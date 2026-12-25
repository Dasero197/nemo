//! Nettoyage conservateur des dérivations audio validées.

use std::path::{Path, PathBuf};

use nemo_ai::{AiRunRecord, AiRunStore};
use nemo_core::{AudioEngine, AudioNormalizationOptions, ExecutionProgress, VoiceEnhancementTool};
use nemo_fs::scratch::SweepReport;
use nemo_media::FfmpegAudioEngine;
use nemo_store::{AudioNormalizationCleanupRecord, SqliteStore};
use nemo_vault::Vault;

use crate::{AppError, privacy_lock};

/// Met en quarantaine une sortie IA payée et ses checkpoints sous le même verrou
/// que les sauvegardes du vault.
pub fn quarantine_paid_ai_result(
    vault_path: impl AsRef<Path>,
    operation_id: &str,
) -> Result<(AiRunRecord, u64), AppError> {
    let vault = Vault::open(vault_path)?;
    let _privacy = privacy_lock::exclusive_or_refuse(&vault)?;
    let runs = AiRunStore::open(&vault);
    runs.validate_obsolete_paid_result(operation_id)?;
    let bytes = runs.paid_result_artifact_size_bytes(operation_id)?;
    let record = runs.quarantine_obsolete_paid_result(operation_id)?;
    Ok((record, bytes))
}

/// Restaure le résultat IA et ses checkpoints sous le verrou du vault.
pub fn restore_quarantined_ai_result(
    vault_path: impl AsRef<Path>,
    operation_id: &str,
) -> Result<AiRunRecord, AppError> {
    let vault = Vault::open(vault_path)?;
    let _privacy = privacy_lock::exclusive_or_refuse(&vault)?;
    AiRunStore::open(&vault).restore_quarantined_result(operation_id).map_err(Into::into)
}

/// Inventaire des runs de normalisation et leur admissibilité L1.
pub fn audio_normalization_cleanup_inventory(
    vault_path: impl AsRef<Path>,
) -> Result<Vec<AudioNormalizationCleanupRecord>, AppError> {
    let vault = Vault::open(vault_path)?;
    validated_records(&vault)
}

/// Retire les WAV L1 listés dans l’aperçu, après relecture sous verrou exclusif.
/// Refuse toute différence de candidats ou d’empreinte avant la première suppression.
pub fn apply_audio_normalization_cleanup(
    vault_path: impl AsRef<Path>,
    expected: &[AudioNormalizationCleanupRecord],
) -> Result<SweepReport, AppError> {
    let vault = Vault::open(vault_path)?;
    let _privacy = privacy_lock::exclusive_or_refuse(&vault)?;
    let current = validated_records(&vault)?;
    let expected_current =
        current.iter().filter(|record| record.removable).cloned().collect::<Vec<_>>();
    if expected_current != expected {
        return Err(AppError::Refused(
            "les dérivations audio admissibles ont changé depuis l’aperçu ; relance `nemo clean` pour obtenir un nouvel aperçu".to_owned(),
        ));
    }

    let mut report = SweepReport {
        kept: current.iter().filter(|record| !record.removable).count(),
        ..SweepReport::default()
    };
    for record in expected {
        let path = vault.resolve_relative(&record.output_path)?;
        let fingerprint = Vault::fingerprint_file(&path)?;
        if fingerprint.sha256 != record.output_sha256
            || fingerprint.size_bytes != record.output_size_bytes
        {
            return Err(AppError::Refused(
                "un WAV normalisé a changé depuis l’aperçu ; aucun nettoyage L1 n’a été appliqué, relance `nemo clean`".to_owned(),
            ));
        }
    }
    for record in expected {
        let path = vault.resolve_relative(&record.output_path)?;
        let fingerprint = Vault::fingerprint_file(&path)?;
        if fingerprint.sha256 != record.output_sha256
            || fingerprint.size_bytes != record.output_size_bytes
        {
            return Err(AppError::Refused(
                "un WAV normalisé a changé pendant le nettoyage ; relance `nemo clean` pour obtenir un nouvel aperçu".to_owned(),
            ));
        }
        vault.remove_file(&record.output_path)?;
        report.removed += 1;
        report.bytes = report.bytes.saturating_add(record.output_size_bytes);
        let parent =
            PathBuf::from(&record.output_path).parent().map(Path::to_path_buf).unwrap_or_default();
        let _removed_if_empty = vault.remove_empty_directory(parent)?;
    }
    Ok(report)
}

