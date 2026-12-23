// Internal helpers for the service layer.
use super::*;

pub(super) fn digest_evidence_sources(
    packet: &DigestPreparedPacket,
) -> Result<Vec<DigestEvidenceSource>, AppError> {
    let mut sources = BTreeMap::<String, DigestEvidenceSource>::new();
    let mut chunk_ids = HashSet::with_capacity(packet.chunks.len());
    for chunk in &packet.chunks {
        if chunk.chunk_id.trim().is_empty()
            || !chunk_ids.insert(chunk.chunk_id.as_str())
            || chunk.source_id.trim().is_empty()
            || chunk.source_kind.trim().is_empty()
            || chunk.source_title.trim().is_empty()
            || chunk.source_media_kind.trim().is_empty()
            || chunk.content.trim().is_empty()
        {
            return Err(CoreError::Conflict(
                "le paquet digest contient un extrait vide ou dupliqué".to_owned(),
            )
            .into());
        }
        let resource_id = chunk.source_id.clone();
        let allow_resource_only = chunk.source_format == "text_file";
        let source = sources.entry(resource_id.clone()).or_insert_with(|| DigestEvidenceSource {
            resource_id,
            session_id: Some(packet.session_id.clone()),
            page_numbers: Vec::new(),
            time_ranges: Vec::new(),
            text_chunks: Vec::new(),
            allow_resource_only,
        });
        if source.allow_resource_only != allow_resource_only {
            return Err(CoreError::Conflict(format!(
                "les formats de provenance de la ressource `{}` sont incohérents",
                chunk.source_id
            ))
            .into());
        }
        match (chunk.source_format.as_str(), chunk.page_number, chunk.start_ms, chunk.end_ms) {
            ("pdf_page", Some(page), None, None)
                if page > 0 && chunk.source_revision_id.is_none() =>
            {
                source.page_numbers.push(page);
            }
            ("approved_transcript", None, Some(start_ms), Some(end_ms))
                if start_ms < end_ms
                    && chunk
                        .source_revision_id
                        .as_deref()
                        .is_some_and(|value| !value.trim().is_empty()) =>
            {
                source.time_ranges.push(DigestTimeRange { start_ms, end_ms });
            }
            ("text_file", None, None, None) if chunk.source_revision_id.is_none() => {
                source.text_chunks.push(chunk.content.clone());
            }
            _ => {
                return Err(CoreError::Conflict(format!(
                    "les coordonnées de provenance de l'extrait `{}` sont invalides",
                    chunk.chunk_id
                ))
                .into());
            }
        }
    }
    let mut result = sources.into_values().collect::<Vec<_>>();
    for source in &mut result {
        source.page_numbers.sort_unstable();
        source.page_numbers.dedup();
        source.time_ranges.sort_by_key(|range| (range.start_ms, range.end_ms));
        source.time_ranges.dedup();
    }
    Ok(result)
}

pub(super) fn export_reviewed_items(
    review: &DigestReviewDraft,
) -> Result<Vec<ReviewedDigestItem>, AppError> {
    review
        .items
        .iter()
        .map(|reviewed| {
            let review_state = match reviewed.review_state.as_str() {
                "approved" => ExportReviewState::Approved,
                "rejected" => ExportReviewState::Rejected,
                "needs_review" => ExportReviewState::Pending,
                "unsupported" => ExportReviewState::Unsupported,
                state => {
                    return Err(CoreError::Conflict(format!(
                        "état de revue digest inconnu pour l'export : {state}"
                    ))
                    .into());
                }
            };
            Ok(ReviewedDigestItem { item: reviewed.item.clone(), review_state })
        })
        .collect()
}

pub(super) fn validate_review_item_ids(
    items: &[StoredDigestReviewItem],
    digest: &nemo_domain::digest::DigestDraft,
) -> Result<(), AppError> {
    let known_ids = digest.items.iter().map(|item| item.id.as_str()).collect::<HashSet<_>>();
    if items.iter().any(|item| !known_ids.contains(item.item_id.as_str())) {
        return Err(CoreError::Conflict(
            "l'historique de revue référence un élément absent du digest immuable".to_owned(),
        )
        .into());
    }
    Ok(())
}

