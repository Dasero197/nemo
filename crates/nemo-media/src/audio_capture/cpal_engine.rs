//! Adaptateur CPAL : liste des périphériques, démarrage et pilotage d'une session de capture.

use super::convert::enqueue_cpal_data;
use super::writer::{sync_parent_directory, writer_loop};
use super::*;
use nemo_fs::ReadablePath;

/// Adaptateur CPAL : capture du périphérique jusqu'au WAV de staging.
#[derive(Debug, Clone, Copy, Default)]
pub struct CpalAudioCaptureEngine;

impl CpalAudioCaptureEngine {
    /// Moteur de capture sur les périphériques audio du système (cpal).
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
                format!("répertoire de staging absent : {}", parent.readable()),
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
                format!("la destination existe déjà : {}", options.ready_path.readable()),
            ));
        }

        let partial_file = nemo_fs::private_create_new()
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

    fn peak_amplitude(&self) -> Option<u16> {
        Some(self.signals.peak_amplitude.load(Ordering::Acquire))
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
