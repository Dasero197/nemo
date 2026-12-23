//! Reprise d'une transcription distante : morceaux enregistrés et dossiers de travail.

use std::{
    fs,
    io::{self, Read},
    path::Path,
};

use nemo_core::{CoreResult, RemoteModelIdentity, TranscriptionOptions};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{OVERLAP_MS, RemotePieceTranscript, audio::Piece, remote_error};

/// Version des morceaux enregistrés ; toute règle de découpe nouvelle l'incrémente.
const PIECE_CHECKPOINT_VERSION: &str = "remote-asr-pieces-v1";
const PIECE_SCHEMA_VERSION: u32 = 1;
const MAX_PIECE_CHECKPOINT_BYTES: u64 = 16 * 1024 * 1024;

/// Dossier de reprise propre à l'audio, au modèle et aux options transmises.
pub(super) fn work_key(
    audio_sha256: &str,
    identity: &RemoteModelIdentity,
    segment_ms: u64,
    options: &TranscriptionOptions,
) -> String {
    let key = serde_json::json!({
        "version": PIECE_CHECKPOINT_VERSION,
        "audio_sha256": audio_sha256,
        "profile_id": identity.profile_id,
        "provider_kind": identity.provider_kind,
        "model": identity.model,
        "segment_ms": segment_ms,
        "overlap_ms": OVERLAP_MS,
        "language": options.language,
        "vocabulary": options.lexicon_terms,
    });
    hex::encode(Sha256::digest(key.to_string().as_bytes()))
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PieceCheckpoint {
    schema_version: u32,
    start_ms: u64,
    end_ms: u64,
    transcript: RemotePieceTranscript,
}

pub(super) fn load_piece(path: &Path, piece: &Piece) -> CoreResult<Option<RemotePieceTranscript>> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(remote_error("checkpoint", format!("lecture d'un morceau : {error}")));
        }
    };
    if !metadata.is_file() || metadata.len() > MAX_PIECE_CHECKPOINT_BYTES {
        return Ok(None);
    }
    // La borne est appliquée à la lecture elle-même : le fichier peut grossir
    // entre l'inspection et l'ouverture.
    let mut bytes = Vec::new();
    fs::File::open(path)
        .and_then(|file| {
            io::Read::take(file, MAX_PIECE_CHECKPOINT_BYTES.saturating_add(1))
                .read_to_end(&mut bytes)
        })
        .map_err(|error| remote_error("checkpoint", format!("lecture d'un morceau : {error}")))?;
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > MAX_PIECE_CHECKPOINT_BYTES {
        return Ok(None);
    }
    let Ok(checkpoint) = serde_json::from_slice::<PieceCheckpoint>(&bytes) else {
        return Ok(None);
    };
    let valid = checkpoint.schema_version == PIECE_SCHEMA_VERSION
        && checkpoint.start_ms == piece.start_ms
        && checkpoint.end_ms == piece.end_ms
        && piece_is_usable(&checkpoint.transcript);
    Ok(valid.then_some(checkpoint.transcript))
}

pub(super) fn save_piece(
    path: &Path,
    piece: &Piece,
    transcript: &RemotePieceTranscript,
) -> CoreResult<()> {
    let checkpoint = PieceCheckpoint {
        schema_version: PIECE_SCHEMA_VERSION,
        start_ms: piece.start_ms,
        end_ms: piece.end_ms,
        transcript: transcript.clone(),
    };
    let bytes = serde_json::to_vec(&checkpoint).map_err(|error| {
        remote_error("checkpoint", format!("sérialisation d'un morceau : {error}"))
    })?;
    nemo_fs::write_atomic(path, &bytes, nemo_fs::Mode::Private).map_err(|error| {
        remote_error("checkpoint", format!("enregistrement d'un morceau : {error}"))
    })?;
    // Temporaire à nom fixe des versions précédentes.
    let _legacy = fs::remove_file(path.with_extension("json.tmp"));
    Ok(())
}

/// Un morceau avec du texte mais sans mot horodaté ne peut pas être recalé.
fn piece_is_usable(transcript: &RemotePieceTranscript) -> bool {
    !transcript.words.is_empty() || transcript.text.trim().is_empty()
}

pub(super) fn validate_piece(index: usize, transcript: &RemotePieceTranscript) -> CoreResult<()> {
    if piece_is_usable(transcript) {
        return Ok(());
    }
    Err(remote_error(
        "merge",
        format!("le fournisseur n'a pas horodaté les mots du morceau {}", index.saturating_add(1)),
    ))
}

/// Durée au-delà de laquelle un dossier de reprise abandonné est supprimé.
const STALE_WORK_SECONDS: u64 = 14 * 24 * 3_600;

/// Supprime les dossiers de reprise abandonnés (autre lexique, autre profil,
/// audio retiré) : ils contiennent du texte transcrit et ne serviront plus.
pub(super) fn purge_stale_work_directories(work_root: &Path, current: &Path) {
    let Ok(entries) = fs::read_dir(work_root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path == current {
            continue;
        }
        if path.extension().is_some_and(|extension| extension == "lock") {
            remove_orphan_lock(&path);
            continue;
        }
        if path.extension().is_some() {
            continue;
        }
        let stale = entry
            .metadata()
            .ok()
            .filter(fs::Metadata::is_dir)
            .and_then(|metadata| metadata.modified().ok())
            .and_then(|modified| modified.elapsed().ok())
            .is_some_and(|age| age.as_secs() > STALE_WORK_SECONDS);
        if !stale {
            continue;
        }
        // Un dossier verrouillé appartient à une transcription en cours.
        let lock_path = path.with_extension("lock");
        let free = nemo_fs::private_lock_file()
            .open(&lock_path)
            .is_ok_and(|lock| fs2::FileExt::try_lock_exclusive(&lock).is_ok());
        if free {
            let _removed = fs::remove_dir_all(&path);
            let _unlocked = fs::remove_file(&lock_path);
        }
    }
}

/// Retire le fichier de verrou d'un point de reprise dont le dossier n'existe plus
/// (supprimé, ou tué entre la création du verrou et celle du dossier), quand
/// personne ne le tient et que rien n'y a été écrit depuis quatorze jours.
fn remove_orphan_lock(lock_path: &Path) {
    if lock_path.with_extension("").exists() {
        return;
    }
    let old = fs::metadata(lock_path)
        .ok()
        .and_then(|metadata| metadata.modified().ok())
        .and_then(|modified| modified.elapsed().ok())
        .is_some_and(|age| age.as_secs() > STALE_WORK_SECONDS);
    let free = nemo_fs::private_lock_file()
        .open(lock_path)
        .is_ok_and(|lock| fs2::FileExt::try_lock_exclusive(&lock).is_ok());
    if old && free {
        let _removed = fs::remove_file(lock_path);
    }
}