/// Actions que `last_action` d'un snapshot de revue peut porter ; l'énumération du schéma
/// `digest-review-snapshot.schema.json` doit rester identique (un test le vérifie).
pub(super) const REVIEW_LAST_ACTIONS: [&str; 4] =
    ["approve", "reject", "edit", "correct_and_approve"];

pub(super) fn validate_stored_review_items(
    items: &[StoredDigestReviewItem],
) -> Result<(), AppError> {
    let mut seen = HashSet::with_capacity(items.len());
    for item in items {
        if item.item_id.trim().is_empty()
            || item.item_id.chars().count() > 128
            || !seen.insert(item.item_id.as_str())
            || !matches!(item.review_state.as_str(), "needs_review" | "approved" | "rejected")
            || !REVIEW_LAST_ACTIONS.contains(&item.last_action.as_str())
            || (item.review_state == "approved"
                && !matches!(item.last_action.as_str(), "approve" | "correct_and_approve"))
            || (item.review_state == "rejected"
                && (item.last_action != "reject" || item.reason.is_none()))
            || (item.review_state != "rejected" && item.reason.is_some())
            || (item.last_action == "reject" && item.review_state != "rejected")
            || (item.last_action == "approve" && item.review_state != "approved")
            || (item.last_action == "edit"
                && (item.review_state != "needs_review"
                    || (item.content_override.is_none()
                        && item.latex_override.is_none()
                        && item.explanation_override.is_none())))
            || (item.last_action == "correct_and_approve"
                && (item.review_state != "approved"
                    || (item.content_override.is_none()
                        && item.latex_override.is_none()
                        && item.explanation_override.is_none())))
            || DateTime::parse_from_rfc3339(&item.updated_at).is_err()
            || item.content_override.as_ref().is_some_and(|content| {
                content.trim().is_empty()
                    || content.chars().count() > MAX_DIGEST_REVIEW_CONTENT_CHARS
                    || content.chars().any(|character| {
                        character.is_control() && !matches!(character, '\n' | '\r' | '\t')
                    })
            })
            || item.latex_override.as_ref().is_some_and(|latex| {
                latex.trim().is_empty()
                    || latex.chars().count() > 20_000
                    || latex.chars().any(|character| {
                        character.is_control() && !matches!(character, '\n' | '\r' | '\t')
                    })
            })
            || item.explanation_override.as_ref().is_some_and(|explanation| {
                explanation.trim().is_empty()
                    || explanation.chars().count() > 20_000
                    || explanation.chars().any(|character| {
                        character.is_control() && !matches!(character, '\n' | '\r' | '\t')
                    })
            })
            || item.reason.as_ref().is_some_and(|reason| {
                reason.trim().is_empty()
                    || reason.chars().count() > MAX_DIGEST_REVIEW_REASON_CHARS
                    || reason.chars().any(char::is_control)
            })
        {
            return Err(CoreError::Conflict(
                "entrée de revue stockée invalide ou dupliquée".to_owned(),
            )
            .into());
        }
    }
    Ok(())
}

pub(super) fn validate_digest_review_reason(reason: &str) -> Result<(), AppError> {
    if reason.trim().is_empty()
        || reason.chars().count() > MAX_DIGEST_REVIEW_REASON_CHARS
        || nemo_domain::has_disallowed_text_char(reason, false)
    {
        return Err(CoreError::Conflict(format!(
            "le motif de rejet doit contenir entre 1 et {MAX_DIGEST_REVIEW_REASON_CHARS} caractères sans caractères de contrôle ni invisibles"
        )).into());
    }
    Ok(())
}

/// Limite du LaTeX et de l'explication d'une correction.
const MAX_DIGEST_REVIEW_FIELD_CHARS: usize = 20_000;

pub(super) fn validate_digest_correction_fields(
    content: Option<&str>,
    latex: Option<&str>,
    explanation: Option<&str>,
) -> Result<(), AppError> {
    if content.is_none() && latex.is_none() && explanation.is_none() {
        return Err(CoreError::Conflict(
            "indique au moins un champ à corriger : contenu, LaTeX ou explication".to_owned(),
        )
        .into());
    }
    let fields = [
        ("le contenu corrigé", content, MAX_DIGEST_REVIEW_CONTENT_CHARS),
        ("le LaTeX corrigé", latex, MAX_DIGEST_REVIEW_FIELD_CHARS),
        ("l'explication corrigée", explanation, MAX_DIGEST_REVIEW_FIELD_CHARS),
    ];
    for (label, value, maximum) in fields {
        if value.is_some_and(|value| {
            value.is_empty()
                || value.chars().count() > maximum
                || nemo_domain::has_disallowed_text_char(value, true)
        }) {
            return Err(CoreError::Conflict(format!(
                "{label} doit contenir entre 1 et {maximum} caractères sans caractères de contrôle ni invisibles"
            ))
            .into());
        }
    }
    Ok(())
}

