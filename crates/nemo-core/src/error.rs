use nemo_domain::DomainError;
use thiserror::Error;

/// Erreur normalisée exposée par les ports applicatifs.
#[derive(Debug, Error)]
pub enum CoreError {
    #[error(transparent)]
    Domain(#[from] DomainError),
    #[error("{entity} introuvable : {reference}")]
    NotFound { entity: &'static str, reference: String },
    #[error("{}", ambiguity_message(reference, matches))]
    AmbiguousReference { reference: String, matches: Vec<String> },
    #[error("conflit : {0}")]
    Conflict(String),
    #[error("erreur de persistance : {0}")]
    Persistence(String),
    #[error("composant externe `{component}` pendant `{operation}` : {message}")]
    External { component: &'static str, operation: &'static str, message: String },
}

/// Résultat normalisé des ports.
pub type CoreResult<T> = Result<T, CoreError>;

/// Référence nommée par l'erreur d'ambiguïté quand le cours vient du contexte.
pub const CURRENT_COURSE_REFERENCE: &str = "cours courant";
/// Référence nommée par l'erreur d'ambiguïté quand la séance vient du contexte.
pub const CURRENT_SESSION_REFERENCE: &str = "séance dans le contexte courant";

/// Message d'une référence ambiguë : un candidat par ligne, puis la commande ou
/// l'option qui lève l'ambiguïté selon l'origine de la référence.
fn ambiguity_message(reference: &str, matches: &[String]) -> String {
    let candidates =
        matches.iter().map(|candidate| format!("\n  - {candidate}")).collect::<String>();
    let fix = match reference {
        CURRENT_COURSE_REFERENCE => {
            "choisis le cours avec `nemo context use <cours>` ou passe `--course <réf>`"
        }
        CURRENT_SESSION_REFERENCE => {
            "choisis la séance avec `nemo context use <séance>` ou passe `--session <réf>`"
        }
        _ => "reprends la référence courte d'un des candidats, ou allonge la référence saisie",
    };
    format!("référence ambiguë `{reference}` ; candidats :{candidates}\n{fix}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_ambiguous_context_course_lists_candidates_and_names_the_fix() {
        let message = CoreError::AmbiguousReference {
            reference: CURRENT_COURSE_REFERENCE.to_owned(),
            matches: vec!["Algèbre (01a2)".to_owned(), "Analyse (01a3)".to_owned()],
        }
        .to_string();
        assert!(message.contains("\n  - Algèbre (01a2)\n  - Analyse (01a3)\n"), "{message}");
        assert!(message.contains("nemo context use <cours>"), "{message}");
        assert!(message.contains("--course <réf>"), "{message}");
        assert!(!message.contains('"') && !message.contains('['), "{message}");
    }

    #[test]
    fn an_ambiguous_explicit_reference_points_to_the_short_reference() {
        let message = CoreError::AmbiguousReference {
            reference: "01a2".to_owned(),
            matches: vec!["a".to_owned(), "b".to_owned()],
        }
        .to_string();
        assert!(message.contains("référence courte d'un des candidats"), "{message}");
    }
}
