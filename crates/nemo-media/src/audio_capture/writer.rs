//! Thread writer : vidage de la file vers le WAV, points de reprise et publication finale.

use super::*;
use nemo_fs::ReadablePath;

/// Plus grande taille de données qu'un en-tête WAV (champ 32 bits) peut
/// déclarer, en gardant une marge pour l'en-tête lui-même.
const MAX_WAV_DATA_BYTES: u64 = 0xFFFF_FFFF - 4_096;
/// Échantillons PCM 16 bits.
const BYTES_PER_SAMPLE: u64 = 2;

#[allow(clippy::too_many_arguments)]
pub(super) fn writer_loop(
    mut consumer: Consumer<i16>,
    mut writer: WavWriter<BufWriter<File>>,
    sync_file: File,
    signals: Arc<CaptureSignals>,
    partial_path: PathBuf,
    ready_path: PathBuf,
    device_id: Option<String>,
    device_name: String,
    input_sample_format: String,
    sample_rate_hz: u32,
    channels: u16,
    checkpoint_interval: Duration,
) -> CoreResult<AudioCaptureResult> {
    let mut scratch = [0_i16; WRITER_CHUNK_SAMPLES];
    let mut written_samples = 0_u64;
    let mut last_checkpoint = Instant::now();
    // Le WAV déclare sa taille sur 32 bits : au-delà, l'en-tête serait faux. Les
    // échantillons suivants sont lus puis écartés, et le fichier reste valide.
    let max_samples = {
        let samples = MAX_WAV_DATA_BYTES / BYTES_PER_SAMPLE;
        samples.saturating_sub(samples % u64::from(channels.max(1)))
    };
    let mut size_limit_reached = false;

    loop {
        let (available, _) = consumer.pop_partial_slice(&mut scratch);
        if !available.is_empty() {
            let room =
                usize::try_from(max_samples.saturating_sub(written_samples)).unwrap_or(usize::MAX);
            let kept = available.len().min(room);
            if kept < available.len() && !size_limit_reached {
                size_limit_reached = true;
                tracing::warn!(
                    channels,
                    sample_rate_hz,
                    "limite de 4 Gio du format WAV atteinte : la suite de l'enregistrement est ignorée"
                );
            }
            let sample_count = kept;
            let mut chunk_peak = 0_u16;
            for sample in available.iter().take(kept) {
                writer
                    .write_sample(*sample)
                    .map_err(|error| capture_error("write_wav", error.to_string()))?;
                chunk_peak = chunk_peak.max(sample.unsigned_abs());
            }
            signals.peak_amplitude.fetch_max(chunk_peak, Ordering::AcqRel);
            written_samples = written_samples.saturating_add(sample_count as u64);
            signals.frames_written.store(written_samples / u64::from(channels), Ordering::Release);
        } else if consumer.is_abandoned() {
            break;
        } else {
            thread::sleep(WRITER_POLL_INTERVAL);
        }

        if last_checkpoint.elapsed() >= checkpoint_interval
            && written_samples.is_multiple_of(u64::from(channels))
        {
            writer.flush().map_err(|error| capture_error("checkpoint_wav", error.to_string()))?;
            sync_file
                .sync_data()
                .map_err(|error| capture_error("checkpoint_sync", error.to_string()))?;
            last_checkpoint = Instant::now();
        }
    }

    // Dernier checkpoint lisible même si l'arrêt est anormal ou si la file a débordé.
    writer.flush().map_err(|error| capture_error("final_checkpoint", error.to_string()))?;
    sync_file
        .sync_data()
        .map_err(|error| capture_error("final_checkpoint_sync", error.to_string()))?;

    let failure = if signals.abort.load(Ordering::Acquire) {
        Some("session abandonnée avant l'arrêt normal")
    } else if signals.overflow.load(Ordering::Acquire) {
        Some("file de capture saturée : des échantillons ont été refusés")
    } else if signals.device_error.load(Ordering::Acquire) {
        Some("erreur asynchrone signalée par le périphérique audio")
    } else if signals.malformed_callback.load(Ordering::Acquire) {
        Some("format ou alignement inattendu dans le callback audio")
    } else {
        None
    };
    if let Some(message) = failure {
        return Err(capture_error(
            "capture_incomplete",
            format!("{message} ; WAV partiel conservé dans {}", partial_path.readable()),
        ));
    }

    writer.finalize().map_err(|error| capture_error("finalize_wav", error.to_string()))?;
    sync_file.sync_all().map_err(|error| capture_error("finalize_sync", error.to_string()))?;
    drop(sync_file);

    // Nom final créé sans écraser une destination concurrente (même dossier).
    nemo_core::publish_file_new(&partial_path, &ready_path)
        .map_err(|error| capture_error("publish_ready", error.to_string()))?;
    sync_parent_directory(&ready_path)?;

    let metadata = fs::metadata(&ready_path)
        .map_err(|error| capture_error("stat_ready", error.to_string()))?;
    let frames_written = written_samples / u64::from(channels);
    let duration_ms = frames_written.saturating_mul(1_000) / u64::from(sample_rate_hz);

    Ok(AudioCaptureResult {
        output_path: ready_path,
        device_id,
        device_name,
        input_sample_format,
        sample_rate_hz,
        channels,
        frames_written,
        duration_ms,
        size_bytes: metadata.len(),
        peak_amplitude: Some(signals.peak_amplitude.load(Ordering::Acquire)),
    })
}

#[cfg(unix)]
pub(super) fn sync_parent_directory(path: &Path) -> CoreResult<()> {
    let parent =
        path.parent().filter(|value| !value.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let directory = File::open(parent)
        .map_err(|error| capture_error("open_output_directory", error.to_string()))?;
    directory.sync_all().map_err(|error| capture_error("sync_output_directory", error.to_string()))
}

#[cfg(not(unix))]
pub(super) fn sync_parent_directory(_path: &Path) -> CoreResult<()> {
    // std ne permet pas de synchroniser un répertoire de façon portable sur toutes les plateformes.
    Ok(())
}
