//! Valeurs d'arguments que le parseur vérifie : un outil, un modèle ou un moteur
//! ASR, un type de fournisseur ou une capacité inconnus sont refusés avant toute
//! action, avec le message du domaine.
//!
//! Le parseur applique la règle du dispatch, qui reste la seule : la valeur est
//! gardée telle quelle et relue par la commande. Les commandes que Nemo propose
//! (catalogue des aides, commandes écrites dans le code et la documentation)
//! passent par ce parseur dans leurs tests : une valeur fausse y est visible.

use std::ffi::OsStr;
use std::str::FromStr;

use anyhow::{Context, Result};
use clap::builder::TypedValueParser;
use clap::error::{ContextKind, ContextValue, ErrorKind};
use nemo_ai::ProviderKind;

/// Vérifie une valeur avec une règle du domaine.
#[derive(Clone, Copy)]
pub(crate) struct Checked(fn(&str) -> Result<()>);

impl TypedValueParser for Checked {
    type Value = String;

    fn parse_ref(
        &self,
        command: &clap::Command,
        _argument: Option<&clap::Arg>,
        value: &OsStr,
    ) -> Result<String, clap::Error> {
        let Some(text) = value.to_str() else {
            return Err(clap::Error::new(ErrorKind::InvalidUtf8).with_cmd(command));
        };
        (self.0)(text).map(|()| text.to_owned()).map_err(|error| {
            // Le message du domaine, en français ; la valeur refusée reste lisible
            // par les tests qui distinguent une valeur d'exemple d'une vraie erreur.
            let mut refused = clap::Error::raw(ErrorKind::InvalidValue, format!("{error:#}\n"));
            refused.insert(ContextKind::InvalidValue, ContextValue::String(text.to_owned()));
            refused
        })
    }
}

/// Outil du catalogue de `nemo deps tools`.
pub(crate) fn tool() -> Checked {
    Checked(|value| crate::cli::dependency_commands::parse_tool(value).map(drop))
}

/// Moteur ASR : faster-whisper, whisper.cpp ou remote.
pub(crate) fn asr_engine() -> Checked {
    Checked(|value| crate::cli::parse_asr_engine(value).map(drop))
}

/// Modèle ASR logique : tiny, base, small, medium ou large-v3.
pub(crate) fn asr_model() -> Checked {
    Checked(|value| crate::cli::parse_asr_model(value).map(drop))
}

/// Modèle ASR logique, ou artefact partagé par les modèles d'un moteur
/// (`silero-vad`).
pub(crate) fn asr_artifact() -> Checked {
    Checked(|value| crate::cli::parse_asr_artifact(value).map(drop))
}

/// Type de fournisseur IA, alias compris.
pub(crate) fn provider_kind() -> Checked {
    Checked(|value| parse_provider_kind(value).map(drop))
}

/// Capacité IA : text_generation, decision, transcription ou embeddings.
pub(crate) fn capability() -> Checked {
    Checked(|value| crate::cli::parse_capability(value).map(drop))
}

/// Type de fournisseur IA, alias compris (`google`, `claude`, `llama.cpp`…).
pub(crate) fn parse_provider_kind(value: &str) -> Result<ProviderKind> {
    ProviderKind::from_str(value).context("type de fournisseur invalide")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::Cli;
    use clap::Parser;

    fn refused(arguments: &[&str]) -> clap::Error {
        match Cli::try_parse_from(arguments) {
            Ok(_) => panic!("{arguments:?} aurait dû être refusée"),
            Err(error) => error,
        }
    }

    #[test]
    fn an_unknown_value_is_refused_with_the_domain_message() {
        for (arguments, message) in [
            (&["nemo", "deps", "tools", "install", "typstt"][..], "ressource inconnue"),
            (&["nemo", "config", "asr", "engine", "set", "whisper"], "moteur ASR invalide"),
            (&["nemo", "deps", "asr-models", "download", "huge"], "artefact ASR invalide"),
            (&["nemo", "config", "asr", "local", "set-model", "silero-vad"], "modèle ASR invalide"),
            (
                &["nemo", "config", "providers", "connections", "add", "x", "--kind", "openia"],
                "type de fournisseur invalide",
            ),
            (&["nemo", "config", "providers", "defaults", "clear", "chat"], "capacité `chat`"),
        ] {
            let error = refused(arguments);
            assert_eq!(error.kind(), ErrorKind::InvalidValue, "{arguments:?}");
            assert!(error.to_string().contains(message), "{arguments:?} : {error}");
            let value = arguments.last().copied().unwrap_or_default();
            assert!(
                error.context().any(|(kind, context)| kind == ContextKind::InvalidValue
                    && matches!(context, ContextValue::String(text) if text == value)),
                "{arguments:?} : valeur refusée absente du contexte"
            );
        }
    }

    #[test]
    fn known_values_and_aliases_pass() {
        for arguments in [
            &["nemo", "deps", "tools", "install", "typst", "tesseract"][..],
            &["nemo", "config", "asr", "engine", "set", "whisper.cpp"],
            &["nemo", "deps", "asr-models", "download", "large-v3", "--engine", "faster-whisper"],
            &["nemo", "deps", "asr-models", "remove", "silero-vad"],
            &["nemo", "config", "providers", "connections", "add", "g", "--kind", "google"],
            &["nemo", "config", "providers", "defaults", "clear", "text-generation"],
        ] {
            assert!(Cli::try_parse_from(arguments).is_ok(), "{arguments:?}");
        }
    }
}
