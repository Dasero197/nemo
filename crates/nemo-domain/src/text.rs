//! Règles communes sur les caractères invisibles ou de contrôle des textes saisis.

use crate::DomainError;

/// Indique si le caractère est invisible et change l'ordre, la jonction ou la largeur du
/// texte affiché : marques d'orientation, formes de mise en page bidirectionnelle,
/// espaces de largeur nulle, séparateurs invisibles et marque d'ordre des octets.
///
/// Les liants `U+200C` et `U+200D` ne sont pas concernés : l'écriture de plusieurs
/// langues et certains émojis en ont besoin.
#[must_use]
pub const fn is_invisible_format(character: char) -> bool {
    matches!(
        character,
        '\u{061c}'
            | '\u{200b}'
            | '\u{200e}'
            | '\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{2064}'
            | '\u{2066}'..='\u{2069}'
            | '\u{feff}'
    )
}

/// Indique si un texte saisi contient un caractère à refuser : un caractère de contrôle
/// (les sauts de ligne et tabulations restent permis quand `multiline` est vrai) ou un
/// caractère invisible qui fausse l'affichage.
#[must_use]
pub fn has_disallowed_text_char(value: &str, multiline: bool) -> bool {
    value.chars().any(|character| {
        is_invisible_format(character)
            || (character.is_control() && !(multiline && matches!(character, '\n' | '\r' | '\t')))
    })
}

/// Longueur maximale d'un terme de lexique, en caractères.
pub const MAX_LEXICON_TERM_CHARS: usize = 64;

/// Terme de lexique nettoyé : caractères invisibles et marque d'ordre des octets
/// retirés, blancs réduits à une espace. Une règle pour tous les chemins qui
/// lisent un lexique (fichier, options de transcription, transcript approuvé).
#[must_use]
pub fn clean_lexicon_term(raw: &str) -> String {
    let visible: String =
        raw.chars().filter(|character| !is_invisible_format(*character)).collect();
    visible.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Un terme sans aucun caractère alphanumérique (ponctuation seule, ligne
/// décorative) n'aide pas la transcription : il est ignoré.
#[must_use]
pub fn is_usable_lexicon_term(term: &str) -> bool {
    term.chars().any(char::is_alphanumeric)
}

/// Valide un texte saisi d'une seule ligne : non vide, borné, sans caractère de contrôle
/// ni caractère invisible. Le message nomme le champ.
pub(crate) fn non_empty(
    field: &'static str,
    value: String,
    max_chars: usize,
) -> Result<String, DomainError> {
    checked_text(field, value, max_chars, false)
}

/// Valide un nom de fichier ou un chemin : non vide et borné, sans refuser les caractères
/// de contrôle ou invisibles, que les systèmes de fichiers et les exports laissent passer.
/// Le texte affiché est nettoyé à l'import ; la lecture d'une base existante ne doit pas
/// échouer pour un tel nom.
pub(crate) fn non_empty_name(
    field: &'static str,
    value: String,
    max_chars: usize,
) -> Result<String, DomainError> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(DomainError::invalid_field(field, "ne peut pas être vide"));
    }
    if trimmed.chars().count() > max_chars {
        return Err(DomainError::invalid_field(field, format!("dépasse {max_chars} caractères")));
    }
    Ok(trimmed.to_owned())
}

/// Valide un texte multiligne déjà enregistré : non vide et borné, sans refuser les
/// caractères de contrôle ou invisibles que les versions précédentes acceptaient.
/// La lecture d'une base existante ne doit pas échouer pour un tel texte.
pub(crate) fn non_empty_stored_multiline(
    field: &'static str,
    value: String,
    max_chars: usize,
) -> Result<String, DomainError> {
    non_empty_name(field, value, max_chars)
}

/// Comme [`non_empty`], mais les sauts de ligne et les tabulations sont permis.
pub(crate) fn non_empty_multiline(
    field: &'static str,
    value: String,
    max_chars: usize,
) -> Result<String, DomainError> {
    checked_text(field, value, max_chars, true)
}

fn checked_text(
    field: &'static str,
    value: String,
    max_chars: usize,
    multiline: bool,
) -> Result<String, DomainError> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(DomainError::invalid_field(field, "ne peut pas être vide"));
    }
    if trimmed.chars().count() > max_chars {
        return Err(DomainError::invalid_field(field, format!("dépasse {max_chars} caractères")));
    }
    if has_disallowed_text_char(trimmed, multiline) {
        let detail = if multiline {
            "contient un caractère de contrôle ou un caractère invisible"
        } else {
            "doit tenir sur une ligne, sans caractère de contrôle ni caractère invisible"
        };
        return Err(DomainError::invalid_field(field, detail));
    }
    Ok(trimmed.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn controls_and_invisible_marks_are_refused() {
        assert!(has_disallowed_text_char("a\0b", true));
        assert!(has_disallowed_text_char("a\nb", false));
        assert!(!has_disallowed_text_char("a\nb\tc", true));
        assert!(has_disallowed_text_char("a\u{202e}b", true));
        assert!(has_disallowed_text_char("\u{feff}a", false));
        assert!(has_disallowed_text_char("a\u{200b}b", true));
        assert!(!has_disallowed_text_char("e\u{200d}f ह\u{094d}न्दी", false));
    }

    #[test]
    fn lexicon_terms_lose_invisible_marks_and_extra_blanks() {
        assert_eq!(
            clean_lexicon_term("\u{feff}  Ré\u{200b}seau \t de  neurones "),
            "Réseau de neurones"
        );
        assert!(is_usable_lexicon_term("C++"));
        assert!(!is_usable_lexicon_term("---"));
        assert!(!is_usable_lexicon_term(&clean_lexicon_term("\u{200b}\u{feff}")));
    }

    #[test]
    fn names_keep_invisible_marks_but_stay_bounded() {
        assert!(non_empty_name("f", "\u{200e}a\nb".to_owned(), 10).is_ok());
        assert!(non_empty_name("f", "  ".to_owned(), 10).is_err());
        assert!(non_empty_name("f", "abcdef".to_owned(), 3).is_err());
        assert!(non_empty("f", "\u{200e}a".to_owned(), 10).is_err());
    }
}
