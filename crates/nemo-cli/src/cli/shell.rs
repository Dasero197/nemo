//! Citation des arguments dans les commandes que Nemo affiche à copier.
//!
//! Une règle par shell, pour toute commande imprimée : un argument sûr reste tel
//! quel, les autres sont cités. Une valeur qu'aucune citation ne rend sûre
//! (caractère de contrôle, guillemet que PowerShell 5.1 retire, `%` que cmd
//! développe même entre guillemets) n'est jamais imprimée : un nom entre chevrons
//! la remplace, et la vraie valeur figure dans le récapitulatif.

use std::borrow::Cow;
use std::ffi::OsString;
use std::path::Path;

/// ShellKind dans lequel une commande affichée sera collée.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ShellKind {
    /// sh, bash, zsh et fish 3+ : `a && b; c`.
    Posix,
    /// PowerShell 5 et 7 : PowerShell 5 ne connaît pas `&&`.
    PowerShell,
    /// Invite de commandes Windows : `a && b & c`.
    Cmd,
}

impl ShellKind {
    #[cfg(test)]
    pub(crate) const ALL: [Self; 3] = [Self::Posix, Self::PowerShell, Self::Cmd];

    /// ShellKind des commandes citées dans le texte : PowerShell sous Windows (le
    /// terminal par défaut), POSIX ailleurs. Le shell réellement ouvert ne se
    /// devine pas : `$SHELL` et `PSModulePath` décrivent la session de connexion.
    pub(crate) const fn for_hints() -> Self {
        if cfg!(windows) { Self::PowerShell } else { Self::Posix }
    }

    /// Shells pour lesquels une commande à copier est écrite : sous Windows,
    /// PowerShell et cmd.
    pub(crate) const fn for_copy() -> &'static [Self] {
        if cfg!(windows) { &[Self::PowerShell, Self::Cmd] } else { &[Self::Posix] }
    }

    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Posix => "bash, zsh ou fish",
            Self::PowerShell => "PowerShell",
            Self::Cmd => "Invite de commandes (cmd)",
        }
    }
}

/// Valeur qu'aucune citation ne rend sûre pour ce shell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Unquotable;

/// Cite `argument` pour `shell`, ou le refuse s'il ne peut pas l'être sans risque.
pub(crate) fn quote(argument: &str, shell: ShellKind) -> Result<Cow<'_, str>, Unquotable> {
    // Un caractère de contrôle serait retiré ou interprété à l'affichage : la
    // commande imprimée ne serait pas celle qui est voulue.
    if argument
        .chars()
        .any(|character| character.is_control() || matches!(character, '\u{2028}' | '\u{2029}'))
    {
        return Err(Unquotable);
    }
    match shell {
        ShellKind::Posix => Ok(quote_posix(argument)),
        ShellKind::PowerShell => quote_powershell(argument),
        ShellKind::Cmd => quote_cmd(argument),
    }
}

/// [`quote`], ou `<nom>` si la valeur ne peut pas être citée.
pub(crate) fn quote_or_placeholder<'a>(
    argument: &'a str,
    shell: ShellKind,
    name: &str,
) -> Cow<'a, str> {
    quote(argument, shell).unwrap_or_else(|Unquotable| Cow::Owned(format!("<{name}>")))
}

/// Ligne qui définit la variable d'environnement `name` dans la session du
/// shell ; `…` marque la valeur à coller. `name` est un nom de variable valide
/// (lettres, chiffres, `_`), qui n'a pas besoin d'être cité.
pub(crate) fn set_variable_line(name: &str, shell: ShellKind) -> String {
    match shell {
        ShellKind::Posix => format!("export {name}=\"…\""),
        ShellKind::PowerShell => format!("$env:{name} = \"…\""),
        ShellKind::Cmd => format!("set \"{name}=…\""),
    }
}

