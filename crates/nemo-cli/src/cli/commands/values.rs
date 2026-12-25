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
            let mut refused = clap::Error::raw(
                ErrorKind::InvalidValue,
                format!("{}\n", crate::cli::support::error_text(&error)),
            );
            refused.insert(ContextKind::InvalidValue, ContextValue::String(text.to_owned()));
            refused
        })
    }
}

/// Pourcentage entier borné par la règle métier (`1 à 100`, `0 à 100`), pas par le type
/// qui le porte : une valeur refusée nomme l'option, la valeur reçue et les bornes.
#[derive(Clone, Copy)]
pub(crate) struct Percent {
    option: &'static str,
    minimum: u8,
    maximum: u8,
}

impl Percent {
    pub(crate) fn check(self, text: &str) -> Result<u8> {
        let Self { option, minimum, maximum } = self;
        let value = text.trim().parse::<i64>().map_err(|_| {
            anyhow::anyhow!(
                "{option} attend un nombre entier de {minimum} à {maximum}, reçu `{text}`"
            )
        })?;
        match u8::try_from(value) {
            Ok(value) if (minimum..=maximum).contains(&value) => Ok(value),
            _ => anyhow::bail!(
                "{option} doit être compris entre {minimum} et {maximum}, reçu {value}"
            ),
        }
    }
}

impl TypedValueParser for Percent {
    type Value = u8;

    fn parse_ref(
        &self,
        command: &clap::Command,
        _argument: Option<&clap::Arg>,
        value: &OsStr,
    ) -> Result<u8, clap::Error> {
        let Some(text) = value.to_str() else {
            return Err(clap::Error::new(ErrorKind::InvalidUtf8).with_cmd(command));
        };
        self.check(text).map_err(|error| {
            let mut refused = clap::Error::raw(
                ErrorKind::InvalidValue,
                format!("{}\n", crate::cli::support::error_text(&error)),
            );
            refused.insert(ContextKind::InvalidValue, ContextValue::String(text.to_owned()));
            refused
        })
    }
}

/// `--context-utilization-percent` : 1 à 100.
pub(crate) fn context_utilization_percent() -> Percent {
    Percent { option: "--context-utilization-percent", minimum: 1, maximum: 100 }
}

/// `--output-utilization-percent` : 1 à 100.
pub(crate) fn output_utilization_percent() -> Percent {
    Percent { option: "--output-utilization-percent", minimum: 1, maximum: 100 }
}

/// `--max-estimation-error-percent` : 0 à 100.
pub(crate) fn max_estimation_error_percent() -> Percent {
    Percent { option: "--max-estimation-error-percent", minimum: 0, maximum: 100 }
}

/// `--uncertainty-percent` : 0 à 100.
pub(crate) fn uncertainty_percent() -> Percent {
    Percent { option: "--uncertainty-percent", minimum: 0, maximum: 100 }
}

/// `--jitter-percent` : 0 à 50.
pub(crate) fn jitter_percent() -> Percent {
    Percent { option: "--jitter-percent", minimum: 0, maximum: 50 }
}

/// Nombre décimal borné d'une option : la virgule et le point sont acceptés (`0,5` comme `0.5`) ;
/// une valeur refusée nomme l'option, la valeur reçue et les bornes.
#[derive(Clone, Copy)]
pub(crate) struct DecimalOption {
    option: &'static str,
    minimum: f64,
    maximum: f64,
}

impl DecimalOption {
    pub(crate) fn check(self, text: &str) -> Result<f64> {
        let Self { option, minimum, maximum } = self;
        let value = nemo_config::parse_decimal(text).ok_or_else(|| {
            anyhow::anyhow!(
                "{option} attend un nombre de {minimum} à {maximum} (virgule ou point décimal, par exemple 0,5), reçu `{text}`"
            )
        })?;
        if !(minimum..=maximum).contains(&value) {
            anyhow::bail!("{option} doit être compris entre {minimum} et {maximum}, reçu `{text}`");
        }
        Ok(value)
    }
}

impl TypedValueParser for DecimalOption {
    type Value = f32;

