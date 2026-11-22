//! Capture CPAL vers WAV PCM16 avec une file SPSC bornée.
//!
//! Le callback ne fait que convertir les échantillons et les pousser dans la
//! file. Toute opération de fichier et toute synchronisation disque restent
//! dans le thread writer.

use std::{
    fs::{self, File, OpenOptions},
    io::BufWriter,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use cpal::{
    Data, SampleFormat,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
use hound::{SampleFormat as WavSampleFormat, WavSpec, WavWriter};
use nemo_core::{
    AudioCaptureEngine, AudioCaptureOptions, AudioCaptureResult, AudioCaptureSession,
    AudioInputConfiguration, AudioInputDevice, CoreError, CoreResult,
};
use rtrb::{Consumer, Producer, RingBuffer};

const MAX_CHANNELS: usize = 64;
const MIN_QUEUE_FRAMES: usize = 1_024;
const MAX_QUEUE_FRAMES: usize = 1_000_000;
const WRITER_POLL_INTERVAL: Duration = Duration::from_millis(2);
const WRITER_CHUNK_SAMPLES: usize = 4_096;

#[derive(Default)]
struct CaptureSignals {
    overflow: AtomicBool,
    device_error: AtomicBool,
    malformed_callback: AtomicBool,
    writer_failed: AtomicBool,
    abort: AtomicBool,
    frames_written: AtomicU64,
}

/// Adaptateur CPAL : capture du périphérique jusqu'au WAV de staging.
#[derive(Debug, Clone, Copy, Default)]
pub struct CpalAudioCaptureEngine;

impl CpalAudioCaptureEngine {
    #[must_use]
    pub const fn new() -> Self {
        Self
    }

    fn input_devices(&self) -> CoreResult<Vec<cpal::Device>> {
        cpal::default_host()
            .input_devices()
            .map(|devices| devices.collect())
            .map_err(|error| capture_error("enumerate_input_devices", error.to_string()))
    }
}

impl AudioCaptureEngine for CpalAudioCaptureEngine {
    fn list_input_devices(&self) -> CoreResult<Vec<AudioInputDevice>> {
        let host = cpal::default_host();
        let default_device = host.default_input_device();
        let devices = self.input_devices()?;
        let mut result = Vec::with_capacity(devices.len());

        for device in devices {
            let name = device
                .description()
                .map(|description| description.name().to_owned())
                .unwrap_or_else(|_| device.to_string());
            let id = device.id().ok().map(|value| value.to_string());
            let is_default = default_device.as_ref().is_some_and(|default| default == &device);
            let (default_config, configuration_error) = match device.default_input_config() {
                Ok(config) => (
                    Some(AudioInputConfiguration {
                        sample_rate_hz: config.sample_rate(),
                        channels: config.channels(),
                        sample_format: config.sample_format().to_string(),
                    }),
                    None,
                ),
                Err(error) => (None, Some(error.to_string())),
            };

            result.push(AudioInputDevice {
                id,
                name,
                is_default,
                default_config,
                configuration_error,
            });
        }

        result.sort_by(|left, right| {
            right
                .is_default
                .cmp(&left.is_default)
                .then_with(|| left.name.to_lowercase().cmp(&right.name.to_lowercase()))
                .then_with(|| left.id.cmp(&right.id))
        });
        Ok(result)
    }

    fn start_capture(
        &self,
        options: AudioCaptureOptions,
    ) -> CoreResult<Box<dyn AudioCaptureSession>> {
        validate_options(&options)?;

        let host = cpal::default_host();
        let devices = self.input_devices()?;
        let (device, device_id, device_name) = match options.device_id.as_deref() {
            Some(requested_id) => {
                let mut selected = None;
                for candidate in devices {
                    let candidate_id = candidate.id().ok().map(|id| id.to_string());
                    if candidate_id.as_deref() == Some(requested_id) {
                        selected = Some((candidate, candidate_id));
                        break;
                    }
                }
                let (device, id) = selected.ok_or_else(|| {
                    CoreError::Conflict(format!(
                        "périphérique d'entrée `{requested_id}` introuvable ou indisponible"
                    ))
                })?;
                let name = device
                    .description()
                    .map(|description| description.name().to_owned())
                    .unwrap_or_else(|_| device.to_string());
                (device, id, name)
            }
            None => {
                let device = host.default_input_device().ok_or_else(|| {
                    CoreError::Conflict("aucun périphérique d'entrée audio par défaut".to_owned())
                })?;
                let id = device.id().ok().map(|value| value.to_string());
                let name = device
                    .description()
                    .map(|description| description.name().to_owned())
                    .unwrap_or_else(|_| device.to_string());
                (device, id, name)
            }
        };

        let supported_config = device
            .default_input_config()
            .map_err(|error| capture_error("default_input_config", error.to_string()))?;
        let sample_rate_hz = supported_config.sample_rate();
        let channels = supported_config.channels();
        let sample_format = supported_config.sample_format();
        validate_stream_config(sample_rate_hz, channels, sample_format)?;

        let parent = options
            .partial_path
            .parent()
            .filter(|path| !path.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        if !parent.is_dir() {
            return Err(capture_error(
                "prepare_output",
                format!("répertoire de staging absent : {}", parent.display()),
            ));
        }
        if options.partial_path == options.ready_path {
            return Err(capture_error(
                "prepare_output",
                "les chemins partial et ready doivent être distincts",
            ));
        }
        if options
            .ready_path
            .parent()
            .filter(|path| !path.as_os_str().is_empty())
            .unwrap_or(Path::new("."))
            != parent
        {
            return Err(capture_error(
                "prepare_output",
                "les fichiers partial et ready doivent être dans le même répertoire",
            ));
        }
        if options.ready_path.exists() {
            return Err(capture_error(
                "prepare_output",
                format!("la destination existe déjà : {}", options.ready_path.display()),
            ));
        }

        let partial_file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&options.partial_path)
            .map_err(|error| capture_error("create_partial", error.to_string()))?;
        let sync_file = partial_file
            .try_clone()
            .map_err(|error| capture_error("clone_partial_handle", error.to_string()))?;
        let wav_spec = WavSpec {
            channels,
            sample_rate: sample_rate_hz,
            bits_per_sample: 16,
            sample_format: WavSampleFormat::Int,
        };
        let mut writer = WavWriter::new(BufWriter::new(partial_file), wav_spec)
            .map_err(|error| capture_error("create_wav_writer", error.to_string()))?;

        // Le tout premier checkpoint rend également le nom `.partial` durable :
        // après un arrêt brutal très précoce, le fichier existe déjà comme WAV vide valide.
        writer.flush().map_err(|error| capture_error("initial_checkpoint", error.to_string()))?;
        sync_file
            .sync_all()
            .map_err(|error| capture_error("initial_checkpoint_sync", error.to_string()))?;
        sync_parent_directory(&options.partial_path)?;

        let queue_capacity_samples = options
            .queue_capacity_frames
            .checked_mul(usize::from(channels))
            .ok_or_else(|| capture_error("prepare_queue", "capacité de file hors limites"))?;
        let (mut producer, consumer) = RingBuffer::<i16>::new(queue_capacity_samples);
        let signals = Arc::new(CaptureSignals::default());
        let writer_signals = Arc::clone(&signals);
        let writer_failure_signals = Arc::clone(&signals);
        let writer_partial = options.partial_path.clone();
        let writer_ready = options.ready_path.clone();
        let writer_device_id = device_id.clone();
        let writer_device_name = device_name.clone();
        let writer_format = sample_format.to_string();
        let checkpoint_interval = options.checkpoint_interval;
        let writer_handle = thread::Builder::new()
            .name("nemo-audio-writer".to_owned())
            .spawn(move || {
                let result = writer_loop(
                    consumer,
                    writer,
                    sync_file,
                    writer_signals,
                    writer_partial,
                    writer_ready,
                    writer_device_id,
                    writer_device_name,
                    writer_format,
                    sample_rate_hz,
                    channels,
                    checkpoint_interval,
                );
                if result.is_err() {
                    writer_failure_signals.writer_failed.store(true, Ordering::Release);
                }
                result
            })
            .map_err(|error| capture_error("spawn_writer", error.to_string()))?;

        let callback_signals = Arc::clone(&signals);
        let error_signals = Arc::clone(&signals);
        let config = supported_config.config();
        let stream = match device.build_input_stream_raw(
            config,
            sample_format,
            move |data: &Data, _| {
                if callback_signals.overflow.load(Ordering::Acquire)
                    || callback_signals.device_error.load(Ordering::Acquire)
                    || callback_signals.malformed_callback.load(Ordering::Acquire)
                {
                    return;
                }
                if let Err(message) =
                    enqueue_cpal_data(data, sample_format, usize::from(channels), &mut producer)
                {
                    if message == "queue_full" {
                        callback_signals.overflow.store(true, Ordering::Release);
                    } else {
                        callback_signals.malformed_callback.store(true, Ordering::Release);
                    }
                }
            },
            move |_error| {
                error_signals.device_error.store(true, Ordering::Release);
            },
            None,
        ) {
            Ok(stream) => stream,
            Err(error) => {
                signals.abort.store(true, Ordering::Release);
                let _ = writer_handle.join();
                return Err(capture_error("build_input_stream", error.to_string()));
            }
        };

        if let Err(error) = stream.play() {
            signals.abort.store(true, Ordering::Release);
            drop(stream);
            let _ = writer_handle.join();
            return Err(capture_error("start_input_stream", error.to_string()));
        }

        Ok(Box::new(CpalAudioCaptureSession {
            stream: Some(stream),
            writer: Some(writer_handle),
            signals,
            paused: false,
        }))
    }
}

struct CpalAudioCaptureSession {
    stream: Option<cpal::Stream>,
    writer: Option<JoinHandle<CoreResult<AudioCaptureResult>>>,
    signals: Arc<CaptureSignals>,
    paused: bool,
}

impl AudioCaptureSession for CpalAudioCaptureSession {
    fn check_status(&self) -> CoreResult<()> {
        check_capture_status(&self.signals)
    }

    fn pause(&mut self) -> CoreResult<()> {
        self.check_status()?;
        if self.paused {
            return Ok(());
        }
        self.stream
            .as_ref()
            .ok_or_else(|| capture_error("pause", "flux déjà arrêté"))?
            .pause()
            .map_err(|error| capture_error("pause", error.to_string()))?;
        self.paused = true;
        Ok(())
    }

    fn resume(&mut self) -> CoreResult<()> {
        self.check_status()?;
        if !self.paused {
            return Ok(());
        }
        self.stream
            .as_ref()
            .ok_or_else(|| capture_error("resume", "flux déjà arrêté"))?
            .play()
            .map_err(|error| capture_error("resume", error.to_string()))?;
        self.paused = false;
        Ok(())
    }

    fn frames_written(&self) -> u64 {
        self.signals.frames_written.load(Ordering::Acquire)
    }

    fn stop(mut self: Box<Self>) -> CoreResult<AudioCaptureResult> {
        self.stream.take();
        let writer =
            self.writer.take().ok_or_else(|| capture_error("stop", "thread writer déjà arrêté"))?;
        writer.join().map_err(|_| capture_error("join_writer", "le thread writer a paniqué"))?
    }
}

impl Drop for CpalAudioCaptureSession {
    fn drop(&mut self) {
        if self.stream.is_some() {
            self.signals.abort.store(true, Ordering::Release);
            self.stream.take();
        }
        if let Some(writer) = self.writer.take() {
            let _ = writer.join();
        }
    }
}

fn validate_options(options: &AudioCaptureOptions) -> CoreResult<()> {
    if !(MIN_QUEUE_FRAMES..=MAX_QUEUE_FRAMES).contains(&options.queue_capacity_frames) {
        return Err(capture_error(
            "validate_options",
            format!("la file doit contenir entre {MIN_QUEUE_FRAMES} et {MAX_QUEUE_FRAMES} frames"),
        ));
    }
    if options.checkpoint_interval < Duration::from_millis(100)
        || options.checkpoint_interval > Duration::from_secs(60)
    {
        return Err(capture_error(
            "validate_options",
            "intervalle de checkpoint hors limites (100 ms à 60 s)",
        ));
    }
    if options.partial_path.file_name().is_none() || options.ready_path.file_name().is_none() {
        return Err(capture_error("validate_options", "nom de fichier partial/ready absent"));
    }
    Ok(())
}

fn validate_stream_config(
    sample_rate_hz: u32,
    channels: u16,
    sample_format: SampleFormat,
) -> CoreResult<()> {
    if sample_rate_hz == 0 {
        return Err(capture_error("validate_stream_config", "fréquence d'échantillonnage nulle"));
    }
    if channels == 0 || usize::from(channels) > MAX_CHANNELS {
        return Err(capture_error(
            "validate_stream_config",
            format!("nombre de canaux non pris en charge : {channels}"),
        ));
    }
    if !matches!(
        sample_format,
        SampleFormat::F32
            | SampleFormat::F64
            | SampleFormat::I8
            | SampleFormat::I16
            | SampleFormat::I24
            | SampleFormat::I32
            | SampleFormat::I64
            | SampleFormat::U8
            | SampleFormat::U16
            | SampleFormat::U24
            | SampleFormat::U32
            | SampleFormat::U64
    ) {
        return Err(capture_error(
            "validate_stream_config",
            format!(
                "format d'échantillon CPAL non pris en charge pour cette version : {sample_format}"
            ),
        ));
    }
    Ok(())
}

fn enqueue_cpal_data(
    data: &Data,
    expected_format: SampleFormat,
    channels: usize,
    producer: &mut Producer<i16>,
) -> Result<(), &'static str> {
    if data.sample_format() != expected_format || channels == 0 {
        return Err("malformed_callback");
    }

    macro_rules! enqueue_as {
        ($sample:ty, $convert:expr) => {{
            match data.as_slice::<$sample>() {
                Some(samples) => push_converted(samples, channels, producer, $convert),
                None => Err("malformed_callback"),
            }
        }};
    }

    match expected_format {
        SampleFormat::F32 => enqueue_as!(f32, f32_to_pcm16),
        SampleFormat::F64 => enqueue_as!(f64, f64_to_pcm16),
        SampleFormat::I8 => enqueue_as!(i8, i8_to_pcm16),
        SampleFormat::I16 => enqueue_as!(i16, |value: i16| value),
        SampleFormat::I24 => enqueue_as!(cpal::I24, i24_to_pcm16),
        SampleFormat::I32 => enqueue_as!(i32, i32_to_pcm16),
        SampleFormat::I64 => enqueue_as!(i64, i64_to_pcm16),
        SampleFormat::U8 => enqueue_as!(u8, u8_to_pcm16),
        SampleFormat::U16 => enqueue_as!(u16, u16_to_pcm16),
        SampleFormat::U24 => enqueue_as!(cpal::U24, u24_to_pcm16),
        SampleFormat::U32 => enqueue_as!(u32, u32_to_pcm16),
        SampleFormat::U64 => enqueue_as!(u64, u64_to_pcm16),
        _ => Err("malformed_callback"),
    }
}

#[allow(clippy::manual_is_multiple_of)]
fn push_converted<T, F>(
    samples: &[T],
    channels: usize,
    producer: &mut Producer<i16>,
    convert: F,
) -> Result<(), &'static str>
where
    F: Fn(T) -> i16,
    T: Copy,
{
    if samples.len() % channels != 0 {
        return Err("malformed_callback");
    }

    // Buffer fixe sur la pile : aucune allocation dans le callback audio.
    let mut frame_buffer = [0_i16; MAX_CHANNELS];
    for frame in samples.chunks_exact(channels) {
        for (destination, source) in frame_buffer.iter_mut().zip(frame.iter().copied()) {
            *destination = convert(source);
        }
        if producer.push_entire_slice(&frame_buffer[..channels]).is_err() {
            return Err("queue_full");
        }
    }
    Ok(())
}

fn f32_to_pcm16(value: f32) -> i16 {
    if !value.is_finite() {
        return 0;
    }
    if value <= -1.0 {
        i16::MIN
    } else {
        (value.clamp(-1.0, 1.0) * f32::from(i16::MAX)).round() as i16
    }
}

fn f64_to_pcm16(value: f64) -> i16 {
    if !value.is_finite() {
        return 0;
    }
    if value <= -1.0 {
        i16::MIN
    } else {
        (value.clamp(-1.0, 1.0) * f64::from(i16::MAX)).round() as i16
    }
}

fn i8_to_pcm16(value: i8) -> i16 {
    i16::from(value) << 8
}
fn u8_to_pcm16(value: u8) -> i16 {
    (i16::from(value) - 128) << 8
}
fn u16_to_pcm16(value: u16) -> i16 {
    (i32::from(value) - 32_768) as i16
}
fn i24_to_pcm16(value: cpal::I24) -> i16 {
    (value.inner() >> 8) as i16
}
fn u24_to_pcm16(value: cpal::U24) -> i16 {
    ((value.inner() - 8_388_608) >> 8) as i16
}
fn i32_to_pcm16(value: i32) -> i16 {
    (value >> 16) as i16
}
fn u32_to_pcm16(value: u32) -> i16 {
    ((i64::from(value) - 2_147_483_648) >> 16) as i16
}
fn i64_to_pcm16(value: i64) -> i16 {
    (value >> 48) as i16
}
fn u64_to_pcm16(value: u64) -> i16 {
    (((value as i128) - (1_i128 << 63)) >> 48) as i16
}

#[allow(clippy::too_many_arguments)]
fn writer_loop(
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

    loop {
        let (available, _) = consumer.pop_partial_slice(&mut scratch);
        if !available.is_empty() {
            let sample_count = available.len();
            for sample in available.iter() {
                writer
                    .write_sample(*sample)
                    .map_err(|error| capture_error("write_wav", error.to_string()))?;
            }
            written_samples = written_samples.saturating_add(sample_count as u64);
            signals.frames_written.store(written_samples / u64::from(channels), Ordering::Release);
        } else if consumer.is_abandoned() {
            break;
        } else {
            thread::sleep(WRITER_POLL_INTERVAL);
        }

        if last_checkpoint.elapsed() >= checkpoint_interval
            && written_samples % u64::from(channels) == 0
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
            format!("{message} ; WAV partiel conservé dans {}", partial_path.display()),
        ));
    }

    writer.finalize().map_err(|error| capture_error("finalize_wav", error.to_string()))?;
    sync_file.sync_all().map_err(|error| capture_error("finalize_sync", error.to_string()))?;
    drop(sync_file);

    // hard_link crée le nom final sans écraser une destination concurrente.
    // Les deux chemins sont sur le même système de fichiers et dans le même dossier.
    fs::hard_link(&partial_path, &ready_path)
        .map_err(|error| capture_error("publish_ready", error.to_string()))?;
    fs::remove_file(&partial_path)
        .map_err(|error| capture_error("remove_partial_name", error.to_string()))?;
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
    })
}

