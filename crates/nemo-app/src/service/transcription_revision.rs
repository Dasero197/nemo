//! Validation, persistence helpers and editing rules for human transcript revisions.

use super::*;

/// Loads the most recent immutable revision in a run's `revisions/` directory.
///
/// The revision directory is trusted only after its type, every candidate entry,
/// the selected file size and the bytes read from disk have been checked.
pub(super) fn load_latest_transcription_revision(
    directory: &Path,
) -> nemo_core::CoreResult<Option<StoredTranscriptionRevision>> {
    let directory_metadata = match fs::symlink_metadata(directory) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(CoreError::Persistence(format!(
                "inspection du dossier des révisions impossible : {error}"
            )));
        }
    };
    if !directory_metadata.is_dir() || directory_metadata.file_type().is_symlink() {
        return Err(CoreError::Persistence(
            "le dossier des révisions doit être un répertoire réel".to_owned(),
        ));
    }

    let entries = fs::read_dir(directory).map_err(|error| {
        CoreError::Persistence(format!("lecture du dossier des révisions impossible : {error}"))
    })?;
    let mut paths = Vec::new();
    const MAX_REVISION_FILES_PER_RUN: usize = 100_000;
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
            if paths.len() >= MAX_REVISION_FILES_PER_RUN {
                return Err(CoreError::Conflict(format!(
                    concat!("le dossier contient plus de {} révisions ", "de transcription"),
                    MAX_REVISION_FILES_PER_RUN
                )));
            }
            paths.push(entry.path());
        }
    }

    // UUIDv7 lexicographical order follows creation time. Lock files and other
    // artifacts are ignored because only `revision-*.json` is considered.
    paths.sort();
    let Some(path) = paths.pop() else {
        return Ok(None);
    };

    let bytes = read_regular_file_limited(&path, MAX_TRANSCRIPTION_REVISION_BYTES)?;
    let metadata_after_read = fs::symlink_metadata(&path).map_err(|error| {
        CoreError::Persistence(format!("réinspection de la révision impossible : {error}"))
    })?;
    if !metadata_after_read.is_file()
        || metadata_after_read.file_type().is_symlink()
        || u64::try_from(bytes.len()).ok() != Some(metadata_after_read.len())
    {
        return Err(CoreError::Conflict(
            "la dernière révision a changé pendant sa lecture ; recharge la transcription"
                .to_owned(),
        ));
    }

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
    if let Some(parent_id) = revision.parent_revision_id.as_deref() {
        let parent_name = format!("revision-{parent_id}.json");
        if !paths.iter().any(|candidate| {
            candidate.file_name().and_then(std::ffi::OsStr::to_str) == Some(parent_name.as_str())
        }) {
            return Err(CoreError::Persistence(
                "la révision parente référencée est absente du dossier d'historique".to_owned(),
            ));
        }
    }
    Ok(Some(revision))
}

