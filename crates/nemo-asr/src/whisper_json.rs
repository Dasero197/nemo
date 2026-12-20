//! Analyse et réparation du JSON produit par `whisper-cli --output-json`.

use std::collections::HashSet;

use nemo_core::{
    AsrEngineId, CoreResult, TranscriptionDiagnostic, TranscriptionOutput, TranscriptionSegment,
};
use serde_json::Value;

use crate::process::external_error;

/// Parse le JSON officiel `--output-json` ; les offsets numériques upstream sont déjà en millisecondes.
///
/// Cette entrée publique sert également à récupérer une sortie brute conservée après un échec
/// de validation. Les segments localement incohérents sont mis en quarantaine dans les
/// diagnostics ; les segments valides restent disponibles sans relancer Whisper.
///
/// `prompt` est le prompt effectivement soumis au modèle (voir
/// [`prompt_submitted_to_model`]) : les segments qui le recopient sont retirés.
pub fn parse_whisper_json_for_recovery(
    bytes: &[u8],
    prompt: Option<&str>,
) -> CoreResult<TranscriptionOutput> {
    parse_whisper_json_with_diagnostics(bytes, prompt).map(|(output, _)| output)
}

#[cfg(test)]
pub(crate) fn parse_whisper_json(bytes: &[u8]) -> CoreResult<TranscriptionOutput> {
    parse_whisper_json_for_recovery(bytes, None)
}

/// Prompt que le modèle a réellement reçu, d'après le moteur et ses options.
/// Sans contexte textuel (`condition_on_previous_text = false`), whisper-cli
/// n'applique pas le prompt initial ; le moteur distant ne reçoit pas de prompt
/// Whisper. Seul ce prompt peut être recopié par le modèle.
#[must_use]
pub fn prompt_submitted_to_model<'a>(
    engine: AsrEngineId,
    engine_options: &Value,
    effective_prompt: Option<&'a str>,
) -> Option<&'a str> {
    match engine {
        AsrEngineId::FasterWhisper => effective_prompt,
        AsrEngineId::WhisperCpp => effective_prompt.filter(|_| {
            engine_options
                .get("condition_on_previous_text")
                .and_then(Value::as_bool)
                .unwrap_or(false)
        }),
        AsrEngineId::Remote => None,
    }
}

/// Répare uniquement les séquences Unicode qui ne peuvent pas représenter un scalaire valide.
/// Les paires UTF-16 valides et les échappements JSON sans rapport sont copiés à l'identique.
fn sanitize_whisper_json(bytes: &[u8]) -> (Vec<u8>, bool) {
    let mut repaired = std::str::from_utf8(bytes).is_err();
    let decoded = String::from_utf8_lossy(bytes);
    let input = decoded.as_bytes();
    let mut output = Vec::with_capacity(input.len());
    let mut index = 0_usize;
    let mut inside_string = false;

    while index < input.len() {
        let byte = input[index];
        if !inside_string {
            output.push(byte);
            if byte == b'"' {
                inside_string = true;
            }
            index += 1;
            continue;
        }

        match byte {
            b'"' => {
                inside_string = false;
                output.push(byte);
                index += 1;
            }
            b'\\' if input.get(index + 1) == Some(&b'u') => {
                let Some(code_unit) = parse_json_hex_unit(input, index + 2) else {
                    // Laisser serde_json produire l'erreur précise pour un échappement invalide.
                    output.push(byte);
                    index += 1;
                    continue;
                };
                if (0xD800..=0xDBFF).contains(&code_unit) {
                    let low_start = index.saturating_add(6);
                    let low_unit = if input.get(low_start) == Some(&b'\\')
                        && input.get(low_start + 1) == Some(&b'u')
                    {
                        parse_json_hex_unit(input, low_start + 2)
                    } else {
                        None
                    };
                    if low_unit.is_some_and(|unit| (0xDC00..=0xDFFF).contains(&unit)) {
                        output.extend_from_slice(&input[index..index + 12]);
                        index += 12;
                    } else {
                        output.extend_from_slice(b"\\uFFFD");
                        index += 6;
                        repaired = true;
                    }
                } else if (0xDC00..=0xDFFF).contains(&code_unit) {
                    output.extend_from_slice(b"\\uFFFD");
                    index += 6;
                    repaired = true;
                } else {
                    output.extend_from_slice(&input[index..index + 6]);
                    index += 6;
                }
            }
            b'\\' if index + 1 < input.len() => {
                output.extend_from_slice(&input[index..index + 2]);
                index += 2;
            }
            _ => {
                output.push(byte);
                index += 1;
            }
        }
    }

    (output, repaired)
}