/// Argument d'une commande citée dans le texte ([`ShellKind::for_hints`]).
pub(crate) fn hint_argument<'a>(argument: &'a str, name: &str) -> Cow<'a, str> {
    quote_or_placeholder(argument, ShellKind::for_hints(), name)
}

/// `nemo` suivi de ses arguments, cités pour `shell`. Un argument impossible à
/// citer devient `<valeur>`.
pub(crate) fn render_nemo(arguments: &[String], shell: ShellKind) -> String {
    std::iter::once(Cow::Borrowed("nemo"))
        .chain(arguments.iter().map(|argument| quote_or_placeholder(argument, shell, "valeur")))
        .collect::<Vec<_>>()
        .join(" ")
}

/// `nemo` suivi des arguments tels que le système les a donnés, cités pour `shell`.
/// Un argument qui n'est pas du texte (octets non UTF-8) ou qu'aucune citation ne
/// rend sûre devient `<argument>` : la ligne affichée ne ment jamais, et la vraie
/// valeur est celle qui s'exécute.
pub(crate) fn render_nemo_os(arguments: &[OsString], shell: ShellKind) -> String {
    std::iter::once(Cow::Borrowed("nemo"))
        .chain(arguments.iter().map(|argument| match argument.to_str() {
            Some(text) => quote_or_placeholder(text, shell, "argument"),
            None => Cow::Borrowed("<argument>"),
        }))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Arguments de `nemo doctor`, sur le vault donné s'il y en a un.
pub(crate) fn doctor_arguments(vault: Option<&Path>) -> Vec<String> {
    let mut arguments = Vec::new();
    if let Some(vault) = vault {
        arguments.push("--vault".to_owned());
        arguments.push(vault.to_string_lossy().into_owned());
    }
    arguments.push("doctor".to_owned());
    arguments
}

/// Enchaîne des commandes `nemo` : chacune ne part que si la précédente a réussi,
/// puis `nemo doctor` s'exécute toujours, pour montrer ce qui est prêt et ce qui
/// manque encore. Le diagnostic vise `vault` quand il est donné : une commande copiée
/// dans un autre terminal ne retrouve pas l'option `--vault` de la ligne d'origine.
pub(crate) fn render_chain_then_doctor(
    commands: &[Vec<String>],
    vault: Option<&Path>,
    shell: ShellKind,
) -> String {
    let doctor = render_nemo(&doctor_arguments(vault), shell);
    let doctor = doctor.as_str();
    let commands: Vec<String> =
        commands.iter().map(|arguments| render_nemo(arguments, shell)).collect();
    if commands.is_empty() {
        return doctor.to_owned();
    }
    match shell {
        ShellKind::Posix => format!("{}; {doctor}", commands.join(" && ")),
        ShellKind::Cmd => format!("{} & {doctor}", commands.join(" && ")),
        ShellKind::PowerShell => {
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

/// sh, bash, zsh et fish. Sûrs : lettres et chiffres ASCII et `_ . / : , + @ % = -`,
/// sauf en tête `~` (dossier personnel), `=` (zsh) et `%` (fish). Sinon la valeur
/// est mise entre apostrophes ; `'` et `\` sont écrits hors des apostrophes
/// (`\'`, `\\`), ce que sh et fish lisent de la même façon.
fn quote_posix(argument: &str) -> Cow<'_, str> {
    let safe = !argument.is_empty()
        && !argument.starts_with(['~', '=', '%'])
        && argument
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || "_./:,+@%=-".contains(character));
    if safe {
        return Cow::Borrowed(argument);
    }
    let mut quoted = String::with_capacity(argument.len() + 2);
    quoted.push('\'');
    for character in argument.chars() {
        match character {
            '\'' => quoted.push_str(r"'\''"),
            '\\' => quoted.push_str(r"'\\'"),
            _ => quoted.push(character),
        }
    }
    quoted.push('\'');
    Cow::Owned(quoted)
}

/// PowerShell. Sûrs : lettres et chiffres ASCII et `_ . / : -` ; une valeur qui
/// commence par `-` n'est sûre qu'avec des lettres, des chiffres et des `-`
/// (PowerShell 5.1 coupe `-a.b` en deux arguments). Sinon `'…'`, en doublant `'`
/// et les apostrophes typographiques U+2018–U+201B, qui terminent aussi la chaîne.
///
/// Refusés : `"`, que PowerShell 5.1 retire en appelant un programme ; une valeur
/// vide, qu'il ne transmet pas ; une valeur avec espace qui finit par `\`, qui
/// échapperait le guillemet qu'il ajoute autour.
fn quote_powershell(argument: &str) -> Result<Cow<'_, str>, Unquotable> {
    if argument.is_empty()
        || argument.contains('"')
        || (argument.contains(char::is_whitespace) && argument.ends_with('\\'))
    {
        return Err(Unquotable);
    }
    let safe = if argument.starts_with('-') {
        argument.chars().all(|character| character.is_ascii_alphanumeric() || character == '-')
    } else {
        argument
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || "_./:-".contains(character))
    };
    if safe {
        return Ok(Cow::Borrowed(argument));
    }
    let mut quoted = String::with_capacity(argument.len() + 2);
    quoted.push('\'');
    for character in argument.chars() {
        if matches!(character, '\'' | '\u{2018}'..='\u{201B}') {
            quoted.push(character);
        }
        quoted.push(character);
    }
    quoted.push('\'');
    Ok(Cow::Owned(quoted))
}