fn validated_records(vault: &Vault) -> Result<Vec<AudioNormalizationCleanupRecord>, AppError> {
    let mut records = SqliteStore::audio_normalization_cleanup_inventory(vault.database_path())?;
    for record in &mut records {
        if !record.removable && !record.replay_candidate {
            continue;
        }
        if !is_expected_normalization_path(record) {
            record.replay_candidate = false;
            record.removable = false;
            continue;
        }
        let path = match vault.resolve_relative(&record.output_path) {
            Ok(path) => path,
            Err(_) => {
                record.replay_candidate = false;
                record.removable = false;
                continue;
            }
        };
        if !std::fs::symlink_metadata(&path)
            .is_ok_and(|metadata| metadata.is_file() && !metadata.file_type().is_symlink())
        {
            record.replay_candidate = false;
            record.removable = false;
            continue;
        }
        let Ok(fingerprint) = Vault::fingerprint_file(path) else {
            record.replay_candidate = false;
            record.removable = false;
            continue;
        };
        if fingerprint.sha256 != record.output_sha256
            || fingerprint.size_bytes != record.output_size_bytes
        {
            record.replay_candidate = false;
            record.removable = false;
        }
    }
    Ok(records)
}

/// Reproduit une normalisation WAV avec la même chaîne d'outils et ne valide L2
/// qu'après égalité du SHA-256 et de la taille enregistrés.
pub fn verify_audio_normalization_reproduction(
    vault_path: impl AsRef<Path>,
    record: &AudioNormalizationCleanupRecord,
) -> Result<bool, AppError> {
    let vault = Vault::open(vault_path)?;
    let _privacy = privacy_lock::shared_or_refuse(&vault)?;
    let current = validated_records(&vault)?;
    let Some(current_record) = current.iter().find(|candidate| candidate.run_id == record.run_id)
    else {
        return Ok(false);
    };
    if current_record != record {
        return Ok(false);
    }
    reproduce_normalization(&vault, current_record)
}

fn reproduce_normalization(
    vault: &Vault,
    record: &AudioNormalizationCleanupRecord,
) -> Result<bool, AppError> {
    let engine = FfmpegAudioEngine::new().with_work_root(vault.scratch_root("audio-clean-replay"));
    reproduce_normalization_with_engine(vault, record, &engine)
}