pub(super) fn digest_item_kind_label(kind: nemo_domain::digest::DigestItemKind) -> &'static str {
    match kind {
        nemo_domain::digest::DigestItemKind::CourseOutline => "Plan du cours",
        nemo_domain::digest::DigestItemKind::Section => "Section",
        nemo_domain::digest::DigestItemKind::Summary => "Résumé",
        nemo_domain::digest::DigestItemKind::Definition => "Définition",
        nemo_domain::digest::DigestItemKind::Formula => "Formule",
        nemo_domain::digest::DigestItemKind::Example => "Exemple",
        nemo_domain::digest::DigestItemKind::Exercise => "Exercice",
        nemo_domain::digest::DigestItemKind::ProfessorEmphasis => {
            "Point souligné par le professeur"
        }
        nemo_domain::digest::DigestItemKind::Uncertainty => "Point à clarifier",
        nemo_domain::digest::DigestItemKind::GlossaryEntry => "Entrée de glossaire",
        nemo_domain::digest::DigestItemKind::FlashcardDraft => "Carte mémoire proposée",
        nemo_domain::digest::DigestItemKind::QuestionDraft => "Question proposée",
        nemo_domain::digest::DigestItemKind::EssentialPoint => "Point essentiel",
        nemo_domain::digest::DigestItemKind::ComprehensionQuestion => "Question de compréhension",
        nemo_domain::digest::DigestItemKind::Application => "Application pratique",
        nemo_domain::digest::DigestItemKind::KeyCommand => "Commande clé",
        nemo_domain::digest::DigestItemKind::Comparison => "Comparaison",
        nemo_domain::digest::DigestItemKind::ExamGuidance => "Préparation à l'évaluation",
        nemo_domain::digest::DigestItemKind::RevisionChecklist => "Liste de révision",
        nemo_domain::digest::DigestItemKind::Principle => "Principe",
        nemo_domain::digest::DigestItemKind::Prerequisite => "Prérequis",
        nemo_domain::digest::DigestItemKind::TheoremOrLaw => "Théorème ou loi",
        nemo_domain::digest::DigestItemKind::Assumption => "Hypothèse",
        nemo_domain::digest::DigestItemKind::ProofOutline => "Ébauche de démonstration",
        nemo_domain::digest::DigestItemKind::Algorithm => "Algorithme",
        nemo_domain::digest::DigestItemKind::Procedure => "Procédure",
        nemo_domain::digest::DigestItemKind::WorkflowStep => "Étape de workflow",
        nemo_domain::digest::DigestItemKind::CaseStudy => "Étude de cas",
        nemo_domain::digest::DigestItemKind::Counterexample => "Contre-exemple",
        nemo_domain::digest::DigestItemKind::Analogy => "Analogie",
        nemo_domain::digest::DigestItemKind::Limitation => "Limite",
        nemo_domain::digest::DigestItemKind::TradeOff => "Compromis",
        nemo_domain::digest::DigestItemKind::CommonPitfall => "Piège courant",
    }
}

pub(super) fn digest_origin_label(origin: nemo_domain::digest::DigestOriginType) -> &'static str {
    match origin {
        nemo_domain::digest::DigestOriginType::SourceExtracted => "Extrait des sources",
        nemo_domain::digest::DigestOriginType::SourceSynthesized => "Synthèse des sources",
        nemo_domain::digest::DigestOriginType::AiEnriched => {
            "Complément généré par Nemo — non présent dans les sources"
        }
        nemo_domain::digest::DigestOriginType::LegacyUnknown => "Provenance historique inconnue",
    }
}

/// Fins de ligne que Markdown ou un lecteur de texte peuvent traiter comme un saut de ligne.
fn is_line_break(character: char) -> bool {
    matches!(character, '\r' | '\u{0085}' | '\u{2028}' | '\u{2029}')
}

