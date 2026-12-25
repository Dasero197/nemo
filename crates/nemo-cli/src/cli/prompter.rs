//! Questions posées au clavier.
//!
//! Une valeur saisie passe par [`ask`] avec sa règle de validation. Une saisie
//! refusée ([`Refusal::Invalid`]) est expliquée et la question reposée : elle
//! n'est jamais enregistrée et ne fait pas échouer la commande. Il n'y a pas de
//! limite d'essais, car une limite ramènerait l'échec. Seule une erreur qui ne
//! dépend pas de la saisie (fin de l'entrée, Ctrl+C, disque) arrête la
//! commande.
//!
//! [`Prompter`] sépare la question du terminal : [`Terminal`] lit le clavier,
//! les tests rejouent un script.

use nemo_fs::ReadablePath;
use std::path::{Path, PathBuf};

use anyhow::Result;

/// Le clavier, vu par une question.
pub(crate) trait Prompter {
    /// Affiche l'invite et lit une ligne, sans ses espaces de bord. La fin de
    /// l'entrée est une erreur.
    fn line(&mut self, prompt: &str) -> Result<String>;
    /// Lit une ligne sans l'afficher (clé, phrase secrète).
    fn masked(&mut self, prompt: &str) -> Result<String>;
    /// Explique pourquoi une saisie est refusée.
    fn notice(&mut self, text: &str) -> Result<()>;
    /// Pose une question oui/non et retourne la réponse.
    fn yes_no(&mut self, prompt: &str) -> Result<bool>;
    /// Présente `options` et retourne l'index de celle que l'utilisateur
    /// choisit. Échap laisse la question sans réponse (`SelectionCancelled`) ;
    /// Ctrl+C est une `nemo_shutdown::Interrupted`.
    fn choice(&mut self, prompt: &str, options: &[String]) -> Result<usize>;
}

/// Le terminal de l'utilisateur.
pub(crate) struct Terminal;

impl Prompter for Terminal {
    fn line(&mut self, prompt: &str) -> Result<String> {
        super::interactions::prompt_line(prompt)
    }

    fn masked(&mut self, prompt: &str) -> Result<String> {
        let _waiting = nemo_notify::awaiting_input(prompt);
        super::interactions::prompt_masked(prompt)
    }

    fn notice(&mut self, text: &str) -> Result<()> {
        crate::nemo_eprintln!("{text}");
        Ok(())
    }

    fn yes_no(&mut self, prompt: &str) -> Result<bool> {
        super::interactions::prompt_yes_no_or_cancel(prompt)
    }

    fn choice(&mut self, prompt: &str, options: &[String]) -> Result<usize> {
        super::interactions::prompt_function_key_choice(prompt, options)
    }
}

/// Ce que signifie une ligne vide.
#[derive(Clone, Copy)]
enum Empty<'a> {
    /// La valeur proposée, affichée entre crochets.
    Default(&'a str),
    /// Rien : la question est reposée.
    Required,
    /// Une réponse comme une autre, que la validation interprète.
    Allowed,
}

/// Une question et le sens d'une ligne vide.
#[derive(Clone, Copy)]
pub(crate) struct Question<'a> {
    label: &'a str,
    empty: Empty<'a>,
}

impl<'a> Question<'a> {
    /// Une ligne vide est refusée.
    pub(crate) fn required(label: &'a str) -> Self {
        Self { label, empty: Empty::Required }
    }

    /// Une ligne vide choisit `default`.
    pub(crate) fn with_default(label: &'a str, default: &'a str) -> Self {
        Self { label, empty: Empty::Default(default) }
    }

    /// Une ligne vide est transmise telle quelle à la validation.
    pub(crate) fn optional(label: &'a str) -> Self {
        Self { label, empty: Empty::Allowed }
    }

    fn prompt(&self) -> String {
        match self.empty {
            Empty::Default(default) => format!("{} [{default}] > ", self.label),
            Empty::Required | Empty::Allowed => format!("{} > ", self.label),
        }
    }
}

