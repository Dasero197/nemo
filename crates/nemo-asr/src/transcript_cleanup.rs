//! Nettoyage déterministe et versionné d'une transcription analysée.
//!
//! Une seule passe, appliquée par `nemo-app` après le bornage audio, que la
//! transcription vienne d'un moteur ou d'une récupération : le même JSON brut
//! et la même politique donnent le même transcript. Chaque détecteur analyse
//! la forme du contenu (répétition, alphabet) ou le compare au contexte de la
//! transcription (prompt soumis, langue) : aucun ne repose sur une liste de
//! mots ou de phrases, qu'un cours peut prononcer réellement.

use nemo_core::{
    PromptDelivery, SegmentDisposition, TranscriptCleanupReport, TranscriptionDiagnostic,
};
use serde_json::Value;

use crate::whisper_json::{ParsedTranscription, whisper_diagnostic};

mod certain;
mod probable;

/// Politique de nettoyage, consignée avec chaque run et chaque récupération.
pub const TRANSCRIPT_CLEANUP_POLICY: &str = "decoding-artifacts-v2";

/// Segments consécutifs identiques : occurrences requises pour une phrase
/// d'au moins [`LONG_SENTENCE_WORDS`] mots.
const LONG_SENTENCE_REPEATS: usize = 3;
/// Segments consécutifs identiques : occurrences requises pour une phrase
/// plus courte.
const SHORT_SENTENCE_REPEATS: usize = 5;
const LONG_SENTENCE_WORDS: usize = 4;
/// Boucle dans un segment : un mot seul répété au moins six fois d'affilée.
const SINGLE_WORD_REPEATS: usize = 6;
/// Boucle dans un segment : deux à cinq mots répétés au moins cinq fois.
const PHRASE_REPEATS: usize = 5;
const MAX_PHRASE_WORDS: usize = 5;
/// Écho du prompt : longueur des suites de mots comparées au prompt.
const ECHO_NGRAM_WORDS: usize = 3;
/// Écho du prompt appliqué à la seule première fenêtre : parole transcrite
/// que cette fenêtre couvre.
const FIRST_WINDOW_SPEECH_MS: u64 = 30_000;
/// Écriture inattendue : lettres étrangères requises dans un segment.
const MIN_FOREIGN_LETTERS: usize = 2;
/// Langue suspecte : part des lettres écrites hors de son alphabet.
const SUSPECT_LANGUAGE_PERCENT: usize = 50;
/// Défauts probables : au-delà de cette part de la parole transcrite, et de
/// [`PROBABLE_CAP_MIN_SEGMENTS`] segments, aucun n'est retiré.
const PROBABLE_CAP_PERCENT: u64 = 20;
const PROBABLE_CAP_MIN_SEGMENTS: usize = 3;

/// Prompt que le modèle a réellement reçu, et jusqu'où il agit.
#[derive(Debug, Clone, Copy)]
pub struct CleanupPrompt<'a> {
    pub text: &'a str,
    pub delivery: PromptDelivery,
}

/// Contexte propre à la transcription, seule référence des détecteurs.
#[derive(Debug, Clone, Copy, Default)]
pub struct CleanupContext<'a> {
    /// Langue fixée par l'utilisateur ; `None` quand Whisper la détecte.
    pub requested_language: Option<&'a str>,
    /// Prompt soumis au modèle ; `None` s'il ne l'a pas reçu.
    pub prompt: Option<CleanupPrompt<'a>>,
    /// Lexique du cours.
    pub lexicon_terms: &'a [String],
    /// Prompt libre du cours.
    pub initial_prompt: Option<&'a str>,
}

/// Politique et constantes, telles que consignées dans les options d'un run.
#[must_use]
pub fn cleanup_policy_record() -> Value {
    serde_json::json!({
        "policy": TRANSCRIPT_CLEANUP_POLICY,
        "repeated_segments": {
            "long_sentence_words": LONG_SENTENCE_WORDS,
            "long_sentence_repeats": LONG_SENTENCE_REPEATS,
            "short_sentence_repeats": SHORT_SENTENCE_REPEATS,
        },
        "repeated_phrase_in_segment": {
            "single_word_repeats": SINGLE_WORD_REPEATS,
            "phrase_repeats": PHRASE_REPEATS,
            "max_phrase_words": MAX_PHRASE_WORDS,
        },
        "prompt_echo": {
            "ngram_words": ECHO_NGRAM_WORDS,
            "first_window_speech_ms": FIRST_WINDOW_SPEECH_MS,
        },
        "unexpected_script": {
            "min_foreign_letters": MIN_FOREIGN_LETTERS,
            "suspect_language_percent": SUSPECT_LANGUAGE_PERCENT,
        },
        "probable_cap": {
            "speech_percent": PROBABLE_CAP_PERCENT,
            "more_than_segments": PROBABLE_CAP_MIN_SEGMENTS,
        },
    })
}

