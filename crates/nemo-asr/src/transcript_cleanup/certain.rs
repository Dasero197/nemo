//! Défauts avérés : copies consécutives d'un segment et boucle dans un
//! segment. Une copie est retirée, une boucle ramenée à une occurrence ; la
//! première occurrence reste toujours.

use nemo_core::{SegmentDisposition, TranscriptionDiagnostic};

use super::{
    LONG_SENTENCE_REPEATS, LONG_SENTENCE_WORDS, MAX_PHRASE_WORDS, PHRASE_REPEATS,
    SHORT_SENTENCE_REPEATS, SINGLE_WORD_REPEATS, segment_diagnostic,
};
use crate::whisper_json::{ParsedTranscription, whisper_diagnostic};

/// Copies consécutives d'un segment : même phrase dans des segments
/// consécutifs, au moins cinq fois, ou trois fois dès quatre mots. Le premier
/// segment reste, les suivants sont retirés.
pub(super) fn repeated_segments(
    parsed: &ParsedTranscription,
    diagnostics: &mut Vec<TranscriptionDiagnostic>,
) -> Vec<bool> {
    let segments = &parsed.output.segments;
    let mut keep = vec![true; segments.len()];
    let mut index = 0_usize;
    while index < segments.len() {
        let normalized = normalize_repeated_text(&segments[index].text);
        if normalized.is_empty() {
            index += 1;
            continue;
        }
        let mut end = index + 1;
        while end < segments.len()
            && parsed.source_index(end) == parsed.source_index(end - 1).saturating_add(1)
            && normalize_repeated_text(&segments[end].text) == normalized
        {
            end += 1;
        }
        let required = if normalized.split_whitespace().count() >= LONG_SENTENCE_WORDS {
            LONG_SENTENCE_REPEATS
        } else {
            SHORT_SENTENCE_REPEATS
        };
        if end - index >= required {
            let first = parsed.source_index(index);
            keep[index + 1..end].fill(false);
            for repeated in index + 1..end {
                let mut diagnostic = segment_diagnostic(
                    parsed,
                    repeated,
                    "repeated_segment_sequence",
                    SegmentDisposition::RemovedArtifact,
                    &format!(
                        "répétition du segment source {first} ({} occurrences consécutives) : \
                         boucle de décodage, segment retiré du transcript",
                        end - index
                    ),
                );
                diagnostic.source_segment_end_index = Some(parsed.source_index(end - 1));
                diagnostics.push(diagnostic);
            }
        }
        index = end;
    }
    keep
}

fn normalize_repeated_text(value: &str) -> String {
    value
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
        .trim_matches(|character: char| !character.is_alphanumeric())
        .to_owned()
}

/// Ramène chaque boucle d'un segment à une occurrence.
///
/// Le segment reste, avec son début et sa fin : le texte avant la boucle,
/// sa première occurrence et le texte après sont gardés tels quels. Les
/// répétitions retirées reçoivent chacune un diagnostic qui porte leur
/// position dans le texte : la quarantaine les reconstruit depuis le JSON
/// brut. Aucun horodatage n'est inventé dans le segment.
pub(super) fn shorten_loops(
    parsed: &mut ParsedTranscription,
    diagnostics: &mut Vec<TranscriptionDiagnostic>,
) {
    for index in 0..parsed.output.segments.len() {
        let characters = parsed.output.segments[index].text.chars().collect::<Vec<_>>();
        let runs = loop_runs(&characters);
        if runs.is_empty() {
            continue;
        }
        for run in &runs {
            let removed = characters[run.start_char..run.end_char].iter().collect::<String>();
            let segment = &parsed.output.segments[index];
            let mut diagnostic = whisper_diagnostic(
                "repeated_phrase_in_segment",
                parsed.source_index(index),
                Some(segment.start_ms),
                Some(segment.end_ms),
                Some(removed.trim().to_owned()),
                &format!(
                    "la séquence « {} » est répétée {} fois d'affilée : boucle de décodage \
                     ramenée à une occurrence ; {} en quarantaine",
                    run.phrase,
                    run.repeats,
                    nemo_core::count_noun(
                        (run.repeats - 1) as u64,
                        "répétition mise",
                        "répétitions mises"
                    )
                ),
            );
            diagnostic.disposition = Some(SegmentDisposition::TrimmedRepetition {
                start_char: run.start_char,
                end_char: run.end_char,
            });
            diagnostics.push(diagnostic);
        }
        let mut kept = String::with_capacity(characters.len());
        let mut cursor = 0_usize;
        for run in &runs {
            kept.extend(&characters[cursor..run.start_char]);
            cursor = run.end_char;
        }
        kept.extend(&characters[cursor..]);
        parsed.output.segments[index].text = kept;
    }
}