    fn parse_ref(
        &self,
        command: &clap::Command,
        _argument: Option<&clap::Arg>,
        value: &OsStr,
    ) -> Result<f32, clap::Error> {
        let Some(text) = value.to_str() else {
            return Err(clap::Error::new(ErrorKind::InvalidUtf8).with_cmd(command));
        };
        self.check(text).map(|number| number as f32).map_err(|error| {
            let mut refused = clap::Error::raw(
                ErrorKind::InvalidValue,
                format!("{}\n", crate::cli::support::error_text(&error)),
            );
            refused.insert(ContextKind::InvalidValue, ContextValue::String(text.to_owned()));
            refused
        })
    }
}

/// Prix d'un million de tokens : même analyseur décimal que [`DecimalOption`], en `f64` pour ne
/// pas arrondir un tarif (`0,15` reste `0,15`).
#[derive(Clone, Copy)]
pub(crate) struct PriceOption(DecimalOption);

impl TypedValueParser for PriceOption {
    type Value = f64;

    fn parse_ref(
        &self,
        command: &clap::Command,
        _argument: Option<&clap::Arg>,
        value: &OsStr,
    ) -> Result<f64, clap::Error> {
        let Some(text) = value.to_str() else {
            return Err(clap::Error::new(ErrorKind::InvalidUtf8).with_cmd(command));
        };
        self.0.check(text).map_err(|error| {
            let mut refused = clap::Error::raw(
                ErrorKind::InvalidValue,
                format!("{}\n", crate::cli::support::error_text(&error)),
            );
            refused.insert(ContextKind::InvalidValue, ContextValue::String(text.to_owned()));
            refused
        })
    }
}

/// `--input-per-million` : 0 à 1 000 000 000 (devise du tarif).
pub(crate) fn input_price_per_million() -> PriceOption {
    PriceOption(DecimalOption {
        option: "--input-per-million",
        minimum: 0.0,
        maximum: 1_000_000_000.0,
    })
}

/// `--output-per-million` : 0 à 1 000 000 000 (devise du tarif).
pub(crate) fn output_price_per_million() -> PriceOption {
    PriceOption(DecimalOption {
        option: "--output-per-million",
        minimum: 0.0,
        maximum: 1_000_000_000.0,
    })
}

/// `--temperature` : 0 à 2.
pub(crate) fn temperature() -> DecimalOption {
    DecimalOption { option: "--temperature", minimum: 0.0, maximum: 2.0 }
}

/// Date civile au format AAAA-MM-JJ ; une saisie refusée dit le format attendu et, pour
/// une date qui n'existe pas au calendrier, le dit aussi.
#[derive(Clone, Copy)]
pub(crate) struct IsoDate;

impl IsoDate {
    pub(crate) fn parse(text: &str) -> Result<chrono::NaiveDate> {
        let shaped = text.len() == 10
            && text.char_indices().all(|(index, character)| match index {
                4 | 7 => character == '-',
                _ => character.is_ascii_digit(),
            });
        if !shaped {
            anyhow::bail!("date invalide `{text}` : écris-la AAAA-MM-JJ, par exemple 2026-12-22");
        }
        chrono::NaiveDate::parse_from_str(text, "%Y-%m-%d").map_err(|_| {
            anyhow::anyhow!(
                "date invalide `{text}` : ce jour n'existe pas au calendrier ; écris-la \
                 AAAA-MM-JJ, par exemple 2026-12-22"
            )
        })
    }
}

impl TypedValueParser for IsoDate {
    type Value = chrono::NaiveDate;

    fn parse_ref(
        &self,
        command: &clap::Command,
        _argument: Option<&clap::Arg>,
        value: &OsStr,
    ) -> Result<chrono::NaiveDate, clap::Error> {
        let Some(text) = value.to_str() else {
            return Err(clap::Error::new(ErrorKind::InvalidUtf8).with_cmd(command));
        };
        Self::parse(text).map_err(|error| {
            let mut refused = clap::Error::raw(
                ErrorKind::InvalidValue,
                format!("{}\n", crate::cli::support::error_text(&error)),
            );
            refused.insert(ContextKind::InvalidValue, ContextValue::String(text.to_owned()));
            refused
        })
    }
}