/// Texte venu du modèle, sur une seule ligne : tout saut de ligne devient une espace.
fn markdown_single_line(text: &str) -> String {
    let mut single = String::with_capacity(text.len());
    for character in text.trim().chars() {
        single.push(if character == '\n' || is_line_break(character) { ' ' } else { character });
    }
    escape_markdown_line(&single, false)
}

/// Texte venu du modèle, sur plusieurs lignes : les débuts de ligne qui changeraient la structure
/// de la note (titre, bloc de code, HTML, soulignement de titre) sont neutralisés, et un
/// commentaire HTML ouvert en cours de ligne ne peut plus avaler la suite. Quand
/// `first_line_follows_label` est vrai, la première ligne suit un libellé sur la même ligne : elle
/// n'est pas un début de ligne.
fn markdown_multiline(text: &str, first_line_follows_label: bool) -> String {
    let normalized =
        text.trim().replace("\r\n", "\n").replace(|character: char| is_line_break(character), "\n");
    normalized
        .split('\n')
        .enumerate()
        .map(|(index, line)| escape_markdown_line(line, !(index == 0 && first_line_follows_label)))
        .collect::<Vec<_>>()
        .join("\n")
}

fn escape_markdown_line(line: &str, at_line_start: bool) -> String {
    let line = line.replace("<!--", "&lt;!--");
    if !at_line_start {
        return line;
    }
    let indent = line.len() - line.trim_start_matches(' ').len();
    let rest = &line[indent..];
    let structural = rest.starts_with('#')
        || rest.starts_with("```")
        || rest.starts_with("~~~")
        || rest.starts_with('<')
        || rest.starts_with("$$")
        || rest.starts_with("---")
        || rest.starts_with("===");
    if structural { format!("{}\\{rest}", &line[..indent]) } else { line }
}

