//! Lecture du WAV normalisé : découpe en morceaux recouvrants et empreinte du fichier.

use std::{
    fs,
    io::{Cursor, Read},
    path::{Path, PathBuf},
};

use nemo_core::CoreResult;
use sha2::{Digest, Sha256};

use super::{OVERLAP_MS, remote_error};

/// Format attendu du WAV normalisé par Nemo.
pub(super) const SAMPLE_RATE: u32 = 16_000;

/// Morceau d'audio, en millisecondes depuis le début du WAV.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Piece {
    pub(super) start_ms: u64,
    pub(super) end_ms: u64,
}

/// Découpe `[0, duration)` en morceaux de `segment_ms` qui se recouvrent de
/// [`OVERLAP_MS`].
pub(super) fn plan_pieces(duration_ms: u64, segment_ms: u64) -> Vec<Piece> {
    let segment_ms = segment_ms.max(OVERLAP_MS.saturating_mul(2));
    let mut pieces = Vec::new();
    let mut start_ms = 0_u64;
    loop {
        let end_ms = start_ms.saturating_add(segment_ms).min(duration_ms);
        pieces.push(Piece { start_ms, end_ms });
        if end_ms >= duration_ms {
            break;
        }
        start_ms = end_ms.saturating_sub(OVERLAP_MS);
    }
    pieces
}

pub(super) struct WavSource {
    path: PathBuf,
    pub(super) duration_ms: u64,
    pub(super) sha256: String,
}

impl WavSource {
    pub(super) fn open(path: &Path) -> CoreResult<Self> {
        let reader = hound::WavReader::open(path)
            .map_err(|error| remote_error("read_audio", format!("lecture du WAV : {error}")))?;
        let spec = reader.spec();
        if spec.channels != 1
            || spec.sample_rate != SAMPLE_RATE
            || spec.bits_per_sample != 16
            || spec.sample_format != hound::SampleFormat::Int
        {
            return Err(remote_error(
                "read_audio",
                "le moteur distant attend le WAV normalisé par Nemo (PCM 16 bits, 16 kHz, mono)",
            ));
        }
        let duration_ms =
            u64::from(reader.duration()).saturating_mul(1_000) / u64::from(SAMPLE_RATE);
        if duration_ms == 0 {
            return Err(remote_error(
                "read_audio",
                "le WAV normalisé ne contient aucun échantillon",
            ));
        }
        Ok(Self { path: path.to_path_buf(), duration_ms, sha256: sha256_file(path)? })
    }

    /// WAV autonome du morceau, lu directement à sa position.
    pub(super) fn piece_wav(&self, piece: &Piece) -> CoreResult<Vec<u8>> {
        let to_sample = |ms: u64| {
            u32::try_from(ms.saturating_mul(u64::from(SAMPLE_RATE)) / 1_000).unwrap_or(u32::MAX)
        };
        let start = to_sample(piece.start_ms);
        let count = to_sample(piece.end_ms).saturating_sub(start);
        let mut reader = hound::WavReader::open(&self.path)
            .map_err(|error| remote_error("read_audio", format!("lecture du WAV : {error}")))?;
        let spec = reader.spec();
        reader.seek(start).map_err(|error| {
            remote_error("read_audio", format!("positionnement dans le WAV : {error}"))
        })?;
        let mut buffer = Cursor::new(Vec::new());
        {
            let mut writer = hound::WavWriter::new(&mut buffer, spec)
                .map_err(|error| remote_error("encode_piece", error.to_string()))?;
            for sample in reader.samples::<i16>().take(usize::try_from(count).unwrap_or(usize::MAX))
            {
                let sample = sample.map_err(|error| {
                    remote_error("read_audio", format!("échantillon illisible : {error}"))
                })?;
                writer
                    .write_sample(sample)
                    .map_err(|error| remote_error("encode_piece", error.to_string()))?;
            }
            writer.finalize().map_err(|error| remote_error("encode_piece", error.to_string()))?;
        }
        Ok(buffer.into_inner())
    }
}

fn sha256_file(path: &Path) -> CoreResult<String> {
    let mut file = fs::File::open(path)
        .map_err(|error| remote_error("read_audio", format!("ouverture du WAV : {error}")))?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0_u8; 1024 * 1024];
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|error| remote_error("read_audio", format!("lecture du WAV : {error}")))?;
        if read == 0 {
            break;
        }
        hasher.update(buffer.get(..read).unwrap_or_default());
    }
    Ok(hex::encode(hasher.finalize()))
}