/// Type de relation entre deux notions : related_to, prerequisite_of, part_of ou
/// contrasts_with.
pub(crate) fn topic_relation_kind() -> Checked {
    Checked(|value| {
        value.parse::<nemo_domain::TopicRelationKind>().map(drop).map_err(anyhow::Error::from)
    })
}

/// État d'une suggestion de notion : pending, accepted ou rejected.
pub(crate) fn topic_suggestion_state() -> Checked {
    Checked(|value| {
        value.parse::<nemo_domain::TopicSuggestionState>().map(drop).map_err(anyhow::Error::from)
    })
}

/// État d'une question : draft, active, disabled ou archived.
pub(crate) fn question_state() -> Checked {
    Checked(|value| {
        value.parse::<nemo_domain::QuestionState>().map(drop).map_err(anyhow::Error::from)
    })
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
            (
                &["nemo", "topics", "relate", "A", "B", "--kind", "PartOf"],
                "valeurs possibles : related_to, prerequisite_of, part_of, contrasts_with",
            ),
            (
                &["nemo", "topics", "suggestions", "--state", "done"],
                "valeurs possibles : pending, accepted, rejected",
            ),
            (&["nemo", "questions", "list", "--state", "done"], "état de la question invalide"),
            (&["nemo", "session", "new", "--date", "22/12/2026"], "écris-la AAAA-MM-JJ"),
            (&["nemo", "session", "new", "--date", "2025-02-29"], "n'existe pas au calendrier"),
            (&["nemo", "year", "new", "X", "--start", "demain"], "par exemple 2026-12-22"),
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
            &["nemo", "questions", "list", "--state", "active"],
        ] {
            assert!(Cli::try_parse_from(arguments).is_ok(), "{arguments:?}");
        }
    }
}

#[cfg(test)]
mod percent_tests {
    use super::*;

    fn refusal(parser: Percent, text: &str) -> Result<String> {
        match parser.check(text) {
            Ok(value) => anyhow::bail!("`{text}` accepté comme {value}"),
            Err(error) => Ok(error.to_string()),
        }
    }

    #[test]
    fn a_refused_percentage_names_the_option_the_value_and_the_business_bounds() -> Result<()> {
        let message = refusal(context_utilization_percent(), "150")?;
        assert_eq!(
            message,
            "--context-utilization-percent doit être compris entre 1 et 100, reçu 150"
        );
        let message = refusal(context_utilization_percent(), "300")?;
        assert!(message.contains("entre 1 et 100, reçu 300"), "{message}");
        let message = refusal(output_utilization_percent(), "0")?;
        assert!(message.contains("--output-utilization-percent"), "{message}");
        assert_eq!(max_estimation_error_percent().check("0")?, 0);
        assert!(refusal(uncertainty_percent(), "abc")?.contains("`abc`"));
        assert_eq!(context_utilization_percent().check("100")?, 100);
        let message = refusal(jitter_percent(), "300")?;
        assert_eq!(message, "--jitter-percent doit être compris entre 0 et 50, reçu 300");
        assert!(refusal(jitter_percent(), "51")?.contains("entre 0 et 50, reçu 51"));
        assert_eq!(jitter_percent().check("50")?, 50);
        Ok(())
    }
}

#[cfg(test)]
mod decimal_option_tests {
    use super::*;

    #[test]
    fn the_temperature_accepts_the_decimal_comma_and_the_point() -> Result<()> {
        assert!((temperature().check("0,5")? - 0.5).abs() < f64::EPSILON);
        assert!((temperature().check("1.5")? - 1.5).abs() < f64::EPSILON);
        assert!((temperature().check("2")? - 2.0).abs() < f64::EPSILON);
        Ok(())
    }

    #[test]
    fn a_refused_temperature_says_how_to_write_it_in_french() {
        for text in ["abc", "1,5,5", "1,000.5", "inf", ""] {
            let message = temperature().check(text).err().map(|error| error.to_string());
            let message = message.unwrap_or_default();
            assert!(
                message.starts_with("--temperature attend un nombre de 0 à 2")
                    && message.contains("virgule ou point décimal"),
                "{text} : {message}"
            );
        }
        let message =
            temperature().check("2,5").err().map(|error| error.to_string()).unwrap_or_default();
        assert_eq!(message, "--temperature doit être compris entre 0 et 2, reçu `2,5`");
    }
}