fn reproduce_normalization_with_engine(
    vault: &Vault,
    record: &AudioNormalizationCleanupRecord,
    engine: &dyn AudioEngine,
) -> Result<bool, AppError> {
    if !record.replay_candidate || !is_expected_normalization_path(record) {
        return Ok(false);
    }
    let output = vault.resolve_relative(&record.output_path)?;
    let output_metadata = std::fs::symlink_metadata(&output)
        .map_err(|error| AppError::Refused(format!("WAV original inaccessible : {error}")))?;
    if output_metadata.file_type().is_symlink() || !output_metadata.is_file() {
        return Ok(false);
    }
    let current_output = Vault::fingerprint_file(&output)?;
    if current_output.sha256 != record.output_sha256
        || current_output.size_bytes != record.output_size_bytes
    {
        return Ok(false);
    }
    let manifest_path = output.with_file_name("normalization.json");
    let manifest_metadata = std::fs::symlink_metadata(&manifest_path).map_err(|error| {
        AppError::Refused(format!("manifeste de normalisation inaccessible : {error}"))
    })?;
    if manifest_metadata.file_type().is_symlink() || !manifest_metadata.is_file() {
        return Ok(false);
    }
    let manifest_bytes =
        nemo_fs::read_bounded_required(&manifest_path, 1024 * 1024).map_err(|error| {
            AppError::Refused(format!("manifeste de normalisation illisible : {error}"))
        })?;
    let manifest: serde_json::Value = serde_json::from_slice(&manifest_bytes).map_err(|error| {
        AppError::Refused(format!("manifeste de normalisation invalide : {error}"))
    })?;
    if manifest.get("run_id").and_then(serde_json::Value::as_str) != Some(record.run_id.as_str())
        || manifest.get("schema_version").and_then(serde_json::Value::as_u64) != Some(1)
        || manifest.get("artifact_kind").and_then(serde_json::Value::as_str)
            != Some("normalized_audio")
        || manifest.get("engine").and_then(serde_json::Value::as_str) != Some("ffmpeg")
        || manifest.get("source_path").and_then(serde_json::Value::as_str)
            != Some(record.material_original_path.as_str())
        || manifest
            .get("output")
            .and_then(|output| output.get("path"))
            .and_then(serde_json::Value::as_str)
            != Some(record.output_path.as_str())
        || manifest
            .get("output")
            .and_then(|output| output.get("sha256"))
            .and_then(serde_json::Value::as_str)
            != Some(record.output_sha256.as_str())
        || manifest
            .get("output")
            .and_then(|output| output.get("size_bytes"))
            .and_then(serde_json::Value::as_u64)
            != Some(record.output_size_bytes)
    {
        return Ok(false);
    }
    let source = vault.resolve_relative(&record.material_original_path)?;
    let source_metadata = std::fs::symlink_metadata(&source)
        .map_err(|error| AppError::Refused(format!("original audio inaccessible : {error}")))?;
    if source_metadata.file_type().is_symlink() || !source_metadata.is_file() {
        return Ok(false);
    }
    let source_fingerprint = Vault::fingerprint_file(&source)?;
    if source_fingerprint.sha256 != record.material_sha256
        || manifest.get("source_sha256").and_then(serde_json::Value::as_str)
            != Some(record.material_sha256.as_str())
    {
        return Ok(false);
    }
    let options: AudioNormalizationOptions =
        serde_json::from_value(manifest.get("options").cloned().ok_or_else(|| {
            AppError::Refused("options de normalisation absentes du manifeste".to_owned())
        })?)
        .map_err(|error| {
            AppError::Refused(format!("options de normalisation invalides : {error}"))
        })?;
    let expected_ffmpeg = manifest.get("engine_version").and_then(serde_json::Value::as_str);
    let expected_ffprobe = manifest.get("ffprobe_version").and_then(serde_json::Value::as_str);
    let recorded_options: serde_json::Value = serde_json::from_str(&record.options_json)
        .map_err(|error| AppError::Refused(format!("options SQLite illisibles : {error}")))?;
    let expected_options = serde_json::json!({
        "output_container": "wav",
        "output_codec": "pcm_s16le",
        "source_sha256": record.material_sha256,
        "ffprobe_version": expected_ffprobe,
        "sample_rate_hz": options.sample_rate_hz,
        "channels": options.channels,
        "enhancement": options.enhancement,
        "noise_sample_duration_ms": options.noise_sample_duration_ms,
    });
    if expected_ffmpeg != Some(record.engine_version.as_str())
        || recorded_options.get("output_container") != expected_options.get("output_container")
        || recorded_options.get("output_codec") != expected_options.get("output_codec")
        || recorded_options.get("source_sha256") != expected_options.get("source_sha256")
        || recorded_options.get("ffprobe_version") != expected_options.get("ffprobe_version")
        || recorded_options.get("sample_rate_hz") != expected_options.get("sample_rate_hz")
        || recorded_options.get("channels") != expected_options.get("channels")
        || recorded_options.get("enhancement") != expected_options.get("enhancement")
        || recorded_options.get("noise_sample_duration_ms")
            != expected_options.get("noise_sample_duration_ms")
    {
        return Ok(false);
    }
    let versions = engine.versions()?;
    if expected_ffmpeg != Some(versions.ffmpeg.as_str())
        || expected_ffprobe != Some(versions.ffprobe.as_str())
    {
        return Ok(false);
    }
    let mut no_progress = |_event: ExecutionProgress| {};
    let expected_voice_tool = manifest
        .get("voice_enhancement_tool")
        .filter(|value| !value.is_null())
        .cloned()
        .map(serde_json::from_value::<VoiceEnhancementTool>)
        .transpose()
        .map_err(|error| {
            AppError::Refused(format!("outil vocal du manifeste invalide : {error}"))
        })?;
    if options.voice_enhancement.is_some() {
        let voice_enhancement =
            serde_json::to_value(options.voice_enhancement).map_err(|error| {
                AppError::Refused(format!("options de débruitage illisibles : {error}"))
            })?;
        if recorded_options.get("voice_enhancement") != Some(&voice_enhancement)
            || recorded_options.get("voice_enhancement_tool")
                != manifest.get("voice_enhancement_tool")
        {
            return Ok(false);
        }
    }
    let actual_voice_tool = options
        .voice_enhancement
        .map(|enhancement| engine.check_voice_enhancement(enhancement, &mut no_progress))
        .transpose()?;
    if expected_voice_tool != actual_voice_tool {
        return Ok(false);
    }
    let replay_directory =
        vault.scratch_root("audio-clean-replay").join(uuid::Uuid::now_v7().to_string());
    nemo_fs::create_dir_all_private(&replay_directory).map_err(|error| {
        AppError::Refused(format!("dossier temporaire de reproduction inaccessible : {error}"))
    })?;
    let replay_output = replay_directory.join("normalized.wav");
    let replay = (|| -> Result<bool, AppError> {
        let source_before = Vault::fingerprint_file(&source)?;
        if source_before != source_fingerprint {
            return Ok(false);
        }
        let normalized = engine.normalize(&source, &replay_output, options)?;
        if expected_voice_tool != normalized.voice_enhancement_tool {
            return Ok(false);
        }
        let source_after = Vault::fingerprint_file(&source)?;
        let replay_fingerprint = Vault::fingerprint_file(&replay_output)?;
        Ok(source_after == source_fingerprint
            && replay_fingerprint.sha256 == record.output_sha256
            && replay_fingerprint.size_bytes == record.output_size_bytes)
    })();
    let _removed_replay = std::fs::remove_dir_all(&replay_directory);
    replay
}