/// Boucle trouvée dans un segment : la séquence, son nombre d'occurrences
/// consécutives et les caractères à retirer, de la fin de la première
/// occurrence à la fin de la dernière.
#[derive(Debug, Clone, PartialEq, Eq)]
struct LoopRun {
    phrase: String,
    repeats: usize,
    start_char: usize,
    end_char: usize,
}

/// Boucles d'un segment, de gauche à droite et sans chevauchement : un mot
/// seul répété au moins six fois (« SGBD, SGBD, … »), ou deux à cinq mots
/// répétés au moins cinq fois. Une boucle doit contenir une lettre : une
/// suite de chiffres dictée (« 0 0 0 0 0 0 », « 1 0 1 0 1 0 1 0 1 0 ») reste. Les mots se comparent
/// sans casse ni ponctuation de bord.
fn loop_runs(characters: &[char]) -> Vec<LoopRun> {
    // Mots séparés par des espaces, avec leurs bornes en caractères.
    let mut words = Vec::<(usize, usize, String)>::new();
    let mut start = None;
    for (position, character) in characters.iter().enumerate() {
        match (character.is_whitespace(), start) {
            (true, Some(begin)) => {
                words.push(word(characters, begin, position));
                start = None;
            }
            (false, None) => start = Some(position),
            _ => {}
        }
    }
    if let Some(begin) = start {
        words.push(word(characters, begin, characters.len()));
    }

    let mut runs = Vec::new();
    let mut start = 0_usize;
    'scan: while start < words.len() {
        for phrase_len in 1..=MAX_PHRASE_WORDS {
            let required = if phrase_len == 1 { SINGLE_WORD_REPEATS } else { PHRASE_REPEATS };
            if start + phrase_len * required > words.len() {
                break;
            }
            let phrase = &words[start..start + phrase_len];
            if phrase.iter().any(|(_, _, word)| word.is_empty())
                || !phrase.iter().flat_map(|(_, _, word)| word.chars()).any(char::is_alphabetic)
            {
                continue;
            }
            let mut repeats = 1_usize;
            let mut cursor = start + phrase_len;
            while cursor + phrase_len <= words.len()
                && words[cursor..cursor + phrase_len]
                    .iter()
                    .zip(phrase)
                    .all(|((_, _, left), (_, _, right))| left == right)
            {
                repeats += 1;
                cursor += phrase_len;
            }
            if repeats >= required {
                runs.push(LoopRun {
                    phrase: phrase
                        .iter()
                        .map(|(_, _, word)| word.as_str())
                        .collect::<Vec<_>>()
                        .join(" "),
                    repeats,
                    start_char: words[start + phrase_len - 1].1,
                    end_char: words[cursor - 1].1,
                });
                start = cursor;
                continue 'scan;
            }
        }
        start += 1;
    }
    runs
}

/// Mot entre deux positions : bornes en caractères et forme comparée.
fn word(characters: &[char], begin: usize, end: usize) -> (usize, usize, String) {
    let text = characters[begin..end].iter().collect::<String>();
    let normalized =
        text.trim_matches(|character: char| !character.is_alphanumeric()).to_lowercase();
    (begin, end, normalized)
}