/// Pourquoi une validation n'aboutit pas.
#[derive(Debug)]
pub(crate) enum Refusal {
    /// L'utilisateur peut corriger : la raison s'affiche, la question revient.
    Invalid(String),
    /// Échec indépendant de la saisie : la commande s'arrête.
    Abort(anyhow::Error),
}

impl Refusal {
    pub(crate) fn invalid(reason: impl std::fmt::Display) -> Self {
        Self::Invalid(reason.to_string())
    }
}

impl From<anyhow::Error> for Refusal {
    fn from(error: anyhow::Error) -> Self {
        Self::Abort(error)
    }
}

/// Validation qui accepte toute saisie : la valeur n'a pas d'autre règle que
/// celle de la question (obligatoire, valeur proposée).
pub(crate) fn as_typed(value: &str) -> Result<String, Refusal> {
    Ok(value.to_owned())
}

/// Pose `question` jusqu'à ce que `validate` accepte la réponse.
pub(crate) fn ask<T>(
    ui: &mut dyn Prompter,
    question: Question<'_>,
    mut validate: impl FnMut(&str) -> Result<T, Refusal>,
) -> Result<T> {
    let prompt = question.prompt();
    loop {
        let typed = ui.line(&prompt)?;
        let answer = match (&question.empty, typed.is_empty()) {
            (Empty::Default(default), true) => (*default).to_owned(),
            (Empty::Required, true) => {
                ui.notice("Cette valeur est obligatoire.")?;
                continue;
            }
            _ => typed,
        };
        match validate(&answer) {
            Ok(value) => return Ok(value),
            Err(Refusal::Invalid(reason)) => {
                ui.notice(&format!("{reason} ; corrige ou Ctrl+C pour arrêter."))?;
            }
            Err(Refusal::Abort(error)) => return Err(error),
        }
    }
}

/// Le dossier personnel : `HOME`, sinon `USERPROFILE` (Windows). Une valeur
/// vide ou relative n'est pas un dossier personnel.
fn home_directory() -> Option<PathBuf> {
    home_from(["HOME", "USERPROFILE"].iter().map(std::env::var_os))
}

/// Premier chemin absolu parmi les valeurs données, dans l'ordre de priorité.
fn home_from(values: impl Iterator<Item = Option<std::ffi::OsString>>) -> Option<PathBuf> {
    values.flatten().map(PathBuf::from).find(|path| path.is_absolute())
}

/// Vrai si `text` contient `$NOM`, `${NOM}` ou `%NOM%`. Un `$` ou un `%` isolé
/// reste un caractère ordinaire du chemin.
fn mentions_variable(text: &str) -> bool {
    let characters: Vec<char> = text.chars().collect();
    let identifier = |character: char| character.is_alphanumeric() || character == '_';
    // `$NOM` désigne une variable en tête d'un élément du chemin ; ailleurs
    // (`prix$total`), le `$` reste un caractère du nom.
    let dollar = characters.iter().enumerate().any(|(index, character)| {
        let Some(next) = characters.get(index + 1) else { return false };
        *character == '$'
            && (*next == '{'
                || ((next.is_alphabetic() || *next == '_')
                    && (index == 0 || matches!(characters[index - 1], '/' | '\\'))))
    });
    let percent = characters.iter().enumerate().any(|(start, character)| {
        *character == '%'
            && characters[start + 1..]
                .iter()
                .position(|next| !identifier(*next))
                .is_some_and(|length| length > 0 && characters[start + 1 + length] == '%')
    });
    dollar || percent
}