/// Vérifie L2 une nouvelle fois sous verrou exclusif, puis met le WAV en quarantaine.
pub fn apply_audio_normalization_l2(
    vault_path: impl AsRef<Path>,
    expected: &AudioNormalizationCleanupRecord,
) -> Result<u64, AppError> {
    let vault = Vault::open(vault_path)?;
    let engine = FfmpegAudioEngine::new().with_work_root(vault.scratch_root("audio-clean-replay"));
    apply_audio_normalization_l2_with_engine(&vault, expected, &engine)
}

fn apply_audio_normalization_l2_with_engine(
    vault: &Vault,
    expected: &AudioNormalizationCleanupRecord,
    engine: &dyn AudioEngine,
) -> Result<u64, AppError> {
    let _privacy = privacy_lock::exclusive_or_refuse(vault)?;
    let current = validated_records(vault)?;
    let Some(record) = current.iter().find(|record| record.run_id == expected.run_id) else {
        return Err(AppError::Refused("la normalisation a disparu depuis l'aperçu L2".to_owned()));
    };
    if record != expected
        || !record.replay_candidate
        || !reproduce_normalization_with_engine(vault, record, engine)?
    {
        return Err(AppError::Refused(
            "la normalisation n'est plus reproductible à l'identique; aucun fichier n'a été déplacé".to_owned(),
        ));
    }
    let source = vault.resolve_relative(&record.output_path)?;
    reject_path_symlinks(
        source
            .parent()
            .ok_or_else(|| AppError::Refused("dossier source audio invalide".to_owned()))?,
    )?;
    let quarantine = l2_quarantine_path(vault, &record.run_id)?;
    let parent = quarantine
        .parent()
        .ok_or_else(|| AppError::Refused("chemin de quarantaine audio invalide".to_owned()))?;
    reject_path_symlinks(parent)?;
    nemo_fs::create_dir_all_private(parent)
        .map_err(|error| AppError::Refused(format!("quarantaine audio inaccessible : {error}")))?;
    if std::fs::symlink_metadata(&quarantine).is_ok() {
        return Err(AppError::Refused("cette normalisation est déjà en quarantaine".to_owned()));
    }
    let fingerprint = Vault::fingerprint_file(&source)?;
    if fingerprint.sha256 != record.output_sha256
        || fingerprint.size_bytes != record.output_size_bytes
    {
        return Err(AppError::Refused("le WAV a changé après la reproduction L2".to_owned()));
    }
    nemo_fs::rename_no_replace(&source, &quarantine).map_err(|error| {
        AppError::Refused(format!("mise en quarantaine du WAV impossible : {error}"))
    })?;
    Ok(record.output_size_bytes)
}

/// Restaure un WAV L2 et vérifie son empreinte contre la trace durable.
pub fn restore_audio_normalization_l2(
    vault_path: impl AsRef<Path>,
    run_id: &str,
) -> Result<(), AppError> {
    let vault = Vault::open(vault_path)?;
    let _privacy = privacy_lock::exclusive_or_refuse(&vault)?;
    let records = SqliteStore::audio_normalization_cleanup_inventory(vault.database_path())?;
    let record = records.iter().find(|record| record.run_id == run_id).ok_or_else(|| {
        AppError::Refused("trace de normalisation introuvable; restauration refusée".to_owned())
    })?;
    if !is_expected_normalization_path(record) {
        return Err(AppError::Refused(
            "chemin de normalisation différent de celui attendu; restauration refusée".to_owned(),
        ));
    }
    let source = vault.resolve_relative(&record.output_path)?;
    reject_path_symlinks(
        source.parent().ok_or_else(|| {
            AppError::Refused("dossier de restauration audio invalide".to_owned())
        })?,
    )?;
    if std::fs::symlink_metadata(&source).is_ok() {
        return Err(AppError::Refused(
            "un WAV existe déjà à l'emplacement de restauration".to_owned(),
        ));
    }
    let quarantined = l2_quarantine_path(&vault, run_id)?;
    reject_path_symlinks(
        quarantined
            .parent()
            .ok_or_else(|| AppError::Refused("chemin de quarantaine audio invalide".to_owned()))?,
    )?;
    let quarantined_metadata = std::fs::symlink_metadata(&quarantined)
        .map_err(|error| AppError::Refused(format!("WAV en quarantaine inaccessible : {error}")))?;
    if quarantined_metadata.file_type().is_symlink() || !quarantined_metadata.is_file() {
        return Err(AppError::Refused(
            "le WAV en quarantaine n'est pas un fichier ordinaire".to_owned(),
        ));
    }
    let fingerprint = Vault::fingerprint_file(&quarantined)?;
    if fingerprint.sha256 != record.output_sha256
        || fingerprint.size_bytes != record.output_size_bytes
    {
        return Err(AppError::Refused(
            "le WAV en quarantaine ne correspond plus à sa trace".to_owned(),
        ));
    }
    nemo_fs::rename_no_replace(&quarantined, &source)
        .map_err(|error| AppError::Refused(format!("restauration du WAV impossible : {error}")))?;
    Ok(())
}

