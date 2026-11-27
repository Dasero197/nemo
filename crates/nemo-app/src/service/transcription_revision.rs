// Internal helpers for the service layer.
use super::*;

pub(super) fn load_latest_transcription_revision(
    directory: &Path,
) -> nemo_core::CoreResult<Option<StoredTranscriptionRevision>> {
    let entries = match fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(CoreError::Persistence(format!(
                "lecture du dossier des révisions impossible : {error}"
            )));
        }
    };
    let mut paths = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|error| {
            CoreError::Persistence(format!("lecture d'une entrée de révision impossible : {error}"))
        })?;
        let file_type = entry.file_type().map_err(|error| {
            CoreError::Persistence(format!("inspection d'une révision impossible : {error}"))
        })?;
        if file_type.is_symlink() {
            return Err(CoreError::Persistence(
                "un lien symbolique inattendu existe dans le dossier des révisions".to_owned(),
            ));
        }
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if file_type.is_file() && name.starts_with("revision-") && name.ends_with(".json") {
            paths.push(entry.path());
        }
    }
    paths.sort(); // Les identifiants UUIDv7 sont ordonnés par instant de création.
    let Some(path) = paths.pop() else {
        return Ok(None);
    };
    let bytes = read_regular_file_limited(&path, MAX_DIGEST_REVISION_BYTES)?;
    let revision: StoredTranscriptionRevision =
        serde_json::from_slice(&bytes).map_err(|error| {
            CoreError::Persistence(format!("JSON de la dernière révision invalide : {error}"))
        })?;
    let expected_name = format!("revision-{}.json", revision.revision_id);
    if path.file_name().and_then(std::ffi::OsStr::to_str) != Some(expected_name.as_str()) {
        return Err(CoreError::Persistence(
            "l'identifiant de la révision ne correspond pas à son nom de fichier".to_owned(),
        ));
    }
    Ok(Some(revision))
}

pub(super) fn validate_stored_transcription_revision(
    revision: &StoredTranscriptionRevision,
) -> nemo_core::CoreResult<()> {
    if revision.schema_version != 1
        || revision.artifact_kind != "transcription_revision"
        || revision.review_state != "approved"
        || revision.revision_id.is_empty()
        || revision.source_run_id.is_empty()
        || revision.source_transcript_path.is_empty()
        || revision.source_transcript_sha256.len() != 64
        || revision.material_id.is_empty()
    {
        return Err(CoreError::Persistence(
            "métadonnées de la révision de transcription incohérentes".to_owned(),
        ));
    }
    TranscriptionOutput {
        detected_language: revision.detected_language.clone(),
        segments: revision.segments.clone(),
    }
    .validate()
}

pub(super) fn apply_transcription_segment_edits(
    draft: &TranscriptionEditDraft,
    edits: &[TranscriptionSegmentEdit],
) -> nemo_core::CoreResult<TranscriptionOutput> {
    if edits.len() != draft.segments.len() {
        return Err(CoreError::Conflict(format!(
            "le nombre de segments a changé ({} attendu(s), {} reçu(s))",
            draft.segments.len(),
            edits.len()
        )));
    }
    let mut segments = draft
        .segments
        .iter()
        .map(|item| TranscriptionSegment {
            start_ms: item.start_ms,
            end_ms: item.end_ms,
            text: item.text.clone(),
            speaker_label: item.speaker_label.clone(),
            confidence: item.confidence,
        })
        .collect::<Vec<_>>();
    for (index, (original, edited)) in draft.segments.iter().zip(edits).enumerate() {
        if edited.start_ms != original.start_ms || edited.end_ms != original.end_ms {
            return Err(CoreError::Conflict(format!(
                "les horodatages du segment {} sont protégés et ne peuvent pas être modifiés",
                index + 1
            )));
        }
        if edited.speaker_label != original.speaker_label
            || edited.confidence != original.confidence
        {
            return Err(CoreError::Conflict(format!(
                "les métadonnées du segment {} sont protégées et ne peuvent pas être modifiées",
                index + 1
            )));
        }
        if edited.text.trim().is_empty() {
            return Err(CoreError::Conflict(format!(
                "le texte du segment {} ne peut pas être vide",
                index + 1
            )));
        }
        if edited.text.chars().any(|character| character.is_control() && !character.is_whitespace())
        {
            return Err(CoreError::Conflict(format!(
                "le texte du segment {} contient un caractère de contrôle interdit",
                index + 1
            )));
        }
        segments[index].text.clone_from(&edited.text);
    }
    let output =
        TranscriptionOutput { detected_language: draft.detected_language.clone(), segments };
    output.validate()?;
    Ok(output)
}
