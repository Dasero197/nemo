use super::*;
use nemo_fs::ReadablePath;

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

/// `nemo questions new|revise --example` : chaque exemple en JSON brut, copiable tel quel dans
/// un fichier d'entrée ; les valeurs acceptées et les règles suivent en listes lisibles.
pub(crate) fn emit_question_examples(json: bool) -> Result<()> {
    let document = question_input_examples();
    let mut model = presentation_from_data("Exemples de fichiers de questions", &document)?;
    model.add_paragraph(
        "Chaque exemple ci-dessous est un fichier autonome valide : copie-le dans un fichier et remplace ses UUID par des références existantes dans ton vault.",
    );
    for example in document
        .get("examples")
        .and_then(serde_json::Value::as_array)
        .map_or(&[][..], Vec::as_slice)
    {
        let kind = example.get("question_type").and_then(serde_json::Value::as_str);
        model.add_heading(format!(
            "Exemple : {}",
            match kind {
                Some("single_choice") => "choix unique",
                Some("multi_select") => "choix multiples",
                Some("true_false") => "vrai ou faux",
                _ => "question",
            }
        ));
        model.add_raw_json(example.clone());
    }
    let text = |value: &serde_json::Value, key: &str| {
        value.get(key).map(|found| match found {
            serde_json::Value::String(text) => text.clone(),
            serde_json::Value::Array(items) => items
                .iter()
                .map(|item| item.as_str().map_or_else(|| item.to_string(), str::to_owned))
                .collect::<Vec<_>>()
                .join(", "),
            other => other.to_string(),
        })
    };
    let mut accepted = Vec::new();
    for entry in document
        .get("accepted_values")
        .and_then(serde_json::Value::as_array)
        .map_or(&[][..], Vec::as_slice)
    {
        let field = text(entry, "field").unwrap_or_default();
        let allowed = text(entry, "values").or_else(|| text(entry, "format")).unwrap_or_default();
        accepted.push(format!("{field} : {allowed}"));
    }
    if !accepted.is_empty() {
        model.add_heading("Valeurs acceptées");
        model.add_list(PresentationList::bullet(accepted));
    }
    let mut rules = Vec::new();
    for entry in document
        .get("business_rules")
        .and_then(serde_json::Value::as_array)
        .map_or(&[][..], Vec::as_slice)
    {
        rules.push(format!(
            "{} : {}",
            text(entry, "question_type").unwrap_or_default(),
            text(entry, "rule").unwrap_or_default()
        ));
    }
    for entry in document
        .get("derived_fields")
        .and_then(serde_json::Value::as_array)
        .map_or(&[][..], Vec::as_slice)
    {
        rules.push(format!(
            "{} : {}",
            text(entry, "field").unwrap_or_default(),
            text(entry, "rule").unwrap_or_default()
        ));
    }
    if !rules.is_empty() {
        model.add_heading("Règles");
        model.add_list(PresentationList::bullet(rules));
    }
    if let Some(limits) = document.get("limits").and_then(serde_json::Value::as_object) {
        model.add_heading("Limites");
        model.add_list(PresentationList::bullet(limits.iter().map(|(key, value)| {
            let label = match key.as_str() {
                "prompt_and_explanation_max_chars" => "énoncé et explication, caractères au plus",
                "option_count" => "nombre d'options",
                "option_text_max_chars" => "texte d'une option, caractères au plus",
                "topic_ids_count" => "notions",
                "evidence_count" => "preuves",
                "excerpt_max_chars" => "extrait d'une preuve, caractères au plus",
                other => other,
            };
            format!("{label} : {}", value.as_str().map_or_else(|| value.to_string(), str::to_owned))
        })));
    }
    emit_presentation(json, &model)
}

