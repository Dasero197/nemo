//! Règles communes sur les caractères invisibles ou de contrôle des textes saisis.

use crate::DomainError;

pub use nemo_search::{is_invisible_format, is_joiner_or_selector, is_without_glyph};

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

/// Texte produit par un modèle, débarrassé des caractères invisibles ([`is_invisible_format`]).
/// Règle unique des contrats IA : un trait d'union conditionnel copié d'un PDF ne fait pas
/// perdre une réponse déjà payée, alors que la saisie d'un utilisateur reste refusée par
/// [`has_disallowed_text_char`]. Les caractères de contrôle ne sont pas touchés : ils restent
/// refusés par la validation.
#[must_use]
pub fn strip_invisible_format(value: &str) -> String {
    value.chars().filter(|character| !is_invisible_format(*character)).collect()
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

/// Clé de dédoublonnage d'un terme de lexique : formes de compatibilité Unicode remplacées
/// (`ﬂux`, `Ｆlux` donnent `flux`), puis minuscules. Les accents sont conservés : ils
/// changent l'orthographe voulue (`Hélène` n'est pas `Helene`), contrairement à la
/// comparaison des noms ([`nemo_search::same_term`]). Une règle pour tous les chemins qui
/// lisent un lexique (fichier, options de transcription, transcript approuvé, Digest).
#[must_use]
pub fn lexicon_key(term: &str) -> String {
    use unicode_normalization::UnicodeNormalization as _;
    term.nfkc().flat_map(char::to_lowercase).collect()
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
    if trimmed.chars().all(|character| is_without_glyph(character) || character.is_whitespace()) {
        return Err(DomainError::invalid_field(
            field,
            "ne contient aucun caractère visible (que des caractères invisibles)",
        ));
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
    fn the_lexicon_key_folds_compatibility_forms_but_keeps_accents() {
        assert_eq!(lexicon_key("ﬂux"), lexicon_key("Ｆlux"));
        assert_eq!(lexicon_key("ﬂux"), "flux");
        assert_eq!(lexicon_key("Hélène"), "hélène");
        assert_ne!(lexicon_key("Hélène"), lexicon_key("Helene"));
    }

    #[test]
    fn model_text_loses_invisible_marks_but_keeps_joiners_and_controls() {
        assert_eq!(strip_invisible_format("co\u{ad}ur\u{2060}s\u{e0041}"), "cours");
        assert_eq!(strip_invisible_format("❤\u{fe0f} a\u{200c}b"), "❤\u{fe0f} a\u{200c}b");
        assert!(has_disallowed_text_char(&strip_invisible_format("a\u{1b}b"), false));
    }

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
    fn every_invisible_character_that_hides_a_difference_is_refused() {
        for code in [
            0x00ad_u32, 0x034f, 0x115f, 0x1160, 0x17b4, 0x17b5, 0x180e, 0x206a, 0x2800, 0x3164,
            0xffa0, 0xfff9, 0xe0041,
        ] {
            let name = format!("Cours{}X", char::from_u32(code).unwrap_or('?'));
            assert!(has_disallowed_text_char(&name, false), "U+{code:04X}");
            assert!(non_empty("f", name, 50).is_err(), "U+{code:04X}");
        }
        // Les liants et sélecteurs de variante des émojis et des écritures restent permis.
        assert!(!has_disallowed_text_char("❤\u{fe0f} a\u{200c}b", false));
        // Variantes d'idéogrammes et sélecteurs mongols : texte japonais ou mongol valide.
        assert!(!has_disallowed_text_char("葛\u{e0100}城 ᠠ\u{180b}", false));
        assert!(non_empty("f", "葛\u{e0100}城".to_owned(), 50).is_ok());
        // Un nom fait seulement de liants ou de sélecteurs n'affiche rien : refusé.
        for blank in ["\u{200d}", "\u{fe0f}", "\u{200c} \u{200d}"] {
            assert!(non_empty("f", blank.to_owned(), 50).is_err(), "{blank:?}");
        }
        assert!(non_empty("f", "❤\u{fe0f}".to_owned(), 50).is_ok());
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
