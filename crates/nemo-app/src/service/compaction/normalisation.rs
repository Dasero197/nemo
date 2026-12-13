//! Normalisation déterministe d'un extrait : mise en forme d'origine, hésitations, césures et préfixe temporel.

use serde::{Deserialize, Serialize};

/// Version de la normalisation déterministe ; toute règle nouvelle l'incrémente.
pub(super) const NORMALISATION_VERSION: &str = "normalisation@2";

/// Hésitations retirées quand elles forment un mot isolé.
///
/// « um » n'y figure pas : c'est un mot courant en portugais et en allemand.
const HESITATIONS: &[&str] = &["euh", "heu", "hum", "hmm", "mmh", "uh", "erm"];
/// Mots dont la répétition immédiate est grammaticale (« nous nous levons »).
const ALLOWED_REPETITIONS: &[&str] = &["nous", "vous"];

/// Sépare le préfixe temporel `[début-fin ms] ` d'un extrait de transcription.
#[must_use]
pub(super) fn split_timestamp_prefix(content: &str) -> (&str, &str) {
    let Some(rest) = content.strip_prefix('[') else { return ("", content) };
    let Some(end) = rest.find(" ms] ") else { return ("", content) };
    let range = rest.get(..end).unwrap_or_default();
    let is_range = range.split_once('-').is_some_and(|(start, finish)| {
        !start.is_empty()
            && !finish.is_empty()
            && start.bytes().all(|byte| byte.is_ascii_digit())
            && finish.bytes().all(|byte| byte.is_ascii_digit())
    });
    if !is_range {
        return ("", content);
    }
    // `[` + plage + ` ms] `.
    let prefix_len = end.saturating_add(6);
    match (content.get(..prefix_len), content.get(prefix_len..)) {
        (Some(prefix), Some(body)) => (prefix, body),
        _ => ("", content),
    }
}

/// Normalisation déterministe d'un texte (mode `normalisation`, version 1).
/// Mise en forme d'origine d'un extrait : elle décide des règles de
/// normalisation qui ne détruisent pas son contenu.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextLayout {
    /// Transcription d'oral : hésitations et répétitions immédiates retirées.
    Spoken,
    /// Page PDF : retours de mise en page et césures recollés.
    Paged,
    /// Fichier texte : lignes et indentation gardées telles quelles.
    #[default]
    Plain,
}

impl TextLayout {
    /// Mise en forme d'un extrait d'après son `source_format`.
    #[must_use]
    pub fn of(source_format: &str) -> Self {
        match source_format {
            "approved_transcript" => Self::Spoken,
            "pdf_page" => Self::Paged,
            _ => Self::Plain,
        }
    }
}

/// Plus courte ligne considérée comme un en-tête répété quand elle se
/// reproduit à l'identique (une ligne de table ou de code reste intacte).
const MIN_REPEATED_LINE_CHARS: usize = 20;

/// Normalisation déterministe d'un texte selon sa mise en forme d'origine.
///
/// Toujours : caractères invisibles et de contrôle retirés, lignes vides
/// consécutives réduites à une. Les règles qui pourraient altérer un contenu
/// sont limitées à la mise en forme qu'elles visent : hésitations et
/// répétitions de mots pour l'oral, recollage des lignes et césures pour les
/// pages PDF, en-têtes répétés pour l'oral et le PDF. Un fichier texte garde
/// ses lignes et son indentation (code, tableaux, formules).
#[must_use]
pub fn normalize_text(text: &str, layout: TextLayout) -> String {
    let cleaned = text
        .chars()
        .filter_map(|character| match character {
            '\r' => None,
            '\u{200B}' | '\u{200C}' | '\u{200D}' | '\u{2060}' | '\u{FEFF}' | '\u{AD}' => None,
            '\n' => Some('\n'),
            '\t' if layout == TextLayout::Plain => Some('\t'),
            character if character.is_whitespace() => Some(' '),
            character if character.is_control() => None,
            character => Some(character),
        })
        .collect::<String>();
    let paragraphs = match layout {
        TextLayout::Plain => {
            cleaned.split('\n').map(|line| line.trim_end().to_owned()).collect::<Vec<_>>()
        }
        TextLayout::Paged => join_lines(
            &cleaned.split('\n').map(|line| collapse_spaces(line.trim())).collect::<Vec<_>>(),
        ),
        TextLayout::Spoken => join_lines(
            &cleaned
                .split('\n')
                .map(|line| clean_spoken_words(&collapse_spaces(line.trim())))
                .collect::<Vec<_>>(),
        ),
    };
    let mut output: Vec<String> = Vec::new();
    for paragraph in paragraphs {
        if paragraph.trim().is_empty() {
            if output.last().is_some_and(|last| !last.is_empty()) {
                output.push(String::new());
            }
            continue;
        }
        if layout != TextLayout::Plain
            && output.last().is_some_and(|last| *last == paragraph)
            && is_repeated_header_candidate(&paragraph)
        {
            continue;
        }
        output.push(paragraph);
    }
    while output.last().is_some_and(String::is_empty) {
        output.pop();
    }
    while output.first().is_some_and(String::is_empty) {
        output.remove(0);
    }
    output.join("\n")
}

