//! Commandes déplacées. L'ancienne forme reste reconnue, cachée de l'aide et
//! de `nemo discover`, et échoue en nommant la commande qui la remplace.
//!
//! [`Moved`] est l'unique table des déplacements : le routage ([`of`]), ses
//! tests et la vérification des commandes écrites (`command_scan_tests.rs`), qui
//! refuse une ancienne forme présentée comme actuelle, la lisent.

use super::commands::{
    AsrConfigCommand, AsrLocalCommand, Command, ConfigCommand, CourseCommand, DepsCommand,
};

/// Un déplacement : l'ancien chemin de commande et celui qui le remplace.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Moved {
    DepsInstall,
    DepsRemove,
    DepsUpgrade,
    Pdf,
    CourseTranscriptionProfileSet,
    CourseTranscriptionProfileReset,
    /// Le choix du modèle reste dans la configuration…
    AsrLocalModelSetDefault,
    /// … les téléchargements passent dans `nemo deps asr-models`.
    AsrLocalModel,
}

impl Moved {
    #[cfg(test)]
    pub(crate) const ALL: [Self; 8] = [
        Self::DepsInstall,
        Self::DepsRemove,
        Self::DepsUpgrade,
        Self::Pdf,
        Self::CourseTranscriptionProfileSet,
        Self::CourseTranscriptionProfileReset,
        Self::AsrLocalModelSetDefault,
        Self::AsrLocalModel,
    ];

    /// Chemin de l'ancienne forme, sans `nemo`.
    pub(crate) fn old_path(self) -> &'static [&'static str] {
        match self {
            Self::DepsInstall => &["deps", "install"],
            Self::DepsRemove => &["deps", "remove"],
            Self::DepsUpgrade => &["deps", "upgrade"],
            Self::Pdf => &["pdf", "theme"],
            Self::CourseTranscriptionProfileSet => &["course", "transcription-profile-set"],
            Self::CourseTranscriptionProfileReset => &["course", "transcription-profile-reset"],
            Self::AsrLocalModelSetDefault => &["config", "asr", "local", "model", "set-default"],
            Self::AsrLocalModel => &["config", "asr", "local", "model"],
        }
    }

    /// Chemin de la commande qui la remplace, sans `nemo`.
    pub(crate) fn new_path(self) -> &'static [&'static str] {
        match self {
            Self::DepsInstall => &["deps", "tools", "install"],
            Self::DepsRemove => &["deps", "tools", "remove"],
            Self::DepsUpgrade => &["deps", "tools", "upgrade"],
            Self::Pdf => &["config", "pdf", "theme"],
            Self::CourseTranscriptionProfileSet => &["config", "asr", "course-profile", "set"],
            Self::CourseTranscriptionProfileReset => &["config", "asr", "course-profile", "reset"],
            Self::AsrLocalModelSetDefault => &["config", "asr", "local", "set-model"],
            Self::AsrLocalModel => &["deps", "asr-models"],
        }
    }

    /// Erreur qui nomme la nouvelle commande, arguments reportés.
    pub(crate) fn error(self, args: &[String]) -> anyhow::Error {
        let old = self.old_path().join(" ");
        let replacement = self
            .new_path()
            .iter()
            .map(|word| (*word).to_owned())
            .chain(
                args.iter()
                    .map(|argument| super::shell::hint_argument(argument, "argument").into_owned()),
            )
            .collect::<Vec<_>>()
            .join(" ");
        anyhow::anyhow!("`nemo {old}` a été déplacée : utilise `nemo {replacement}`.")
    }
}

/// L'erreur d'une ancienne forme, `None` pour toute autre commande. Appelée
/// avant toute lecture des réglages ou du vault : une ancienne forme n'a
/// aucun effet.
pub(super) fn of(command: &Command) -> Option<anyhow::Error> {
    let (moved, args) = match command {
        Command::Pdf(moved) => return Some(pdf(&moved.args)),
        Command::Deps(deps) => match &deps.command {
            DepsCommand::Install(moved) => (Moved::DepsInstall, &moved.args),
            DepsCommand::Remove(moved) => (Moved::DepsRemove, &moved.args),
            DepsCommand::Upgrade(moved) => (Moved::DepsUpgrade, &moved.args),
            _ => return None,
        },
        Command::Course { command: CourseCommand::TranscriptionProfileSet(moved) } => {
            (Moved::CourseTranscriptionProfileSet, &moved.args)
        }
        Command::Course { command: CourseCommand::TranscriptionProfileReset(moved) } => {
            (Moved::CourseTranscriptionProfileReset, &moved.args)
        }
        Command::Config {
            command:
                ConfigCommand::Asr {
                    command: AsrConfigCommand::Local { command: AsrLocalCommand::Model(moved) },
                },
        } => return Some(asr_model(&moved.args)),
        _ => return None,
    };
    Some(moved.error(args))
}