fn parse_json_hex_unit(input: &[u8], start: usize) -> Option<u16> {
    let digits = input.get(start..start.checked_add(4)?)?;
    let mut value = 0_u16;
    for digit in digits {
        let nibble = match *digit {
            b'0'..=b'9' => *digit - b'0',
            b'a'..=b'f' => *digit - b'a' + 10,
            b'A'..=b'F' => *digit - b'A' + 10,
            _ => return None,
        };
        value = value.checked_mul(16)?.checked_add(u16::from(nibble))?;
    }
    Some(value)
}

pub(crate) fn parse_whisper_json_with_diagnostics(
    bytes: &[u8],
    prompt: Option<&str>,
) -> CoreResult<(TranscriptionOutput, bool)> {
    let (sanitized_bytes, repaired_unicode) = sanitize_whisper_json(bytes);
    let document: Value = serde_json::from_slice(&sanitized_bytes).map_err(|error| {
        external_error("parse_output", format!("JSON Whisper invalide : {error}"))
    })?;
    let mut diagnostics = Vec::new();
    let raw_language = document
        .get("result")
        .and_then(|result| result.get("language"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_ascii_lowercase);
    let language = match raw_language {
        Some(language)
            if (2..=3).contains(&language.len())
                && language.bytes().all(|byte| byte.is_ascii_alphabetic()) =>
        {
            Some(language)
        }
        Some(language) => {
            diagnostics.push(whisper_diagnostic(
                "invalid_detected_language",
                0,
                None,
                None,
                Some(language),
                concat!(
                    "le code de langue retourné par Whisper est invalide ; ",
                    "la langue reste indéterminée"
                ),
            ));
            None
        }
        None => None,
    };
    let raw_segments = document
        .get("transcription")
        .and_then(Value::as_array)
        .ok_or_else(|| external_error("parse_output", "tableau `transcription` absent"))?;

    const MAX_PARSED_SEGMENTS: usize = 250_000;
    let parse_segment_count = raw_segments.len().min(MAX_PARSED_SEGMENTS);
    let mut segments = Vec::with_capacity(parse_segment_count);
    let mut source_segment_indices = Vec::with_capacity(parse_segment_count);
    let mut previous_start = None;

    for (index, raw_segment) in raw_segments.iter().take(parse_segment_count).enumerate() {
        let source_segment_index = index + 1;
        let raw_text_value = raw_segment.get("text");
        let raw_text = raw_text_value.and_then(Value::as_str);
        let text = raw_text.map(str::trim).filter(|value| !value.is_empty()).map(str::to_owned);
        let offsets = raw_segment.get("offsets");
        let start_ms = offsets.and_then(|value| parse_non_negative_integer(value.get("from")));
        let end_ms = offsets.and_then(|value| parse_non_negative_integer(value.get("to")));

        let Some(text_value) = text else {
            let (code, message, diagnostic_text) = match raw_text {
                Some(value) => (
                    "empty_segment_text",
                    "texte vide après suppression des espaces ; segment ignoré",
                    Some(value.to_owned()),
                ),
                None if raw_text_value.is_some() => (
                    "invalid_segment_text_type",
                    "le champ texte n'est pas une chaîne ; segment isolé",
                    None,
                ),
                None => ("missing_segment_text", "texte absent ; segment isolé", None),
            };
            diagnostics.push(whisper_diagnostic(
                code,
                source_segment_index,
                start_ms,
                end_ms,
                diagnostic_text,
                message,
            ));
            continue;
        };

        if text_value.chars().any(|character| character.is_control() && !character.is_whitespace())
        {
            diagnostics.push(whisper_diagnostic(
                "invalid_segment_text",
                source_segment_index,
                start_ms,
                end_ms,
                Some(text_value),
                "texte contenant un caractère de contrôle interdit ; segment isolé \
                 et texte conservé pour révision",
            ));
            continue;
        }
        let (Some(start_ms), Some(end_ms)) = (start_ms, end_ms) else {
            diagnostics.push(whisper_diagnostic(
                "invalid_segment_offsets",
                source_segment_index,
                start_ms,
                end_ms,
                Some(text_value),
                "horodatage absent ou invalide ; texte conservé pour révision",
            ));
            continue;
        };
        if start_ms >= end_ms {
            diagnostics.push(whisper_diagnostic(
                "invalid_segment_duration",
                source_segment_index,
                Some(start_ms),
                Some(end_ms),
                Some(text_value),
                concat!(
                    "la fin du segment doit être postérieure à son début ; ",
                    "texte conservé pour révision"
                ),
            ));
            continue;
        }
        if previous_start.is_some_and(|previous| start_ms < previous) {
            diagnostics.push(whisper_diagnostic(
                "out_of_order_segment",
                source_segment_index,
                Some(start_ms),
                Some(end_ms),
                Some(text_value),
                "segment hors de l'ordre chronologique ; texte conservé pour révision",
            ));
            continue;
        }

        previous_start = Some(start_ms);
        source_segment_indices.push(source_segment_index);
        segments.push(TranscriptionSegment {
            start_ms,
            end_ms,
            text: text_value,
            speaker_label: None,
            confidence: None,
        });
    }

    if raw_segments.len() > parse_segment_count {
        let omitted_count = raw_segments.len() - parse_segment_count;
        let mut diagnostic = whisper_diagnostic(
            "segment_limit_exceeded",
            parse_segment_count + 1,
            None,
            None,
            None,
            &format!(
                concat!(
                    "{} segment(s) supplémentaires non chargés : ",
                    "limite de sécurité de {} segments atteinte ; ",
                    "le JSON brut reste conservé"
                ),
                omitted_count, MAX_PARSED_SEGMENTS
            ),
        );
        diagnostic.source_segment_end_index = Some(raw_segments.len());
        diagnostics.push(diagnostic);
    }

    if repaired_unicode {
        diagnostics.push(whisper_diagnostic(
            "unicode_repaired",
            0,
            None,
            None,
            None,
            "des séquences Unicode invalides ont été remplacées par U+FFFD ; le JSON brut est conservé",
        ));
    }
    if let Some(prompt) = prompt {
        remove_prompt_echoes(&mut segments, &mut source_segment_indices, &mut diagnostics, prompt);
    }
    if let Some(language) = language.as_deref() {
        remove_unexpected_script(
            &mut segments,
            &mut source_segment_indices,
            &mut diagnostics,
            language,
        );
    }
    remove_repeated_segments(&mut segments, &mut source_segment_indices, &mut diagnostics);

    let output = TranscriptionOutput { detected_language: language, segments, diagnostics };
    // Les anomalies locales sont mises en quarantaine ; les blocs valides restent exploitables.
    output.validate().map_err(|error| {
        external_error("validate_output", format!("résultat ASR incohérent : {error}"))
    })?;
    Ok((output, repaired_unicode))
}

fn whisper_diagnostic(
    code: &str,
    source_segment_index: usize,
    start_ms: Option<u64>,
    end_ms: Option<u64>,
    text: Option<String>,
    message: &str,
) -> TranscriptionDiagnostic {
    const MAX_DIAGNOSTIC_TEXT_CHARS: usize = 2_000;
    let text = text.map(|value| {
        if value.chars().count() <= MAX_DIAGNOSTIC_TEXT_CHARS {
            value
        } else {
            value.chars().take(MAX_DIAGNOSTIC_TEXT_CHARS).collect()
        }
    });
    TranscriptionDiagnostic {
        code: code.to_owned(),
        source_segment_index,
        source_segment_end_index: None,
        start_ms,
        end_ms,
        text,
        message: message.to_owned(),
    }
}

/// Codes des diagnostics posés sur un segment retiré du transcript : boucle de
/// décodage, écho du prompt ou écriture étrangère à la langue.
///
/// Chaque détecteur analyse la forme du contenu (répétition, alphabet) ou le
/// compare au contexte de la transcription (prompt, langue) : aucun ne repose
/// sur une liste de mots ou de phrases, qu'un cours peut prononcer réellement.
pub(crate) const REMOVED_SEGMENT_CODES: [&str; 4] =
    ["repeated_segment_sequence", "repeated_phrase_in_segment", "prompt_echo", "unexpected_script"];

/// Vrai si le diagnostic signale un segment retiré du transcript (boucle de
/// décodage, écho du prompt, écriture étrangère à la langue) : la quarantaine
/// propose alors son rejet (`discard`) par défaut.
#[must_use]
pub fn is_removed_decoding_artifact(code: &str) -> bool {
    REMOVED_SEGMENT_CODES.contains(&code)
}

/// Mots en minuscules, sans ponctuation, pour comparer un segment au prompt.
fn echo_words(text: &str) -> Vec<String> {
    text.split(|character: char| !character.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_lowercase)
        .collect()
}

/// Retire les segments qui recopient le prompt au lieu de transcrire l'audio.
///
/// Un mot est « repris » s'il appartient à une suite d'au moins trois mots
/// consécutifs du prompt. Le segment est un écho quand au moins trois mots et
/// la moitié de ses mots sont repris. Une phrase qui cite seulement un terme
/// ou un groupe court du prompt (« les bases de données du type NoSQL ») reste.
fn remove_prompt_echoes(
    segments: &mut Vec<TranscriptionSegment>,
    source_segment_indices: &mut Vec<usize>,
    diagnostics: &mut Vec<TranscriptionDiagnostic>,
    prompt: &str,
) {
    let prompt_words = echo_words(prompt);
    let trigrams = prompt_words.windows(3).map(|window| window.join(" ")).collect::<HashSet<_>>();
    if trigrams.is_empty() {
        return;
    }
    let mut keep = vec![true; segments.len()];
    for (index, segment) in segments.iter().enumerate() {
        let words = echo_words(&segment.text);
        let mut covered = vec![false; words.len()];
        for (start, window) in words.windows(3).enumerate() {
            if trigrams.contains(&window.join(" ")) {
                covered[start..start + 3].fill(true);
            }
        }
        let echoed = covered.iter().filter(|word| **word).count();
        if echoed < 3 || echoed * 2 < words.len() {
            continue;
        }
        keep[index] = false;
        diagnostics.push(whisper_diagnostic(
            "prompt_echo",
            source_segment_indices.get(index).copied().unwrap_or(index + 1),
            Some(segment.start_ms),
            Some(segment.end_ms),
            Some(segment.text.clone()),
            &format!(
                "{echoed} mots sur {} recopient le prompt du cours : écho du prompt, \
                 segment retiré du transcript",
                words.len()
            ),
        ));
    }
    retain_kept(segments, source_segment_indices, &keep);
}

/// Langues que Whisper écrit en alphabet latin.
const LATIN_SCRIPT_LANGUAGES: [&str; 56] = [
    "af", "az", "br", "bs", "ca", "cs", "cy", "da", "de", "en", "es", "et", "eu", "fi", "fo", "fr",
    "gl", "ha", "haw", "hr", "ht", "hu", "id", "is", "it", "jw", "la", "lb", "ln", "lt", "lv",
    "mg", "mi", "ms", "mt", "nl", "nn", "no", "oc", "pl", "pt", "ro", "sk", "sl", "sn", "so", "sq",
    "su", "sv", "sw", "tk", "tl", "tr", "uz", "vi", "yo",
];

/// Lettre de l'alphabet latin, accents et ligatures compris.
fn is_latin_letter(character: char) -> bool {
    matches!(
        u32::from(character),
        0x41..=0x5A
            | 0x61..=0x7A
            | 0xAA
            | 0xBA
            | 0xC0..=0x2AF
            | 0x1D00..=0x1DBF
            | 0x1E00..=0x1EFF
            | 0x2C60..=0x2C7F
            | 0xA720..=0xA7FF
            | 0xAB30..=0xAB6F
            | 0xFB00..=0xFB06
            | 0xFF21..=0xFF3A
            | 0xFF41..=0xFF5A
    )
}

/// Lettre qu'un cours en alphabet latin emploie en notation : grec (σ, π, ∆),
/// symboles de type lettre (ℕ, ℝ) et lettres mathématiques. Ni latine ni
/// étrangère.
fn is_notation_letter(character: char) -> bool {
    matches!(
        u32::from(character),
        0x370..=0x3FF | 0x1F00..=0x1FFF | 0x2100..=0x214F | 0x1D400..=0x1D7FF
    )
}

/// Retire les segments écrits pour l'essentiel hors de l'alphabet latin quand
/// la langue de la transcription s'écrit en alphabet latin : au moins deux
/// lettres étrangères, et la moitié des lettres du segment. Le modèle part
/// alors dans une autre langue (chinois, cyrillique) sur un passage qu'il
/// n'entend pas. Un mot étranger isolé dans une phrase française reste.
fn remove_unexpected_script(
    segments: &mut Vec<TranscriptionSegment>,
    source_segment_indices: &mut Vec<usize>,
    diagnostics: &mut Vec<TranscriptionDiagnostic>,
    language: &str,
) {
    if !LATIN_SCRIPT_LANGUAGES.contains(&language) {
        return;
    }
    let mut keep = vec![true; segments.len()];
    for (index, segment) in segments.iter().enumerate() {
        let (mut latin, mut foreign) = (0_usize, 0_usize);
        for character in segment.text.chars().filter(|character| character.is_alphabetic()) {
            if is_latin_letter(character) {
                latin += 1;
            } else if !is_notation_letter(character) {
                foreign += 1;
            }
        }
        if foreign < 2 || foreign < latin {
            continue;
        }
        keep[index] = false;
        diagnostics.push(whisper_diagnostic(
            "unexpected_script",
            source_segment_indices.get(index).copied().unwrap_or(index + 1),
            Some(segment.start_ms),
            Some(segment.end_ms),
            Some(segment.text.clone()),
            &format!(
                "{foreign} lettres sur {} hors de l'alphabet latin de la langue « {language} » : \
                 hallucination dans une autre langue, segment retiré du transcript",
                latin + foreign
            ),
        ));
    }
    retain_kept(segments, source_segment_indices, &keep);
}

/// Ne garde que les segments marqués `true`, avec leur index source.
fn retain_kept(
    segments: &mut Vec<TranscriptionSegment>,
    source_segment_indices: &mut Vec<usize>,
    keep: &[bool],
) {
    let mut flags = keep.iter();
    segments.retain(|_| flags.next().copied().unwrap_or(true));
    let mut flags = keep.iter();
    source_segment_indices.retain(|_| flags.next().copied().unwrap_or(true));
}

/// Retire les boucles de décodage avérées et les signale.
///
/// - Même phrase dans des segments consécutifs, au moins cinq fois, ou trois
///   fois dès quatre mots : le premier segment reste, les suivants sont retirés.
/// - Courte séquence répétée au moins cinq fois dans un segment : le segment
///   est retiré.
///
/// Chaque segment retiré reçoit son diagnostic : la quarantaine conserve son
/// objet source, et `transcript reconcile` peut le réintégrer. Le texte d'un
/// segment conservé n'est jamais réécrit.
fn remove_repeated_segments(
    segments: &mut Vec<TranscriptionSegment>,
    source_segment_indices: &mut Vec<usize>,
    diagnostics: &mut Vec<TranscriptionDiagnostic>,
) {
    let source_index =
        |indices: &[usize], index: usize| indices.get(index).copied().unwrap_or(index + 1);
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
            && source_segment_indices
                .get(end)
                .copied()
                .zip(source_segment_indices.get(end - 1).copied())
                .is_some_and(|(current, previous)| current == previous.saturating_add(1))
            && normalize_repeated_text(&segments[end].text) == normalized
        {
            end += 1;
        }
        let required = if normalized.split_whitespace().count() >= 4 { 3 } else { 5 };
        if end - index >= required {
            let first = source_index(source_segment_indices, index);
            for repeated in index + 1..end {
                keep[repeated] = false;
                let mut diagnostic = whisper_diagnostic(
                    "repeated_segment_sequence",
                    source_index(source_segment_indices, repeated),
                    Some(segments[repeated].start_ms),
                    Some(segments[repeated].end_ms),
                    Some(segments[repeated].text.clone()),
                    &format!(
                        "répétition du segment source {first} ({} occurrences consécutives) : \
                         boucle de décodage, segment retiré du transcript",
                        end - index
                    ),
                );
                diagnostic.source_segment_end_index =
                    Some(source_index(source_segment_indices, end - 1));
                diagnostics.push(diagnostic);
            }
        }
        index = end;
    }

    for (index, segment) in segments.iter().enumerate() {
        if !keep[index] {
            continue;
        }
        if let Some((phrase, repeats)) = repeated_phrase(&segment.text) {
            keep[index] = false;
            diagnostics.push(whisper_diagnostic(
                "repeated_phrase_in_segment",
                source_index(source_segment_indices, index),
                Some(segment.start_ms),
                Some(segment.end_ms),
                Some(segment.text.clone()),
                &format!(
                    "la séquence « {phrase} » est répétée {repeats} fois d'affilée : boucle de \
                     décodage, segment retiré du transcript"
                ),
            ));
        }
    }

    retain_kept(segments, source_segment_indices, &keep);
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

/// Séquence sur laquelle le segment boucle, avec son nombre d'occurrences
/// consécutives : un mot seul répété au moins six fois (« SGBD, SGBD, … »), ou
/// deux à cinq mots répétés au moins cinq fois. Un mot seul doit contenir une
/// lettre : une suite de chiffres dictée (« 0 0 0 0 0 0 ») reste.
fn repeated_phrase(value: &str) -> Option<(String, usize)> {
    let words = value
        .split_whitespace()
        .map(|word| {
            word.trim_matches(|character: char| !character.is_alphanumeric()).to_lowercase()
        })
        .collect::<Vec<_>>();
    for phrase_len in 1..=5_usize {
        let required = if phrase_len == 1 { 6 } else { 5 };
        if words.len() < phrase_len * required {
            break;
        }
        for start in 0..=words.len() - phrase_len * required {
            let phrase = &words[start..start + phrase_len];
            if phrase.iter().any(String::is_empty)
                || (phrase_len == 1
                    && !phrase.iter().flat_map(|word| word.chars()).any(char::is_alphabetic))
            {
                continue;
            }
            let mut repeats = 1_usize;
            let mut cursor = start + phrase_len;
            while cursor + phrase_len <= words.len()
                && words[cursor..cursor + phrase_len] == *phrase
            {
                repeats += 1;
                cursor += phrase_len;
            }
            if repeats >= required {
                return Some((phrase.join(" "), repeats));
            }
        }
    }
    None
}

fn parse_non_negative_integer(value: Option<&Value>) -> Option<u64> {
    value?.as_u64().or_else(|| value?.as_str()?.parse::<u64>().ok())
}