/// Une ligne répétée n'est retirée que si elle ressemble à un en-tête : assez
/// longue et faite de mots, pas une ligne de chiffres ou de symboles.
fn is_repeated_header_candidate(line: &str) -> bool {
    line.chars().count() >= MIN_REPEATED_LINE_CHARS
        && line.chars().filter(|character| character.is_alphabetic()).count()
            >= MIN_REPEATED_LINE_CHARS / 2
}

fn collapse_spaces(line: &str) -> String {
    let mut collapsed = String::with_capacity(line.len());
    let mut previous_space = false;
    for character in line.chars() {
        if character == ' ' {
            if !previous_space {
                collapsed.push(' ');
            }
            previous_space = true;
        } else {
            collapsed.push(character);
            previous_space = false;
        }
    }
    collapsed
}

/// Lettres du mot, sans ponctuation attenante, en minuscules.
fn bare_word(word: &str) -> String {
    word.trim_matches(|character: char| !character.is_alphanumeric()).to_lowercase()
}

/// Retire d'une transcription les hésitations isolées et les répétitions
/// immédiates d'un mot (seulement des mots d'au moins deux lettres : un
/// nombre ou un symbole répété reste).
fn clean_spoken_words(line: &str) -> String {
    let mut kept: Vec<&str> = Vec::new();
    for word in line.split(' ').filter(|word| !word.is_empty()) {
        let bare = bare_word(word);
        if HESITATIONS.contains(&bare.as_str()) {
            continue;
        }
        let repeated = kept.last().is_some_and(|last| {
            bare.chars().count() >= 2
                && bare.chars().all(char::is_alphabetic)
                && *last == word
                && !ALLOWED_REPETITIONS.contains(&bare.as_str())
        });
        if repeated {
            continue;
        }
        kept.push(word);
    }
    let mut joined = kept.join(" ");
    // Une hésitation retirée peut laisser « , , » ou une virgule initiale.
    while joined.contains(" ,") {
        joined = joined.replace(" ,", ",");
    }
    while joined.contains(",,") {
        joined = joined.replace(",,", ",");
    }
    joined.trim_start_matches([',', ' ']).to_owned()
}

/// Une ligne qui ressemble à du code ou à une formule ne se recolle pas.
fn looks_like_code_or_formula(line: &str) -> bool {
    line.contains(" = ")
        || line.contains("==")
        || line.ends_with(['{', '}', ';', '=', '(', '['])
        || line.starts_with(['}', ')', ']'])
}

/// Dernier mot (lettres seulement) avant un tiret de fin de ligne.
fn letters_before_trailing_hyphen(line: &str) -> usize {
    line.trim_end_matches('-')
        .chars()
        .rev()
        .take_while(|character| character.is_alphabetic())
        .count()
}

