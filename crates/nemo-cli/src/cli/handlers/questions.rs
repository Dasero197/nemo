use super::*;

pub(crate) const MAX_QUESTION_INPUT_BYTES: u64 = 1024 * 1024;

pub(crate) fn question_input_examples() -> serde_json::Value {
    let topic_id = "00000000-0000-0000-0000-000000000001";
    let material_id = "00000000-0000-0000-0000-000000000002";
    let evidence = serde_json::json!([{
        "material_id": material_id,
        "page_number": 12,
        "quote_or_excerpt": "Remplace cet extrait par une preuve issue de ta ressource."
    }]);
    serde_json::json!({
        "note": concat!(
            "Chaque entrée de examples est un fichier autonome valide. ",
            "Remplace ses UUID par des références existantes dans ton vault."
        ),
        "examples": [
            {
                "question_type": "single_choice",
                "prompt": "Quel est le rôle principal de la photosynthèse ?",
                "options": [
                    {"key":"a","text":"Convertir l'énergie lumineuse en énergie chimique","is_correct":true},
                    {"key":"b","text":"Produire de l'azote atmosphérique","is_correct":false}
                ],
                "explanation": "La photosynthèse stocke l'énergie lumineuse sous forme chimique.",
                "topic_ids": [topic_id],
                "evidence": evidence
            },
            {
                "question_type": "multi_select",
                "prompt": "Quels éléments sont nécessaires à la photosynthèse ?",
                "options": [
                    {"key":"light","text":"Lumière","is_correct":true},
                    {"key":"water","text":"Eau","is_correct":true},
                    {"key":"nitrogen","text":"Diazote","is_correct":false}
                ],
                "explanation": "La lumière et l'eau sont utilisées avec le dioxyde de carbone.",
                "topic_ids": [topic_id],
                "evidence": evidence
            },
            {
                "question_type": "true_false",
                "prompt": "La photosynthèse se déroule uniquement la nuit.",
                "options": [
                    {"key":"true","text":"Vrai","is_correct":false},
                    {"key":"false","text":"Faux","is_correct":true}
                ],
                "explanation": "La phase photo-dépendante requiert de la lumière.",
                "topic_ids": [topic_id],
                "evidence": evidence
            }
        ],
        "accepted_values": [
            {"field":"question_type","values":["single_choice","multi_select","true_false"]},
            {"field":"options[].is_correct","values":[true,false]},
            {"field":"options[].key","format":"1 à 24 caractères : minuscules, chiffres, _, -"},
            {"field":"evidence.location","values":["page_number positif","start_ms >= 0 et end_ms > 0"]}
        ],
        "business_rules": [
            {"question_type":"single_choice","rule":"exactement une option correcte"},
            {"question_type":"multi_select","rule":"au moins une option correcte"},
            {"question_type":"true_false","rule":"clés true et false, exactement une option correcte"}
        ],
        "derived_fields": [
            {"field":"correct_option_ids","rule":"calculé par Nemo depuis options[].is_correct ; ne pas le fournir"}
        ],
        "limits": {
            "prompt_and_explanation_max_chars": 4000,
            "option_count": "2 à 8",
            "option_text_max_chars": 1000,
            "topic_ids_count": "1 à 64, UUID uniques",
            "evidence_count": "1 à 16",
            "excerpt_max_chars": 2000
        }
    })
}

/// Lit un payload JSON de question sans suivre les liens symboliques et avec une taille bornée.
pub(crate) fn read_question_payload(path: &Path) -> Result<QuestionPayload> {
    let metadata = fs::symlink_metadata(path).with_context(|| {
        format!("lecture des métadonnées du fichier question {}", path.display())
    })?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        bail!(
            "le fichier question doit être un fichier régulier, pas un lien symbolique : {}",
            path.display()
        );
    }
    if metadata.len() > MAX_QUESTION_INPUT_BYTES {
        bail!("le fichier question dépasse la limite de {MAX_QUESTION_INPUT_BYTES} octets");
    }
    let bytes = fs::read(path)
        .with_context(|| format!("lecture du fichier question {}", path.display()))?;
    let actual_size =
        u64::try_from(bytes.len()).context("taille du fichier question hors limites")?;
    if actual_size > MAX_QUESTION_INPUT_BYTES {
        bail!("le fichier question dépasse la limite de {MAX_QUESTION_INPUT_BYTES} octets");
    }
    let input: QuestionInputFile = serde_json::from_slice(&bytes).with_context(|| {
        format!("le fichier question {} doit respecter le contrat JSON", path.display())
    })?;
    input.into_payload()
}

pub(crate) fn emit_question_details(json: bool, details: &nemo_app::QuestionDetails) -> Result<()> {
    let question = &details.question;
    let mut model = presentation_from_data(
        format!("Question {} — {}", question.id.short_ref(), question.question_type),
        details,
    )?;
    let mut metadata = presentation::KeyValueGroup::with_title("Question");
    metadata
        .add("Cours", question.course_id.short_ref())
        .add("État", question.state.to_string())
        .add(
            "Version active",
            question
                .active_version_id
                .map(|id| id.short_ref())
                .unwrap_or_else(|| "aucune".to_owned()),
        );
    model.add_key_values(metadata);
    add_question_versions(&mut model, &details.versions);
    emit_presentation(json, &model)
}