/// Applique la passe de nettoyage et rend son bilan.
///
/// Deux niveaux de certitude :
/// - défauts avérés (copies consécutives, boucle dans un segment) : retirés,
///   leur rejet est proposé ;
/// - défauts probables (écho du prompt, écriture étrangère à la langue) :
///   retirés du transcript, ils attendent une décision ; au-delà de
///   20 % (`PROBABLE_CAP_PERCENT`) de la parole transcrite, ou quand la langue
///   paraît fausse, ils restent et un diagnostic global le dit.
///
/// Chaque retrait reçoit un diagnostic qui porte son sort : la quarantaine
/// conserve le texte source et `transcript reconcile` peut le réintégrer.
pub fn apply(
    parsed: &mut ParsedTranscription,
    context: &CleanupContext<'_>,
) -> TranscriptCleanupReport {
    let mut report = TranscriptCleanupReport {
        policy: TRANSCRIPT_CLEANUP_POLICY.to_owned(),
        transcribed_speech_ms: speech_duration_ms(parsed, None),
        ..TranscriptCleanupReport::default()
    };
    let mut diagnostics = Vec::new();
    probable::apply(parsed, context, &mut report, &mut diagnostics);
    let keep = certain::repeated_segments(parsed, &mut diagnostics);
    report.removed_duration_ms =
        report.removed_duration_ms.saturating_add(speech_duration_ms(parsed, Some(&keep)));
    parsed.retain_segments(&keep);
    certain::shorten_loops(parsed, &mut diagnostics);

    for diagnostic in &diagnostics {
        match (diagnostic.disposition, diagnostic.code.as_str()) {
            (Some(SegmentDisposition::TrimmedRepetition { .. }), _) => report.loops_shortened += 1,
            (Some(SegmentDisposition::RemovedArtifact), "repeated_segment_sequence") => {
                report.copies_removed += 1;
            }
            (Some(SegmentDisposition::RemovedPendingReview), _) => report.pending_decision += 1,
            (Some(SegmentDisposition::Flagged), _) => report.flagged += 1,
            _ => {}
        }
    }
    parsed.output.diagnostics.extend(diagnostics);
    report
}

/// Somme des durées des segments (tous, ou ceux marqués `false`).
fn speech_duration_ms(parsed: &ParsedTranscription, removed: Option<&[bool]>) -> u64 {
    parsed
        .output
        .segments
        .iter()
        .enumerate()
        .filter(|(index, _)| removed.is_none_or(|keep| !keep.get(*index).copied().unwrap_or(true)))
        .map(|(_, segment)| segment.end_ms.saturating_sub(segment.start_ms))
        .sum()
}

/// Part entière arrondie de `part` dans `whole`.
fn percent(part: u64, whole: u64) -> u64 {
    if whole == 0 {
        return 0;
    }
    (part.saturating_mul(100) + whole / 2) / whole
}

/// Durée lisible : « 45 s », « 3 min 07 s ».
fn duration_label(milliseconds: u64) -> String {
    let seconds = (milliseconds + 500) / 1_000;
    if seconds < 60 {
        format!("{seconds} s")
    } else {
        format!("{} min {:02} s", seconds / 60, seconds % 60)
    }
}

fn segment_diagnostic(
    parsed: &ParsedTranscription,
    index: usize,
    code: &str,
    disposition: SegmentDisposition,
    message: &str,
) -> TranscriptionDiagnostic {
    let segment = &parsed.output.segments[index];
    let mut diagnostic = whisper_diagnostic(
        code,
        parsed.source_index(index),
        Some(segment.start_ms),
        Some(segment.end_ms),
        Some(segment.text.clone()),
        message,
    );
    diagnostic.disposition = Some(disposition);
    diagnostic
}

#[cfg(test)]
mod tests;