#[cfg(unix)]
fn sync_parent_directory(path: &Path) -> CoreResult<()> {
    let parent =
        path.parent().filter(|value| !value.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let directory = File::open(parent)
        .map_err(|error| capture_error("open_output_directory", error.to_string()))?;
    directory.sync_all().map_err(|error| capture_error("sync_output_directory", error.to_string()))
}

#[cfg(not(unix))]
fn sync_parent_directory(_path: &Path) -> CoreResult<()> {
    // std ne permet pas de synchroniser un répertoire de façon portable sur toutes les plateformes.
    Ok(())
}

fn check_capture_status(signals: &CaptureSignals) -> CoreResult<()> {
    if signals.overflow.load(Ordering::Acquire) {
        return Err(capture_error(
            "capture_status",
            "file de capture saturée ; arrêt requis, le WAV partiel est conservé",
        ));
    }
    if signals.device_error.load(Ordering::Acquire) {
        return Err(capture_error(
            "capture_status",
            "le périphérique audio a signalé une erreur ; arrêt requis",
        ));
    }
    if signals.malformed_callback.load(Ordering::Acquire) {
        return Err(capture_error(
            "capture_status",
            "données inattendues du callback audio ; arrêt requis",
        ));
    }
    if signals.writer_failed.load(Ordering::Acquire) {
        return Err(capture_error(
            "capture_status",
            "le thread writer a échoué ; arrêt requis, le WAV partiel est conservé",
        ));
    }
    Ok(())
}

fn capture_error(operation: &'static str, message: impl Into<String>) -> CoreError {
    CoreError::External { component: "audio_capture", operation, message: message.into() }
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        io::BufWriter,
        sync::{Arc, atomic::Ordering},
        time::Duration,
    };

    use hound::{SampleFormat, WavReader, WavSpec, WavWriter};
    use nemo_core::AudioCaptureOptions;
    use rtrb::RingBuffer;

    use super::{
        CaptureSignals, check_capture_status, f32_to_pcm16, f64_to_pcm16, i8_to_pcm16,
        i24_to_pcm16, i32_to_pcm16, i64_to_pcm16, push_converted, u8_to_pcm16, u16_to_pcm16,
        u24_to_pcm16, u32_to_pcm16, u64_to_pcm16, writer_loop,
    };

    #[test]
    fn capture_status_exposes_callback_device_and_writer_failures() {
        let signals = CaptureSignals::default();
        assert!(check_capture_status(&signals).is_ok());

        signals.device_error.store(true, Ordering::Release);
        assert!(check_capture_status(&signals).is_err());
        signals.device_error.store(false, Ordering::Release);

        signals.overflow.store(true, Ordering::Release);
        assert!(check_capture_status(&signals).is_err());
        signals.overflow.store(false, Ordering::Release);

        signals.writer_failed.store(true, Ordering::Release);
        assert!(check_capture_status(&signals).is_err());
    }

    #[test]
    fn converts_supported_sample_formats_to_bounded_pcm16() {
        assert_eq!(f32_to_pcm16(-1.0), i16::MIN);
        assert_eq!(f32_to_pcm16(1.0), i16::MAX);
        assert_eq!(f32_to_pcm16(f32::NAN), 0);
        assert_eq!(f64_to_pcm16(f64::INFINITY), 0);
        assert_eq!(i8_to_pcm16(i8::MIN), i16::MIN);
        assert_eq!(u8_to_pcm16(128), 0);
        assert_eq!(u16_to_pcm16(32_768), 0);
        assert_eq!(cpal::I24::new(-8_388_608).map(i24_to_pcm16), Some(i16::MIN));
        assert_eq!(cpal::I24::new(8_388_607).map(i24_to_pcm16), Some(i16::MAX));
        assert_eq!(cpal::U24::new(0).map(u24_to_pcm16), Some(i16::MIN));
        assert_eq!(cpal::U24::new(8_388_608).map(u24_to_pcm16), Some(0));
        assert_eq!(cpal::U24::new(16_777_215).map(u24_to_pcm16), Some(i16::MAX));
        assert_eq!(i32_to_pcm16(i32::MIN), i16::MIN);
        assert_eq!(u32_to_pcm16(2_147_483_648), 0);
        assert_eq!(i64_to_pcm16(i64::MIN), i16::MIN);
        assert_eq!(u64_to_pcm16(1_u64 << 63), 0);
    }

    #[test]
    fn queue_overflow_is_reported_without_partial_frame_insertion() {
        let (mut producer, mut consumer) = RingBuffer::<i16>::new(4);
        assert!(push_converted(&[0_i16, 1, 2, 3], 2, &mut producer, |value| value).is_ok());
        assert!(push_converted(&[4_i16, 5], 2, &mut producer, |value| value).is_err());
        assert_eq!(consumer.pop(), Ok(0));
        assert_eq!(consumer.pop(), Ok(1));
        assert_eq!(consumer.pop(), Ok(2));
        assert_eq!(consumer.pop(), Ok(3));
    }

    #[test]
    fn writer_checkpoints_partial_and_publishes_final_wav() -> Result<(), Box<dyn std::error::Error>>
    {
        let directory = tempfile::tempdir()?;
        let partial = directory.path().join("capture.partial.wav");
        let ready = directory.path().join("capture.ready.wav");
        let file = fs::OpenOptions::new().write(true).create_new(true).open(&partial)?;
        let sync_file = file.try_clone()?;
        let writer = WavWriter::new(
            BufWriter::new(file),
            WavSpec {
                channels: 2,
                sample_rate: 48_000,
                bits_per_sample: 16,
                sample_format: SampleFormat::Int,
            },
        )?;
        let (mut producer, consumer) = RingBuffer::<i16>::new(32);
        assert!(producer.push_entire_slice(&[1, -1, 2, -2, 3, -3, 4, -4]).is_ok());
        drop(producer);
        let signals = Arc::new(CaptureSignals::default());
        let result = writer_loop(
            consumer,
            writer,
            sync_file,
            Arc::clone(&signals),
            partial.clone(),
            ready.clone(),
            Some("test:microphone".to_owned()),
            "Microphone test".to_owned(),
            "F32".to_owned(),
            48_000,
            2,
            Duration::from_millis(100),
        )?;

        assert!(!partial.exists());
        assert!(ready.exists());
        assert_eq!(result.frames_written, 4);
        assert_eq!(result.duration_ms, 0);
        let mut reader = WavReader::open(&ready)?;
        assert_eq!(reader.spec().channels, 2);
        assert_eq!(reader.spec().sample_rate, 48_000);
        let samples = reader.samples::<i16>().collect::<Result<Vec<_>, _>>()?;
        assert_eq!(samples, vec![1, -1, 2, -2, 3, -3, 4, -4]);
        assert_eq!(signals.frames_written.load(Ordering::Acquire), 4);
        Ok(())
    }

    #[test]
    fn writer_checkpoint_keeps_partial_wav_readable_during_capture()
    -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let partial = directory.path().join("capture.partial.wav");
        let ready = directory.path().join("capture.ready.wav");
        let file = fs::OpenOptions::new().write(true).create_new(true).open(&partial)?;
        let sync_file = file.try_clone()?;
        let writer = WavWriter::new(
            BufWriter::new(file),
            WavSpec {
                channels: 1,
                sample_rate: 16_000,
                bits_per_sample: 16,
                sample_format: SampleFormat::Int,
            },
        )?;
        let (mut producer, consumer) = RingBuffer::<i16>::new(64);
        let signals = Arc::new(CaptureSignals::default());
        let worker_signals = Arc::clone(&signals);
        let worker_partial = partial.clone();
        let worker_ready = ready.clone();
        let worker = std::thread::spawn(move || {
            writer_loop(
                consumer,
                writer,
                sync_file,
                worker_signals,
                worker_partial,
                worker_ready,
                None,
                "Microphone test".to_owned(),
                "I16".to_owned(),
                16_000,
                1,
                Duration::from_millis(100),
            )
        });

        assert!(producer.push_entire_slice(&[11, 12, 13, 14, 15, 16, 17, 18]).is_ok());
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        let mut checkpoint_observed = false;
        while std::time::Instant::now() < deadline {
            if let Ok(reader) = WavReader::open(&partial) {
                if reader.duration() >= 8 {
                    checkpoint_observed = true;
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(
            checkpoint_observed,
            "le checkpoint WAV n'est pas devenu lisible pendant la capture"
        );
        assert!(!ready.exists(), "le fichier ready ne doit pas exister avant stop");

        drop(producer);
        let result =
            worker.join().map_err(|_| std::io::Error::other("writer thread panicked"))??;
        assert_eq!(result.frames_written, 8);
        assert!(ready.exists());
        assert!(!partial.exists());
        Ok(())
    }

    #[test]
    fn writer_does_not_overwrite_existing_ready_file() -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let partial = directory.path().join("capture.partial.wav");
        let ready = directory.path().join("capture.ready.wav");
        fs::write(&ready, b"existing-data")?;
        let file = fs::OpenOptions::new().write(true).create_new(true).open(&partial)?;
        let sync_file = file.try_clone()?;
        let writer = WavWriter::new(
            BufWriter::new(file),
            WavSpec {
                channels: 1,
                sample_rate: 16_000,
                bits_per_sample: 16,
                sample_format: SampleFormat::Int,
            },
        )?;
        let (mut producer, consumer) = RingBuffer::<i16>::new(8);
        assert!(producer.push_entire_slice(&[1, 2, 3, 4]).is_ok());
        drop(producer);
        let result = writer_loop(
            consumer,
            writer,
            sync_file,
            Arc::new(CaptureSignals::default()),
            partial.clone(),
            ready.clone(),
            None,
            "Microphone test".to_owned(),
            "I16".to_owned(),
            16_000,
            1,
            Duration::from_secs(1),
        );
        assert!(result.is_err());
        assert!(
            partial.exists(),
            "le partiel doit rester disponible après un échec de publication"
        );
        assert_eq!(fs::read(&ready)?, b"existing-data");
        Ok(())
    }

    #[test]
    fn writer_keeps_partial_when_queue_overflowed() -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let partial = directory.path().join("capture.partial.wav");
        let ready = directory.path().join("capture.ready.wav");
        let file = fs::OpenOptions::new().write(true).create_new(true).open(&partial)?;
        let sync_file = file.try_clone()?;
        let writer = WavWriter::new(
            BufWriter::new(file),
            WavSpec {
                channels: 1,
                sample_rate: 16_000,
                bits_per_sample: 16,
                sample_format: SampleFormat::Int,
            },
        )?;
        let (mut producer, consumer) = RingBuffer::<i16>::new(8);
        assert!(producer.push_entire_slice(&[7, 8, 9, 10]).is_ok());
        drop(producer);
        let signals = Arc::new(CaptureSignals::default());
        signals.overflow.store(true, Ordering::Release);
        let result = writer_loop(
            consumer,
            writer,
            sync_file,
            signals,
            partial.clone(),
            ready.clone(),
            None,
            "Microphone test".to_owned(),
            "F32".to_owned(),
            16_000,
            1,
            Duration::from_secs(1),
        );
        assert!(result.is_err());
        assert!(partial.exists());
        assert!(!ready.exists());
        let reader = WavReader::open(&partial)?;
        assert_eq!(reader.duration(), 4);
        Ok(())
    }

    #[test]
    fn capture_options_have_bounded_defaults() {
        let options = AudioCaptureOptions::new("partial.wav".into(), "ready.wav".into());
        assert_eq!(options.queue_capacity_frames, 96_000);
        assert_eq!(options.checkpoint_interval, Duration::from_secs(2));
    }
}