pub(crate) fn emit_question_versions(
    json: bool,
    versions: &[nemo_app::QuestionVersion],
) -> Result<()> {
    let mut model = presentation_from_data("Versions de la question", versions)?;
    add_question_versions(&mut model, versions);
    emit_presentation(json, &model)
}

pub(super) fn add_question_versions(
    model: &mut presentation::PresentationModel,
    versions: &[nemo_app::QuestionVersion],
) {
    if versions.is_empty() {
        model.add_paragraph("Aucune version enregistrée.");
        return;
    }

    for version in versions {
        model.add_heading(format!("Version v{} — {}", version.version_no, version.id.short_ref(),));
        let mut metadata = presentation::KeyValueGroup::new();
        metadata
            .add("État", version.state.to_string())
            .add("Créée le", version.created_at.to_string())
            .add("Origine", version.payload.origin.as_str())
            .add("Réponse", version.payload.answer_status.as_str());
        if let Some(approved_at) = version.approved_at.as_ref() {
            metadata.add("Approuvée le", approved_at.to_string());
        }
        model.add_key_values(metadata);
        model.add_paragraph(version.payload.prompt.clone());

        if !version.payload.options.is_empty() {
            model.add_heading("Options de réponse");
            for option in &version.payload.options {
                let correction = match option.is_correct {
                    Some(true) => " · correcte",
                    Some(false) => " · incorrecte",
                    None => "",
                };
                model.add_paragraph(format!("{}{} — {}", option.key, correction, option.text));
            }
        }

        model.add_heading("Explication");
        model.add_paragraph(
            version.payload.explanation.as_deref().unwrap_or("Aucune explication source."),
        );
        if let Some(expected_answer) = version.payload.expected_answer.as_deref() {
            model.add_heading("Réponse attendue présente dans la source");
            model.add_paragraph(expected_answer);
        }
        model.add_heading("Notions");
        model.add_paragraph(
            version
                .payload
                .topic_ids
                .iter()
                .map(|id| id.short_ref())
                .collect::<Vec<_>>()
                .join(", "),
        );

        if !version.payload.evidence.is_empty() {
            model.add_heading("Preuves et provenance");
            for proof in &version.payload.evidence {
                let location = match (proof.page_number, proof.start_ms, proof.end_ms) {
                    (Some(page), None, None) => Some(format!("page {page}")),
                    (None, Some(start), Some(end)) => Some(format!("{start}–{end} ms")),
                    (None, None, None) if proof.quote_or_excerpt.is_some() => None,
                    _ => Some("position invalide".to_owned()),
                };
                model.add_paragraph(match location {
                    Some(location) => {
                        format!("Ressource {} · {location}", proof.material_id.short_ref())
                    }
                    None => format!("Ressource {}", proof.material_id.short_ref()),
                });
                if let Some(quote) = proof.quote_or_excerpt.as_deref() {
                    model.add_paragraph(format!("Citation : {}", quote.replace('\n', " ")));
                }
            }
        }
    }
}

#[cfg(test)]
mod presentation_tests {
    use std::io::Cursor;

    use super::add_question_versions;
    use nemo_core::PresentationModel;
    use nemo_domain::{
        MaterialId, QuestionEvidence, QuestionId, QuestionOption, QuestionPayload, QuestionType,
        QuestionVersion, TopicId,
    };

    #[test]
    fn question_version_presentation_includes_options_explanation_and_evidence()
    -> Result<(), Box<dyn std::error::Error>> {
        let material_id = MaterialId::new();
        let payload = QuestionPayload::new(
            QuestionType::SingleChoice,
            "Quel mécanisme réduit la variance ?",
            vec![
                QuestionOption::new(
                    "a",
                    "La régularisation limite les coefficients excessifs",
                    true,
                )?,
                QuestionOption::new("b", "La mémorisation", false)?,
            ],
            "La pénalisation limite les coefficients excessifs.",
            vec![TopicId::new()],
            vec![QuestionEvidence::new(
                material_id,
                Some(4),
                None,
                None,
                Some(
                    "limiter la complexité du modèle sans introduire de biais excessif".to_owned(),
                ),
            )?],
        )?;
        let version = QuestionVersion::draft(QuestionId::new(), 1, payload)?;
        let mut model = PresentationModel::with_title("Question");
        add_question_versions(&mut model, std::slice::from_ref(&version));

        let mut output = Cursor::new(Vec::new());
        crate::cli::output::render_model_to(&mut output, false, &model, false)?;
        let rendered = String::from_utf8(output.into_inner())?;
        for expected in [
            "Quel mécanisme réduit la variance ?",
            "La régularisation limite les coefficients excessifs",
            "correcte",
            "La pénalisation limite les coefficients excessifs.",
            "limiter la complexité du modèle sans introduire de biais excessif",
            "page 4",
        ] {
            assert!(rendered.contains(expected), "détail de question absent : {expected}");
        }
        Ok(())
    }
}
