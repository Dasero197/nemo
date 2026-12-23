//! Vues des questions : génération, liste, révision, export Anki et accumulation.

use super::*;
use nemo_fs::ReadablePath;

pub(crate) fn emit_questions_generated_outcome(
    json: bool,
    outcome: &nemo_app::QuestionDraftGenerationOutcome,
) -> Result<()> {
    let title = if outcome.reused_existing {
        "Questions existantes — entrées identiques, aucun appel IA"
    } else {
        "Questions générées — brouillons à relire"
    };
    let mut model =
        presentation_from_data(title, outcome)?.with_badge(PresentationBadge::info("BROUILLONS"));
    let mut kv = KeyValueGroup::new();
    kv.add("Digest", format!("{} · {}", outcome.session_title, outcome.digest_run_reference))
        .add(
            "Questions / doublons ignorés",
            format!("{} / {}", outcome.generated_count, outcome.duplicate_count),
        )
        .add("Maximum configuré", outcome.max_questions.to_string())
        .add(
            "Fournisseur",
            format!(
                "{} / {} / {}",
                outcome.provider_profile_id, outcome.provider_kind, outcome.model
            ),
        )
        .add("Manifeste", outcome.manifest_path.clone());
    model.add_key_values(kv);
    if let Some(paragraph) = dropped_questions_paragraph(&outcome.dropped_reasons) {
        model.add_paragraph(paragraph);
    }

    if outcome.questions.is_empty() {
        model.add_paragraph("Aucune nouvelle question distincte et exploitable n'a été créée.");
    } else {
        model.add_paragraph(format!("Référence du cours : {}", outcome.course_reference));
        for question in &outcome.questions {
            model.add_heading(format!(
                "Question {} · version {} · {}",
                question.question_reference,
                question.version_reference,
                question_type_label(&question.question_type)
            ));
            model.add_paragraph(question.prompt.clone());
        }
        model.add_paragraph(format!(
            "Revue : `{}`",
            crate::cli::hints::question_review(&outcome.course_reference)
        ));
    }
    model.add_paragraph(
        "Les propositions restent des brouillons immuables ; aucune question n'est activée avant la revue et l'approbation d'une version.",
    );
    emit_presentation(json, &model)
}

pub(crate) fn emit_question_created(
    json: bool,
    question: &nemo_domain::QuizQuestion,
    version: &nemo_domain::QuestionVersion,
) -> Result<()> {
    let data = serde_json::json!({"question": question, "version": version});
    let mut model = presentation_from_data("Question créée", &data)?
        .with_badge(PresentationBadge::info("BROUILLON"));
    let mut kv = KeyValueGroup::new();
    kv.add("Référence", question.id.short_ref())
        .add(
            "Type / cours",
            format!("{} · {}", question.question_type.label(), question.course_id.short_ref()),
        )
        .add(
            format!("Version v{}", version.version_no),
            format!("{} · brouillon", version.id.short_ref()),
        );
    model.add_key_values(kv);
    super::questions::add_question_versions(&mut model, std::slice::from_ref(version));
    model.add_paragraph(format!(
        "Elle reste en brouillon ; lance `{}` pour la revue.",
        crate::cli::hints::question_review(&question.course_id.short_ref())
    ));
    emit_presentation(json, &model)
}

pub(crate) fn emit_question_list(
    json: bool,
    questions: &[nemo_app::QuestionListEntry],
) -> Result<()> {
    let mut model = presentation_from_data("Banque de questions", questions)?;
    if questions.is_empty() {
        model.add_paragraph("Aucune question dans ce cours pour ce filtre.");
        return emit_presentation(json, &model);
    }

    let mut table =
        PresentationTable::new(["Réf.", "Type", "État", "Version"]).with_status_columns([2]);
    for entry in questions {
        table.add_row([
            entry.question.id.short_ref(),
            entry.question.question_type.label().to_owned(),
            entry.question.state.label().to_owned(),
            format!(
                "v{} · {}",
                entry.latest_version_no.unwrap_or(0),
                entry
                    .latest_version_state
                    .map_or_else(|| "sans version".to_owned(), |value| value.label().to_owned())
            ),
        ]);
    }
    model.add_table(table);

    let mut prompts = KeyValueGroup::with_title("Énoncés");
    for entry in questions {
        prompts.add(
            format!("Énoncé {}", entry.question.id.short_ref()),
            entry.latest_prompt.as_deref().unwrap_or("(aucune version)"),
        );
    }
    model.add_key_values(prompts);
    emit_presentation(json, &model)
}