/// Lit un payload JSON de question sans suivre les liens symboliques et avec une taille bornée.
pub(crate) fn read_question_payload(path: &Path) -> Result<QuestionPayload> {
    let metadata = fs::symlink_metadata(path)
        .map_err(|error| question_file_error(path, "ouverture", &error))?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        bail!(
            "le fichier question doit être un fichier régulier, pas un lien symbolique : {}",
            path.readable()
        );
    }
    if metadata.len() > MAX_QUESTION_INPUT_BYTES {
        bail!("le fichier question dépasse la limite de {MAX_QUESTION_INPUT_BYTES} octets");
    }
    let bytes = fs::read(path).map_err(|error| question_file_error(path, "lecture", &error))?;
    let actual_size =
        u64::try_from(bytes.len()).context("taille du fichier question hors limites")?;
    if actual_size > MAX_QUESTION_INPUT_BYTES {
        bail!("le fichier question dépasse la limite de {MAX_QUESTION_INPUT_BYTES} octets");
    }
    let input: QuestionInputFile = serde_json::from_slice(&bytes).map_err(|error| {
        anyhow::anyhow!(
            "le fichier question {} ne respecte pas le contrat JSON : {}. `{}` affiche des modèles valides",
            path.readable(),
            french_json_error(&error, &bytes),
            crate::cli::hints::questions_new_example()
        )
    })?;
    input.into_payload()
}

/// Erreur d'accès au fichier question, dite en français sans le texte système anglais.
fn question_file_error(path: &Path, action: &str, error: &std::io::Error) -> anyhow::Error {
    let cause = match error.kind() {
        std::io::ErrorKind::NotFound => "le fichier n'existe pas".to_owned(),
        std::io::ErrorKind::PermissionDenied => "accès refusé".to_owned(),
        _ => "le fichier est illisible".to_owned(),
    };
    anyhow::anyhow!("{action} du fichier question {} impossible : {cause}", path.readable())
}

/// Traduit les erreurs usuelles de désérialisation JSON ; le texte brut reste le repli.
/// Traduit « invalid type: X, expected Y » en « reçu X, attendu Y ».
fn french_invalid_type(message: &str) -> String {
    // Only the leading type word is translated: the rest may quote the
    // user's own text, which must stay untouched.
    let translate = |text: &str| -> String {
        let text = text.strip_prefix("a ").or_else(|| text.strip_prefix("an ")).unwrap_or(text);
        for (english, french) in [
            ("string", "texte"),
            ("integer", "entier"),
            ("floating point", "nombre décimal"),
            ("boolean", "booléen"),
            ("sequence", "liste"),
            ("map", "objet"),
            ("null", "valeur nulle"),
            ("unit value", "valeur nulle"),
        ] {
            if let Some(rest) = text.strip_prefix(english)
                && (rest.is_empty() || rest.starts_with([' ', '`', '"']))
            {
                return format!("{french}{rest}");
            }
        }
        text.to_owned()
    };
    match message.strip_prefix("invalid type: ").and_then(|rest| rest.split_once(", expected ")) {
        Some((got, expected)) => {
            format!("reçu {}, attendu {}", translate(got), translate(expected))
        }
        None => "type inattendu".to_owned(),
    }
}

fn french_json_error(error: &serde_json::Error, source: &[u8]) -> String {
    use serde_json::error::Category;
    let raw = error.to_string();
    let position = format!("ligne {}, colonne {}", error.line(), error.column());
    let strip_position = |text: &str| -> String {
        text.rsplit_once(" at line ").map_or(text, |(head, _)| head).to_owned()
    };
    let message = strip_position(&raw);
    let between = |text: &str, prefix: &str| -> Option<String> {
        let rest = text.strip_prefix(prefix)?;
        let rest = rest.strip_prefix('`')?;
        rest.split_once('`').map(|(name, _)| name.to_owned())
    };
    match error.classify() {
        Category::Eof => format!("le JSON s'arrête trop tôt ({position})"),
        // serde_json range sous « syntaxe » une valeur inattendue pour une
        // énumération (`{"question_type": 3}`) : si le texte est un JSON bien
        // formé, c'est la valeur qui n'a pas le bon type, pas la syntaxe.
        Category::Syntax if serde_json::from_slice::<serde::de::IgnoredAny>(source).is_ok() => {
            format!(
                "une valeur n'a pas le bon type ({position}) : un champ à valeurs prédéfinies, comme `question_type`, attend un texte"
            )
        }
        Category::Syntax => format!("JSON invalide ({position})"),
        Category::Io => "lecture impossible".to_owned(),
        Category::Data => {
            if let Some(field) = between(&message, "missing field ") {
                format!("le champ `{field}` est obligatoire")
            } else if let Some(field) = between(&message, "unknown field ") {
                format!("le champ `{field}` n'existe pas dans ce contrat")
            } else if let Some(variant) = between(&message, "unknown variant ") {
                format!("la valeur `{variant}` n'est pas autorisée à cet endroit")
            } else if message.starts_with("invalid type") {
                format!(
                    "un champ n'a pas le bon type ({position}) : {}",
                    french_invalid_type(&message)
                )
            } else if message.starts_with("invalid length") {
                format!(
                    "le JSON fourni n'a pas la forme attendue : un objet avec les champs du contrat est attendu, pas un tableau ({position})"
                )
            } else {
                format!("contenu inattendu ({position})")
            }
        }
    }
}