/// cmd. Sûrs : lettres et chiffres ASCII et `_ . / : , + @ = -`. Sinon `"…"`, les
/// `\` finaux doublés (le programme lirait `\"` comme un guillemet échappé).
/// Refusés : `"`, `%` et `!`, que cmd développe même entre guillemets.
fn quote_cmd(argument: &str) -> Result<Cow<'_, str>, Unquotable> {
    if argument.contains(['"', '%', '!']) {
        return Err(Unquotable);
    }
    let safe = !argument.is_empty()
        && argument
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || "_./:,+@=-".contains(character));
    if safe {
        return Ok(Cow::Borrowed(argument));
    }
    let trailing = argument.len() - argument.trim_end_matches('\\').len();
    Ok(Cow::Owned(format!("\"{argument}{}\"", "\\".repeat(trailing))))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quoted(argument: &str, shell: ShellKind) -> Option<String> {
        quote(argument, shell).ok().map(Cow::into_owned)
    }

    /// Valeurs difficiles : citations, substitutions, opérateurs, tête spéciale,
    /// vide, espaces, non ASCII.
    const INPUTS: &[&str] = &[
        "'",
        "\\",
        "\\'",
        "\"",
        "\u{2018}",
        "\u{2019}",
        "\u{201A}",
        "\u{201B}",
        "$(x)",
        "`x`",
        "%PATH%",
        "!x!",
        ";|&<>()",
        "=x",
        "~x",
        "-x",
        "",
        " a  b ",
        "é",
        "*",
        "?",
        "[a]",
        "{a,b}",
        "#x",
        "%self",
        "a\\ b",
        "C:\\Program Files\\",
        "--opt=a.b",
        "-a.b",
    ];

    #[test]
    fn expected_quoting_for_each_shell() {
        /// Valeur, puis citation attendue pour POSIX, PowerShell et cmd.
        type Row = (&'static str, Option<&'static str>, Option<&'static str>, Option<&'static str>);
        let table: &[Row] = &[
            // (valeur, POSIX, PowerShell, cmd)
            (
                "gemini-2.5-flash",
                Some("gemini-2.5-flash"),
                Some("gemini-2.5-flash"),
                Some("gemini-2.5-flash"),
            ),
            ("a,b", Some("a,b"), Some("'a,b'"), Some("a,b")),
            ("@profil", Some("@profil"), Some("'@profil'"), Some("@profil")),
            ("it's", Some(r"'it'\''s'"), Some("'it''s'"), Some("\"it's\"")),
            ("a\\b", Some(r"'a'\\'b'"), Some(r"'a\b'"), Some(r#""a\b""#)),
            ("\u{2019}", Some("'\u{2019}'"), Some("'\u{2019}\u{2019}'"), Some("\"\u{2019}\"")),
            ("$(x)", Some("'$(x)'"), Some("'$(x)'"), Some("\"$(x)\"")),
            ("%PATH%", Some("'%PATH%'"), Some("'%PATH%'"), None),
            ("!x!", Some("'!x!'"), Some("'!x!'"), None),
            ("\"", Some("'\"'"), None, None),
            ("=x", Some("'=x'"), Some("'=x'"), Some("=x")),
            ("~x", Some("'~x'"), Some("'~x'"), Some("\"~x\"")),
            ("-x", Some("-x"), Some("-x"), Some("-x")),
            ("-a.b", Some("-a.b"), Some("'-a.b'"), Some("-a.b")),
            ("", Some("''"), None, Some("\"\"")),
            ("a b\\", Some(r"'a b'\\''"), None, Some(r#""a b\\""#)),
            ("é", Some("'é'"), Some("'é'"), Some("\"é\"")),
            ("a\nb", None, None, None),
            ("a\tb", None, None, None),
            ("a\0b", None, None, None),
            ("a\u{2028}b", None, None, None),
            ("a\u{85}b", None, None, None),
        ];
        for (input, posix, powershell, cmd) in table {
            assert_eq!(quoted(input, ShellKind::Posix).as_deref(), *posix, "POSIX {input:?}");
            assert_eq!(
                quoted(input, ShellKind::PowerShell).as_deref(),
                *powershell,
                "PowerShell {input:?}"
            );
            assert_eq!(quoted(input, ShellKind::Cmd).as_deref(), *cmd, "cmd {input:?}");
        }
    }

    #[test]
    fn an_unquotable_value_becomes_a_named_placeholder() {
        assert_eq!(quote_or_placeholder("a\nb", ShellKind::Posix, "modèle"), "<modèle>");
        assert_eq!(quote_or_placeholder("small", ShellKind::Posix, "modèle"), "small");
        assert_eq!(
            render_nemo(&["deps".to_owned(), "x\u{1b}[2J".to_owned()], ShellKind::Posix),
            "nemo deps <valeur>"
        );
    }

    #[test]
    fn the_original_command_is_rendered_without_lying_about_odd_arguments() {
        let os = |words: &[&str]| words.iter().map(OsString::from).collect::<Vec<_>>();
        assert_eq!(
            render_nemo_os(&os(&["courses", "list"]), ShellKind::Posix),
            "nemo courses list"
        );
        assert_eq!(
            render_nemo_os(&os(&["--vault", "mon vault", "doctor"]), ShellKind::Posix),
            "nemo --vault 'mon vault' doctor"
        );
        assert_eq!(
            render_nemo_os(&os(&["note", "a\nb"]), ShellKind::Posix),
            "nemo note <argument>"
        );
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStringExt;
            let raw = vec![OsString::from("doc"), OsString::from_vec(vec![0x66, 0xff, 0x6f])];
            assert_eq!(render_nemo_os(&raw, ShellKind::Posix), "nemo doc <argument>");
        }
    }

    #[test]
    fn the_final_doctor_targets_the_vault_it_was_given() {
        let downloads = vec![vec!["deps".to_owned(), "tools".to_owned(), "install".to_owned()]];
        let vault = Some(Path::new("/data/mon vault"));
        assert_eq!(
            render_chain_then_doctor(&downloads, vault, ShellKind::Posix),
            "nemo deps tools install; nemo --vault '/data/mon vault' doctor"
        );
        assert_eq!(
            render_chain_then_doctor(&[], vault, ShellKind::Posix),
            "nemo --vault '/data/mon vault' doctor"
        );
        assert_eq!(doctor_arguments(None), ["doctor"]);
    }

    #[test]
    fn downloads_chain_on_success_and_end_with_doctor() {
        let downloads = vec![
            vec!["deps".to_owned(), "tools".to_owned(), "install".to_owned(), "ffmpeg".to_owned()],
            vec![
                "deps".to_owned(),
                "asr-models".to_owned(),
                "download".to_owned(),
                "small".to_owned(),
            ],
        ];
        assert_eq!(
            render_chain_then_doctor(&downloads, None, ShellKind::Posix),
            "nemo deps tools install ffmpeg && nemo deps asr-models download small; nemo doctor"
        );
        assert_eq!(
            render_chain_then_doctor(&downloads, None, ShellKind::Cmd),
            "nemo deps tools install ffmpeg && nemo deps asr-models download small & nemo doctor"
        );
        assert_eq!(
            render_chain_then_doctor(&downloads, None, ShellKind::PowerShell),
            "nemo deps tools install ffmpeg; if ($?) { nemo deps asr-models download small }; nemo doctor"
        );
        assert_eq!(render_chain_then_doctor(&[], None, ShellKind::PowerShell), "nemo doctor");
        assert_eq!(
            ShellKind::for_hints(),
            if cfg!(windows) { ShellKind::PowerShell } else { ShellKind::Posix }
        );
    }

    /// Chaque valeur citée, relue par un vrai shell, redonne la valeur d'origine.
    #[cfg(unix)]
    #[test]
    fn posix_quoting_round_trips_through_real_shells() -> Result<(), Box<dyn std::error::Error>> {
        let mut tried = 0;
        for program in ["sh", "bash", "zsh", "fish"] {
            for input in INPUTS {
                let Ok(argument) = quote(input, ShellKind::Posix) else { continue };
                let script = format!("printf '%s' {argument}");
                let output = match std::process::Command::new(program)
                    .args(["-c", &script])
                    .env_remove("ENV")
                    .stdin(std::process::Stdio::null())
                    .output()
                {
                    Ok(output) => output,
                    // ShellKind absent de la machine : il n'est pas vérifié.
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => break,
                    Err(error) => return Err(error.into()),
                };
                assert!(output.status.success(), "{program} {script}: {output:?}");
                assert_eq!(String::from_utf8(output.stdout)?, *input, "{program} {script}");
                tried += 1;
            }
        }
        assert!(tried >= INPUTS.len(), "sh au moins doit être vérifié");
        Ok(())
    }

    /// Le conseil se copie tel quel : une fois `…` remplacé par la clé, la ligne
    /// définit la variable.
    #[test]
    fn the_variable_line_sets_the_key_once_the_placeholder_is_filled() {
        let lines = ShellKind::ALL.map(|shell| set_variable_line("OPENAI_API_KEY", shell));
        assert_eq!(
            lines,
            [
                r#"export OPENAI_API_KEY="…""#,
                r#"$env:OPENAI_API_KEY = "…""#,
                r#"set "OPENAI_API_KEY=…""#,
            ]
        );
    }

    #[cfg(unix)]
    #[test]
    fn the_posix_variable_line_works_in_sh() -> Result<(), Box<dyn std::error::Error>> {
        let key = "sk-proj-Ab3_x-9Zq";
        let line = set_variable_line("NEMO_SHELL_TEST_KEY", ShellKind::Posix).replace('…', key);
        let output = std::process::Command::new("sh")
            .args(["-c", &format!("{line}; printf '%s' \"$NEMO_SHELL_TEST_KEY\"")])
            .env_remove("ENV")
            .stdin(std::process::Stdio::null())
            .output()?;
        assert!(output.status.success(), "{output:?}");
        assert_eq!(String::from_utf8(output.stdout)?, key);
        Ok(())
    }

    #[test]
    fn every_shell_refuses_or_quotes_each_input() {
        for shell in ShellKind::ALL {
            for input in INPUTS {
                if let Ok(argument) = quote(input, shell) {
                    assert!(!argument.is_empty(), "{shell:?} {input:?}");
                }
            }
        }
    }
}
