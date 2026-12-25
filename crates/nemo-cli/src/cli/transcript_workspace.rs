//! Espace de travail des documents de transcription édités : chemins, documents JSON et lectures bornées.

use nemo_fs::ReadablePath;
use std::io::Read;

use super::*;

pub(super) const MAX_TRANSCRIPT_EDIT_DOCUMENT_BYTES: u64 = 64 * 1024 * 1024;

pub(super) fn read_bounded_transcript_edit_file(path: &Path) -> Result<Vec<u8>> {
    read_bounded_transcript_edit_file_with_limit(path, MAX_TRANSCRIPT_EDIT_DOCUMENT_BYTES)
}

/// Lit un document d'édition en imposant une limite explicite.
///
/// Le paramètre `max_bytes` permet de tester les bornes sans créer de fichiers de 64 Mio.
/// Le contrôle de taille est effectué avant et pendant la lecture afin de résister à une
/// croissance concurrente du fichier pendant que l'éditeur le modifie.
pub(super) fn read_bounded_transcript_edit_file_with_limit(
    path: &Path,
    max_bytes: u64,
) -> Result<Vec<u8>> {
    let metadata = fs::symlink_metadata(path)
        .with_context(|| format!("inspection du document édité {}", path.readable()))?;
    if !metadata.is_file() || metadata.file_type().is_symlink() {
        bail!("le document édité doit être un fichier régulier : {}", path.readable());
    }
    if metadata.len() > max_bytes {
        bail!("le document édité dépasse la limite autorisée de {max_bytes} octets");
    }

    let file = OpenOptions::new()
        .read(true)
        .open(path)
        .with_context(|| format!("lecture du document édité {}", path.readable()))?;
    let opened_metadata = file
        .metadata()
        .with_context(|| format!("inspection du document ouvert {}", path.readable()))?;
    if !opened_metadata.is_file() || opened_metadata.len() > max_bytes {
        bail!("le document édité n'est plus un fichier régulier de taille autorisée");
    }

    let metadata_handle =
        file.try_clone().context("duplication du descripteur du document édité")?;
    let mut bytes = Vec::new();
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut bytes)
        .with_context(|| format!("lecture du document édité {}", path.readable()))?;
    let actual_size =
        u64::try_from(bytes.len()).context("taille du document édité non représentable")?;
    let metadata_after_read =
        metadata_handle.metadata().context("réinspection du document édité")?;
    let path_metadata_after_read = fs::symlink_metadata(path)
        .with_context(|| format!("réinspection du chemin édité {}", path.readable()))?;
    if actual_size > max_bytes
        || metadata_after_read.len() != actual_size
        || !path_metadata_after_read.is_file()
        || path_metadata_after_read.file_type().is_symlink()
        || path_metadata_after_read.len() != actual_size
    {
        bail!("le document édité a changé ou dépasse la limite autorisée de {max_bytes} octets");
    }
    Ok(bytes)
}

const TRANSCRIPT_WORKSPACE_ROOT: &str = ".nemo/transcript-workspaces";
const TRANSCRIPT_RECONCILIATION_JOURNAL: &str = "reconciliation-pending.json";
pub(super) const MAX_TRANSCRIPT_RECONCILIATION_JOURNAL_BYTES: u64 = 130 * 1024 * 1024;

pub(super) fn transcript_workspace_document_path(
    app: &NemoApp,
    draft: &nemo_app::TranscriptionEditDraft,
) -> Result<PathBuf> {
    let run_key = draft
        .run_id
        .chars()
        .filter(|character| character.is_ascii_alphanumeric() || *character == '-')
        .take(64)
        .collect::<String>();
    if run_key.is_empty() {
        bail!("identifiant de run invalide pour le document de travail");
    }
    let revision_key = draft
        .parent_revision_id
        .as_deref()
        .unwrap_or(&draft.transcript_sha256)
        .chars()
        .filter(|character| character.is_ascii_alphanumeric() || *character == '-')
        .take(32)
        .collect::<String>();
    if revision_key.is_empty() {
        bail!("empreinte/révision invalide pour le document de travail");
    }
    let directory = Path::new(TRANSCRIPT_WORKSPACE_ROOT).join(run_key);
    let absolute_directory = app.vault().ensure_directory(&directory)?;
    Ok(absolute_directory.join(format!("draft-{revision_key}.json")))
}

