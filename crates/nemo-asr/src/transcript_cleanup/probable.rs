//! Défauts probables : écho du prompt et écriture étrangère à la langue.
//!
//! Un passage cité ou un cours qui lit son propre vocabulaire leur
//! ressemble : un segment retenu quitte le transcript mais attend une
//! décision. Au-delà d'une part de la parole transcrite, rien n'est retiré.

use std::collections::HashSet;

use nemo_core::{
    PromptDelivery, SegmentDisposition, TranscriptCleanupReport, TranscriptionDiagnostic,
};

use super::{
    CleanupContext, CleanupPrompt, ECHO_NGRAM_WORDS, FIRST_WINDOW_SPEECH_MS, MIN_FOREIGN_LETTERS,
    PROBABLE_CAP_MIN_SEGMENTS, PROBABLE_CAP_PERCENT, SUSPECT_LANGUAGE_PERCENT, duration_label,
    percent, segment_diagnostic, speech_duration_ms,
};
use crate::whisper_json::{ParsedTranscription, whisper_diagnostic};

/// Segment qu'un détecteur retient comme défaut probable.
struct Candidate {
    index: usize,
    code: &'static str,
    /// Ce que le détecteur a mesuré (« 7 mots sur 9 recopient le prompt »).
    evidence: String,
    /// Nature du défaut (« écho probable du prompt »).
    nature: &'static str,
}

/// Retient les défauts probables, puis les retire en attente de décision, ou
/// les laisse tous signalés quand ils sont trop nombreux.
pub(super) fn apply(
    parsed: &mut ParsedTranscription,
    context: &CleanupContext<'_>,
    report: &mut TranscriptCleanupReport,
    diagnostics: &mut Vec<TranscriptionDiagnostic>,
) {
    let mut candidates = Vec::new();
    if let Some(prompt) = context.prompt.filter(|prompt| prompt.delivery != PromptDelivery::NotSent)
    {
        candidates.extend(prompt_echoes(parsed, prompt));
    }
    if let Some(language) = parsed
        .output
        .detected_language
        .clone()
        .filter(|language| LATIN_SCRIPT_LANGUAGES.contains(&language.as_str()))
    {
        if let Some(diagnostic) = suspect_language(parsed, &language, context, report) {
            diagnostics.push(diagnostic);
        } else {
            let echoes = candidates.iter().map(|candidate| candidate.index).collect::<HashSet<_>>();
            let expected = expected_scripts(context);
            candidates.extend(
                unexpected_script(parsed, &language, &expected)
                    .into_iter()
                    .filter(|candidate| !echoes.contains(&candidate.index)),
            );
        }
    }
    if candidates.is_empty() {
        return;
    }
    candidates.sort_by_key(|candidate| candidate.index);

    let mut keep = vec![true; parsed.output.segments.len()];
    for candidate in &candidates {
        keep[candidate.index] = false;
    }
    let duration_ms = speech_duration_ms(parsed, Some(&keep));
    let share = percent(duration_ms, report.transcribed_speech_ms);
    // Trop de défauts probables : le doute porte sur la transcription (langue,
    // prompt), pas sur ces segments. Ils restent tous, signalés.
    let suspended = candidates.len() > PROBABLE_CAP_MIN_SEGMENTS
        && duration_ms.saturating_mul(100)
            > report.transcribed_speech_ms.saturating_mul(PROBABLE_CAP_PERCENT);
    for candidate in &candidates {
        let (disposition, outcome) = if suspended {
            (SegmentDisposition::Flagged, "laissé dans le transcript : nettoyage suspendu")
        } else {
            (
                SegmentDisposition::RemovedPendingReview,
                "segment retiré du transcript en attendant ta décision",
            )
        };
        diagnostics.push(segment_diagnostic(
            parsed,
            candidate.index,
            candidate.code,
            disposition,
            &format!("{} : {}, {outcome}", candidate.evidence, candidate.nature),
        ));
    }
    if suspended {
        report.suspended = true;
        diagnostics.push(whisper_diagnostic(
            "cleanup_suspended",
            0,
            None,
            None,
            None,
            &format!(
                "{} ({}, {share} % de la parole transcrite) {} à des défauts \
                 probables : trop pour un retrait automatique, ils restent dans le transcript et \
                 sont signalés. Vérifie la langue et le prompt du cours.",
                nemo_core::count_noun(candidates.len() as u64, "segment", "segments"),
                duration_label(duration_ms),
                if candidates.len() <= 1 { "ressemble" } else { "ressemblent" },
            ),
        ));
    } else {
        report.removed_duration_ms = report.removed_duration_ms.saturating_add(duration_ms);
        parsed.retain_segments(&keep);
    }
}