pub(crate) fn emit_question_revised(
    json: bool,
    version: &nemo_domain::QuestionVersion,
) -> Result<()> {
    let mut model = presentation_from_data("Nouvelle version créée", version)?
        .with_badge(PresentationBadge::info("BROUILLON"));
    let mut kv = KeyValueGroup::new();
    kv.add("Version", format!("{} · v{} · brouillon", version.id.short_ref(), version.version_no));
    model.add_key_values(kv);
    super::questions::add_question_versions(&mut model, std::slice::from_ref(version));
    model.add_paragraph(
        "La version précédente est conservée ; lance `nemo iter start questions --course <course-ref>` pour revoir la dernière version.",
    );
    emit_presentation(json, &model)
}

pub(crate) fn emit_anki_exported(json: bool, cards_count: usize, output_path: &Path) -> Result<()> {
    let data = serde_json::json!({
        "status": "exported",
        "format": "anki_tsv",
        "cards": cards_count,
        "path": output_path,
    });
    let mut model = presentation_from_data("Export Anki créé", &data)?
        .with_badge(PresentationBadge::success("OK"));
    let mut kv = KeyValueGroup::new();
    kv.add("Cartes", cards_count.to_string()).add("Fichier", output_path.readable());
    model.add_key_values(kv);
    model.add_paragraph(
        "Importe le fichier dans Anki avec le séparateur tabulation et les champs recto, verso, tags.",
    );
    emit_presentation(json, &model)
}

pub(crate) fn emit_accumulated_questions(
    json: bool,
    outcome: &nemo_app::AccumulatedQuestionsOutcome,
) -> Result<()> {
    let mut model = presentation_from_data("Questions accumulées (multi-runs)", outcome)?;
    let mut kv = KeyValueGroup::new();
    kv.add("Séance", short_or_full(&outcome.session_id))
        .add("Runs utilisés", outcome.runs_used.len().to_string())
        .add("Total accumulé", outcome.total_accumulated.to_string())
        .add("Doublons détectés", outcome.deduplicated_count.to_string());
    model.add_key_values(kv);
    if outcome.questions.is_empty() {
        model.add_paragraph("Aucune question validée trouvée pour les runs demandés.");
    } else {
        let mut table =
            PresentationTable::new(["Type", "Version", "Énoncé", "Run source", "Doublon"]);
        for entry in &outcome.questions {
            table.add_row([
                entry.question_type.clone(),
                entry.version_reference.clone(),
                entry.prompt_preview.clone(),
                entry.source_run_id.clone(),
                if entry.is_duplicate { "oui" } else { "non" }.to_owned(),
            ]);
        }
        model.add_table(table);
    }
    emit_presentation(json, &model)
}

/// Tableau lisible des paires proches (questions ou notions) : références courtes,
/// extraits, similarité et doublon exact. Les objets complets restent dans `data`.
pub(crate) fn emit_similarities(
    json: bool,
    title: &str,
    empty_message: &str,
    comparisons: &[nemo_app::ResourceSimilarity],
) -> Result<()> {
    let mut model = presentation_from_data(title, comparisons)?;
    if comparisons.is_empty() {
        model.add_paragraph(empty_message);
        return emit_presentation(json, &model);
    }
    let short = |id: &str| nemo_domain::short_ref_from_str(id).unwrap_or_else(|| id.to_owned());
    let mut table = PresentationTable::new(["Réf. A", "Réf. B", "Similarité", "Doublon exact"]);
    for pair in comparisons {
        table.add_row([
            short(&pair.left_id),
            short(&pair.right_id),
            format!("{} %", pair.similarity_percent),
            if pair.exact_duplicate { "oui" } else { "non" }.to_owned(),
        ]);
    }
    model.add_table(table);
    let mut texts = KeyValueGroup::with_title("Textes comparés");
    for pair in comparisons {
        texts.add(
            format!("{} / {}", short(&pair.left_id), short(&pair.right_id)),
            format!("« {} » et « {} »", pair.left_label, pair.right_label),
        );
    }
    model.add_key_values(texts);
    emit_presentation(json, &model)
}

