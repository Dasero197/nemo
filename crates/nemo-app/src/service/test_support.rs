//! Montage de test : une application dont les moteurs audio et ASR sont
//! factices, pour exercer le câblage des couches supérieures sans FFmpeg ni
//! Whisper. Réservé à la fonctionnalité `test-support`.

use std::path::Path;
use std::sync::Arc;

use nemo_core::{
    AudioEngine, AudioInspection, AudioNormalizationOptions, AudioNormalizationResult,
    AudioStreamInfo, AudioToolchainVersion, CoreError, CoreResult, TranscriptionEngine,
    TranscriptionOptions, TranscriptionOutput,
};
use nemo_vault::Vault;

use super::NemoApp;

/// Application de test et références d'une transcription réalisée.
pub struct TranscribedFixture {
    pub app: NemoApp,
    /// Référence courte de la ressource transcrite.
    pub material_reference: String,
    /// Référence courte du job de transcription.
    pub job_reference: String,
    /// Référence courte du run de transcription.
    pub run_reference: String,
}

#[derive(Debug)]
struct FixtureAudioEngine;

fn external(operation: &'static str, error: impl std::fmt::Display) -> CoreError {
    CoreError::External { component: "fake-audio", operation, message: error.to_string() }
}

impl AudioEngine for FixtureAudioEngine {
    fn versions(&self) -> CoreResult<AudioToolchainVersion> {
        Ok(AudioToolchainVersion {
            ffmpeg: "ffmpeg test 1.0".to_owned(),
            ffprobe: "ffprobe test 1.0".to_owned(),
        })
    }

    fn inspect(&self, input: &Path) -> CoreResult<AudioInspection> {
        let metadata = std::fs::metadata(input).map_err(|error| external("inspect", error))?;
        Ok(AudioInspection {
            format_name: "mov,mp4,m4a".to_owned(),
            duration_ms: 12_000,
            size_bytes: metadata.len(),
            audio_streams: vec![AudioStreamInfo {
                stream_index: 0,
                codec_name: "aac".to_owned(),
                sample_rate_hz: 44_100,
                channels: 2,
                channel_layout: Some("stereo".to_owned()),
                sample_format: Some("fltp".to_owned()),
                bit_rate_bps: Some(128_000),
            }],
        })
    }

    fn normalize(
        &self,
        _input: &Path,
        output: &Path,
        options: AudioNormalizationOptions,
    ) -> CoreResult<AudioNormalizationResult> {
        std::fs::write(output, b"RIFF0000WAVE normalized fixture")
            .map_err(|error| external("normalize", error))?;
        let size = std::fs::metadata(output).map_err(|error| external("inspect_output", error))?;
        Ok(AudioNormalizationResult {
            format_name: "wav".to_owned(),
            duration_ms: 12_000,
            size_bytes: size.len(),
            codec_name: "pcm_s16le".to_owned(),
            sample_rate_hz: options.sample_rate_hz,
            channels: options.channels,
            voice_enhancement_tool: None,
        })
    }
}

/// Moteur qui écrit un JSON Whisper brut donné, comme un moteur réel.
#[derive(Debug)]
struct RawJsonEngine {
    raw: serde_json::Value,
}

impl TranscriptionEngine for RawJsonEngine {
    fn version(&self) -> CoreResult<String> {
        Ok("whisper-cli test 1.0".to_owned())
    }

    fn transcribe(
        &self,
        _input_audio: &Path,
        _model_path: &Path,
        output_json: &Path,
        _options: TranscriptionOptions,
    ) -> CoreResult<TranscriptionOutput> {
        let bytes =
            serde_json::to_vec(&self.raw).map_err(|error| external("write_output", error))?;
        std::fs::write(output_json, &bytes).map_err(|error| external("write_output", error))?;
        nemo_asr::parse_whisper_json(&bytes).map(|parsed| parsed.output)
    }
}

/// Crée un vault sous `root`, y importe un faux audio et le fait « transcrire »
/// par un moteur qui rend `raw` (JSON Whisper), nettoyage automatique compris :
/// un segment dans une autre écriture que le reste est retiré et attend une
/// décision.
///
/// # Errors
///
/// Retourne l'erreur de l'initialisation, de l'import ou de la transcription.
pub fn transcribe_raw_json(
    root: &Path,
    raw: serde_json::Value,
) -> Result<TranscribedFixture, Box<dyn std::error::Error>> {
    let vault = Vault::initialize(root.join("vault"), super::default_timezone())?;
    let app = NemoApp::from_vault_with_engines(
        vault,
        Arc::new(FixtureAudioEngine),
        Arc::new(RawJsonEngine { raw }),
    )?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Bases de données", None)?;
    let source = root.join("cours.m4a");
    std::fs::write(&source, b"\0\0\0\x18ftypM4A immutable source")?;
    let imported =
        app.ingest_add(&source, "professor_lecture", Some(&course.id.short_ref()), None)?;
    let model = root.join("ggml-test.bin");
    std::fs::write(&model, b"test model bytes")?;
    let outcome = app.transcribe_audio_with_progress(
        &imported.material.id.short_ref(),
        &model,
        TranscriptionOptions::default(),
        &mut |_| {},
    )?;
    Ok(TranscribedFixture {
        material_reference: imported.material.id.short_ref(),
        job_reference: outcome.job.id.short_ref(),
        run_reference: outcome.run.id.short_ref(),
        app,
    })
}
