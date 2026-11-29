// Internal helpers for the service layer.
use super::*;

#[cfg(any(all(unix, not(target_os = "linux")), windows))]
use std::process::Command;

pub(super) fn find_matching_audio_capture_run<'a>(
    manifest: &AudioCaptureManifest,
    details: &'a ProcessingJobDetails,
) -> Option<&'a ProcessingRun> {
    if details.job.id.to_string() != manifest.job_id
        || details.job.job_type != ProcessingJobType::AudioCapture
        || details.job.target.target_type() != "session"
        || details.job.target.target_id() != manifest.session_id
    {
        return None;
    }
    details.runs.iter().find(|run| {
        run.id.to_string() == manifest.run_id
            && run.job_id == details.job.id
            && run.engine == "cpal"
            && run.input_manifest_path == manifest.manifest_path
    })
}

pub(super) fn safe_regular_file_exists(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .is_ok_and(|metadata| metadata.is_file() && !metadata.file_type().is_symlink())
}

pub(super) fn capture_process_is_running_nemo(process_id: u32) -> bool {
    if process_id == 0 {
        return false;
    }
    #[cfg(target_os = "linux")]
    {
        let command_path = format!("/proc/{process_id}/cmdline");
        let Ok(command_line) = fs::read(command_path) else {
            return false;
        };
        let executable = command_line.split(|byte| *byte == 0).next().unwrap_or_default();
        let executable = String::from_utf8_lossy(executable);
        Path::new(executable.as_ref())
            .file_name()
            .is_some_and(|name| name.to_string_lossy() == "nemo")
    }
    #[cfg(all(unix, not(target_os = "linux")))]
    {
        // `kill -0` vérifie l'existence du PID sans envoyer de signal.
        Command::new("/bin/kill")
            .arg("-0")
            .arg(process_id.to_string())
            .status()
            .is_ok_and(|status| status.success())
    }
    #[cfg(windows)]
    {
        let filter = format!("PID eq {process_id}");
        let Ok(output) =
            Command::new("tasklist").args(["/FI", filter.as_str(), "/FO", "CSV", "/NH"]).output()
        else {
            // En cas d'impossibilité de vérifier, bloquer par prudence la récupération.
            return true;
        };
        let expected_pid = process_id.to_string();
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .any(|line| line.split(',').any(|field| field.trim().trim_matches('"') == expected_pid))
    }
    #[cfg(not(any(unix, windows)))]
    {
        // Ne jamais récupérer un fichier tant que la vivacité du créateur est inconnue.
        true
    }
}

