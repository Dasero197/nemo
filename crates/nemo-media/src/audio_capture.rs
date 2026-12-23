//! Capture CPAL vers WAV PCM16 avec une file SPSC bornée.
//!
//! Le callback ne fait que convertir les échantillons et les pousser dans la
//! file. Toute opération de fichier et toute synchronisation disque restent
//! dans le thread writer.

use std::{
    fs::{self, File},
    io::BufWriter,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU16, AtomicU64, Ordering},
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
    /// Plus grande amplitude absolue écrite jusqu'ici.
    peak_amplitude: AtomicU16,
}

mod convert;
mod cpal_engine;
mod writer;

pub use cpal_engine::CpalAudioCaptureEngine;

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

    use super::convert::{
        f32_to_pcm16, f64_to_pcm16, i8_to_pcm16, i24_to_pcm16, i32_to_pcm16, i64_to_pcm16,
        push_converted, u8_to_pcm16, u16_to_pcm16, u24_to_pcm16, u32_to_pcm16, u64_to_pcm16,
    };
    use super::writer::writer_loop;
    use super::{CaptureSignals, check_capture_status};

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

    /// Un microphone refusé par le système fournit des zéros sans erreur : la capture est
    /// reconnue muette, y compris pour le plus grand échantillon négatif.
    #[test]
    fn writer_reports_a_silent_capture_and_the_true_peak() -> Result<(), Box<dyn std::error::Error>>
    {
        for (samples, peak, silent) in
            [(vec![0_i16; 64], 0_u16, true), (vec![0, 0, i16::MIN, 0], 32_768, false)]
        {
            let directory = tempfile::tempdir()?;
            let partial = directory.path().join("c.partial.wav");
            let ready = directory.path().join("c.ready.wav");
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
            let (mut producer, consumer) = RingBuffer::<i16>::new(128);
            assert!(producer.push_entire_slice(&samples).is_ok());
            drop(producer);
            let signals = Arc::new(CaptureSignals::default());
            let result = writer_loop(
                consumer,
                writer,
                sync_file,
                Arc::clone(&signals),
                partial,
                ready,
                None,
                "Microphone test".to_owned(),
                "F32".to_owned(),
                16_000,
                1,
                Duration::from_millis(100),
            )?;
            assert_eq!(result.peak_amplitude, Some(peak));
            assert_eq!(result.is_silent(), silent);
            assert_eq!(signals.peak_amplitude.load(Ordering::Acquire), peak);
        }
        Ok(())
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
        assert_eq!(result.peak_amplitude, Some(4));
        assert!(!result.is_silent());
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
            if let Ok(reader) = WavReader::open(&partial)
                && reader.duration() >= 8
            {
                checkpoint_observed = true;
                break;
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