fn question_type_label(raw: &str) -> &str {
    match raw {
        "single_choice" => "choix unique",
        "multi_select" => "choix multiples",
        "true_false" => "vrai ou faux",
        "open_question" => "question ouverte",
        other => other,
    }
}

fn question_version_state_label(raw: &str) -> &str {
    match raw {
        "draft" => "brouillon",
        "pending_review" => "en attente de revue",
        "approved" | "active" => "approuvée",
        "rejected" => "rejetée",
        "archived" => "archivée",
        other => other,
    }
}

fn short_id_text(value: &serde_json::Value) -> String {
    let text = value.as_str().unwrap_or_default();
    short_ref_from_str(text).unwrap_or_else(|| text.to_owned())
}

/// Contenu d'une version de question soumise à la revue (`nemo iter start|show questions`) :
/// l'énoncé, les options avec les bonnes réponses marquées, les notions et les preuves.
/// Les identifiants complets du document `details` laissent place à des références courtes.
pub(crate) fn question_review_details(details: &serde_json::Value) -> PresentationModel {
    let mut model = PresentationModel::new();
    let text = |key: &str| details.get(key).and_then(serde_json::Value::as_str);
    let mut kv = KeyValueGroup::new();
    if let Some(kind) = text("question_type") {
        kv.add("Type", question_type_label(kind));
    }
    if let Some(id) = details.get("question_id") {
        kv.add("Question", short_id_text(id));
    }
    if let Some(number) = details.get("version_no").and_then(serde_json::Value::as_u64) {
        kv.add("Version", number.to_string());
    }
    if let Some(state) = text("version_state") {
        kv.add("État de la version", question_version_state_label(state));
    }
    if let Some(state) = text("question_state") {
        kv.add("État de la question", question_version_state_label(state));
    }
    model.add_key_values(kv);
    if let Some(prompt) = text("prompt") {
        model.add_heading("Énoncé");
        model.add_paragraph(prompt);
    }
    if let Some(options) = details.get("options").and_then(serde_json::Value::as_array) {
        model.add_heading("Options");
        let mut table = PresentationTable::new(["Clé", "Option", "Bonne réponse"]);
        for option in options {
            table.add_row([
                option.get("key").and_then(serde_json::Value::as_str).unwrap_or("—").to_owned(),
                option.get("text").and_then(serde_json::Value::as_str).unwrap_or("—").to_owned(),
                if option.get("is_correct").and_then(serde_json::Value::as_bool) == Some(true) {
                    "oui"
                } else {
                    "non"
                }
                .to_owned(),
            ]);
        }
        model.add_table(table);
    }
    if let Some(explanation) = text("explanation") {
        model.add_heading("Explication");
        model.add_paragraph(explanation);
    }
    if let Some(topics) = details.get("topic_ids").and_then(serde_json::Value::as_array)
        && !topics.is_empty()
    {
        model.add_paragraph(format!(
            "Notions : {}",
            topics.iter().map(short_id_text).collect::<Vec<_>>().join(", ")
        ));
    }
    if let Some(evidence) = details.get("evidence").and_then(serde_json::Value::as_array)
        && !evidence.is_empty()
    {
        model.add_heading("Preuves");
        for proof in evidence {
            let resource = proof.get("material_id").map(short_id_text).unwrap_or_default();
            let position =
                if let Some(page) = proof.get("page_number").and_then(serde_json::Value::as_u64) {
                    format!("page {page}")
                } else if let (Some(start), Some(end)) = (
                    proof.get("start_ms").and_then(serde_json::Value::as_u64),
                    proof.get("end_ms").and_then(serde_json::Value::as_u64),
                ) {
                    format!(
                        "{}–{}",
                        format_transcript_timestamp(start, '.'),
                        format_transcript_timestamp(end, '.')
                    )
                } else {
                    "extrait texte".to_owned()
                };
            let quote = proof
                .get("quote_or_excerpt")
                .and_then(serde_json::Value::as_str)
                .map(|quote| format!(" — « {} »", quote.replace('\n', " ")))
                .unwrap_or_default();
            model.add_paragraph(format!("Ressource {resource} · {position}{quote}"));
        }
    }
    model
}