/// Recolle les lignes d'un même paragraphe (retours de mise en page) et les
/// césures de fin de ligne ; une ligne vide reste une séparation.
fn join_lines(lines: &[String]) -> Vec<String> {
    let mut paragraphs: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut previous_line = "";
    for line in lines {
        if line.is_empty() {
            if !current.is_empty() {
                paragraphs.push(std::mem::take(&mut current));
            }
            paragraphs.push(String::new());
            previous_line = "";
            continue;
        }
        if current.is_empty() {
            current.push_str(line);
            previous_line = line;
            continue;
        }
        let starts_lowercase = line.chars().next().is_some_and(char::is_lowercase);
        let structured =
            looks_like_code_or_formula(previous_line) || looks_like_code_or_formula(line);
        let next_word_letters =
            line.chars().take_while(|character| character.is_alphabetic()).count();
        let hyphenated = !structured
            && current.ends_with('-')
            && letters_before_trailing_hyphen(&current) >= 2
            && next_word_letters >= 2
            && starts_lowercase;
        if hyphenated {
            current.pop();
            current.push_str(line);
        } else if !structured
            && starts_lowercase
            && !current.ends_with(['.', '?', '!', ':', ';', '-'])
        {
            current.push(' ');
            current.push_str(line);
        } else {
            paragraphs.push(std::mem::take(&mut current));
            current.push_str(line);
        }
        previous_line = line;
    }
    if !current.is_empty() {
        paragraphs.push(current);
    }
    paragraphs
}

/// Applique la normalisation au contenu d'un extrait, préfixe temporel conservé.
#[must_use]
pub(super) fn normalize_chunk_content(content: &str, layout: TextLayout) -> String {
    let (prefix, body) = split_timestamp_prefix(content);
    let normalized = normalize_text(body, layout);
    if normalized.is_empty() { String::new() } else { format!("{prefix}{normalized}") }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalisation_cleans_layout_without_touching_words() {
        let text = "Le  théo-\nrème de\u{00A0}Pythagore\nrelie les côtés.\n\n\n\nEuh, le le carré\u{200B} de l'hypoténuse.\nNous nous levons.\nChapitre 3 — Les triangles\nChapitre 3 — Les triangles\n";
        assert_eq!(
            normalize_text(text, TextLayout::Spoken),
            "Le théorème de Pythagore relie les côtés.\n\nle carré de l'hypoténuse.\nNous nous levons.\nChapitre 3 — Les triangles"
        );
    }

    #[test]
    fn normalisation_is_idempotent() {
        let text = "Une ligne\ncoupée en deux.\n\nUn autre   paragraphe, hum, ici.";
        for layout in [TextLayout::Spoken, TextLayout::Paged, TextLayout::Plain] {
            let once = normalize_text(text, layout);
            assert_eq!(normalize_text(&once, layout), once);
        }
        assert_eq!(
            normalize_text(text, TextLayout::Spoken),
            "Une ligne coupée en deux.\n\nUn autre paragraphe, ici."
        );
    }

    #[test]
    fn page_and_file_content_keeps_numbers_code_and_formulas() {
        let table = "0 0 0\n0 1 1\n1 1 0\n12\n12\n}\n}";
        assert_eq!(normalize_text(table, TextLayout::Paged), table);
        assert_eq!(normalize_text("x = 1\ny = 2\nx-\ny", TextLayout::Paged), "x = 1\ny = 2\nx-\ny");
        assert_eq!(normalize_text("Um dia, um livro.", TextLayout::Paged), "Um dia, um livro.");
        assert_eq!(normalize_text("He had had enough.", TextLayout::Paged), "He had had enough.");
        let code = "def f(x):\n    if x:\n\treturn 1   \n    return 0\n";
        assert_eq!(
            normalize_text(code, TextLayout::Plain),
            "def f(x):\n    if x:\n\treturn 1\n    return 0"
        );
        assert_eq!(normalize_text("1 1 0 0", TextLayout::Spoken), "1 1 0 0");
    }

    #[test]
    fn the_timestamp_prefix_is_kept_apart() {
        assert_eq!(split_timestamp_prefix("[10-20 ms] bonjour"), ("[10-20 ms] ", "bonjour"));
        assert_eq!(split_timestamp_prefix("[note] bonjour"), ("", "[note] bonjour"));
        assert_eq!(
            normalize_chunk_content("[0-5 ms] euh  bonjour", TextLayout::Spoken),
            "[0-5 ms] bonjour"
        );
        assert_eq!(normalize_chunk_content("[0-5 ms] euh", TextLayout::Spoken), "");
    }
}
