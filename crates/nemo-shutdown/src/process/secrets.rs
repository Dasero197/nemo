//! Les secrets de l'environnement ne suivent pas les outils lancés par Nemo.
//!
//! Un enfant (FFmpeg, Whisper, un outil PDF, un gestionnaire de paquets) hérite
//! de l'environnement de Nemo, donc des clés d'API que l'utilisateur y a posées
//! pour ses fournisseurs. Aucun n'en a besoin. L'environnement n'est pas vidé
//! pour autant (`PATH`, `HOME`, CUDA et les proxys restent) : seules sont
//! retirées les variables dont le nom désigne un secret.

use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::process::Command;
use std::sync::{Mutex, OnceLock};

/// Fins de nom qui désignent une clé secrète, en majuscules.
const SECRET_SUFFIXES: [&str; 4] = ["_API_KEY", "_APIKEY", "_SECRET_KEY", "_SECRET_ACCESS_KEY"];

fn registered() -> &'static Mutex<BTreeSet<String>> {
    static NAMES: OnceLock<Mutex<BTreeSet<String>>> = OnceLock::new();
    NAMES.get_or_init(|| Mutex::new(BTreeSet::new()))
}

/// Déclare le nom d'une variable qui porte un secret (la variable d'identifiant
/// d'un profil de fournisseur) : [`scrub_secrets`] la retire quel que soit son nom.
pub fn register_secret_env(name: &str) {
    let name = name.trim();
    if name.is_empty() {
        return;
    }
    if let Ok(mut names) = registered().lock() {
        names.insert(name.to_owned());
    }
}

/// Vrai si le nom de variable désigne un secret : déclaré, ou terminé par un des
/// suffixes de clé usuels (`OPENAI_API_KEY`, `AWS_SECRET_ACCESS_KEY`…).
#[must_use]
pub fn is_secret_env_name(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    if SECRET_SUFFIXES.iter().any(|suffix| upper.ends_with(suffix)) {
        return true;
    }
    registered().lock().is_ok_and(|names| names.contains(name))
}

/// Retire de l'environnement de l'enfant les secrets hérités. Les variables
/// que l'appelant a fixées lui-même sur la commande restent : elles sont voulues.
pub fn scrub_secrets(command: &mut Command) -> &mut Command {
    let explicit: BTreeSet<&OsStr> = command.get_envs().map(|(key, _)| key).collect();
    let inherited: Vec<_> = std::env::vars_os()
        .map(|(key, _)| key)
        .filter(|key| !explicit.contains(key.as_os_str()))
        .collect();
    remove_secret_names(command, inherited)
}

/// Retire de l'enfant celles de `names` qui désignent un secret.
fn remove_secret_names<I>(command: &mut Command, names: I) -> &mut Command
where
    I: IntoIterator<Item = std::ffi::OsString>,
{
    for name in names {
        if name.to_str().is_some_and(is_secret_env_name) {
            command.env_remove(name);
        }
    }
    command
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::ffi::OsString;

    fn printed(command: &mut Command) -> String {
        let output = command.output().unwrap_or_else(|error| panic!("sh se lance : {error}"));
        String::from_utf8_lossy(&output.stdout).into_owned()
    }

    fn command_with_secrets() -> Command {
        let mut command = Command::new("sh");
        command
            .args([
                "-c",
                "printf '%s|%s|%s' \"${NEMO_TEST_CUSTOM_CREDENTIAL-}\" \
                 \"${NEMO_TEST_PROVIDER_API_KEY-}\" \"${NEMO_TEST_HARMLESS-}\"",
            ])
            .env("NEMO_TEST_CUSTOM_CREDENTIAL", "secret-1")
            .env("NEMO_TEST_PROVIDER_API_KEY", "secret-2")
            .env("NEMO_TEST_HARMLESS", "ok");
        command
    }

    fn names() -> Vec<OsString> {
        ["NEMO_TEST_CUSTOM_CREDENTIAL", "NEMO_TEST_PROVIDER_API_KEY", "NEMO_TEST_HARMLESS"]
            .map(OsString::from)
            .to_vec()
    }

    #[test]
    fn secrets_do_not_reach_the_child_but_other_variables_do() {
        assert_eq!(printed(&mut command_with_secrets()), "secret-1|secret-2|ok");

        register_secret_env("NEMO_TEST_CUSTOM_CREDENTIAL");
        let mut command = command_with_secrets();
        remove_secret_names(&mut command, names());
        assert_eq!(printed(&mut command), "||ok");
    }

    #[test]
    fn a_secret_set_on_the_command_itself_is_kept_by_the_public_entry_point() {
        let mut command = Command::new("sh");
        command.args(["-c", "printf '%s' \"${NEMO_TEST_EXPLICIT_API_KEY-}\""]);
        command.env("NEMO_TEST_EXPLICIT_API_KEY", "voulu");
        assert_eq!(printed(scrub_secrets(&mut command)), "voulu");
    }

    #[test]
    fn names_are_classified_without_a_fixed_list_of_vendors() {
        assert!(is_secret_env_name("OPENAI_API_KEY"));
        assert!(is_secret_env_name("mistral_api_key"));
        assert!(is_secret_env_name("AWS_SECRET_ACCESS_KEY"));
        assert!(!is_secret_env_name("PATH"));
        assert!(!is_secret_env_name("HTTPS_PROXY"));
        assert!(!is_secret_env_name("CUDA_VISIBLE_DEVICES"));
    }
}
