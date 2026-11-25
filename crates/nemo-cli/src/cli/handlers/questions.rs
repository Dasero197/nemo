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

pub(crate) fn print_question_details(details: &nemo_app::QuestionDetails) {
    let question = &details.question;
    print!(
        "{}",
        pretty::heading(&format!(
            "Question {} — {}",
            question.id.short_ref(),
            question.question_type
        ))
    );
    print!("{}", pretty::label_value("Cours", &question.course_id.short_ref()));
    print!("{}", pretty::label_value("État", &question.state.to_string()));
    if let Some(active_id) = question.active_version_id {
        print!("{}", pretty::label_value("Version active", &active_id.short_ref()));
    } else {
        print!("{}", pretty::label_value("Version active", "aucune"));
    }
    print_question_versions(&details.versions);
}

pub(crate) fn print_question_versions(versions: &[nemo_app::QuestionVersion]) {
    if versions.is_empty() {
        println!("Aucune version enregistrée.");
        return;
    }
    for version in versions {
        println!();
        print!(
            "{}",
            pretty::heading(&format!(
                "Version v{} — {}",
                version.version_no,
                version.id.short_ref(),
            ))
        );
        print!("{}", pretty::label_value("État", &version.state.to_string()));
        print!("{}", pretty::label_value("Créée le", &version.created_at.to_string()));
        if let Some(approved_at) = version.approved_at.as_ref() {
            print!("{}", pretty::label_value("Approuvée le", &approved_at.to_string()));
        }
        println!("{}", version.payload.prompt);
        for option in &version.payload.options {
            let marker = if option.is_correct { "[correcte]" } else { "" };
            println!("  {}. {} {}", option.key, option.text, marker);
        }
        print!("{}", pretty::label_value("Explication", &version.payload.explanation));
        print!(
            "{}",
            pretty::label_value(
                "Notions",
                &version
                    .payload
                    .topic_ids
                    .iter()
                    .map(|id| id.short_ref())
                    .collect::<Vec<_>>()
                    .join(", "),
            )
        );
        println!("{}", pretty::heading("Preuves"));
        for proof in &version.payload.evidence {
            let location = match (proof.page_number, proof.start_ms, proof.end_ms) {
                (Some(page), None, None) => format!("page {page}"),
                (None, Some(start), Some(end)) => format!("{}–{} ms", start, end),
                _ => "position invalide".to_owned(),
            };
            println!("  - {} · ressource {}", location, proof.material_id.short_ref());
            if let Some(excerpt) = proof.quote_or_excerpt.as_deref() {
                println!("    « {excerpt} »");
            }
        }
    }
}