pub(crate) fn emit_question_details(json: bool, details: &nemo_app::QuestionDetails) -> Result<()> {
    let question = &details.question;
    let mut model = presentation_from_data(
        format!("Question {} — {}", question.id.short_ref(), question.question_type.label()),
        details,
    )?;
    let mut metadata = presentation::KeyValueGroup::with_title("Question");
    metadata.add("Cours", question.course_id.short_ref()).add("État", question.state.label()).add(
        "Version active",
        question.active_version_id.map(|id| id.short_ref()).unwrap_or_else(|| "aucune".to_owned()),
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
            .add("État", version.state.label())
            .add("Créée le", crate::cli::format_instant(&version.created_at))
            .add("Origine", version.payload.origin.label())
            .add("Réponse", version.payload.answer_status.label());
        if let Some(approved_at) = version.approved_at.as_ref() {
            metadata.add("Approuvée le", crate::cli::format_instant(approved_at));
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

#[cfg(test)]
mod question_file_tests {
    use super::*;

    fn message_for(contents: &str) -> Result<String, Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("q.json");
        fs::write(&path, contents)?;
        let error = read_question_payload(&path).err().ok_or("fichier accepté")?;
        Ok(error.to_string())
    }

    #[test]
    fn json_contract_errors_are_french_and_point_to_the_examples()
    -> Result<(), Box<dyn std::error::Error>> {
        for (contents, expected) in [
            ("{}", "le champ `question_type` est obligatoire"),
            ("[]", "pas un tableau"),
            ("{", "s'arrête trop tôt"),
            ("{\"x\": 1}", "le champ `x` n'existe pas"),
        ] {
            let message = message_for(contents)?;
            assert!(message.contains(expected), "{message}");
            assert!(message.contains("`nemo questions new --example`"), "{message}");
            assert!(!message.contains("missing field") && !message.contains("unknown field"));
        }
        Ok(())
    }

    #[test]
    fn missing_file_is_said_without_the_system_text() -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let error = read_question_payload(&directory.path().join("absent.json"))
            .err()
            .ok_or("fichier absent accepté")?;
        let message = error.to_string();
        assert!(message.contains("le fichier n'existe pas"), "{message}");
        assert!(!message.contains("os error"), "{message}");
        Ok(())
    }
}

#[cfg(test)]
mod json_error_tests {
    use super::*;

    fn message_for(json: &str) -> String {
        match serde_json::from_str::<QuestionInputFile>(json) {
            Ok(_) => String::new(),
            Err(error) => french_json_error(&error, json.as_bytes()),
        }
    }

    #[test]
    fn type_translation_leaves_quoted_values_intact() {
        let text = french_invalid_type("invalid type: string \"mapping\", expected a map");
        assert_eq!(text, "reçu texte \"mapping\", attendu objet");
    }

    #[test]
    fn a_wrong_type_for_an_enum_field_is_not_reported_as_invalid_json() {
        let text = message_for(r#"{"question_type":3}"#);
        assert!(text.contains("pas le bon type") && text.contains("`question_type`"), "{text}");
        assert!(text.contains("ligne 1, colonne 18"), "{text}");
        assert!(!text.contains("JSON invalide"), "{text}");
        let syntax = message_for(r#"{"question_type":"#);
        assert!(!syntax.contains("bon type"), "{syntax}");
        let broken = message_for("{question_type}");
        assert!(broken.contains("JSON invalide"), "{broken}");
    }

    #[test]
    fn type_errors_and_arrays_are_in_french() {
        let array = message_for("[]");
        assert!(array.contains("pas un tableau"), "{array}");
        let wrong_type = message_for(r#"{"prompt": 3}"#);
        assert!(wrong_type.contains("reçu") && wrong_type.contains("attendu"), "{wrong_type}");
        for text in [&array, &wrong_type] {
            assert!(!text.contains("invalid") && !text.contains("expected"), "{text}");
        }
    }
}