/// Validates revision metadata and the canonical transcript invariants.
pub(super) fn validate_stored_transcription_revision(
    revision: &StoredTranscriptionRevision,
    audio_duration_ms: Option<u64>,
) -> nemo_core::CoreResult<()> {
    let valid_sha256 = revision.source_transcript_sha256.len() == 64
        && revision.source_transcript_sha256.bytes().all(|byte| byte.is_ascii_hexdigit());
    let valid_source_path = {
        let path = Path::new(&revision.source_transcript_path);
        let components = path.components().collect::<Vec<_>>();
        let normalized = components
            .iter()
            .filter_map(|component| match component {
                std::path::Component::Normal(value) => value.to_str(),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("/");
        !path.as_os_str().is_empty()
            && !path.is_absolute()
            && !components.is_empty()
            && components
                .iter()
                .all(|component| matches!(component, std::path::Component::Normal(_)))
            && normalized == revision.source_transcript_path
    };
    let valid_created_at = DateTime::parse_from_rfc3339(&revision.created_at).is_ok();
    let valid_identifiers = Uuid::parse_str(&revision.revision_id).is_ok()
        && Uuid::parse_str(&revision.source_run_id).is_ok()
        && Uuid::parse_str(&revision.material_id).is_ok()
        && revision
            .parent_revision_id
            .as_deref()
            .is_none_or(|value| Uuid::parse_str(value).is_ok());

    if revision.schema_version != 1
        || revision.artifact_kind != "transcription_revision"
        || revision.review_state != "approved"
        || !valid_identifiers
        || !valid_source_path
        || !valid_sha256
        || !valid_created_at
    {
        return Err(CoreError::Persistence(
            "métadonnées de la révision de transcription incohérentes".to_owned(),
        ));
    }

    let transcription = TranscriptionOutput {
        detected_language: revision.detected_language.clone(),
        diagnostics: Vec::new(),
        segments: revision.segments.clone(),
    };
    transcription.validate()?;
    validate_transcription_duration(&transcription, audio_duration_ms)
}

/// Ensures the editor is saving against the exact run and revision it loaded.
pub(super) fn ensure_transcription_edit_draft_is_current(
    draft: &TranscriptionEditDraft,
    current: &TranscriptionEditDraft,
) -> nemo_core::CoreResult<()> {
    if draft.job_reference != current.job_reference
        || draft.run_reference != current.run_reference
        || draft.run_id != current.run_id
        || draft.material_id != current.material_id
        || draft.transcript_path != current.transcript_path
        || draft.transcript_sha256 != current.transcript_sha256
        || draft.parent_revision_id != current.parent_revision_id
        || draft.detected_language != current.detected_language
        || draft.audio_duration_ms != current.audio_duration_ms
        || draft.diagnostics != current.diagnostics
        || draft.segments != current.segments
    {
        return Err(CoreError::Conflict(
            "le transcript ou sa révision a changé pendant l'édition ; recharge le brouillon"
                .to_owned(),
        ));
    }
    Ok(())
}

/// Ensures edited timestamps stay inside the known source duration.
pub(super) fn validate_transcription_duration(
    transcription: &TranscriptionOutput,
    audio_duration_ms: Option<u64>,
) -> nemo_core::CoreResult<()> {
    let Some(audio_duration_ms) = audio_duration_ms else {
        return Ok(());
    };
    if transcription.segments.iter().any(|segment| segment.end_ms > audio_duration_ms) {
        return Err(CoreError::Conflict(
            "un segment dépasse la durée de l'audio source".to_owned(),
        ));
    }
    Ok(())
}

/// Acquires an exclusive per-run lock so concurrent editors cannot fork one parent revision.
pub(super) fn acquire_transcription_revision_lock(
    vault: &Vault,
    revision_directory: &Path,
) -> Result<File, AppError> {
    let relative = revision_directory.join(".revision.lock");
    let absolute = vault.resolve_relative(&relative)?;
    match fs::symlink_metadata(&absolute) {
        Ok(metadata) if !metadata.is_file() || metadata.file_type().is_symlink() => {
            return Err(CoreError::Conflict(
                "le verrou des révisions de transcription n'est pas un fichier régulier".to_owned(),
            )
            .into());
        }
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let mut options = OpenOptions::new();
            options.read(true).write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            match options.open(&absolute) {
                Ok(file) => {
                    FileExt::try_lock_exclusive(&file).map_err(|error| {
                        CoreError::Conflict(format!(
                            "verrouillage des révisions de transcription impossible : {error}"
                        ))
                    })?;
                    return Ok(file);
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => {
                    return Err(CoreError::Persistence(format!(
                        "création du verrou des révisions de transcription : {error}"
                    ))
                    .into());
                }
            }
        }
        Err(error) => {
            return Err(CoreError::Persistence(format!(
                "inspection du verrou des révisions de transcription : {error}"
            ))
            .into());
        }
    }

    let file = OpenOptions::new().read(true).write(true).open(&absolute).map_err(|error| {
        CoreError::Persistence(format!(
            "ouverture du verrou des révisions de transcription : {error}"
        ))
    })?;
    let metadata = file.metadata().map_err(|error| {
        CoreError::Persistence(format!(
            "inspection du verrou des révisions de transcription ouvert : {error}"
        ))
    })?;
    if !metadata.is_file() {
        return Err(CoreError::Conflict(
            "le verrou des révisions de transcription n'est pas un fichier régulier".to_owned(),
        )
        .into());
    }
    let acquired = nemo_fs::lock::try_lock_file(&file).map_err(|error| {
        CoreError::Persistence(format!("verrou des révisions de transcription : {error}"))
    })?;
    if !acquired {
        return Err(CoreError::Conflict(
            "une autre édition de cette transcription est déjà en cours".to_owned(),
        )
        .into());
    }
    Ok(file)
}

/// Builds an approved transcript from the complete editor list.
///
/// An empty/whitespace-only `text` explicitly deletes a block. Retained blocks
/// may be added, removed, merged, split, retimed or reordered, but their final
/// order and all canonical transcript invariants are checked before persistence.
pub(super) fn apply_transcription_segment_edits(
    draft: &TranscriptionEditDraft,
    edits: &[TranscriptionSegmentEdit],
) -> nemo_core::CoreResult<TranscriptionOutput> {
    if edits.len() > 250_000 {
        return Err(CoreError::Conflict(
            "la transcription corrigée contient trop de segments".to_owned(),
        ));
    }

    let mut segments = Vec::with_capacity(edits.len());
    for edited in edits {
        if edited.text.trim().is_empty() {
            continue;
        }
        let speaker_label = match edited.speaker_label.as_deref() {
            Some(label) if label.chars().any(char::is_control) => {
                return Err(CoreError::Conflict(
                    "le libellé d'intervenant contient un caractère de contrôle interdit"
                        .to_owned(),
                ));
            }
            Some(label) => {
                let normalized = label.trim();
                (!normalized.is_empty()).then(|| normalized.to_owned())
            }
            None => None,
        };
        segments.push(TranscriptionSegment {
            start_ms: edited.start_ms,
            end_ms: edited.end_ms,
            text: edited.text.trim().to_owned(),
            speaker_label,
            confidence: edited.confidence,
        });
    }

    let output = TranscriptionOutput {
        detected_language: draft.detected_language.clone(),
        diagnostics: Vec::new(),
        segments,
    };
    output.validate()?;
    validate_transcription_duration(&output, draft.audio_duration_ms)?;
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::{
        StoredTranscriptionRevision, acquire_transcription_revision_lock,
        apply_transcription_segment_edits, ensure_transcription_edit_draft_is_current,
        validate_stored_transcription_revision,
    };
    use crate::{TranscriptionEditDraft, TranscriptionSegmentEdit};
    use chrono::Utc;
    use nemo_vault::Vault;
    use std::path::Path;
    use uuid::Uuid;

    fn draft() -> TranscriptionEditDraft {
        TranscriptionEditDraft {
            job_reference: "job-ref".to_owned(),
            run_reference: "run-ref".to_owned(),
            run_id: "run-id".to_owned(),
            material_id: "material-id".to_owned(),
            transcript_path: "materials/transcript.json".to_owned(),
            transcript_sha256: "a".repeat(64),
            parent_revision_id: None,
            detected_language: Some("fr".to_owned()),
            audio_duration_ms: Some(2_000),
            diagnostics: Vec::new(),
            segments: vec![
                TranscriptionSegmentEdit {
                    start_ms: 100,
                    end_ms: 900,
                    text: "Bonjour".to_owned(),
                    speaker_label: Some("A".to_owned()),
                    confidence: Some(0.9),
                },
                TranscriptionSegmentEdit {
                    start_ms: 900,
                    end_ms: 1_700,
                    text: "le monde".to_owned(),
                    speaker_label: None,
                    confidence: None,
                },
            ],
        }
    }

    fn stored_revision() -> Result<StoredTranscriptionRevision, Box<dyn std::error::Error>> {
        let draft = draft();
        let transcription = apply_transcription_segment_edits(&draft, &draft.segments)?;
        Ok(StoredTranscriptionRevision {
            schema_version: 1,
            artifact_kind: "transcription_revision".to_owned(),
            revision_id: Uuid::now_v7().to_string(),
            created_at: Utc::now().to_rfc3339(),
            review_state: "approved".to_owned(),
            source_run_id: Uuid::now_v7().to_string(),
            source_transcript_path: concat!(
                "academic-years/2026/courses/db/materials/m1/",
                "transcripts/run/transcript.json",
            )
            .to_owned(),
            source_transcript_sha256: "a".repeat(64),
            material_id: Uuid::now_v7().to_string(),
            parent_revision_id: None,
            detected_language: transcription.detected_language,
            segments: transcription.segments,
        })
    }

    #[test]
    fn accepts_a_valid_stored_revision_within_source_duration()
    -> Result<(), Box<dyn std::error::Error>> {
        let revision = stored_revision()?;
        validate_stored_transcription_revision(&revision, Some(2_000))?;
        Ok(())
    }

    #[test]
    fn rejects_inconsistent_stored_revision_metadata_and_duration()
    -> Result<(), Box<dyn std::error::Error>> {
        let revision = stored_revision()?;

        let mut invalid = revision.clone();
        invalid.source_transcript_path = "../outside/transcript.json".to_owned();
        assert!(validate_stored_transcription_revision(&invalid, Some(2_000)).is_err());

        let mut invalid = revision.clone();
        invalid.source_transcript_sha256 = "not-a-sha256".to_owned();
        assert!(validate_stored_transcription_revision(&invalid, Some(2_000)).is_err());

        let mut invalid = revision.clone();
        invalid.segments[0].end_ms = 2_001;
        assert!(validate_stored_transcription_revision(&invalid, Some(2_000)).is_err());
        Ok(())
    }

    #[test]
    fn rejects_drafts_whose_segments_or_diagnostics_changed_since_loading()
    -> Result<(), Box<dyn std::error::Error>> {
        let draft = draft();
        let mut current = draft.clone();
        current.segments[0].text = "Texte modifié hors du brouillon".to_owned();
        assert!(ensure_transcription_edit_draft_is_current(&draft, &current).is_err());

        current = draft.clone();
        current.diagnostics.push(nemo_core::TranscriptionDiagnostic {
            code: "new_source_diagnostic".to_owned(),
            source_segment_index: 3,
            source_segment_end_index: None,
            start_ms: None,
            end_ms: None,
            text: None,
            message: "nouveau diagnostic".to_owned(),
            disposition: None,
        });
        assert!(ensure_transcription_edit_draft_is_current(&draft, &current).is_err());
        Ok(())
    }

    #[test]
    fn normalizes_blank_speaker_labels_to_none() -> Result<(), Box<dyn std::error::Error>> {
        let draft = draft();
        let mut edits = draft.segments.clone();
        edits[0].speaker_label = Some("  ".to_owned());
        let output = apply_transcription_segment_edits(&draft, &edits)?;
        assert_eq!(output.segments[0].speaker_label, None);
        Ok(())
    }

    #[test]
    fn edits_text_and_preserves_segment_metadata() -> Result<(), Box<dyn std::error::Error>> {
        let draft = draft();
        let mut edits = draft.segments.clone();
        edits[0].text = "Bonsoir".to_owned();
        edits[1].text = "tout le monde".to_owned();
        let output = apply_transcription_segment_edits(&draft, &edits)?;

        assert_eq!(output.detected_language.as_deref(), Some("fr"));
        assert_eq!(output.segments.len(), 2);
        assert_eq!(output.segments[0].text, "Bonsoir");
        assert_eq!(output.segments[0].speaker_label.as_deref(), Some("A"));
        assert_eq!(output.segments[0].confidence, Some(0.9));
        assert_eq!(output.segments[1].text, "tout le monde");
        Ok(())
    }

    #[test]
    fn allows_deleting_segments_by_omitting_them_or_clearing_text()
    -> Result<(), Box<dyn std::error::Error>> {
        let draft = draft();
        let omitted = apply_transcription_segment_edits(&draft, &draft.segments[..1])?;
        assert_eq!(omitted.segments.len(), 1);
        assert_eq!(omitted.segments[0].text, "Bonjour");

        let mut cleared = draft.segments.clone();
        cleared[0].text = " \n\t ".to_owned();
        let cleared = apply_transcription_segment_edits(&draft, &cleared)?;
        assert_eq!(cleared.segments.len(), 1);
        assert_eq!(cleared.segments[0].text, "le monde");
        Ok(())
    }

    #[test]
    fn allows_timestamp_corrections_and_merging_or_splitting_segments()
    -> Result<(), Box<dyn std::error::Error>> {
        let draft = draft();
        let mut retimed = draft.segments.clone();
        retimed[0].start_ms = 150;
        retimed[0].end_ms = 850;
        retimed[1].start_ms = 900;
        retimed[1].end_ms = 1_750;
        let retimed = apply_transcription_segment_edits(&draft, &retimed)?;
        assert_eq!((retimed.segments[0].start_ms, retimed.segments[0].end_ms), (150, 850));
        assert_eq!((retimed.segments[1].start_ms, retimed.segments[1].end_ms), (900, 1_750));

        let merged = vec![TranscriptionSegmentEdit {
            start_ms: 100,
            end_ms: 1_700,
            text: "Bonjour le monde".to_owned(),
            speaker_label: None,
            confidence: None,
        }];
        assert_eq!(apply_transcription_segment_edits(&draft, &merged)?.segments.len(), 1);

        let split = vec![
            TranscriptionSegmentEdit {
                start_ms: 100,
                end_ms: 500,
                text: "Bonjour".to_owned(),
                speaker_label: None,
                confidence: None,
            },
            TranscriptionSegmentEdit {
                start_ms: 500,
                end_ms: 900,
                text: "le".to_owned(),
                speaker_label: None,
                confidence: None,
            },
            TranscriptionSegmentEdit {
                start_ms: 900,
                end_ms: 1_700,
                text: "monde".to_owned(),
                speaker_label: None,
                confidence: None,
            },
        ];
        assert_eq!(apply_transcription_segment_edits(&draft, &split)?.segments.len(), 3);
        Ok(())
    }

    #[test]
    fn allows_chronological_reordering_and_overlapping_speakers()
    -> Result<(), Box<dyn std::error::Error>> {
        let draft = draft();
        let reordered = vec![
            TranscriptionSegmentEdit {
                start_ms: 100,
                end_ms: 1_000,
                text: "le monde".to_owned(),
                speaker_label: Some("A".to_owned()),
                confidence: None,
            },
            TranscriptionSegmentEdit {
                start_ms: 900,
                end_ms: 1_700,
                text: "Bonjour".to_owned(),
                speaker_label: Some("B".to_owned()),
                confidence: None,
            },
        ];
        let output = apply_transcription_segment_edits(&draft, &reordered)?;
        assert_eq!(output.segments[0].text, "le monde");
        assert_eq!(output.segments[1].start_ms, 900);
        Ok(())
    }

    #[test]
    fn rejects_invalid_timestamps_order_and_source_duration()
    -> Result<(), Box<dyn std::error::Error>> {
        let draft = draft();
        let mut invalid = draft.segments.clone();
        invalid[0].end_ms = invalid[0].start_ms;
        assert!(apply_transcription_segment_edits(&draft, &invalid).is_err());

        invalid = draft.segments.clone();
        invalid[0].start_ms = 1_000;
        invalid[0].end_ms = 1_200;
        assert!(apply_transcription_segment_edits(&draft, &invalid).is_err());

        invalid = draft.segments.clone();
        invalid[1].end_ms = 2_001;
        assert!(apply_transcription_segment_edits(&draft, &invalid).is_err());
        Ok(())
    }

    #[test]
    fn accepts_a_segment_ending_exactly_at_the_source_duration()
    -> Result<(), Box<dyn std::error::Error>> {
        let draft = draft();
        let mut edits = draft.segments.clone();
        edits[1].end_ms = 2_000;
        let output = apply_transcription_segment_edits(&draft, &edits)?;

        assert_eq!(output.segments[1].end_ms, 2_000);
        Ok(())
    }

    #[test]
    fn accepts_confidence_boundary_values() -> Result<(), Box<dyn std::error::Error>> {
        let draft = draft();
        let mut edits = draft.segments.clone();
        edits[0].confidence = Some(0.0);
        edits[1].confidence = Some(1.0);
        let output = apply_transcription_segment_edits(&draft, &edits)?;
        assert_eq!(output.segments[0].confidence, Some(0.0));
        assert_eq!(output.segments[1].confidence, Some(1.0));
        Ok(())
    }

    #[test]
    fn rejects_bad_confidence_control_characters_and_unknown_fields()
    -> Result<(), Box<dyn std::error::Error>> {
        let draft = draft();
        let mut invalid = draft.segments.clone();
        invalid[0].confidence = Some(f32::NAN);
        assert!(apply_transcription_segment_edits(&draft, &invalid).is_err());

        invalid = draft.segments.clone();
        invalid[0].confidence = Some(1.1);
        assert!(apply_transcription_segment_edits(&draft, &invalid).is_err());

        invalid = draft.segments.clone();
        invalid[0].confidence = Some(-0.1);
        assert!(apply_transcription_segment_edits(&draft, &invalid).is_err());

        invalid = draft.segments.clone();
        invalid[0].text = "Bonjour\u{0007}".to_owned();
        assert!(apply_transcription_segment_edits(&draft, &invalid).is_err());

        invalid = draft.segments.clone();
        invalid[0].speaker_label = Some("Prof\n".to_owned());
        assert!(apply_transcription_segment_edits(&draft, &invalid).is_err());

        let malformed = concat!(
            r#"{"start_ms":100,"end_ms":900,"text":"Bonjour","#,
            r#""speaker_label":null,"confidence":null,"end_mss":900}"#,
        );
        assert!(serde_json::from_str::<TranscriptionSegmentEdit>(malformed).is_err());
        Ok(())
    }

    #[test]
    fn permits_an_empty_approved_transcript() -> Result<(), Box<dyn std::error::Error>> {
        let draft = draft();
        let output = apply_transcription_segment_edits(&draft, &[])?;
        assert!(output.segments.is_empty());
        assert!(output.validate().is_ok());
        Ok(())
    }

    #[test]
    fn stale_draft_context_is_rejected_before_saving() -> Result<(), Box<dyn std::error::Error>> {
        let draft = draft();
        let mut current = draft.clone();
        current.audio_duration_ms = Some(2_500);
        assert!(ensure_transcription_edit_draft_is_current(&draft, &current).is_err());

        current = draft.clone();
        current.material_id = "another-material".to_owned();
        assert!(ensure_transcription_edit_draft_is_current(&draft, &current).is_err());
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn revision_lock_serializes_writers_for_the_same_run() -> Result<(), Box<dyn std::error::Error>>
    {
        let directory = tempfile::tempdir()?;
        let vault = Vault::initialize(directory.path().join("vault"), "UTC")?;
        let revisions = Path::new("academic-years/test/courses/test/revisions");
        vault.ensure_directory(revisions)?;

        let first = acquire_transcription_revision_lock(&vault, revisions)?;
        assert!(acquire_transcription_revision_lock(&vault, revisions).is_err());
        drop(first);
        let second = acquire_transcription_revision_lock(&vault, revisions)?;
        drop(second);
        Ok(())
    }
}
