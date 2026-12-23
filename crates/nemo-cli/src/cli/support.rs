//! Aides transverses du CLI : émission des résultats, choix du fournisseur IA, progression
//! des opérations longues et détection des terminaux.
use super::*;

mod ai_failure;
mod ai_route;
mod emit;
mod error_text;
mod progress;

pub(crate) use ai_failure::*;
pub(crate) use ai_route::*;
pub(crate) use emit::*;
pub(crate) use error_text::{error_text, typed_error_text};
pub(crate) use progress::*;

/// Vrai quand la sortie d'erreur est un terminal capable de réécrire une ligne (donc pas
/// `TERM=dumb`) : la progression se met alors à jour sur place.
pub(crate) fn stderr_is_tty() -> bool {
    super::output::stderr_cursor_control()
}

/// Vrai quand l'entrée et la sortie standard sont toutes deux des terminaux.
pub(crate) fn stdin_and_stdout_are_ttys() -> bool {
    io::stdin().is_terminal() && io::stdout().is_terminal()
}

/// Sortie standard des outils lancés par `nemo deps tools install` (apt, brew,
/// cmake…) : redirigée vers la sortie d'erreur, pour que la sortie standard de
/// Nemo ne contienne que son résultat, JSON compris.
pub(crate) fn tool_output() -> std::process::Stdio {
    std::process::Stdio::from(std::io::stderr())
}

#[cfg(test)]
mod support_contract_tests {
    use super::presentation_from_data;
    use nemo_core::{JsonRenderer, PresentationRenderer};
    use serde::Serialize;

    #[derive(Serialize)]
    struct ExampleRecord {
        id: String,
        name: String,
    }

    #[test]
    fn presentation_from_data_accepts_unsized_slice_payloads()
    -> Result<(), Box<dyn std::error::Error>> {
        let records = [
            ExampleRecord {
                id: "01a21523-6a0e-7249-85e6-a9c5b181699d".to_owned(),
                name: "Cours A".to_owned(),
            },
            ExampleRecord {
                id: "01a21523-6a0e-7249-85e6-a9c5b181699e".to_owned(),
                name: "Cours B".to_owned(),
            },
        ];
        let model = presentation_from_data("Cours", records.as_slice())?;
        let rendered = PresentationRenderer::render(&JsonRenderer::new(true), &model)?;
        let value: serde_json::Value = serde_json::from_str(&rendered)?;

        assert_eq!(value["data"].as_array().map(Vec::len), Some(2));
        assert_eq!(value["data"][0]["name"], "Cours A");
        assert_eq!(value["data"][1]["name"], "Cours B");
        assert!(value.get("sections").is_some());
        Ok(())
    }

    #[test]
    fn presentation_from_data_exposes_the_data_envelope_and_short_reference()
    -> Result<(), Box<dyn std::error::Error>> {
        let record = ExampleRecord {
            id: "01a21523-6a0e-7249-85e6-a9c5b181699d".to_owned(),
            name: "Cours de démonstration".to_owned(),
        };
        let model = presentation_from_data("Cours", &record)?;
        let rendered = PresentationRenderer::render(&JsonRenderer::new(true), &model)?;
        let value: serde_json::Value = serde_json::from_str(&rendered)?;

        assert_eq!(value["data"]["name"], "Cours de démonstration");
        assert_eq!(value["data"]["id"], "01a21523-6a0e-7249-85e6-a9c5b181699d");
        assert_eq!(value["data"]["ref"], "01a2a9c5b181699d");
        assert!(value.get("sections").is_some());
        Ok(())
    }
}