/// Formule LaTeX affichée entre `$$` : une ligne `$$` du modèle fermerait le bloc trop tôt, et
/// une ligne de clôture de code ouvrirait un bloc de code qui avalerait la suite de la note.
fn markdown_latex(latex: &str) -> String {
    let mut latex = latex
        .trim()
        .replace("\r\n", "\n")
        .replace(|character: char| is_line_break(character), "\n");
    // Une série de trois dollars ou plus resterait fermante après un seul remplacement.
    while latex.contains("$$") {
        latex = latex.replace("$$", "$ $");
    }
    latex
        .replace("<!--", "&lt;!--")
        .split('\n')
        .map(|line| {
            let rest = line.trim_start_matches(' ');
            if rest.starts_with("```") || rest.starts_with("~~~") {
                format!("{}\\{rest}", &line[..line.len() - rest.len()])
            } else {
                line.to_owned()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub(super) fn render_approved_digest_markdown(
    session: &Session,
    course: &Course,
    year: &AcademicYear,
    run_id: &str,
    review_revision: u64,
    items: &[&DigestReviewItem],
) -> String {
    use std::fmt::Write as _;
    let mut markdown = String::new();
    let _ = writeln!(markdown, "# {}", session.title);
    let _ = writeln!(markdown);
    let _ = writeln!(markdown, "- **Cours :** {}", course.name);
    let _ = writeln!(markdown, "- **Année académique :** {}", year.label);
    let _ = writeln!(markdown, "- **Date :** {}", session.session_date);
    let _ = writeln!(markdown, "- **Run digest :** {}", run_id);
    let _ = writeln!(markdown, "- **Révision de revue :** {}", review_revision);
    let _ = writeln!(markdown);
    let _ = writeln!(
        markdown,
        "<!-- Generated by Nemo; source digest run {run_id}; review revision {review_revision}. -->"
    );
    for reviewed in items {
        let item = &reviewed.item;
        let _ = writeln!(markdown, "## {} — `{}`", digest_item_kind_label(item.kind), item.id);
        let _ = writeln!(markdown);
        let _ = writeln!(
            markdown,
            "**Origine :** {}",
            digest_origin_label(item.effective_origin_type())
        );
        if let Some(subtype) = item.subtype.as_deref() {
            let _ = writeln!(markdown, "**Sous-type :** {}", markdown_single_line(subtype));
        }
        if item.effective_origin_type() == nemo_domain::digest::DigestOriginType::AiEnriched
            && let Some(origin) = item.origin.as_ref()
            && !origin.derived_from_item_ids.is_empty()
        {
            let _ = writeln!(
                markdown,
                "**Éléments sources liés :** {}",
                origin.derived_from_item_ids.join(", ")
            );
        }
        let _ = writeln!(markdown);
        let _ = writeln!(markdown, "{}", markdown_multiline(&item.content, false));
        if let Some(importance) = item.importance {
            let label = match importance {
                nemo_domain::digest::DigestImportance::Essential => "essentielle",
                nemo_domain::digest::DigestImportance::Important => "importante",
                nemo_domain::digest::DigestImportance::Supplementary => "complémentaire",
            };
            let _ = writeln!(markdown, "\n**Importance :** {label}");
        }
        if !item.purposes.is_empty() {
            let purposes = item
                .purposes
                .iter()
                .map(|purpose| match purpose {
                    nemo_domain::digest::DigestPurpose::Memorize => "mémoriser",
                    nemo_domain::digest::DigestPurpose::Understand => "comprendre",
                    nemo_domain::digest::DigestPurpose::Apply => "appliquer",
                    nemo_domain::digest::DigestPurpose::Revise => "réviser",
                    nemo_domain::digest::DigestPurpose::PrepareExam => "préparer une évaluation",
                })
                .collect::<Vec<_>>()
                .join(", ");
            let _ = writeln!(markdown, "**Finalités :** {purposes}");
        }
        if let Some(presentation) = item.presentation.as_ref() {
            if let Some(compact) = presentation.compact.as_deref() {
                let _ = writeln!(
                    markdown,
                    "\n**Version compacte :** {}",
                    markdown_multiline(compact, true)
                );
            }
            if let Some(detailed) = presentation.detailed.as_deref() {
                let _ = writeln!(
                    markdown,
                    "\n**Version développée :** {}",
                    markdown_multiline(detailed, true)
                );
            }
        }
        if let Some(latex) = item.latex.as_deref() {
            let _ = writeln!(markdown);
            let _ = writeln!(markdown, "$$");
            let _ = writeln!(markdown, "{}", markdown_latex(latex));
            let _ = writeln!(markdown, "$$");
        }
        if let Some(explanation) = item.explanation.as_deref() {
            let _ = writeln!(markdown);
            let _ =
                writeln!(markdown, "**Explication :** {}", markdown_multiline(explanation, true));
        }
        if !item.topic_ids.is_empty() {
            let _ = writeln!(markdown);
            let _ = writeln!(markdown, "**Topics :** {}", item.topic_ids.join(", "));
        }
        if !item.evidence.is_empty() {
            let _ = writeln!(markdown);
            let _ = writeln!(markdown, "**Sources :**");
            for evidence in &item.evidence {
                let resource = nemo_domain::short_ref_from_str(&evidence.resource_id)
                    .unwrap_or_else(|| evidence.resource_id.clone());
                let mut reference = format!("ressource `{resource}`");
                if let Some(session_id) = evidence.session_id.as_deref() {
                    let session_reference = nemo_domain::short_ref_from_str(session_id)
                        .unwrap_or_else(|| session_id.to_owned());
                    reference.push_str(&format!(", séance `{session_reference}`"));
                }
                if let Some(page) = evidence.page_number {
                    reference.push_str(&format!(", page {page}"));
                }
                if let (Some(start), Some(end)) = (evidence.start_ms, evidence.end_ms) {
                    reference.push_str(&format!(", {}–{} ms", start, end));
                }
                let _ = writeln!(markdown, "- {reference}");
                if let Some(quote) = evidence.quote_or_excerpt.as_deref() {
                    let _ = writeln!(markdown, "  > {}", markdown_single_line(quote));
                }
            }
        }
        let _ = writeln!(markdown);
    }
    markdown
}

pub(super) fn validate_digest_topics(draft: &DigestDraft) -> Result<(), nemo_ai::LlmError> {
    ensure_no_digest_topics(draft.items.iter().map(|item| item.topic_ids.as_slice()))
}

/// Même règle sur les éléments d'un fragment Map : refusée à l'unité, avant le checkpoint.
/// Le run échoue dès cette unité (le moteur ne la retente pas) ; `nemo digest resume` ne rejoue
/// que cette unité, au lieu de payer tous les appels puis d'échouer à la fin.
pub(super) fn validate_fragment_topics(
    fragment: &crate::ai_contracts::DigestFragment,
) -> Result<(), nemo_ai::LlmError> {
    ensure_no_digest_topics(fragment.items.iter().map(|item| item.topic_ids.as_slice()))
}

fn ensure_no_digest_topics<'a>(
    mut topic_lists: impl Iterator<Item = &'a [String]>,
) -> Result<(), nemo_ai::LlmError> {
    if topic_lists.any(|topic_ids| !topic_ids.is_empty()) {
        return Err(nemo_ai::LlmError::InvalidResult(
            "le paquet courant ne fournit aucun identifiant de topic approuvé ; topic_ids doit rester vide".to_owned(),
        ));
    }
    Ok(())
}

pub(super) fn digest_run_summary(location: &DigestRunLocation) -> DigestRunSummary {
    DigestRunSummary {
        run_id: location.run_id.to_string(),
        run_reference: location.run_id.short_ref(),
        created_at: location.created_at.to_rfc3339(),
        provider_profile_id: location.provider_profile_id.clone(),
        provider_kind: location.provider_kind.clone(),
        model: location.model.clone(),
        item_count: location.digest.items.len(),
    }
}

/// Identifiant attribué par rang en Map/Reduce (`digest-item-000001`) : il ne
/// désigne pas le même élément d'un run à l'autre.
fn is_positional_item_id(id: &str) -> bool {
    id.strip_prefix("digest-item-")
        .is_some_and(|rank| !rank.is_empty() && rank.bytes().all(|byte| byte.is_ascii_digit()))
}

fn changed_item_fields(before: &DigestItem, after: &DigestItem) -> Vec<String> {
    let mut changed_fields = Vec::new();
    let mut compare = |name: &str, differs: bool| {
        if differs {
            changed_fields.push(name.to_owned());
        }
    };
    compare("kind", before.kind != after.kind);
    compare("content", before.content != after.content);
    compare("latex", before.latex != after.latex);
    compare("explanation", before.explanation != after.explanation);
    compare("purposes", before.purposes != after.purposes);
    compare("importance", before.importance != after.importance);
    compare("presentation", before.presentation != after.presentation);
    compare("topic_ids", before.topic_ids != after.topic_ids);
    compare("evidence", before.evidence != after.evidence);
    compare("review_state", before.review_state != after.review_state);
    changed_fields
}

/// Compare les éléments de deux runs sans heuristique de similarité :
/// 1. un élément de même type et de même contenu est le même élément, quel que
///    soit son identifiant (ses autres champs peuvent avoir changé) ;
/// 2. les éléments restants sont rapprochés par identifiant, sauf les
///    identifiants positionnels de Map/Reduce, qui ne désignent pas le même
///    élément d'un run à l'autre ;
/// 3. le reste est compté comme ajouté ou supprimé.
pub(super) fn diff_digest_items(
    before: &DigestDraft,
    after: &DigestDraft,
) -> (Vec<DigestItem>, Vec<DigestItem>, Vec<DigestItemChange>, usize) {
    let mut remaining_before = before.items.iter().collect::<Vec<_>>();
    let mut pairs: Vec<(&DigestItem, &DigestItem)> = Vec::new();
    let mut unpaired_after = Vec::new();
    for after_item in &after.items {
        let same_content = remaining_before.iter().position(|before_item| {
            before_item.kind == after_item.kind && before_item.content == after_item.content
        });
        match same_content {
            Some(index) => pairs.push((remaining_before.remove(index), after_item)),
            None => unpaired_after.push(after_item),
        }
    }
    let mut added = Vec::new();
    for after_item in unpaired_after {
        let same_id = (!is_positional_item_id(&after_item.id))
            .then(|| {
                remaining_before.iter().position(|before_item| before_item.id == after_item.id)
            })
            .flatten();
        match same_id {
            Some(index) => pairs.push((remaining_before.remove(index), after_item)),
            None => added.push(after_item.clone()),
        }
    }
    let removed = remaining_before.into_iter().cloned().collect::<Vec<_>>();

    let mut changed = Vec::new();
    let mut unchanged = 0_usize;
    for (before_item, after_item) in pairs {
        let changed_fields = changed_item_fields(before_item, after_item);
        if changed_fields.is_empty() {
            unchanged = unchanged.saturating_add(1);
        } else {
            changed.push(DigestItemChange {
                item_id: after_item.id.clone(),
                changed_fields,
                before: before_item.clone(),
                after: after_item.clone(),
            });
        }
    }
    (added, removed, changed, unchanged)
}

pub(super) fn digest_source_coverage_snapshot(
    draft: &DigestDraft,
    available_source_ids: &[String],
) -> Result<(DigestSourceCoverageSnapshot, BTreeMap<String, usize>), AppError> {
    let available = available_source_ids.iter().cloned().collect::<HashSet<_>>();
    let mut evidence_counts = BTreeMap::<String, usize>::new();
    for item in &draft.items {
        for evidence in &item.evidence {
            if !available.contains(&evidence.resource_id) {
                return Err(CoreError::Conflict(format!(
                    "la preuve de l'élément `{}` référence une ressource absente du manifeste du run",
                    item.id
                ))
                .into());
            }
            let count = evidence_counts.entry(evidence.resource_id.clone()).or_default();
            *count = count.saturating_add(1);
        }
    }
    let cited_source_ids = evidence_counts.keys().cloned().collect::<Vec<_>>();
    let uncited_source_ids = available_source_ids
        .iter()
        .filter(|source_id| !evidence_counts.contains_key(*source_id))
        .cloned()
        .collect::<Vec<_>>();
    let coverage_percent = if available_source_ids.is_empty() {
        None
    } else {
        Some((cited_source_ids.len().saturating_mul(100) / available_source_ids.len()) as u8)
    };
    let evidence_reference_count = evidence_counts.values().copied().sum();
    Ok((
        DigestSourceCoverageSnapshot {
            available_source_ids: available_source_ids.to_vec(),
            cited_source_ids,
            uncited_source_ids,
            evidence_reference_count,
            coverage_percent,
        },
        evidence_counts,
    ))
}

pub(super) fn diff_digest_source_coverage(
    before: &DigestDraft,
    before_source_ids: &[String],
    after: &DigestDraft,
    after_source_ids: &[String],
) -> Result<DigestSourceCoverageDiff, AppError> {
    let (before_snapshot, before_counts) =
        digest_source_coverage_snapshot(before, before_source_ids)?;
    let (after_snapshot, after_counts) = digest_source_coverage_snapshot(after, after_source_ids)?;
    let before_available =
        before_snapshot.available_source_ids.iter().cloned().collect::<HashSet<_>>();
    let after_available =
        after_snapshot.available_source_ids.iter().cloned().collect::<HashSet<_>>();
    let before_cited = before_snapshot.cited_source_ids.iter().cloned().collect::<HashSet<_>>();
    let after_cited = after_snapshot.cited_source_ids.iter().cloned().collect::<HashSet<_>>();

    let added_source_ids = after_snapshot
        .available_source_ids
        .iter()
        .filter(|id| !before_available.contains(*id))
        .cloned()
        .collect();
    let removed_source_ids = before_snapshot
        .available_source_ids
        .iter()
        .filter(|id| !after_available.contains(*id))
        .cloned()
        .collect();
    let newly_cited_source_ids = after_snapshot
        .cited_source_ids
        .iter()
        .filter(|id| !before_cited.contains(*id))
        .cloned()
        .collect();
    let no_longer_cited_source_ids = before_snapshot
        .cited_source_ids
        .iter()
        .filter(|id| !after_cited.contains(*id))
        .cloned()
        .collect();

    let mut all_resource_ids = BTreeMap::<String, ()>::new();
    for id in before_counts.keys().chain(after_counts.keys()) {
        all_resource_ids.insert((*id).clone(), ());
    }
    let mut evidence_count_deltas = Vec::new();
    for resource_id in all_resource_ids.keys() {
        let before_count = before_counts.get(resource_id).copied().unwrap_or(0);
        let after_count = after_counts.get(resource_id).copied().unwrap_or(0);
        if before_count == after_count {
            continue;
        }
        let delta = i64::try_from(after_count).unwrap_or(i64::MAX)
            - i64::try_from(before_count).unwrap_or(i64::MAX);
        evidence_count_deltas.push(DigestEvidenceCountDelta {
            resource_id: resource_id.clone(),
            before_count,
            after_count,
            delta,
        });
    }

    Ok(DigestSourceCoverageDiff {
        before: before_snapshot,
        after: after_snapshot,
        added_source_ids,
        removed_source_ids,
        newly_cited_source_ids,
        no_longer_cited_source_ids,
        evidence_count_deltas,
    })
}

#[cfg(test)]
mod markdown_note_tests {
    use super::{markdown_latex, markdown_multiline, markdown_single_line};

    #[test]
    fn model_text_cannot_open_a_code_block_a_title_or_a_comment() {
        let hostile = "avant ```\n# Titre\n<!-- caché\n---\nfin";
        let rendered = markdown_multiline(hostile, false);
        for line in rendered.lines() {
            assert!(
                !line.starts_with("```")
                    && !line.starts_with('#')
                    && !line.starts_with("<!--")
                    && !line.starts_with("---"),
                "{rendered}"
            );
        }
        assert!(!rendered.contains("<!--"), "{rendered}");
        let fence_at_start = markdown_multiline("```\nx", false);
        assert!(fence_at_start.starts_with("\\```"), "{fence_at_start}");
        // Après un libellé, la première ligne n'est pas un début de ligne.
        assert_eq!(markdown_multiline("# idée", true), "# idée");
    }

    #[test]
    fn every_kind_of_line_break_is_normalised() {
        let text = "a\r\n# b\r# c\u{2028}# d\u{2029}# e\u{0085}# f";
        let rendered = markdown_multiline(text, false);
        assert_eq!(rendered.lines().count(), 6, "{rendered}");
        assert!(rendered.lines().skip(1).all(|line| line.starts_with("\\#")), "{rendered}");
        assert_eq!(markdown_single_line("a\r\nb\u{2028}c\nd"), "a  b c d");
    }

    #[test]
    fn a_formula_cannot_close_its_own_math_block() {
        let latex = markdown_latex("x\n$$\n# y");
        assert!(!latex.contains("$$"), "{latex}");
    }

    #[test]
    fn long_dollar_runs_cannot_close_the_math_block() {
        for raw in ["a$$$", "$$$", "x$$$$y", "$$$$$"] {
            let latex = markdown_latex(raw);
            assert!(!latex.contains("$$"), "{raw} -> {latex}");
        }
    }

    #[test]
    fn a_formula_cannot_open_a_code_block() {
        let latex = markdown_latex("x\n```\ny\n  ~~~\nz");
        assert!(latex.lines().all(|line| !line.trim_start().starts_with("```")), "{latex}");
        assert!(latex.lines().all(|line| !line.trim_start().starts_with("~~~")), "{latex}");
    }

    #[test]
    fn a_text_line_cannot_open_a_math_block() {
        let rendered = markdown_multiline("Texte ```\n# Titre\n<!-- cache\n$$ fin", false);
        assert!(rendered.lines().all(|line| !line.starts_with("$$")), "{rendered}");
        assert!(rendered.lines().last().is_some_and(|line| line.starts_with("\\$$")), "{rendered}");
    }
}

#[cfg(test)]
mod typed_text_tests {
    use super::{validate_digest_correction_fields, validate_digest_review_reason};
    use crate::service::digest_prompt::validate_digest_user_instructions;

    #[test]
    fn typed_digest_text_refuses_bidirectional_and_invisible_characters() {
        assert!(validate_digest_review_reason("Motif clair").is_ok());
        assert!(validate_digest_review_reason("Motif \u{202e}inversé").is_err());
        assert!(
            validate_digest_correction_fields(Some("Texte\nsur deux lignes"), None, None).is_ok()
        );
        for hostile in ["a\u{202e}b", "a\u{200b}b", "a\u{feff}b", "a\u{2066}b"] {
            assert!(validate_digest_correction_fields(Some(hostile), None, None).is_err());
            assert!(validate_digest_correction_fields(None, Some(hostile), None).is_err());
            assert!(validate_digest_correction_fields(None, None, Some(hostile)).is_err());
            assert!(validate_digest_user_instructions(Some(hostile)).is_err());
        }
        assert!(validate_digest_user_instructions(Some("Insiste sur é\u{200d}f")).is_ok());
    }
}