pub(super) fn transcript_reconciliation_journal_path(
    app: &NemoApp,
    draft: &nemo_app::TranscriptionEditDraft,
) -> Result<PathBuf> {
    let main_path = transcript_workspace_document_path(app, draft)?;
    Ok(main_path
        .parent()
        .context("répertoire du document de travail absent")?
        .join(TRANSCRIPT_RECONCILIATION_JOURNAL))
}

pub(super) fn transcript_edit_document_value(
    draft: &nemo_app::TranscriptionEditDraft,
) -> serde_json::Value {
    serde_json::json!({
        "document_schema_version": 1,
        "instructions": concat!(
            "Document de travail Nemo. Modifie uniquement les champs du tableau segments. ",
            "Tu peux ajouter, supprimer, fusionner, diviser ou réordonner les blocs. ",
            "Les horodatages sont en millisecondes. La fin doit être supérieure au début ",
            "et ne pas dépasser audio_duration_ms. Les champs source et diagnostics ",
            "servent à la provenance et ne doivent pas être modifiés. ",
            "Enregistrer ou fermer ce fichier ne valide rien. Utilise ensuite ",
            "nemo transcript validate pour demander une validation explicite."
        ),
        "source": {
            "job_reference": draft.job_reference,
            "run_reference": draft.run_reference,
            "run_id": draft.run_id,
            "material_id": draft.material_id,
            "transcript_path": draft.transcript_path,
            "transcript_sha256": draft.transcript_sha256,
            "parent_revision_id": draft.parent_revision_id,
        },
        "detected_language": draft.detected_language,
        "audio_duration_ms": draft.audio_duration_ms,
        "diagnostics": draft.diagnostics,
        "segments": draft.segments,
    })
}

pub(super) fn verify_transcript_edit_document_source(
    document: &serde_json::Value,
    draft: &nemo_app::TranscriptionEditDraft,
    path: &Path,
) -> Result<()> {
    if document.get("document_schema_version").and_then(serde_json::Value::as_u64) != Some(1) {
        bail!("version du document de travail absente ou non prise en charge");
    }
    let source = document
        .get("source")
        .and_then(serde_json::Value::as_object)
        .context("métadonnées de provenance `source` absentes du document")?;
    let string_matches = |field: &str, expected: &str| {
        source.get(field).and_then(serde_json::Value::as_str) == Some(expected)
    };
    if !string_matches("job_reference", &draft.job_reference)
        || !string_matches("run_reference", &draft.run_reference)
        || !string_matches("run_id", &draft.run_id)
        || !string_matches("material_id", &draft.material_id)
        || !string_matches("transcript_path", &draft.transcript_path)
        || !string_matches("transcript_sha256", &draft.transcript_sha256)
        || source.get("parent_revision_id").and_then(serde_json::Value::as_str)
            != draft.parent_revision_id.as_deref()
    {
        bail!(
            "le document de travail {} est obsolète ou provient d'un autre run ; `nemo transcript path` renverrait le même fichier : supprime-le, puis relance `{}`",
            path.readable(),
            crate::cli::hints::transcript_path(&draft.material_id),
        );
    }
    Ok(())
}

pub(super) fn read_transcript_edit_document(
    path: &Path,
    draft: &nemo_app::TranscriptionEditDraft,
) -> Result<Vec<nemo_app::TranscriptionSegmentEdit>> {
    let bytes = read_bounded_transcript_edit_file(path)?;
    let document: serde_json::Value = serde_json::from_slice(&bytes)
        .context("le document de travail doit être un JSON valide")?;
    verify_transcript_edit_document_source(&document, draft, path)?;
    serde_json::from_value(
        document
            .get("segments")
            .cloned()
            .context("le document édité doit contenir un tableau `segments`")?,
    )
    .context("le tableau `segments` contient des champs ou des valeurs invalides")
}

pub(super) fn ensure_json_document_size(value: &serde_json::Value, max_bytes: u64) -> Result<()> {
    let bytes = serde_json::to_vec_pretty(value).context("mesure du document JSON")?;
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > max_bytes {
        bail!("le document JSON dépasse la limite de {max_bytes} octets");
    }
    Ok(())
}

