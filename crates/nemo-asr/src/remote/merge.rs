//! Recalage des mots des morceaux sur l'audio complet et regroupement en segments.

use nemo_ai::TranscribedWord;
use nemo_core::CoreResult;

use super::{OVERLAP_MS, RemotePieceTranscript, audio::Piece, checkpoint::validate_piece};

/// Pause entre deux mots qui ouvre un nouveau segment.
const SEGMENT_PAUSE_MS: u64 = 800;
/// Durée maximale d'un segment de sortie.
pub(super) const SEGMENT_MAX_MS: u64 = 30_000;

/// Écart toléré entre le début d'un mot et la fin de son morceau (arrondis du fournisseur) ;
/// au-delà, le mot n'existe pas dans l'audio du morceau et il est écarté.
const TIMESTAMP_TOLERANCE_MS: u64 = 250;

/// Mots de tous les morceaux, recalés sur l'audio complet et sans doublon
/// dans les recouvrements.
pub(super) fn merge_pieces(
    pieces: &[Piece],
    transcripts: &[RemotePieceTranscript],
) -> CoreResult<Vec<TranscribedWord>> {
    let mut words = Vec::new();
    for (index, (piece, transcript)) in pieces.iter().zip(transcripts).enumerate() {
        validate_piece(index, transcript)?;
        let boundary = |next: Option<&Piece>| {
            next.map_or(u64::MAX, |next| next.start_ms.saturating_add(OVERLAP_MS / 2))
        };
        let lower = if index == 0 { 0 } else { boundary(Some(piece)) };
        let upper = boundary(pieces.get(index.saturating_add(1)));
        let piece_duration = piece.end_ms.saturating_sub(piece.start_ms);
        for word in &transcript.words {
            let text = word.text.trim();
            if text.is_empty() {
                continue;
            }
            // Un mot horodaté après la fin du morceau ne vient pas de l'audio : il est écarté
            // pour tous les morceaux, le dernier compris (où rien ne le coupe autrement).
            if word.start_ms > piece_duration.saturating_add(TIMESTAMP_TOLERANCE_MS) {
                continue;
            }
            let start = piece.start_ms.saturating_add(word.start_ms.min(piece_duration));
            let end = piece.start_ms.saturating_add(word.end_ms.min(piece_duration)).max(start);
            if start >= lower && start < upper {
                words.push(TranscribedWord { text: text.to_owned(), start_ms: start, end_ms: end });
            }
        }
    }
    words.sort_by_key(|word| word.start_ms);
    Ok(words)
}

/// Segment de sortie avant sérialisation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct OutputSegment {
    pub(super) start_ms: u64,
    pub(super) end_ms: u64,
    pub(super) text: String,
}

fn is_punctuation(text: &str) -> bool {
    text.chars().all(|character| !character.is_alphanumeric())
}

/// Regroupe les mots en segments : fin de phrase, pause de plus de
/// [`SEGMENT_PAUSE_MS`] ou durée de [`SEGMENT_MAX_MS`].
pub(super) fn group_words(words: &[TranscribedWord]) -> Vec<OutputSegment> {
    let mut segments = Vec::new();
    let mut current: Option<OutputSegment> = None;
    for word in words {
        if let Some(segment) = current.as_ref() {
            let pause = word.start_ms.saturating_sub(segment.end_ms) > SEGMENT_PAUSE_MS;
            let too_long = word.end_ms.saturating_sub(segment.start_ms) > SEGMENT_MAX_MS;
            if (pause || too_long) && !is_punctuation(&word.text) {
                segments.extend(current.take());
            }
        }
        match current.as_mut() {
            Some(segment) => {
                if !is_punctuation(&word.text) {
                    segment.text.push(' ');
                }
                segment.text.push_str(&word.text);
                segment.end_ms = segment.end_ms.max(word.end_ms);
            }
            None => {
                current = Some(OutputSegment {
                    start_ms: word.start_ms,
                    end_ms: word.end_ms,
                    text: word.text.clone(),
                });
            }
        }
        if word.text.ends_with(['.', '?', '!', '…']) {
            segments.extend(current.take());
        }
    }
    segments.extend(current);
    // Un segment doit durer : un mot isolé sans durée reçoit 1 ms.
    for segment in &mut segments {
        if segment.end_ms <= segment.start_ms {
            segment.end_ms = segment.start_ms.saturating_add(1);
        }
    }
    segments
}

/// Sous-étiquette principale d'un code BCP 47 (`fr-FR` → `fr`).
pub(super) fn primary_language(code: &str) -> Option<String> {
    let primary = code.split(['-', '_']).next().unwrap_or_default().to_ascii_lowercase();
    ((2..=3).contains(&primary.len()) && primary.bytes().all(|byte| byte.is_ascii_alphabetic()))
        .then_some(primary)
}