/// Interprète un chemin saisi : espaces de bord retirés, `~` et `~/…` remplacés
/// par le dossier personnel `home`, un chemin relatif ancré dans `cwd`. `~nom` et
/// les variables (`$VAR`, `${VAR}`, `%VAR%`) sont refusés plutôt que créer un
/// dossier au nom surprenant : l'utilisateur écrit le chemin complet. Un dossier
/// vraiment nommé `~` se tape `./~`. Le chemin n'a pas besoin d'exister.
pub(crate) fn expand_user_path(
    input: &str,
    home: Option<&Path>,
    cwd: &Path,
) -> Result<PathBuf, Refusal> {
    let typed = input.trim();
    if typed.chars().any(char::is_control) {
        return Err(Refusal::invalid(
            "le chemin contient un caractère de contrôle (Échap ?) : tape le chemin complet du dossier",
        ));
    }
    if let Some(rest) = typed.strip_prefix('~') {
        let separated = rest.strip_prefix(['/', '\\']);
        if !rest.is_empty() && separated.is_none() {
            return Err(Refusal::invalid(
                "`~nom` n'est pas pris en charge : écris le chemin complet du dossier",
            ));
        }
        if separated.is_some_and(mentions_variable) {
            return Err(Refusal::invalid(
                "Nemo ne remplace pas les variables (`$VAR`, `%VAR%`) : écris le chemin complet du dossier",
            ));
        }
        let Some(home) = home else {
            return Err(Refusal::invalid(
                "le dossier personnel est introuvable (variable HOME ou USERPROFILE) : écris le chemin complet",
            ));
        };
        return Ok(match separated.map(|tail| tail.trim_start_matches(['/', '\\'])) {
            Some(tail) if !tail.is_empty() => home.join(tail),
            _ => home.to_path_buf(),
        });
    }
    if mentions_variable(typed) {
        return Err(Refusal::invalid(
            "Nemo ne remplace pas les variables (`$VAR`, `%VAR%`) : écris le chemin complet du dossier",
        ));
    }
    let path = PathBuf::from(typed);
    Ok(if path.is_absolute() { path } else { cwd.join(path) })
}

/// Pose `question` jusqu'à ce que `validate` accepte le chemin saisi, développé
/// par [`expand_user_path`]. Quand le chemin retenu n'est pas celui qui a été
/// tapé, il est affiché en entier.
pub(crate) fn ask_path<T>(
    ui: &mut dyn Prompter,
    question: Question<'_>,
    validate: impl FnMut(&Path) -> Result<T, Refusal>,
) -> Result<T> {
    ask_path_with(ui, question, home_directory().as_deref(), std::env::current_dir().ok(), validate)
}

fn ask_path_with<T>(
    ui: &mut dyn Prompter,
    question: Question<'_>,
    home: Option<&Path>,
    cwd: Option<PathBuf>,
    mut validate: impl FnMut(&Path) -> Result<T, Refusal>,
) -> Result<T> {
    let cwd = cwd.unwrap_or_default();
    let mut expanded = None;
    let value = ask(ui, question, |line| {
        let path = expand_user_path(line, home, &cwd)?;
        let value = validate(&path)?;
        expanded = (path != Path::new(line.trim())).then_some(path);
        Ok(value)
    })?;
    if let Some(path) = expanded {
        ui.notice(&format!("Emplacement : {}", path.readable()))?;
    }
    Ok(value)
}

/// Clavier rejoué pour les tests : les réponses viennent d'un texte, l'écran
/// est un tampon.
#[cfg(test)]
pub(crate) struct Script<R, W> {
    pub(crate) input: R,
    pub(crate) output: W,
}

#[cfg(test)]
impl<'a> Script<std::io::Cursor<&'a [u8]>, Vec<u8>> {
    /// Une réponse par ligne.
    pub(crate) fn new(answers: &'a str) -> Self {
        Self { input: std::io::Cursor::new(answers.as_bytes()), output: Vec::new() }
    }

    /// Tout ce qui a été affiché.
    pub(crate) fn shown(&self) -> String {
        String::from_utf8_lossy(&self.output).into_owned()
    }
}

#[cfg(test)]
impl<R: std::io::BufRead, W: std::io::Write> Prompter for Script<R, W> {
    fn line(&mut self, prompt: &str) -> Result<String> {
        super::interactions::prompt_line_from(&mut self.input, &mut self.output, prompt)
    }

    fn masked(&mut self, prompt: &str) -> Result<String> {
        self.line(prompt)
    }

