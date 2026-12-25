//! Adaptateurs système pour les médias locaux.
//!
//! La capture CPAL et le traitement FFmpeg/FFprobe sont des adaptateurs distincts
//! du port `nemo-core`.
#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod audio_capture;
mod ffmpeg;
pub mod voice_enhancement;

pub use audio_capture::CpalAudioCaptureEngine;
pub use ffmpeg::{DeepFilterSmokeTest, FfmpegAudioEngine};
