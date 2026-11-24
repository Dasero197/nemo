use super::*;

pub(crate) const MAX_QUESTION_INPUT_BYTES: u64 = 1024 * 1024;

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