fn l2_quarantine_path(vault: &Vault, run_id: &str) -> Result<std::path::PathBuf, AppError> {
    if uuid::Uuid::parse_str(run_id).is_err() {
        return Err(AppError::Refused("identifiant de run audio invalide".to_owned()));
    }
    Ok(vault
        .root()
        .join(".nemo/quarantine/audio-normalizations")
        .join(run_id)
        .join("normalized.wav"))
}

fn reject_path_symlinks(path: &Path) -> Result<(), AppError> {
    for component in path.ancestors().collect::<Vec<_>>().into_iter().rev() {
        match std::fs::symlink_metadata(component) {
            Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_dir() => {
                return Err(AppError::Refused(
                    "un élément du chemin de quarantaine est un lien ou n'est pas un dossier"
                        .to_owned(),
                ));
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(AppError::Refused(format!(
                    "inspection de quarantaine impossible : {error}"
                )));
            }
        }
    }
    Ok(())
}

fn is_expected_normalization_path(record: &AudioNormalizationCleanupRecord) -> bool {
    let Some(short_id) = nemo_domain::short_ref_from_str(&record.run_id) else {
        return false;
    };
    let Some(material_directory) = Path::new(&record.material_original_path).parent() else {
        return false;
    };
    let expected = material_directory
        .join("derived")
        .join("audio")
        .join(format!("run-{short_id}"))
        .join("normalized.wav")
        .to_string_lossy()
        .replace('\\', "/");
    record.output_path.replace('\\', "/") == expected
}

#[cfg(test)]
mod tests {
    use super::{
        apply_audio_normalization_cleanup, audio_normalization_cleanup_inventory,
        is_expected_normalization_path, reproduce_normalization_with_engine,
        restore_audio_normalization_l2,
    };
    use nemo_core::{AcademicRepository, MaterialRepository, ProcessingJobRepository};
    use nemo_domain::{
        AcademicYear, Course, JobState, Material, MediaKind, ProcessingJob, ProcessingJobType,
        ProcessingTarget, RunMetadata, RunValidationState, SourceKind,
    };
    use nemo_store::{AudioNormalizationCleanupRecord, SqliteStore};
    use nemo_vault::Vault;
    use std::fs;
    use std::path::Path;
    use tempfile::TempDir;

    struct ReplayFixtureEngine {
        change_output: bool,
        version_mismatch: bool,
    }

    impl nemo_core::AudioEngine for ReplayFixtureEngine {
        fn versions(&self) -> nemo_core::CoreResult<nemo_core::AudioToolchainVersion> {
            Ok(nemo_core::AudioToolchainVersion {
                ffmpeg: if self.version_mismatch { "ffmpeg fixture 2" } else { "ffmpeg fixture 1" }
                    .to_owned(),
                ffprobe: "ffprobe fixture 1".to_owned(),
            })
        }

        fn inspect(&self, _input: &Path) -> nemo_core::CoreResult<nemo_core::AudioInspection> {
            Err(nemo_core::CoreError::InvalidArgument("inspection inutilisée".to_owned()))
        }

        fn normalize(
            &self,
            input: &Path,
            output: &Path,
            options: nemo_core::AudioNormalizationOptions,
        ) -> nemo_core::CoreResult<nemo_core::AudioNormalizationResult> {
            fs::copy(input, output).map_err(|error| {
                nemo_core::CoreError::Persistence(format!("copie du fixture audio : {error}"))
            })?;
            if self.change_output {
                use std::io::Write;
                fs::OpenOptions::new()
                    .append(true)
                    .open(output)
                    .and_then(|mut file| file.write_all(b"changed"))
                    .map_err(|error| {
                        nemo_core::CoreError::Persistence(format!(
                            "altération du fixture audio : {error}"
                        ))
                    })?;
            }
            Ok(nemo_core::AudioNormalizationResult {
                format_name: "wav".to_owned(),
                duration_ms: 1,
                size_bytes: fs::metadata(output)
                    .map_err(|error| nemo_core::CoreError::Persistence(error.to_string()))?
                    .len(),
                codec_name: "pcm_s16le".to_owned(),
                sample_rate_hz: options.sample_rate_hz,
                channels: options.channels,
                voice_enhancement_tool: None,
            })
        }
    }