/// `nemo pdf …` : seul `theme` a été déplacé ; l'extraction et la construction
/// sont des commandes de premier niveau et le reste n'a jamais existé.
pub(super) fn pdf(args: &[String]) -> anyhow::Error {
    match args.split_first() {
        Some((subcommand, rest)) if subcommand == "theme" => Moved::Pdf.error(rest),
        _ => anyhow::anyhow!(
            "`nemo pdf` n'existe plus : les thèmes PDF se gèrent avec `nemo config pdf theme`, un PDF se construit avec `nemo build` et se lit avec `nemo extract`."
        ),
    }
}

/// `nemo config asr local model …` : `set-default` choisit le modèle, le reste
/// le télécharge ou le gère.
pub(super) fn asr_model(args: &[String]) -> anyhow::Error {
    match args.split_first() {
        Some((subcommand, rest)) if subcommand == "set-default" => {
            Moved::AsrLocalModelSetDefault.error(rest)
        }
        _ => Moved::AsrLocalModel.error(args),
    }
}

#[cfg(test)]
mod tests {
    use clap::{CommandFactory, Parser};

    use super::super::Cli;
    use super::*;

    fn strings(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_owned()).collect()
    }

    #[test]
    fn the_error_names_the_new_command_with_the_given_arguments() {
        assert_eq!(
            Moved::DepsInstall.error(&strings(&["--needed"])).to_string(),
            "`nemo deps install` a été déplacée : utilise `nemo deps tools install --needed`."
        );
        assert_eq!(
            Moved::Pdf.error(&strings(&["init", "mon thème"])).to_string(),
            format!(
                "`nemo pdf theme` a été déplacée : utilise `nemo config pdf theme init {}`.",
                super::super::shell::hint_argument("mon thème", "argument")
            )
        );
    }

    #[test]
    fn pdf_only_redirects_the_theme_commands() {
        assert!(
            pdf(&strings(&["theme", "list"])).to_string().contains("`nemo config pdf theme list`")
        );
        for other in ["extract", "build", "n'importe-quoi"] {
            let message = pdf(&strings(&[other, "x.pdf"])).to_string();
            assert!(!message.contains("config pdf extract"), "{message}");
            assert!(!message.contains("config pdf build"), "{message}");
            assert!(message.contains("`nemo build`") && message.contains("`nemo extract`"));
        }
    }

    #[test]
    fn model_commands_split_between_config_and_deps() {
        assert!(
            asr_model(&strings(&["set-default", "small"]))
                .to_string()
                .contains("`nemo config asr local set-model small`")
        );
        assert!(
            asr_model(&strings(&["download", "small", "--engine", "whisper.cpp"]))
                .to_string()
                .contains("`nemo deps asr-models download small --engine whisper.cpp`")
        );
    }

    /// Chaque ancienne forme, telle que l'utilisateur la tape, est routée vers
    /// son propre remplacement.
    #[test]
    fn every_old_form_is_routed_to_its_replacement() {
        for moved in Moved::ALL {
            let arguments = ["nemo"]
                .into_iter()
                .chain(moved.old_path().iter().copied())
                .chain(["valeur", "--option"]);
            let cli = Cli::try_parse_from(arguments)
                .unwrap_or_else(|error| panic!("{moved:?} n'est plus reconnue : {error}"));
            let routed = of(&cli.command).map(|error| error.to_string());
            assert_eq!(
                routed,
                Some(moved.error(&strings(&["valeur", "--option"])).to_string()),
                "{moved:?}"
            );
        }
    }

    /// Chemins des sous-commandes cachées de la CLI.
    fn hidden_paths(command: &clap::Command, path: &mut Vec<String>, found: &mut Vec<Vec<String>>) {
        for subcommand in command.get_subcommands() {
            path.push(subcommand.get_name().to_owned());
            if subcommand.is_hide_set() {
                found.push(path.clone());
            }
            hidden_paths(subcommand, path, found);
            path.pop();
        }
    }

    /// Les sous-commandes cachées sont exactement les anciennes formes, et
    /// chaque remplacement est une commande visible.
    #[test]
    fn the_table_matches_the_hidden_commands() {
        let cli = Cli::command();
        let mut hidden = Vec::new();
        hidden_paths(&cli, &mut Vec::new(), &mut hidden);
        for path in &hidden {
            assert!(
                Moved::ALL.iter().any(|moved| moved
                    .old_path()
                    .starts_with(&path.iter().map(String::as_str).collect::<Vec<_>>())),
                "`nemo {}` est cachée sans être dans la table des déplacements",
                path.join(" ")
            );
        }
        for moved in Moved::ALL {
            assert!(
                hidden.iter().any(|path| moved
                    .old_path()
                    .starts_with(&path.iter().map(String::as_str).collect::<Vec<_>>())),
                "{moved:?} : l'ancienne forme n'est pas une commande cachée"
            );
            let mut command = &cli;
            for word in moved.new_path() {
                command = command
                    .get_subcommands()
                    .find(|candidate| candidate.get_name() == *word && !candidate.is_hide_set())
                    .unwrap_or_else(|| panic!("{moved:?} : `{word}` n'est pas une commande"));
            }
        }
    }
}