/// Lit le dernier checkpoint durable d'un WAV PCM16. Un partiel peut contenir
/// une queue non checkpointée après la longueur annoncée dans son en-tête.
pub(super) fn inspect_recovery_pcm16_wav(
    path: &Path,
    allow_uncheckpointed_tail: bool,
) -> Result<RecoveryWavInfo, AppError> {
    let metadata = fs::symlink_metadata(path).map_err(|error| CoreError::External {
        component: "audio-capture-recovery",
        operation: "inspect_wav_metadata",
        message: error.to_string(),
    })?;
    if !metadata.is_file() || metadata.file_type().is_symlink() {
        return Err(CoreError::Conflict(
            "l'artefact de capture n'est pas un fichier régulier".to_owned(),
        )
        .into());
    }
    let mut file = fs::File::open(path).map_err(|error| CoreError::External {
        component: "audio-capture-recovery",
        operation: "open_wav",
        message: error.to_string(),
    })?;
    let mut header = [0_u8; 44];
    file.read_exact(&mut header)
        .map_err(|error| CoreError::Conflict(format!("en-tête WAV incomplet : {error}")))?;
    let file_size = metadata.len();
    let channels = u16::from_le_bytes([header[22], header[23]]);
    let sample_rate_hz = u32::from_le_bytes([header[24], header[25], header[26], header[27]]);
    let block_align = u16::from_le_bytes([header[32], header[33]]);
    let data_size = u32::from_le_bytes([header[40], header[41], header[42], header[43]]);
    let checkpoint_size = 44_u64.saturating_add(u64::from(data_size));
    let expected_block_align = channels.saturating_mul(2);
    let header_valid = &header[0..4] == b"RIFF"
        && &header[8..12] == b"WAVE"
        && &header[12..16] == b"fmt "
        && u32::from_le_bytes([header[16], header[17], header[18], header[19]]) == 16
        && u16::from_le_bytes([header[20], header[21]]) == 1
        && channels > 0
        && channels <= 64
        && sample_rate_hz > 0
        && u32::from_le_bytes([header[28], header[29], header[30], header[31]])
            == sample_rate_hz.saturating_mul(u32::from(channels)).saturating_mul(2)
        && block_align == expected_block_align
        && u16::from_le_bytes([header[34], header[35]]) == 16
        && &header[36..40] == b"data"
        && u64::from(u32::from_le_bytes([header[4], header[5], header[6], header[7]])) + 8
            == checkpoint_size
        && data_size > 0
        && data_size % u32::from(expected_block_align) == 0
        && file_size >= checkpoint_size
        && (allow_uncheckpointed_tail || file_size == checkpoint_size);
    if !header_valid {
        return Err(CoreError::Conflict(
            "le WAV n'est pas un PCM16 cohérent au dernier checkpoint".to_owned(),
        )
        .into());
    }
    let frames = u64::from(data_size) / u64::from(expected_block_align);
    Ok(RecoveryWavInfo { sample_rate_hz, channels, frames, checkpoint_size })
}

pub(super) fn validate_pcm_capture_wav(
    path: &Path,
    result: &AudioCaptureResult,
) -> Result<(), AppError> {
    let mut file = fs::File::open(path).map_err(|error| CoreError::External {
        component: "audio-capture",
        operation: "open_finalized_wav",
        message: error.to_string(),
    })?;
    let mut header = [0_u8; 44];
    file.read_exact(&mut header).map_err(|error| {
        CoreError::Conflict(format!("en-tête WAV de capture incomplet : {error}"))
    })?;
    let file_size = file
        .metadata()
        .map_err(|error| CoreError::External {
            component: "audio-capture",
            operation: "inspect_finalized_wav",
            message: error.to_string(),
        })?
        .len();
    let data_size = u32::from_le_bytes([header[40], header[41], header[42], header[43]]);
    let expected_data_size = result
        .frames_written
        .checked_mul(u64::from(result.channels))
        .and_then(|samples| samples.checked_mul(2))
        .ok_or_else(|| CoreError::Conflict("taille WAV de capture hors limites".to_owned()))?;
    let is_pcm16_wav = &header[0..4] == b"RIFF"
        && &header[8..12] == b"WAVE"
        && &header[12..16] == b"fmt "
        && u32::from_le_bytes([header[16], header[17], header[18], header[19]]) == 16
        && u16::from_le_bytes([header[20], header[21]]) == 1
        && u16::from_le_bytes([header[22], header[23]]) == result.channels
        && u32::from_le_bytes([header[24], header[25], header[26], header[27]])
            == result.sample_rate_hz
        && u16::from_le_bytes([header[34], header[35]]) == 16
        && &header[36..40] == b"data";
    let sizes_match = u64::from(data_size) == expected_data_size
        && file_size == 44_u64.saturating_add(u64::from(data_size))
        && u64::from(u32::from_le_bytes([header[4], header[5], header[6], header[7]]))
            == file_size.saturating_sub(8);
    if !is_pcm16_wav || !sizes_match || result.channels == 0 || result.sample_rate_hz == 0 {
        return Err(CoreError::Conflict(
            "le WAV finalisé ne correspond pas au contrat PCM16 ou au nombre de frames déclaré"
                .to_owned(),
        )
        .into());
    }
    Ok(())
}