    fn ready_normalization()
    -> Result<(TempDir, String, u64, nemo_domain::MaterialId), Box<dyn std::error::Error>> {
        let temp = tempfile::tempdir()?;
        let vault = Vault::initialize(temp.path().join("vault"), "UTC")?;
        let store = SqliteStore::open_or_create(vault.database_path())?;
        let year = AcademicYear::new("2026-2027", None, None, "UTC")?;
        store.create_year(&year)?;
        let course = Course::new(year.id, "Cours", "cours")?;
        store.create_course(&course)?;
        let material = Material::new(
            course.id,
            SourceKind::Other,
            MediaKind::Audio,
            "audio.wav",
            "academic-years/2026-2027/courses/cours/materials/audio/original.wav",
            "a".repeat(64),
            1024,
            serde_json::json!({}),
        )?;
        store.register_material(&material, None, None)?;

        let mut normalization = ProcessingJob::with_max_attempts(
            ProcessingTarget::Material(material.id),
            ProcessingJobType::Transcription,
            1,
        )?;
        store.create_processing_job(&normalization)?;
        let mut normalization_run = normalization.start_attempt(RunMetadata::new(
            "ffmpeg",
            Some("7.0".to_owned()),
            None,
            serde_json::json!({"ffprobe_version":"7.0"}),
            None,
            "academic-years/2026-2027/courses/cours/materials/audio/metadata.json",
            Some("audio-normalization-v2".to_owned()),
        )?)?;
        store.start_processing_attempt(&normalization, &normalization_run)?;
        let relative = format!(
            "academic-years/2026-2027/courses/cours/materials/audio/derived/audio/run-{}/normalized.wav",
            normalization_run.id.short_ref()
        );
        let normalized = b"validated normalized audio";
        let normalized_path = vault.resolve_relative(&relative)?;
        fs::create_dir_all(normalized_path.parent().ok_or("dossier absent")?)?;
        fs::write(&normalized_path, normalized)?;
        let fingerprint = Vault::fingerprint_file(&normalized_path)?;
        let normalized_sha256 = fingerprint.sha256.clone();
        normalization.mark_succeeded()?;
        normalization_run.mark_succeeded(Some(relative.clone()), RunValidationState::Valid)?;
        normalization_run.output_sha256 = Some(normalized_sha256.clone());
        normalization_run.output_size_bytes = Some(fingerprint.size_bytes);
        store.persist_processing_job(
            &normalization,
            JobState::Running,
            Some(&normalization_run),
        )?;

        let mut transcription = ProcessingJob::with_max_attempts(
            ProcessingTarget::Material(material.id),
            ProcessingJobType::Transcription,
            1,
        )?;
        store.create_processing_job(&transcription)?;
        let mut transcription_run = transcription.start_attempt(RunMetadata::new(
            "faster-whisper",
            Some("1.2".to_owned()),
            Some("model".to_owned()),
            serde_json::json!({
                "normalization_run_id": normalization_run.id,
                "normalized_audio_sha256": normalized_sha256,
            }),
            None,
            "academic-years/2026-2027/courses/cours/materials/audio/derived/audio/normalization.json",
            Some("faster-whisper-worker-json-v1".to_owned()),
        )?)?;
        store.start_processing_attempt(&transcription, &transcription_run)?;
        transcription.mark_succeeded()?;
        transcription_run.mark_succeeded(
            Some("academic-years/2026-2027/courses/cours/materials/audio/derived/transcripts/run-1/transcript.json".to_owned()),
            RunValidationState::Valid,
        )?;
        transcription_run.output_sha256 = Some("c".repeat(64));
        transcription_run.output_size_bytes = Some(64);
        store.persist_processing_job(
            &transcription,
            JobState::Running,
            Some(&transcription_run),
        )?;
        Ok((temp, relative, normalized.len() as u64, material.id))
    }

    #[test]
    fn normalization_path_must_match_its_run_and_source_material()
    -> Result<(), Box<dyn std::error::Error>> {
        let run_id = nemo_domain::RunId::new().to_string();
        let short_id = nemo_domain::short_ref_from_str(&run_id).ok_or("run invalide")?;
        let record = AudioNormalizationCleanupRecord {
            run_id,
            material_original_path:
                "academic-years/2026-2027/courses/cours/materials/audio/original.wav".to_owned(),
            material_sha256: "b".repeat(64),
            engine_version: "ffmpeg test".to_owned(),
            options_json: "{}".to_owned(),
            output_path: format!(
                "academic-years/2026-2027/courses/cours/materials/audio/derived/audio/run-{short_id}/normalized.wav"
            ),
            output_sha256: "a".repeat(64),
            output_size_bytes: 10,
            replay_candidate: false,
            removable: true,
        };
        assert!(is_expected_normalization_path(&record));

        let forged = AudioNormalizationCleanupRecord {
            output_path: "outside/normalized.wav".to_owned(),
            ..record
        };
        assert!(!is_expected_normalization_path(&forged));
        Ok(())
    }

