//! Vues des questions : génération, liste, révision, export Anki et accumulation.

use super::*;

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
                question.question_reference, question.version_reference, question.question_type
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
            format!("{} · {}", question.question_type, question.course_id.short_ref()),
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
            entry.question.question_type.to_string(),
            entry.question.state.to_string(),
            format!(
                "v{} · {}",
                entry.latest_version_no.unwrap_or(0),
                entry
                    .latest_version_state
                    .map_or_else(|| "sans version".to_owned(), |value| value.to_string())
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
    kv.add("Cartes", cards_count.to_string()).add("Fichier", output_path.display().to_string());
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
    kv.add("Séance", outcome.session_id.clone())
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