pub(super) fn write_json_atomically(path: &Path, value: &serde_json::Value) -> Result<()> {
    write_json_atomically_with_limit(path, value, MAX_TRANSCRIPT_EDIT_DOCUMENT_BYTES)
}

pub(super) fn write_json_atomically_with_limit(
    path: &Path,
    value: &serde_json::Value,
    max_bytes: u64,
) -> Result<()> {
    ensure_json_document_size(value, max_bytes)?;
    let mut bytes = serde_json::to_vec_pretty(value)?;
    bytes.push(b'\n');
    nemo_fs::write_atomic(path, &bytes, nemo_fs::Mode::Private)
        .with_context(|| format!("remplacement atomique du document {}", path.readable()))
}

#[cfg(test)]
mod tests {
    use std::fs;

    use std::path::Path;

    use super::{
        read_bounded_transcript_edit_file, read_bounded_transcript_edit_file_with_limit,
        transcript_edit_document_value, verify_transcript_edit_document_source,
    };

    #[test]
    fn reads_a_regular_editor_document_within_the_limit() -> Result<(), Box<dyn std::error::Error>>
    {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("edited.json");
        fs::write(&path, br#"{"segments":[]}"#)?;
        assert_eq!(read_bounded_transcript_edit_file(&path)?, br#"{"segments":[]}"#);
        Ok(())
    }

    #[test]
    fn accepts_a_document_exactly_at_the_configured_limit() -> Result<(), Box<dyn std::error::Error>>
    {
        let directory = tempfile::tempdir()?;
        let file = directory.path().join("edited.json");
        fs::write(&file, b"12345")?;
        assert_eq!(read_bounded_transcript_edit_file_with_limit(&file, 5)?, b"12345");
        Ok(())
    }

    #[test]
    fn rejects_oversized_and_non_regular_editor_documents() -> Result<(), Box<dyn std::error::Error>>
    {
        let directory = tempfile::tempdir()?;
        let file = directory.path().join("edited.json");
        // Six bytes exceed the deliberately small five-byte test limit. This verifies the
        // actual over-limit branch without allocating a 64 MiB fixture for the production cap.
        fs::write(&file, b"123456")?;
        assert!(read_bounded_transcript_edit_file_with_limit(&file, 5).is_err());
        assert!(read_bounded_transcript_edit_file_with_limit(directory.path(), 5).is_err());
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn rejects_symbolic_links_returned_by_the_editor() -> Result<(), Box<dyn std::error::Error>> {
        use std::os::unix::fs::symlink;

        let directory = tempfile::tempdir()?;
        let target = directory.path().join("target.json");
        let link = directory.path().join("edited.json");
        fs::write(&target, br#"{"segments":[]}"#)?;
        symlink(&target, &link)?;
        assert!(read_bounded_transcript_edit_file(&link).is_err());
        Ok(())
    }

    fn draft() -> nemo_app::TranscriptionEditDraft {
        nemo_app::TranscriptionEditDraft {
            job_reference: "job-ref".to_owned(),
            run_reference: "run-ref".to_owned(),
            run_id: "run-id".to_owned(),
            material_id: "01a2c86517db905d".to_owned(),
            transcript_path: "derived/transcripts/run/transcript.json".to_owned(),
            transcript_sha256: "a".repeat(64),
            parent_revision_id: None,
            detected_language: None,
            audio_duration_ms: None,
            diagnostics: Vec::new(),
            segments: Vec::new(),
        }
    }

    #[test]
    fn stale_document_error_names_the_file_to_delete_and_the_command_to_rerun() {
        let draft = draft();
        let mut document = transcript_edit_document_value(&draft);
        let path = Path::new("/vault/derived/transcripts/run/edit.json");
        assert!(verify_transcript_edit_document_source(&document, &draft, path).is_ok());

        document["source"]["transcript_sha256"] = serde_json::json!("b".repeat(64));
        let message = verify_transcript_edit_document_source(&document, &draft, path)
            .err()
            .map(|error| error.to_string())
            .unwrap_or_default();
        assert!(message.contains("/vault/derived/transcripts/run/edit.json"), "{message}");
        assert!(message.contains("supprime-le"), "{message}");
        assert!(message.contains("nemo transcript path 01a2c86517db905d"), "{message}");
    }
}