    #[test]
    fn l2_requires_matching_tool_versions_and_an_identical_reproduction()
    -> Result<(), Box<dyn std::error::Error>> {
        let temp = tempfile::tempdir()?;
        let vault = Vault::initialize(temp.path().join("vault"), "UTC")?;
        let material_path =
            Path::new("academic-years/2026-2027/courses/cours/materials/audio/original.wav");
        let material_absolute = vault.resolve_relative(material_path)?;
        fs::create_dir_all(material_absolute.parent().ok_or("dossier source absent")?)?;
        fs::write(&material_absolute, b"source audio fixture")?;
        let source = Vault::fingerprint_file(&material_absolute)?;
        let run_id = nemo_domain::RunId::new().to_string();
        let short_id = nemo_domain::short_ref_from_str(&run_id).ok_or("run invalide")?;
        let output_path = material_path
            .parent()
            .ok_or("dossier matériel absent")?
            .join("derived/audio")
            .join(format!("run-{short_id}/normalized.wav"));
        let output_absolute = vault.resolve_relative(&output_path)?;
        fs::create_dir_all(output_absolute.parent().ok_or("dossier sortie absent")?)?;
        fs::copy(&material_absolute, &output_absolute)?;
        let output = Vault::fingerprint_file(&output_absolute)?;
        let options = nemo_core::AudioNormalizationOptions::default();
        let recorded_options = serde_json::json!({
            "output_container": "wav",
            "output_codec": "pcm_s16le",
            "sample_rate_hz": options.sample_rate_hz,
            "channels": options.channels,
            "enhancement": options.enhancement,
            "noise_sample_duration_ms": options.noise_sample_duration_ms,
            "source_sha256": source.sha256,
            "ffprobe_version": "ffprobe fixture 1"
        });
        let manifest = serde_json::json!({
            "schema_version": 1,
            "artifact_kind": "normalized_audio",
            "run_id": run_id,
            "source_path": material_path.to_string_lossy(),
            "source_sha256": source.sha256,
            "engine": "ffmpeg",
            "engine_version": "ffmpeg fixture 1",
            "ffprobe_version": "ffprobe fixture 1",
            "options": options,
            "output": {"path": output_path.to_string_lossy(), "sha256": output.sha256, "size_bytes": output.size_bytes}
        });
        fs::write(
            output_absolute.with_file_name("normalization.json"),
            serde_json::to_vec(&manifest)?,
        )?;
        let record = AudioNormalizationCleanupRecord {
            run_id,
            material_original_path: material_path.to_string_lossy().into_owned(),
            material_sha256: source.sha256.clone(),
            engine_version: "ffmpeg fixture 1".to_owned(),
            options_json: recorded_options.to_string(),
            output_path: output_path.to_string_lossy().into_owned(),
            output_sha256: output.sha256,
            output_size_bytes: output.size_bytes,
            replay_candidate: true,
            removable: false,
        };
        assert!(reproduce_normalization_with_engine(
            &vault,
            &record,
            &ReplayFixtureEngine { change_output: false, version_mismatch: false }
        )?);
        assert!(!reproduce_normalization_with_engine(
            &vault,
            &record,
            &ReplayFixtureEngine { change_output: true, version_mismatch: false }
        )?);
        assert!(!reproduce_normalization_with_engine(
            &vault,
            &record,
            &ReplayFixtureEngine { change_output: false, version_mismatch: true },
        )?);
        fs::write(&material_absolute, b"changed source audio")?;
        assert!(!reproduce_normalization_with_engine(
            &vault,
            &record,
            &ReplayFixtureEngine { change_output: false, version_mismatch: false },
        )?);
        Ok(())
    }