/// Mots en minuscules, sans ponctuation, pour comparer un segment au prompt.
fn echo_words(text: &str) -> Vec<String> {
    text.split(|character: char| !character.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_lowercase)
        .collect()
}

/// Segments qui recopient le prompt au lieu de transcrire l'audio.
///
/// Seuls les segments que le prompt a pu influencer sont comparés : les
/// [`FIRST_WINDOW_SPEECH_MS`] premières millisecondes de parole transcrite
/// quand il ne s'applique qu'à la première fenêtre, toute la transcription
/// sinon. Un mot est « repris » s'il appartient à une suite d'au moins trois
/// mots consécutifs du prompt. Le segment est un écho quand au moins trois
/// mots et la moitié de ses mots sont repris. Une phrase qui cite seulement un
/// terme ou un groupe court du prompt (« les bases de données du type NoSQL »)
/// reste.
fn prompt_echoes(parsed: &ParsedTranscription, prompt: CleanupPrompt<'_>) -> Vec<Candidate> {
    let prompt_words = echo_words(prompt.text);
    let ngrams = prompt_words
        .windows(ECHO_NGRAM_WORDS)
        .map(|window| window.join(" "))
        .collect::<HashSet<_>>();
    if ngrams.is_empty() {
        return Vec::new();
    }
    let mut candidates = Vec::new();
    let mut speech_before_ms = 0_u64;
    for (index, segment) in parsed.output.segments.iter().enumerate() {
        if prompt.delivery == PromptDelivery::FirstWindowOnly
            && speech_before_ms >= FIRST_WINDOW_SPEECH_MS
        {
            break;
        }
        speech_before_ms =
            speech_before_ms.saturating_add(segment.end_ms.saturating_sub(segment.start_ms));
        let words = echo_words(&segment.text);
        let mut covered = vec![false; words.len()];
        for (start, window) in words.windows(ECHO_NGRAM_WORDS).enumerate() {
            if ngrams.contains(&window.join(" ")) {
                covered[start..start + ECHO_NGRAM_WORDS].fill(true);
            }
        }
        let echoed = covered.iter().filter(|word| **word).count();
        if echoed < ECHO_NGRAM_WORDS || echoed * 2 < words.len() {
            continue;
        }
        candidates.push(Candidate {
            index,
            code: "prompt_echo",
            evidence: format!("{echoed} mots sur {} recopient le prompt du cours", words.len()),
            nature: "écho probable du prompt",
        });
    }
    candidates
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

/// Écriture d'une lettre, à la granularité qu'il faut pour reconnaître celle
/// d'un terme du cours : les grandes écritures par leurs blocs Unicode, toute
/// autre lettre par son bloc de 256 points de code.
fn script_of(character: char) -> u32 {
    const SCRIPTS: [(u32, u32, u32); 24] = [
        (0x0400, 0x052F, 1),    // cyrillique
        (0x1C80, 0x1C8F, 1),    // cyrillique
        (0x2DE0, 0x2DFF, 1),    // cyrillique
        (0xA640, 0xA69F, 1),    // cyrillique
        (0x0530, 0x058F, 2),    // arménien
        (0x0590, 0x05FF, 3),    // hébreu
        (0x0600, 0x06FF, 4),    // arabe
        (0x0750, 0x077F, 4),    // arabe
        (0x08A0, 0x08FF, 4),    // arabe
        (0xFB50, 0xFDFF, 4),    // arabe
        (0xFE70, 0xFEFF, 4),    // arabe
        (0x0900, 0x0DFF, 5),    // écritures indiennes
        (0x0E00, 0x0EFF, 6),    // thaï, lao
        (0x10A0, 0x10FF, 7),    // géorgien
        (0x1100, 0x11FF, 8),    // hangeul
        (0x3130, 0x318F, 8),    // hangeul
        (0xAC00, 0xD7AF, 8),    // hangeul
        (0x1200, 0x139F, 9),    // éthiopien
        (0x3040, 0x30FF, 10),   // kana
        (0x31F0, 0x31FF, 10),   // kana
        (0x3400, 0x4DBF, 11),   // idéogrammes
        (0x4E00, 0x9FFF, 11),   // idéogrammes
        (0xF900, 0xFAFF, 11),   // idéogrammes
        (0x20000, 0x3FFFF, 11), // idéogrammes
    ];
    let code = u32::from(character);
    SCRIPTS
        .iter()
        .find(|(start, end, _)| (*start..=*end).contains(&code))
        .map_or(0x1_0000 | (code >> 8), |(_, _, script)| *script)
}

/// Écritures que le cours emploie lui-même : celles des lettres non latines
/// de son lexique et de son prompt. Leurs lettres ne comptent pas comme
/// étrangères.
fn expected_scripts(context: &CleanupContext<'_>) -> HashSet<u32> {
    context
        .lexicon_terms
        .iter()
        .map(String::as_str)
        .chain(context.initial_prompt)
        .flat_map(str::chars)
        .filter(|character| {
            character.is_alphabetic()
                && !is_latin_letter(*character)
                && !is_notation_letter(*character)
        })
        .map(script_of)
        .collect()
}

/// Lettres latines et lettres étrangères d'un texte ; les lettres de notation
/// et celles des écritures attendues ne comptent pas.
fn letter_counts(text: &str, expected: &HashSet<u32>) -> (usize, usize) {
    let (mut latin, mut foreign) = (0_usize, 0_usize);
    for character in text.chars().filter(|character| character.is_alphabetic()) {
        if is_latin_letter(character) {
            latin += 1;
        } else if !is_notation_letter(character) && !expected.contains(&script_of(character)) {
            foreign += 1;
        }
    }
    (latin, foreign)
}

/// La langue retenue est suspecte quand la moitié au moins des lettres de la
/// transcription sont écrites hors de son alphabet : c'est elle qui est
/// fausse, pas les segments, et aucun n'est retiré pour son écriture.
fn suspect_language(
    parsed: &ParsedTranscription,
    language: &str,
    context: &CleanupContext<'_>,
    report: &mut TranscriptCleanupReport,
) -> Option<TranscriptionDiagnostic> {
    let (latin, foreign) = parsed
        .output
        .segments
        .iter()
        .map(|segment| letter_counts(&segment.text, &HashSet::new()))
        .fold((0, 0), |(latin, foreign), (more_latin, more_foreign)| {
            (latin + more_latin, foreign + more_foreign)
        });
    if foreign < MIN_FOREIGN_LETTERS || foreign * 100 < (latin + foreign) * SUSPECT_LANGUAGE_PERCENT
    {
        return None;
    }
    report.suspect_language = true;
    let share = percent(foreign as u64, (latin + foreign) as u64);
    let message = if context.requested_language.is_some() {
        format!(
            "{share} % du texte est écrit hors de l'alphabet latin alors que la langue fixée \
             « {language} » s'écrit en alphabet latin : l'audio est probablement dans une autre \
             langue ; aucun segment n'a été retiré pour son écriture. Vérifie la langue du cours \
             (`nemo config asr course-profile set <cours> --language <code>`) puis relance \
             `nemo transcribe <ressource> --recompute`."
        )
    } else {
        format!(
            "{share} % du texte est écrit hors de l'alphabet latin alors que la langue retenue \
             « {language} » s'écrit en alphabet latin : la langue est probablement mal détectée ; \
             aucun segment n'a été retiré pour son écriture. Fixe la langue du cours \
             (`nemo config asr course-profile set <cours> --language <code>`) puis relance \
             `nemo transcribe <ressource> --recompute`."
        )
    };
    Some(whisper_diagnostic("suspect_detected_language", 0, None, None, None, &message))
}

/// Segments écrits pour l'essentiel hors de l'alphabet latin quand la langue
/// de la transcription s'écrit en alphabet latin : au moins deux lettres
/// étrangères, et plus de lettres étrangères que de lettres latines. Le
/// modèle part alors dans une autre langue (chinois, cyrillique) sur un
/// passage qu'il n'entend pas. Un mot étranger isolé dans une phrase
/// française reste, comme un segment à égalité (« B-tree, точно »).
fn unexpected_script(
    parsed: &ParsedTranscription,
    language: &str,
    expected: &HashSet<u32>,
) -> Vec<Candidate> {
    parsed
        .output
        .segments
        .iter()
        .enumerate()
        .filter_map(|(index, segment)| {
            let (latin, foreign) = letter_counts(&segment.text, expected);
            (foreign >= MIN_FOREIGN_LETTERS && foreign > latin).then(|| Candidate {
                index,
                code: "unexpected_script",
                evidence: format!(
                    "{foreign} lettres sur {} hors de l'alphabet latin de la langue « {language} »",
                    latin + foreign
                ),
                nature: "passage probablement halluciné dans une autre langue",
            })
        })
        .collect()
}
