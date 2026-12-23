//! Erreurs de lecture TOML en français, sur une ligne, avec leur position.
//!
//! Le texte du crate `toml` est en anglais et s'étend sur plusieurs lignes (extrait
//! de la source, repère). Chaque lecteur de fichier TOML de Nemo passe par
//! [`describe_toml_error`] pour donner la même forme : la ligne, la colonne et la
//! cause.

use std::fmt;

/// Ce qui ne va pas dans un texte TOML : la position quand elle est connue, puis la
/// cause en français.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TomlIssue {
    position: Option<(usize, usize)>,
    cause: String,
}

impl TomlIssue {
    /// Ligne et colonne (à partir de 1) du défaut, quand l'analyseur les connaît.
    #[must_use]
    pub const fn position(&self) -> Option<(usize, usize)> {
        self.position
    }

    /// La cause, en une phrase sans majuscule ni point final.
    #[must_use]
    pub fn cause(&self) -> &str {
        &self.cause
    }
}

impl fmt::Display for TomlIssue {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.position {
            Some((line, column)) => {
                write!(formatter, "ligne {line}, colonne {column} : {}", self.cause)
            }
            None => formatter.write_str(&self.cause),
        }
    }
}

/// Traduit une erreur du lecteur TOML. `text` est le texte lu, qui sert à trouver la
/// ligne et la colonne ; une erreur sans position (valeur déjà analysée, convertie
/// ensuite en structure) n'a que sa cause.
#[must_use]
pub fn describe_toml_error(text: &str, error: &toml::de::Error) -> TomlIssue {
    TomlIssue {
        position: error.span().map(|span| position_of(text, span.start)),
        cause: translate_cause(error.message()),
    }
}

fn translate_cause(message: &str) -> String {
    let field = |prefix: &str| {
        message.strip_prefix(prefix).and_then(|rest| rest.split('`').next()).map(str::to_owned)
    };
    if let Some(field) = field("missing field `") {
        format!("le champ `{field}` est absent")
    } else if let Some(field) = field("unknown field `") {
        format!("le champ `{field}` est inconnu")
    } else if message.starts_with("duplicate key") {
        "une clé est écrite deux fois".to_owned()
    } else if message.starts_with("unknown variant") {
        "une valeur n'est pas parmi celles permises".to_owned()
    } else if message.contains("invalid type") || message.contains("invalid value") {
        "une valeur n'a pas le bon type".to_owned()
    } else if message.contains("invalid characters") || message.contains("datetime") {
        "une date ou une heure est invalide (attendu : AAAA-MM-JJTHH:MM:SSZ)".to_owned()
    } else if message.contains("out of range") {
        "un nombre est hors des limites".to_owned()
    } else {
        "syntaxe TOML invalide".to_owned()
    }
}

/// Ligne et colonne (à partir de 1) d'un décalage en octets.
fn position_of(text: &str, offset: usize) -> (usize, usize) {
    let end = offset.min(text.len());
    let before = text.get(..end).unwrap_or_default();
    let line = before.matches('\n').count() + 1;
    let column = before.rsplit('\n').next().map_or(0, |last| last.chars().count()) + 1;
    (line, column)
}

#[cfg(test)]
mod tests {
    use super::describe_toml_error;

    #[derive(Debug, serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    #[allow(dead_code)]
    struct Sample {
        name: String,
        count: Option<u32>,
    }

    fn issue(text: &str) -> String {
        let error = toml::from_str::<Sample>(text).err();
        error.map_or_else(String::new, |error| describe_toml_error(text, &error).to_string())
    }

    #[test]
    fn each_kind_of_defect_is_one_french_line_with_its_position() {
        assert_eq!(issue("count = 1\n"), "ligne 1, colonne 1 : le champ `name` est absent");
        assert_eq!(
            issue("name = \"a\"\nextra = 1\n"),
            "ligne 2, colonne 1 : le champ `extra` est inconnu"
        );
        assert_eq!(
            issue("name = \"a\"\ncount = \"x\"\n"),
            "ligne 2, colonne 9 : une valeur n'a pas le bon type"
        );
        assert_eq!(
            issue("name = \"a\"\nname = \"b\"\n"),
            "ligne 2, colonne 1 : une clé est écrite deux fois"
        );
        let syntax = issue("name = \n");
        assert!(syntax.ends_with("syntaxe TOML invalide"), "{syntax}");
        for text in ["count = 1\n", "name = \"a\"\nextra = [\n", "name = \"é\"\ncount = -3\n"] {
            let line = issue(text);
            assert!(!line.contains('\n') && !line.contains("expected"), "{line}");
        }
    }
}
