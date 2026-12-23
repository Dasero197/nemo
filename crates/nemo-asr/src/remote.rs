//! Moteur ASR `remote` : transcription par un fournisseur distant via `nemo-ai`.
//!
//! Le WAV normalisé (PCM 16 bits, 16 kHz, mono) est découpé en morceaux de
//! `asr.remote.segment_seconds`, qui se recouvrent de 2 s. Chaque morceau est
//! envoyé seul ; sa transcription est enregistrée dès réception, si bien
//! qu'une transcription interrompue reprend au premier morceau manquant. Les
//! mots sont recalés sur l'audio complet ; dans un recouvrement, la frontière
//! est le milieu de la zone commune. Les mots sont ensuite regroupés en
//! segments (fin de phrase, pause, durée maximale) et la sortie brute est
//! écrite au format JSON de whisper.cpp, comme les moteurs locaux : la
//! quarantaine et la récupération restent identiques.

use nemo_fs::ReadablePath;
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::Arc,
};

use nemo_ai::AiCancellation;
use nemo_core::{
    CoreError, CoreResult, ExecutionProgress, ProgressCallback, RemoteModelIdentity,
    TranscriptionEngine, TranscriptionOptions, TranscriptionOutput,
};

mod audio;
mod checkpoint;
mod merge;
mod service;

pub use service::{
    NemoAiTranscriptionService, RemotePieceRequest, RemotePieceTranscript,
    RemoteTranscriptionService,
};

use audio::{WavSource, plan_pieces};
use checkpoint::{load_piece, purge_stale_work_directories, save_piece, validate_piece, work_key};
use merge::{group_words, merge_pieces, primary_language};

/// Recouvrement entre deux morceaux consécutifs.
const OVERLAP_MS: u64 = 2_000;

/// Supprime les points de reprise de transcription distante abandonnés depuis plus de
/// quatorze jours (du texte transcrit qui ne servira plus), sans attendre la prochaine
/// transcription distante. Un point de reprise verrouillé appartient à une transcription
/// en cours et n'est jamais touché.
pub fn purge_stale_remote_work(work_root: &Path) {
    purge_stale_work_directories(work_root, Path::new(""));
}

/// Moteur ASR distant ; voir la documentation du module.
pub struct RemoteAsrEngine {
    service: Arc<dyn RemoteTranscriptionService>,
    segment_ms: u64,
    /// Dossier des morceaux déjà transcrits, pour la reprise.
    work_root: PathBuf,
}

impl RemoteAsrEngine {
    #[must_use]
    pub fn new(
        service: Arc<dyn RemoteTranscriptionService>,
        segment_seconds: u64,
        work_root: PathBuf,
    ) -> Self {
        Self { service, segment_ms: segment_seconds.saturating_mul(1_000), work_root }
    }

