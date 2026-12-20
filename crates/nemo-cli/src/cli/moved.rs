//! Commandes déplacées. L'ancienne forme reste reconnue, cachée de l'aide et
//! de `nemo discover`, et échoue en nommant la commande qui la remplace.

/// Erreur qui nomme la nouvelle commande, arguments reportés.
pub(super) fn moved(old: &str, new: &str, args: &[String]) -> anyhow::Error {
    let arguments = args.iter().map(|argument| quoted(argument)).collect::<Vec<_>>().join(" ");
    let replacement =
        if arguments.is_empty() { new.to_owned() } else { format!("{new} {arguments}") };
    anyhow::anyhow!("`nemo {old}` a été déplacée : utilise `nemo {replacement}`.")
}

/// `nemo config asr local model …` : le choix du modèle reste dans la
/// configuration, les téléchargements passent dans `nemo deps asr-models`.
pub(super) fn moved_asr_model_command(args: &[String]) -> anyhow::Error {
    match args.split_first() {
        Some((subcommand, rest)) if subcommand == "set-default" => {
            moved("config asr local model set-default", "config asr local set-model", rest)
        }
        _ => moved("config asr local model", "deps asr-models", args),
    }
}

/// Un argument avec espaces ou guillemets est cité pour rester copiable.
fn quoted(argument: &str) -> String {
    if !argument.is_empty()
        && argument
            .chars()
            .all(|character| !character.is_whitespace() && !"'\"$`\\".contains(character))
    {
        return argument.to_owned();
    }
    format!("'{}'", argument.replace('\'', r"'\''"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_owned()).collect()
    }

    #[test]
    fn the_error_names_the_new_command_with_the_given_arguments() {
        assert_eq!(
            moved("deps install", "deps tools install", &strings(&["--needed"])).to_string(),
            "`nemo deps install` a été déplacée : utilise `nemo deps tools install --needed`."
        );
        assert_eq!(
            moved("pdf", "config pdf", &strings(&["theme", "init", "mon thème"])).to_string(),
            "`nemo pdf` a été déplacée : utilise `nemo config pdf theme init 'mon thème'`."
        );
    }

    #[test]
    fn model_commands_split_between_config_and_deps() {
        assert!(
            moved_asr_model_command(&strings(&["set-default", "small"]))
                .to_string()
                .contains("`nemo config asr local set-model small`")
        );
        assert!(
            moved_asr_model_command(&strings(&["download", "small", "--engine", "whisper.cpp"]))
                .to_string()
                .contains("`nemo deps asr-models download small --engine whisper.cpp`")
        );
    }
}