    #[test]
    fn l2_quarantines_only_after_reproduction_and_restores_the_verified_wav()
    -> Result<(), Box<dyn std::error::Error>> {
        use super::{apply_audio_normalization_l2_with_engine, l2_quarantine_path};

        let temp = tempfile::tempdir()?;
        let vault = Vault::initialize(temp.path().join("vault"), "UTC")?;
        let store = SqliteStore::open_or_create(vault.database_path())?;
        let year = AcademicYear::new("2026-2027", None, None, "UTC")?;
        store.create_year(&year)?;
        let course = Course::new(year.id, "Cours", "cours")?;
        store.create_course(&course)?;
        let source_relative = "academic-years/2026-2027/courses/cours/materials/audio/original.wav";
        let source_path = vault.resolve_relative(source_relative)?;
        fs::create_dir_all(source_path.parent().ok_or("dossier source absent")?)?;
        fs::write(&source_path, b"deterministic audio fixture")?;
        let source = Vault::fingerprint_file(&source_path)?;
        let material = Material::new(
            course.id,
            SourceKind::Other,
            MediaKind::Audio,
            "audio.wav",
            source_relative,
            source.sha256.clone(),
            source.size_bytes,
            serde_json::json!({}),
        )?;
        store.register_material(&material, None, None)?;
        let options = nemo_core::AudioNormalizationOptions::default();
        let options_json = serde_json::json!({
            "output_container": "wav",
            "output_codec": "pcm_s16le",
            "sample_rate_hz": options.sample_rate_hz,
            "channels": options.channels,
            "enhancement": options.enhancement,
            "noise_sample_duration_ms": options.noise_sample_duration_ms,
            "source_sha256": source.sha256,
            "ffprobe_version": "ffprobe fixture 1"
        });
        let mut job = ProcessingJob::with_max_attempts(
            ProcessingTarget::Material(material.id),
            ProcessingJobType::Transcription,
            1,
        )?;
        store.create_processing_job(&job)?;
        let mut run = job.start_attempt(RunMetadata::new(
            "ffmpeg",
            Some("ffmpeg fixture 1".to_owned()),
            None,
            options_json.clone(),
            None,
            "academic-years/2026-2027/courses/cours/materials/audio/metadata.json",
            Some("audio-normalization-v2".to_owned()),
        )?)?;
        store.start_processing_attempt(&job, &run)?;
        let relative_output = Path::new(source_relative)
            .parent()
            .ok_or("dossier matériel absent")?
            .join("derived/audio")
            .join(format!("run-{}/normalized.wav", run.id.short_ref()))
            .to_string_lossy()
            .into_owned();
        let output_path = vault.resolve_relative(&relative_output)?;
        fs::create_dir_all(output_path.parent().ok_or("dossier sortie absent")?)?;
        fs::copy(&source_path, &output_path)?;
        let output = Vault::fingerprint_file(&output_path)?;
        fs::write(
            output_path.with_file_name("normalization.json"),
            serde_json::to_vec(&serde_json::json!({
                "schema_version": 1,
                "artifact_kind": "normalized_audio",
                "run_id": run.id.to_string(),
                "source_path": source_relative,
                "source_sha256": source.sha256,
                "engine": "ffmpeg",
                "engine_version": "ffmpeg fixture 1",
                "ffprobe_version": "ffprobe fixture 1",
                "options": options,
                "output": {"path": relative_output, "sha256": output.sha256, "size_bytes": output.size_bytes}
            }))?,
        )?;
        job.mark_succeeded()?;
        run.mark_succeeded(Some(relative_output.clone()), RunValidationState::Valid)?;
        run.output_sha256 = Some(output.sha256.clone());
        run.output_size_bytes = Some(output.size_bytes);
        store.persist_processing_job(&job, JobState::Running, Some(&run))?;

        let records = SqliteStore::audio_normalization_cleanup_inventory(vault.database_path())?;
        let record = records.first().ok_or("trace audio absente")?;
        assert!(record.replay_candidate);
        assert!(
            apply_audio_normalization_l2_with_engine(
                &vault,
                record,
                &ReplayFixtureEngine { change_output: false, version_mismatch: false },
            )
            .is_ok()
        );
        assert!(!output_path.exists());
        assert!(l2_quarantine_path(&vault, &record.run_id)?.is_file());
        restore_audio_normalization_l2(temp.path().join("vault"), &record.run_id)?;
        assert_eq!(Vault::fingerprint_file(output_path)?.sha256, record.output_sha256);
        Ok(())
    }

    #[test]
    fn clean_removes_only_the_previewed_unchanged_validated_wav()
    -> Result<(), Box<dyn std::error::Error>> {
        let (temp, relative, bytes, _) = ready_normalization()?;
        let vault_path = temp.path().join("vault");
        let inventory = audio_normalization_cleanup_inventory(&vault_path)?;
        let candidates =
            inventory.into_iter().filter(|record| record.removable).collect::<Vec<_>>();
        assert_eq!(candidates.len(), 1);
        let report = apply_audio_normalization_cleanup(&vault_path, &candidates)?;
        assert_eq!(report.removed, 1);
        assert_eq!(report.bytes, bytes);
        assert!(!Vault::open(&vault_path)?.resolve_relative(relative)?.exists());
        Ok(())
    }

    #[test]
    fn clean_refuses_when_a_transcription_is_queued_after_the_preview()
    -> Result<(), Box<dyn std::error::Error>> {
        let (temp, relative, _, material_id) = ready_normalization()?;
        let vault_path = temp.path().join("vault");
        let inventory = audio_normalization_cleanup_inventory(&vault_path)?;
        let candidates =
            inventory.into_iter().filter(|record| record.removable).collect::<Vec<_>>();
        let vault = Vault::open(&vault_path)?;
        let store = SqliteStore::open_existing(vault.database_path())?;
        let queued = ProcessingJob::with_max_attempts(
            ProcessingTarget::Material(material_id),
            ProcessingJobType::Transcription,
            1,
        )?;
        store.create_processing_job(&queued)?;
        assert!(apply_audio_normalization_cleanup(&vault_path, &candidates).is_err());
        assert!(vault.resolve_relative(relative)?.is_file());
        Ok(())
    }
}
