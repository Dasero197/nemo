//! Texte d'une erreur pour l'humain : la chaîne des causes, sans répétition.

/// Message d'une erreur avec ses causes, séparées par « : ».
///
/// Beaucoup d'erreurs (`thiserror`) recopient déjà le texte de leur cause dans leur propre
/// message, et les erreurs système répètent leur description d'un niveau à l'autre
/// (« file is not a database », puis « Error code 26: file is not a database »). Une cause
/// n'est ajoutée que si elle apporte du texte nouveau : elle est omise quand un message déjà
/// écrit la contient, ou quand sa partie après le premier « : » termine un message déjà écrit.
///
/// Le texte anglais d'une erreur du système (« No such file or directory (os error 2) ») est
/// remplacé par sa cause en français, où que les messages l'aient recopié.
pub(crate) fn error_text(error: &anyhow::Error) -> String {
    join_causes(error.chain().map(ToString::to_string))
}

/// Comme [`error_text`], pour une erreur qui n'est pas encore une `anyhow::Error`.
pub(crate) fn typed_error_text(error: &(dyn std::error::Error + 'static)) -> String {
    join_causes(std::iter::successors(Some(error), |cause| cause.source()).map(ToString::to_string))
}

fn join_causes(causes: impl Iterator<Item = String>) -> String {
    let mut parts: Vec<String> = Vec::new();
    for text in causes {
        if text.is_empty() || is_already_said(&parts, &text) {
            continue;
        }
        parts.push(text);
    }
    nemo_fs::localize_os_errors(&parts.join(": "))
}

fn is_already_said(parts: &[String], text: &str) -> bool {
    if parts.iter().any(|part| part.contains(text)) {
        return true;
    }
    text.split_once(": ")
        .is_some_and(|(_, tail)| !tail.is_empty() && parts.iter().any(|part| part.ends_with(tail)))
}

#[cfg(test)]
mod tests {
    use super::error_text;
    use anyhow::{Context, anyhow};

    #[derive(Debug)]
    struct Layer {
        text: &'static str,
        source: Option<Box<Layer>>,
    }

    impl std::fmt::Display for Layer {
        fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter.write_str(self.text)
        }
    }

    impl std::error::Error for Layer {
        fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
            self.source.as_deref().map(|layer| layer as &(dyn std::error::Error + 'static))
        }
    }

    fn sqlite_error() -> anyhow::Error {
        anyhow::Error::new(Layer {
            text: "SQLite : file is not a database",
            source: Some(Box::new(Layer {
                text: "file is not a database",
                source: Some(Box::new(Layer {
                    text: "Error code 26: file is not a database",
                    source: None,
                })),
            })),
        })
    }

    #[test]
    fn a_cause_copied_into_the_message_is_written_once() {
        let error = sqlite_error();
        assert_eq!(error_text(&error), "SQLite : file is not a database");
    }

    #[test]
    fn io_causes_repeated_by_the_wrapper_are_written_once() {
        let io = std::io::Error::from_raw_os_error(2);
        let text = io.to_string();
        let error = anyhow::Error::new(io).context(format!("erreur de fichier `x` : {text}"));
        assert_eq!(error_text(&error), "erreur de fichier `x` : introuvable");
        assert!(!text.is_empty());
    }

    #[test]
    fn system_texts_are_written_in_french_wherever_a_message_copied_them() {
        for code in [2, 13, 20, 28, 112] {
            let io = std::io::Error::from_raw_os_error(code);
            let copied = format!("ouverture du vault `x`: système de fichiers (`x`): {io}");
            let error = anyhow::Error::new(io).context(copied);
            let text = error_text(&error);
            assert!(!text.contains("os error"), "{code} : {text}");
            assert!(text.starts_with("ouverture du vault `x`: système de fichiers (`x`): "));
        }
        let missing = std::io::Error::from_raw_os_error(2);
        assert!(error_text(&anyhow!("a: {missing}")).ends_with(": introuvable"));
    }

    #[test]
    fn distinct_causes_are_all_kept_in_order() {
        let error = anyhow!("racine").context("milieu").context("haut");
        assert_eq!(error_text(&error), "haut: milieu: racine");
        let plain: anyhow::Result<()> = Err(anyhow!("a"));
        let wrapped = plain.context("b").err().map(|error| error_text(&error));
        assert_eq!(wrapped.as_deref(), Some("b: a"));
    }
}
