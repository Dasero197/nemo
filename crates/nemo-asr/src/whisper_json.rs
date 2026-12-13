//! Analyse et réparation du JSON produit par `whisper-cli --output-json`.

use nemo_core::{CoreResult, TranscriptionDiagnostic, TranscriptionOutput, TranscriptionSegment};
use serde_json::Value;

use crate::process::external_error;

/// Parse le JSON officiel `--output-json` ; les offsets numériques upstream sont déjà en millisecondes.
///
/// Cette entrée publique sert également à récupérer une sortie brute conservée après un échec
/// de validation. Les segments localement incohérents sont mis en quarantaine dans les
/// diagnostics ; les segments valides restent disponibles sans relancer Whisper.
pub fn parse_whisper_json_for_recovery(bytes: &[u8]) -> CoreResult<TranscriptionOutput> {
    parse_whisper_json_with_diagnostics(bytes).map(|(output, _)| output)
}

#[cfg(test)]
pub(crate) fn parse_whisper_json(bytes: &[u8]) -> CoreResult<TranscriptionOutput> {
    parse_whisper_json_for_recovery(bytes)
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
    detect_repeated_segment_sequences(&segments, &source_segment_indices, &mut diagnostics);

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

fn detect_repeated_segment_sequences(
    segments: &[TranscriptionSegment],
    source_segment_indices: &[usize],
    diagnostics: &mut Vec<TranscriptionDiagnostic>,
) {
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
        if end - index >= 5 {
            let mut diagnostic = whisper_diagnostic(
                "repeated_segment_sequence",
                source_segment_indices.get(index).copied().unwrap_or(index + 1),
                Some(segments[index].start_ms),
                Some(segments[end - 1].end_ms),
                Some(segments[index].text.clone()),
                concat!(
                    "la même phrase apparaît dans au moins cinq segments consécutifs ; ",
                    "vérifier une éventuelle boucle de décodage"
                ),
            );
            diagnostic.source_segment_end_index =
                source_segment_indices.get(end - 1).copied().or(Some(end));
            diagnostics.push(diagnostic);
        }
        index = end;
    }

    // Détecte aussi les répétitions internes très visibles dans un même segment,
    // sans supprimer ni réécrire le texte source.
    for (index, segment) in segments.iter().enumerate() {
        if let Some(phrase) = repeated_phrase(&segment.text) {
            diagnostics.push(whisper_diagnostic(
                "repeated_phrase_in_segment",
                source_segment_indices.get(index).copied().unwrap_or(index + 1),
                Some(segment.start_ms),
                Some(segment.end_ms),
                Some(phrase),
                concat!(
                    "une courte séquence de mots est répétée de nombreuses fois dans le même ",
                    "segment ; vérifier le décodage"
                ),
            ));
        }
    }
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

fn repeated_phrase(value: &str) -> Option<String> {
    let words = value.split_whitespace().collect::<Vec<_>>();
    for phrase_len in 2..=5.min(words.len() / 5) {
        for start in 0..=words.len().saturating_sub(phrase_len * 5) {
            let phrase = words[start..start + phrase_len]
                .iter()
                .map(|word| word.trim_matches(|character: char| !character.is_alphanumeric()))
                .collect::<Vec<_>>();
            if phrase.iter().any(|word| word.is_empty()) {
                continue;
            }
            let mut repeats = 1_usize;
            let mut cursor = start + phrase_len;
            while cursor + phrase_len <= words.len() {
                let matches = words[cursor..cursor + phrase_len].iter().zip(&phrase).all(
                    |(actual, expected)| {
                        actual
                            .trim_matches(|character: char| !character.is_alphanumeric())
                            .eq_ignore_ascii_case(expected)
                    },
                );
                if !matches {
                    break;
                }
                repeats += 1;
                cursor += phrase_len;
            }
            if repeats >= 5 {
                return Some(phrase.join(" "));
            }
        }
    }
    None
}

fn parse_non_negative_integer(value: Option<&Value>) -> Option<u64> {
    value?.as_u64().or_else(|| value?.as_str()?.parse::<u64>().ok())
}
