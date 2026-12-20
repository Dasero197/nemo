//! Commande finale : tous les téléchargements choisis, puis `nemo doctor`, en une
//! ligne à copier dans le shell de l'utilisateur.

use serde::Serialize;

/// Famille de shell : la syntaxe d'enchaînement diffère.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Shell {
    /// bash, zsh, fish 3+ et les shells POSIX : `a && b; c`.
    Posix,
    /// PowerShell 5 et 7 : PowerShell 5 ne connaît pas `&&`.
    PowerShell,
    /// Invite de commandes Windows : `a && b & c`.
    Cmd,
}

impl Shell {
    pub const ALL: [Self; 3] = [Self::Posix, Self::PowerShell, Self::Cmd];

    /// Shell le plus probable : PowerShell sous Windows (terminal par défaut),
    /// un shell POSIX ailleurs.
    #[must_use]
    pub const fn detect(windows: bool) -> Self {
        if windows { Self::PowerShell } else { Self::Posix }
    }

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Posix => "bash, zsh ou fish",
            Self::PowerShell => "PowerShell",
            Self::Cmd => "Invite de commandes (cmd)",
        }
    }
}

/// Écrit les téléchargements (arguments après `nemo`), enchaînés : chacun ne part
/// que si le précédent a réussi ; `nemo doctor` s'exécute toujours à la fin, pour
/// montrer ce qui est prêt et ce qui manque encore.
#[must_use]
pub fn render_final_command(downloads: &[Vec<String>], shell: Shell) -> String {
    let doctor = "nemo doctor";
    let commands: Vec<String> = downloads
        .iter()
        .map(|arguments| {
            std::iter::once("nemo".to_owned())
                .chain(arguments.iter().map(|argument| quote_argument(argument, shell)))
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect();
    if commands.is_empty() {
        return doctor.to_owned();
    }
    match shell {
        Shell::Posix => format!("{}; {doctor}", commands.join(" && ")),
        Shell::Cmd => format!("{} & {doctor}", commands.join(" && ")),
        Shell::PowerShell => {
            // `a; if ($?) { b; if ($?) { c } }` : chaque commande attend le succès de
            // la précédente, sans `&&` absent de PowerShell 5.
            let mut chained = String::new();
            for command in commands.iter().rev() {
                chained = if chained.is_empty() {
                    command.clone()
                } else {
                    format!("{command}; if ($?) {{ {chained} }}")
                };
            }
            format!("{chained}; {doctor}")
        }
    }
}

/// Cite un argument pour `shell` quand il contient autre chose que des caractères
/// sûrs : espaces, `$`, guillemets ou caractères que le shell interprète.
#[must_use]
pub fn quote_argument(argument: &str, shell: Shell) -> String {
    // PowerShell lit `,` comme un tableau, `@` comme une projection de variable et
    // `+` comme un opérateur : il les reçoit entre guillemets.
    let safe_punctuation = match shell {
        Shell::Posix | Shell::Cmd => "-_./=:,+@",
        Shell::PowerShell => "-_./=:",
    };
    let safe = !argument.is_empty()
        && argument.chars().all(|character| {
            character.is_ascii_alphanumeric() || safe_punctuation.contains(character)
        });
    if safe {
        return argument.to_owned();
    }
    match shell {
        Shell::Posix => format!("'{}'", argument.replace('\'', r"'\''")),
        Shell::PowerShell => format!("'{}'", argument.replace('\'', "''")),
        Shell::Cmd => format!("\"{}\"", argument.replace('"', "\"\"")),
    }
}