    fn notice(&mut self, text: &str) -> Result<()> {
        super::output::render_paragraph_to(&mut self.output, text, true, false)?;
        Ok(())
    }

    fn yes_no(&mut self, prompt: &str) -> Result<bool> {
        super::interactions::prompt_yes_no_from(&mut self.input, &mut self.output, prompt)
    }

    fn choice(&mut self, prompt: &str, options: &[String]) -> Result<usize> {
        super::interactions::prompt_function_key_choice_from(
            &mut self.input,
            &mut self.output,
            prompt,
            options,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn even(value: &str) -> Result<u32, Refusal> {
        match value.parse::<u32>() {
            Ok(number) if number % 2 == 0 => Ok(number),
            Ok(_) => Err(Refusal::invalid("nombre impair")),
            Err(_) => Err(Refusal::invalid("pas un nombre")),
        }
    }

    #[test]
    fn a_refused_answer_is_explained_and_asked_again() -> Result<()> {
        let mut script = Script::new("x\n3\n4\n");
        assert_eq!(ask(&mut script, Question::required("Nombre pair"), even)?, 4);
        let shown = script.shown();
        assert!(shown.contains("pas un nombre ; corrige ou Ctrl+C pour arrêter."), "{shown}");
        assert!(shown.contains("nombre impair ; corrige"), "{shown}");
        assert_eq!(shown.matches("Nombre pair > ").count(), 3, "{shown}");
        Ok(())
    }

    #[test]
    fn an_empty_line_follows_the_question() -> Result<()> {
        let mut script = Script::new("\n6\n");
        assert_eq!(ask(&mut script, Question::required("Nombre"), even)?, 6);
        assert!(script.shown().contains("Cette valeur est obligatoire."));

        let mut script = Script::new("\n");
        assert_eq!(ask(&mut script, Question::with_default("Nombre", "8"), even)?, 8);
        assert!(script.shown().contains("Nombre [8] > "));

        let mut script = Script::new("\n");
        let answer = ask(&mut script, Question::optional("Nombre"), |value| {
            if value.is_empty() { Ok(None) } else { even(value).map(Some) }
        })?;
        assert_eq!(answer, None);
        Ok(())
    }

    #[test]
    #[cfg(unix)]
    fn a_path_is_trimmed_and_checked_before_it_is_accepted() -> Result<()> {
        let mut script = Script::new("  /a/b  \n/ok\n");
        let accepted = ask_path(&mut script, Question::required("Dossier"), |path| {
            if path == Path::new("/a/b") {
                Err(Refusal::invalid("dossier refusé"))
            } else {
                Ok(path.to_path_buf())
            }
        })?;
        assert_eq!(accepted, PathBuf::from("/ok"));
        assert!(script.shown().contains("dossier refusé ; corrige"), "{}", script.shown());
        Ok(())
    }

    fn expand(input: &str) -> Result<PathBuf, String> {
        expand_user_path(input, Some(Path::new("/home/moi")), Path::new("/ici")).map_err(|error| {
            match error {
                Refusal::Invalid(reason) => reason,
                Refusal::Abort(error) => error.to_string(),
            }
        })
    }

    #[test]
    fn a_plain_tilde_is_expanded_and_a_relative_path_is_anchored() {
        for (typed, expected) in [
            ("~", "/home/moi"),
            ("  ~/Nemo  ", "/home/moi/Nemo"),
            ("~/", "/home/moi"),
            ("~\\Nemo", "/home/moi/Nemo"),
            ("/abs/x", "/abs/x"),
            ("cours/x", "/ici/cours/x"),
            ("./~", "/ici/./~"),
            ("a$b", "/ici/a$b"),
            ("50%", "/ici/50%"),
            ("$", "/ici/$"),
            ("100%/x%", "/ici/100%/x%"),
        ] {
            assert_eq!(expand(typed), Ok(PathBuf::from(expected)), "{typed}");
        }
    }

    #[test]
    fn another_users_home_and_variables_are_refused_with_the_full_path_asked() {
        for typed in [
            "~bob/x",
            "~bob",
            "$HOME/x",
            "${HOME}/x",
            "/a/$USER",
            "%USERPROFILE%\\x",
            "~/$HOME/x",
            "~/${X}",
        ] {
            let reason = expand(typed).err().unwrap_or_default();
            assert!(reason.contains("chemin complet"), "{typed}: {reason}");
        }
    }

    #[test]
    #[cfg(unix)]
    fn the_home_directory_must_be_absolute_else_the_next_variable_is_used() {
        let value = |text: &str| Some(std::ffi::OsString::from(text));
        let home = |values: Vec<Option<std::ffi::OsString>>| home_from(values.into_iter());
        assert_eq!(home(vec![value("/home/moi"), value("/profil")]), Some("/home/moi".into()));
        assert_eq!(home(vec![value("relatif"), value("/profil")]), Some("/profil".into()));
        assert_eq!(home(vec![value(""), value("/profil")]), Some("/profil".into()));
        assert_eq!(home(vec![None, value("/profil")]), Some("/profil".into()));
        assert_eq!(home(vec![None, None]), None);
        assert_eq!(home(vec![value("relatif"), None]), None);
    }

    #[test]
    fn a_path_with_a_control_character_is_asked_again() -> Result<()> {
        let result = expand_user_path("\u{1b}", None, Path::new("/ici"));
        assert!(matches!(result, Err(Refusal::Invalid(reason)) if reason.contains("Échap")));
        // Un caractère de contrôle collé dans le chemin est refusé et la question revient.
        let mut script = Script::new("/a\u{7}b\n/ok\n");
        let accepted = ask_path_with(
            &mut script,
            Question::required("Emplacement : "),
            None,
            Some("/ici".into()),
            |path| Ok(path.to_path_buf()),
        )?;
        assert_eq!(accepted, Path::new("/ok"));
        Ok(())
    }

    #[test]
    fn escape_on_a_path_question_pauses_the_command_like_on_every_other_question() {
        let mut script = Script::new("\u{1b}\n/ok\n");
        let result = ask_path_with(
            &mut script,
            Question::required("Emplacement : "),
            None,
            Some("/ici".into()),
            |path| Ok(path.to_path_buf()),
        );
        assert!(result.is_err_and(|error| crate::cli::interactions::is_cancelled(&error)));
    }

    #[test]
    fn a_tilde_without_a_home_directory_is_refused() {
        let result = expand_user_path("~/x", None, Path::new("/ici"));
        assert!(matches!(result, Err(Refusal::Invalid(reason)) if reason.contains("introuvable")));
        assert_eq!(expand_user_path("/x", None, Path::new("/ici")).ok(), Some("/x".into()));
    }

    #[test]
    #[cfg(unix)]
    fn the_expanded_path_is_shown_and_a_variable_is_asked_again() -> Result<()> {
        let mut script = Script::new("$HOME/x\n~/Nemo\n");
        let accepted = ask_path_with(
            &mut script,
            Question::required("Dossier"),
            Some(Path::new("/home/moi")),
            Some(PathBuf::from("/ici")),
            |path| Ok(path.to_path_buf()),
        )?;
        assert_eq!(accepted, PathBuf::from("/home/moi/Nemo"));
        let shown = script.shown();
        assert!(shown.contains("Nemo ne remplace pas les variables"), "{shown}");
        assert!(shown.contains("Emplacement : /home/moi/Nemo"), "{shown}");

        let mut script = Script::new("/abs/x\n");
        ask_path_with(&mut script, Question::required("Dossier"), None, None, |_| Ok(()))?;
        assert!(!script.shown().contains("Emplacement :"), "{}", script.shown());
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn windows_paths_are_trimmed_expanded_and_require_an_absolute_home() -> Result<()> {
        let rejected = PathBuf::from(r"C:\a\b");
        let accepted_path = PathBuf::from(r"C:\ok");
        let mut script = Script::new("  C:\\a\\b  \r\nC:\\ok\r\n");
        let accepted = ask_path(&mut script, Question::required("Dossier"), |path| {
            if path == rejected {
                Err(Refusal::invalid("dossier refusé"))
            } else {
                Ok(path.to_path_buf())
            }
        })?;
        assert_eq!(accepted, accepted_path);
        assert!(script.shown().contains("dossier refusé ; corrige"));

        let value = |text: &str| Some(std::ffi::OsString::from(text));
        let home = |values: Vec<Option<std::ffi::OsString>>| home_from(values.into_iter());
        assert_eq!(
            home(vec![value(r"C:\home\moi"), value(r"D:\profil")]),
            Some(PathBuf::from(r"C:\home\moi"))
        );
        assert_eq!(
            home(vec![value("relatif"), value(r"D:\profil")]),
            Some(PathBuf::from(r"D:\profil"))
        );

        let expected_home = PathBuf::from(r"C:\Users\moi");
        let mut script = Script::new("$HOME/x\r\n~/Nemo\r\n");
        let accepted = ask_path_with(
            &mut script,
            Question::required("Dossier"),
            Some(&expected_home),
            Some(PathBuf::from(r"C:\ici")),
            |path| Ok(path.to_path_buf()),
        )?;
        assert_eq!(accepted, expected_home.join("Nemo"));
        let shown = script.shown();
        assert!(shown.contains("Nemo ne remplace pas les variables"), "{shown}");
        assert!(shown.contains(&format!("Emplacement : {}", expected_home.join("Nemo").display())));
        Ok(())
    }

    #[test]
    fn yes_no_reads_the_answer_and_repeats_on_noise() -> Result<()> {
        let mut script = Script::new("oui\n\nperhaps\nn\n");
        assert!(script.yes_no("Continuer ?")?);
        assert!(!script.yes_no("Encore ?")?, "une ligne vide vaut non");
        assert!(!script.yes_no("Et ?")?);
        let shown = script.shown();
        assert!(shown.contains("Réponds par oui ou non."), "{shown}");
        assert!(script.yes_no("Fin ?").is_err(), "la fin de l'entrée est une erreur");
        Ok(())
    }

    #[test]
    fn choice_accepts_a_number_a_function_key_or_a_label() -> Result<()> {
        let options = ["Premier".to_owned(), "Deuxième".to_owned(), "Troisième".to_owned()];
        let mut script = Script::new("2\nF3\ndeuxième\n");
        assert_eq!(script.choice("Choix", &options)?, 1);
        assert_eq!(script.choice("Choix", &options)?, 2);
        assert_eq!(script.choice("Choix", &options)?, 1);
        let shown = script.shown();
        assert!(shown.contains("Premier") && shown.contains("Troisième"), "{shown}");
        Ok(())
    }

    #[test]
    fn choice_asks_again_after_an_unknown_answer() -> Result<()> {
        let options = ["Un".to_owned(), "Deux".to_owned()];
        let mut script = Script::new("9\nF0\nzéro\n1\n");
        assert_eq!(script.choice("Choix", &options)?, 0);
        let shown = script.shown();
        assert_eq!(shown.matches("Choix invalide").count(), 3);
        assert_eq!(shown.matches("Valeur refusée").count(), 3);
        Ok(())
    }

    #[test]
    fn choice_without_options_or_input_fails() {
        let mut script = Script::new("1\n");
        assert!(script.choice("Choix", &[]).is_err());
        let options = ["Un".to_owned()];
        let mut script = Script::new("");
        assert!(script.choice("Choix", &options).is_err());
    }

    #[test]
    fn an_abort_or_the_end_of_input_stops_the_question() {
        let mut script = Script::new("1\n");
        let error = ask(&mut script, Question::required("Nombre"), |_| -> Result<(), Refusal> {
            Err(anyhow::anyhow!("disque plein").into())
        })
        .err()
        .map(|error| error.to_string());
        assert_eq!(error.as_deref(), Some("disque plein"));

        let mut script = Script::new("3\n");
        assert!(ask(&mut script, Question::required("Nombre"), even).is_err());
    }
}
