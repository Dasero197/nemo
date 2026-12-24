//! Chargement de la dernière transcription approuvée d'une séance (Digest et compaction).

use super::*;
use nemo_fs::ReadablePath;

impl NemoApp {
    pub(super) fn load_approved_transcription(
        &self,
        material: &Material,
    ) -> Result<Option<ApprovedTranscriptContext>, AppError> {
        let material_directory = Path::new(&material.stored_path)
            .parent()
            .ok_or_else(|| CoreError::Conflict("chemin de ressource audio invalide".to_owned()))?;
        let transcript_root_relative = material_directory.join("derived").join("transcripts");
        let transcript_root = self.vault.resolve_relative(&transcript_root_relative)?;
        match fs::symlink_metadata(&transcript_root) {
            Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {}
            Ok(_) => {
                return Err(CoreError::Conflict(
                    "le dossier des transcriptions doit être un répertoire réel".to_owned(),
                )
                .into());
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => {
                return Err(CoreError::Persistence(format!(
                    "inspection du dossier des transcriptions impossible : {error}"
                ))
                .into());
            }
        }
        let entries = match fs::read_dir(&transcript_root) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => {
                return Err(CoreError::Persistence(format!(
                    "lecture des runs de transcription impossible : {error}"
                ))
                .into());
            }
        };

        let mut latest: Option<(DateTime<chrono::FixedOffset>, ApprovedTranscriptContext)> = None;
        for entry in entries {
            let entry = entry.map_err(|error| {
                CoreError::Persistence(format!(
                    "lecture d'un run de transcription impossible : {error}"
                ))
            })?;
            let file_type = entry.file_type().map_err(|error| {
                CoreError::Persistence(format!(
                    "inspection d'un run de transcription impossible : {error}"
                ))
            })?;
            if file_type.is_symlink() {
                return Err(CoreError::Persistence(
                    "un lien symbolique inattendu existe dans les runs de transcription".to_owned(),
                )
                .into());
            }
            if !file_type.is_dir() {
                continue;
            }
            let run_name = entry.file_name().to_string_lossy().into_owned();
            if !run_name.starts_with("run-") {
                continue;
            }
            let run_relative = transcript_root_relative.join(&run_name);
            let transcript_relative = run_relative.join("transcript.json");
            let transcript_path = self.vault.resolve_relative(&transcript_relative)?;
            let transcript_metadata = match fs::symlink_metadata(&transcript_path) {
                Ok(metadata) => metadata,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => {
                    return Err(CoreError::Persistence(format!(
                        "inspection du transcript {} : {error}",
                        transcript_path.readable()
                    ))
                    .into());
                }
            };
            if !transcript_metadata.is_file() || transcript_metadata.file_type().is_symlink() {
                return Err(CoreError::Conflict(format!(
                    "le transcript du run n'est pas un fichier régulier : {}",
                    transcript_path.readable()
                ))
                .into());
            }
            let revisions_relative = run_relative.join("revisions");
            let revisions_path = self.vault.resolve_relative(&revisions_relative)?;
            match fs::symlink_metadata(&revisions_path) {
                Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {}
                Ok(_) => {
                    return Err(CoreError::Conflict(
                        "le dossier des révisions doit être un répertoire réel".to_owned(),
                    )
                    .into());
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => {
                    return Err(CoreError::Persistence(format!(
                        "inspection du dossier des révisions impossible : {error}"
                    ))
                    .into());
                }
            }
            let Some(revision) = load_latest_transcription_revision(&revisions_path)? else {
                // Le JSON ASR brut n'est jamais utilisé comme source de digest.
                continue;
            };
            if revision.material_id != material.id.to_string() {
                return Err(CoreError::Persistence(
                    "la révision de transcription référence une autre ressource".to_owned(),
                )
                .into());
            }
            let expected_transcript_path = transcript_relative.to_string_lossy().replace('\\', "/");
            if revision.source_transcript_path != expected_transcript_path {
                return Err(CoreError::Persistence(
                    "la révision ne référence pas le transcript de son dossier de run".to_owned(),
                )
                .into());
            }
            let expected_run_ref = nemo_domain::short_ref_from_str(&revision.source_run_id)
                .ok_or_else(|| {
                    CoreError::Persistence("UUID du run de transcription invalide".to_owned())
                })?;
            if run_name != format!("run-{expected_run_ref}") {
                return Err(CoreError::Persistence(
                    "l'identifiant du run ne correspond pas au chemin du transcript".to_owned(),
                )
                .into());
            }
            if transcript_metadata.len() > MAX_DIGEST_TRANSCRIPT_BYTES {
                return Err(CoreError::Conflict(format!(
                    "le transcript source dépasse la limite de {} octets",
                    MAX_DIGEST_TRANSCRIPT_BYTES
                ))
                .into());
            }
            let raw_bytes =
                read_regular_file_limited(&transcript_path, MAX_DIGEST_TRANSCRIPT_BYTES)?;
            let raw_sha256 = hex::encode(Sha256::digest(&raw_bytes));
            let metadata_after_read = fs::symlink_metadata(&transcript_path).map_err(|error| {
                CoreError::Persistence(format!(
                    "réinspection du transcript pendant le digest impossible : {error}"
                ))
            })?;
            let raw_size_bytes = u64::try_from(raw_bytes.len()).map_err(|error| {
                CoreError::Persistence(format!("taille du transcript non représentable : {error}"))
            })?;
            if !metadata_after_read.is_file()
                || metadata_after_read.file_type().is_symlink()
                || metadata_after_read.len() != raw_size_bytes
            {
                return Err(CoreError::Conflict(
                    "le transcript brut a changé pendant la préparation du digest".to_owned(),
                )
                .into());
            }
            if raw_sha256 != revision.source_transcript_sha256 {
                return Err(CoreError::Conflict(
                    "le transcript brut a changé depuis l'approbation de sa révision".to_owned(),
                )
                .into());
            }
            let artifact: serde_json::Value =
                serde_json::from_slice(&raw_bytes).map_err(|error| {
                    CoreError::Persistence(format!("JSON du transcript source invalide : {error}"))
                })?;
            let expected_material_id = material.id.to_string();
            let original_sha256 =
                artifact.pointer("/source/original_sha256").and_then(serde_json::Value::as_str);
            if artifact.get("artifact_kind").and_then(serde_json::Value::as_str)
                != Some("transcription")
                || artifact.get("material_id").and_then(serde_json::Value::as_str)
                    != Some(expected_material_id.as_str())
                || original_sha256 != Some(material.sha256.as_str())
            {
                return Err(CoreError::Persistence(
                    "le transcript brut ne correspond pas à la ressource attendue".to_owned(),
                )
                .into());
            }
            let audio_duration_ms =
                artifact.get("audio_duration_ms").and_then(serde_json::Value::as_u64);
            let terms = approved_lexicon_terms(&artifact);
            let created_at =
                DateTime::parse_from_rfc3339(&revision.created_at).map_err(|error| {
                    CoreError::Persistence(format!("date de révision invalide : {error}"))
                })?;
            let candidate =
                ApprovedTranscriptContext { revision, lexicon_terms: terms, audio_duration_ms };
            if latest.as_ref().is_none_or(|(current, _)| {
                created_at.timestamp_millis() > current.timestamp_millis()
            }) {
                latest = Some((created_at, candidate));
            }
        }
        let Some((_, context)) = latest else {
            return Ok(None);
        };
        validate_stored_transcription_revision(&context.revision, context.audio_duration_ms)?;
        Ok(Some(context))
    }
}

/// Termes du lexique enregistrés dans un transcript brut, relus avec la règle
/// commune des lexiques : invisibles retirés, termes sans caractère
/// alphanumérique, trop longs ou à caractère de contrôle écartés, doublons
/// ignorés sans tenir compte de la casse.
fn approved_lexicon_terms(artifact: &serde_json::Value) -> Vec<String> {
    let mut terms: Vec<String> = Vec::new();
    let values = artifact
        .get("options")
        .and_then(|options| options.get("lexicon_terms"))
        .and_then(serde_json::Value::as_array);
    for term in values.into_iter().flatten().filter_map(serde_json::Value::as_str) {
        let term = nemo_domain::clean_lexicon_term(term);
        if nemo_domain::is_usable_lexicon_term(&term)
            && term.chars().count() <= nemo_domain::MAX_LEXICON_TERM_CHARS
            && !term.chars().any(char::is_control)
            && !terms
                .iter()
                .any(|current| nemo_domain::lexicon_key(current) == nemo_domain::lexicon_key(&term))
        {
            terms.push(term);
        }
    }
    terms
}

#[cfg(test)]
mod lexicon_tests {
    use super::approved_lexicon_terms;

    #[test]
    fn stored_terms_follow_the_shared_lexicon_rule() {
        let artifact = serde_json::json!({"options": {"lexicon_terms": [
            "\u{feff}Réseau\u{200b} de  neurones", "réseau de neurones", "---", "\u{200b}",
            "terme\u{202e}caché",
            "a\u{0}b", "NoSQL"
        ]}});
        assert_eq!(
            approved_lexicon_terms(&artifact),
            ["Réseau de neurones", "termecaché", "NoSQL"]
        );
        assert!(approved_lexicon_terms(&serde_json::json!({})).is_empty());
        let forms = serde_json::json!({"options": {"lexicon_terms": ["ﬂux", "Ｆlux", "flux"]}});
        assert_eq!(approved_lexicon_terms(&forms), ["ﬂux"]);
    }
}