    fn run(
        &self,
        input_audio: &Path,
        output_json: &Path,
        options: &TranscriptionOptions,
        progress: &mut ProgressCallback<'_>,
    ) -> CoreResult<TranscriptionOutput> {
        crate::paths::validate_output_path(output_json)?;
        let identity = self.service.identity()?;
        let audio = WavSource::open(input_audio)?;
        let pieces = plan_pieces(audio.duration_ms, self.segment_ms);
        let language_codes =
            if options.language == "auto" { Vec::new() } else { vec![options.language.clone()] };
        let vocabulary = options.lexicon_terms.clone();
        let work_directory =
            self.work_root.join(work_key(&audio.sha256, &identity, self.segment_ms, options));
        purge_stale_work_directories(&self.work_root, &work_directory);
        nemo_fs::create_dir_all_private(&work_directory).map_err(|error| {
            remote_error("checkpoint", format!("création du dossier de reprise : {error}"))
        })?;
        // Deux transcriptions du même audio partageraient ce dossier : la
        // première terminée le supprimerait sous l'autre.
        let lock_path = work_directory.with_extension("lock");
        let lock = nemo_fs::private_lock_file()
            .open(&lock_path)
            .map_err(|error| remote_error("lock", format!("verrou de reprise : {error}")))?;
        let acquired = nemo_fs::lock::try_lock_file(&lock)
            .map_err(|error| remote_error("lock", format!("verrou de reprise : {error}")))?;
        if !acquired {
            return Err(remote_error(
                "lock",
                "une transcription distante de cet audio est déjà en cours dans un autre processus Nemo",
            ));
        }

        let _activity = nemo_shutdown::activity("transcription distante");
        let cancellation = AiCancellation::new();
        let cancel_on_shutdown = cancellation.clone();
        let _subscription = nemo_shutdown::token().on_request(move || cancel_on_shutdown.cancel());
        // `nemo jobs cancel` : l'envoi en cours va jusqu'à sa réponse (conservée pour la
        // reprise), mais aucun autre morceau n'est demandé (donc payé).
        let cancel_on_job = cancellation.clone();
        let _job_subscription = nemo_shutdown::task::on_cancel(move || cancel_on_job.cancel());
        let total = pieces.len();
        let mut transcripts = Vec::with_capacity(total);
        for (index, piece) in pieces.iter().enumerate() {
            if cancellation.is_cancelled() {
                return Err(remote_error(
                    "cancelled",
                    "transcription distante interrompue ; les morceaux déjà reçus seront réutilisés à la reprise",
                ));
            }
            let checkpoint = work_directory.join(format!("piece-{index:04}.json"));
            let transcript = match load_piece(&checkpoint, piece)? {
                Some(transcript) => {
                    progress(ExecutionProgress::informational(format!(
                        "Morceau {}/{total} déjà transcrit : réutilisé",
                        index.saturating_add(1)
                    )));
                    transcript
                }
                None => {
                    progress(ExecutionProgress::activity(format!(
                        "Envoi du morceau {}/{total} ({} à {})",
                        index.saturating_add(1),
                        format_ms(piece.start_ms),
                        format_ms(piece.end_ms)
                    )));
                    let transcript = self.service.transcribe_piece(RemotePieceRequest {
                        wav: audio.piece_wav(piece)?,
                        duration_ms: piece.end_ms.saturating_sub(piece.start_ms),
                        language_codes: &language_codes,
                        vocabulary: &vocabulary,
                        cancellation: &cancellation,
                    })?;
                    // Un morceau inutilisable n'est jamais enregistré : la reprise
                    // le redemandera au lieu de rejouer le même échec.
                    validate_piece(index, &transcript)?;
                    save_piece(&checkpoint, piece, &transcript)?;
                    transcript
                }
            };
            let done = u64::try_from(index.saturating_add(1)).unwrap_or(u64::MAX);
            let percent = done.saturating_mul(100) / u64::try_from(total).unwrap_or(1).max(1);
            progress(ExecutionProgress::percentage(
                u8::try_from(percent).unwrap_or(100),
                format!("Morceau {}/{total} transcrit", index.saturating_add(1)),
            ));
            transcripts.push(transcript);
        }

        let words = merge_pieces(&pieces, &transcripts)?;
        let segments = group_words(&words);
        let detected_language = if options.language == "auto" {
            transcripts.iter().find_map(|transcript| {
                transcript.detected_language.as_deref().and_then(primary_language)
            })
        } else {
            Some(options.language.clone())
        };
        let raw = serde_json::json!({
            "result": {"language": detected_language},
            "transcription": segments
                .iter()
                .map(|segment| serde_json::json!({
                    "offsets": {"from": segment.start_ms, "to": segment.end_ms},
                    "text": segment.text,
                }))
                .collect::<Vec<_>>(),
            "nemo_remote": {
                "profile_id": identity.profile_id,
                "provider_kind": identity.provider_kind,
                "model": identity.model,
                "segment_ms": self.segment_ms,
                "overlap_ms": OVERLAP_MS,
                "pieces": pieces
                    .iter()
                    .zip(&transcripts)
                    .map(|(piece, transcript)| serde_json::json!({
                        "start_ms": piece.start_ms,
                        "end_ms": piece.end_ms,
                        "ai_operation_id": transcript.operation_id,
                    }))
                    .collect::<Vec<_>>(),
            },
        });
        let bytes = serde_json::to_vec_pretty(&raw)
            .map_err(|error| remote_error("write_output", format!("sérialisation : {error}")))?;
        let mut file = nemo_fs::private_create_new().open(output_json).map_err(|error| {
            remote_error(
                "write_output",
                format!("création de {} : {error}", output_json.readable()),
            )
        })?;
        file.write_all(&bytes).and_then(|()| file.sync_all()).map_err(|error| {
            remote_error("write_output", format!("écriture de la sortie : {error}"))
        })?;
        // La sortie brute fait désormais foi ; les morceaux ne servent plus.
        if let Err(error) = fs::remove_dir_all(&work_directory) {
            tracing::warn!(%error, "dossier de reprise de la transcription distante non supprimé");
        }
        drop(lock);
        // Le verrou n'a plus d'objet ; un échec de suppression est sans effet.
        let _removed = fs::remove_file(&lock_path);
        // Le nettoyage des défauts de décodage revient à `nemo-app`, qui relit
        // ce JSON brut.
        crate::parse_whisper_json(&bytes).map(|parsed| parsed.output)
    }
}

impl TranscriptionEngine for RemoteAsrEngine {
    fn version(&self) -> CoreResult<String> {
        let identity = self.service.identity()?;
        Ok(format!("nemo-ai {} / {}", identity.provider_kind, identity.model))
    }

    fn remote_model(&self) -> CoreResult<Option<RemoteModelIdentity>> {
        self.service.identity().map(Some)
    }

    fn transcribe(
        &self,
        input_audio: &Path,
        _model_path: &Path,
        output_json: &Path,
        options: TranscriptionOptions,
    ) -> CoreResult<TranscriptionOutput> {
        let options = options.validate()?;
        self.run(input_audio, output_json, &options, &mut |_| {})
    }

    fn transcribe_with_progress(
        &self,
        input_audio: &Path,
        _model_path: &Path,
        output_json: &Path,
        options: TranscriptionOptions,
        progress: &mut ProgressCallback<'_>,
    ) -> CoreResult<TranscriptionOutput> {
        let options = options.validate()?;
        self.run(input_audio, output_json, &options, progress)
    }
}

fn format_ms(ms: u64) -> String {
    let seconds = ms / 1_000;
    format!("{:02}:{:02}:{:02}", seconds / 3_600, (seconds / 60) % 60, seconds % 60)
}

fn remote_error(operation: &'static str, message: impl Into<String>) -> CoreError {
    CoreError::External { component: "remote-asr", operation, message: message.into() }
}

#[cfg(test)]
mod tests;
