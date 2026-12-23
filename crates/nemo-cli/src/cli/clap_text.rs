//! Textes que clap écrit lui-même (titres, indicateurs d'aide et de version, sous-commande
//! `help`, annotations entre crochets), traduits en un seul endroit.
//!
//! clap n'expose aucun réglage pour ces textes : l'aide est rendue puis passée dans
//! [`localize`], que la sortie de `nemo --help`, de `nemo help <commande>` et des erreurs
//! d'arguments traversent. `docs/cli-reference.md` reproduit ce rendu. Le préfixe `error:`
//! de clap reste tel quel, par décision.

/// Titres de section, au mot près et seuls sur leur ligne.
const HEADINGS: [(&str, &str); 3] =
    [("Commands:", "Commandes :"), ("Arguments:", "Arguments :"), ("Options:", "Options :")];

/// Phrases et annotations de clap, de la plus longue à la plus courte pour qu'aucune ne
/// recouvre une autre.
const PHRASES: [(&str, &str); 13] = [
    ("Print help (see more with '--help')", "Affiche l'aide (plus de détails avec `--help`)"),
    ("Print help (see a summary with '-h')", "Affiche l'aide (résumé avec `-h`)"),
    (
        "Print this message or the help of the given subcommand(s)",
        "Affiche ce message ou l'aide des sous-commandes données",
    ),
    ("Print help for the subcommand(s)", "Affiche l'aide des sous-commandes"),
    ("Print help", "Affiche l'aide"),
    ("Print version", "Affiche la version"),
    ("For more information, try '--help'.", "Pour en savoir plus, essaie `--help`."),
    ("[possible values: ", "[valeurs possibles : "),
    ("[default: ", "[défaut : "),
    ("[env: ", "[variable : "),
    ("[aliases: ", "[alias : "),
    ("[alias: ", "[alias : "),
    ("[short aliases: ", "[alias courts : "),
];

/// Le texte de clap avec ses mots en français ; ce que l'application a écrit n'est pas touché.
pub(crate) fn localize(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 64);
    // Le conseil de clap pour un nombre négatif (`-- -1`) ne s'applique pas : il est retiré.
    let mut negative_number = false;
    let mut tip_removed = false;
    for (index, line) in text.split('\n').enumerate() {
        if negative_number && line.trim_start().starts_with("tip: to pass ") {
            tip_removed = true;
            continue;
        }
        if index > 0 {
            out.push('\n');
        }
        negative_number |= line
            .trim_start()
            .strip_prefix("error: ")
            .is_some_and(|rest| unexpected_negative_number(rest).is_some());
        if let Some(rest) = line.strip_prefix("Usage: ") {
            out.push_str("Utilisation : ");
            out.push_str(&localize_phrases(rest));
            continue;
        }
        if line.trim() == "Possible values:" {
            let indent = &line[..line.len() - line.trim_start().len()];
            out.push_str(indent);
            out.push_str("Valeurs possibles :");
            continue;
        }
        if let Some((_, french)) = HEADINGS.iter().find(|(english, _)| line == *english) {
            out.push_str(french);
            continue;
        }
        out.push_str(&localize_error_line(&localize_phrases(line)));
    }
    if tip_removed {
        out = out.replace("\n\n\n", "\n\n");
    }
    out
}

fn localize_phrases(line: &str) -> String {
    let mut line = line.to_owned();
    for (english, french) in PHRASES {
        if line.contains(english) {
            line = line.replace(english, french);
        }
    }
    line
}

/// Phrases à trous des erreurs d'arguments de clap : `(anglais, français)`, chacune écrite
/// comme les morceaux de texte fixe qui entourent les valeurs variables (nom, valeur, liste).
/// Le dernier morceau peut être vide.
const ERROR_PATTERNS: [(&[&str], &[&str]); 25] = [
    (&["unrecognized subcommand ", ""], &["sous-commande inconnue ", ""]),
    (&["unexpected argument ", " found"], &["argument inattendu ", ""]),
    (
        &["a value is required for ", " but none was supplied"],
        &["une valeur est requise pour ", ""],
    ),
    (&["a similar subcommand exists: ", ""], &["une sous-commande proche existe : ", ""]),
    (&["a similar argument exists: ", ""], &["un argument proche existe : ", ""]),
    (&["some similar subcommands exist: ", ""], &["des sous-commandes proches existent : ", ""]),
    (&["some similar arguments exist: ", ""], &["des arguments proches existent : ", ""]),
    (&["to pass ", " as a value, use ", ""], &["pour passer ", " comme valeur, utilise ", ""]),
    (
        &["the argument ", " cannot be used with ", ""],
        &["l'argument ", " ne peut pas être utilisé avec ", ""],
    ),
    (
        &["the argument ", " cannot be used multiple times"],
        &["l'argument ", " ne peut pas être répété"],
    ),
    (&["some similar values exist: ", ""], &["des valeurs proches existent : ", ""]),
    (
        &["the following required arguments were not provided:"],
        &["les arguments suivants sont requis :"],
    ),
    (
        &["", " requires a subcommand but one was not provided"],
        &["", " exige une sous-commande, aucune n'est donnée"],
    ),
    (&["[subcommands: ", ""], &["[sous-commandes : ", ""]),
    (&["invalid value ", " for ", ": ", ""], &["valeur invalide ", " pour ", " : ", ""]),
    (&["invalid value ", " for ", ""], &["valeur invalide ", " pour ", ""]),
    (
        &["unexpected value ", " for ", " found; no more were expected"],
        &["valeur inattendue ", " pour ", " : aucune autre n'était attendue"],
    ),
    (
        &["equal sign is needed when assigning values to ", ""],
        &["un signe égal est requis pour donner une valeur à ", ""],
    ),
    (&["a similar value exists: ", ""], &["une valeur proche existe : ", ""]),
    (
        &["the argument ", " cannot be used with one or more of the other specified arguments"],
        &["l'argument ", " ne peut pas être utilisé avec les autres arguments donnés"],
    ),
    (
        &["the argument ", " cannot be used with:"],
        &["l'argument ", " ne peut pas être utilisé avec :"],
    ),
    (
        &["", " values required by ", "; only ", " was provided"],
        &["", " valeurs sont requises par ", " ; nombre de valeurs données : ", ""],
    ),
    (
        &["", " values required by ", "; only ", " were provided"],
        &["", " valeurs sont requises par ", " ; nombre de valeurs données : ", ""],
    ),
    (
        &["", " values required for ", " but ", " was provided"],
        &["", " valeurs sont requises pour ", " ; nombre de valeurs données : ", ""],
    ),
    (
        &["", " values required for ", " but ", " were provided"],
        &["", " valeurs sont requises pour ", " ; nombre de valeurs données : ", ""],
    ),
];

/// Messages des analyseurs de valeurs de la bibliothèque standard, que clap recopie après
/// `valeur invalide … :` sans les traduire.
const REASONS: [(&str, &str); 10] = [
    ("invalid digit found in string", "ce n'est pas un nombre entier"),
    ("cannot parse integer from empty string", "la valeur est vide, un nombre entier est attendu"),
    ("number too large to fit in target type", "le nombre est trop grand"),
    ("number too small to fit in target type", "le nombre est trop petit"),
    ("number would be negative", "un nombre négatif n'est pas admis"),
    ("number would be zero for non-zero type", "zéro n'est pas admis"),
    ("invalid float literal", "ce n'est pas un nombre décimal"),
    ("cannot parse float from empty string", "la valeur est vide, un nombre est attendu"),
    ("provided string was not `true` or `false`", "attendu : `true` ou `false`"),
    ("too many characters in string", "un seul caractère est attendu"),
];

/// Traduit la raison qui suit `valeur invalide … : ` : messages de la bibliothèque standard
/// et bornes (`-1 is not in 0..=255`).
fn localize_reason(translated: &str) -> String {
    let Some((head, reason)) = translated.rsplit_once(" : ") else {
        return translated.to_owned();
    };
    if !translated.starts_with("valeur invalide ") {
        return translated.to_owned();
    }
    if let Some((_, french)) = REASONS.iter().find(|(english, _)| reason == *english) {
        return format!("{head} : {french}");
    }
    if let Some((value, bounds)) = reason.split_once(" is not in ") {
        let french = match bounds.split_once("..") {
            Some((low, high)) => {
                let (inclusive, max) = match high.strip_prefix('=') {
                    Some(max) => (true, max),
                    None => (false, high),
                };
                match (low.is_empty(), max.is_empty(), inclusive) {
                    (false, true, _) => format!("{value} est inférieur au minimum {low}"),
                    (true, false, true) => format!("{value} dépasse le maximum {max}"),
                    (false, false, true) => {
                        format!("{value} n'est pas compris entre {low} et {max}")
                    }
                    _ => format!("{value} n'est pas dans l'intervalle {bounds}"),
                }
            }
            None => format!("{value} n'est pas dans l'intervalle {bounds}"),
        };
        return format!("{head} : {french}");
    }
    translated.to_owned()
}

/// Un argument inattendu qui est un nombre négatif (`-1`, `-0,5`).
fn unexpected_negative_number(text: &str) -> Option<&str> {
    let value = text.strip_prefix("unexpected argument '")?.strip_suffix("' found")?;
    let digits = value.strip_prefix('-')?;
    (digits.starts_with(|c: char| c.is_ascii_digit() || c == '.' || c == ',')).then_some(value)
}

/// Remplace `pattern` par sa version française si `text` en a exactement la forme.
fn apply_pattern(text: &str, english: &[&str], french: &[&str]) -> Option<String> {
    let (first, rest) = english.split_first()?;
    let mut remaining = text.strip_prefix(first)?;
    let mut out = String::from(french[0]);
    for (index, literal) in rest.iter().enumerate() {
        let last = index + 1 == rest.len();
        let value = if last {
            let value = remaining.strip_suffix(literal)?;
            remaining = "";
            value
        } else {
            let (value, tail) = remaining.split_once(literal)?;
            remaining = tail;
            value
        };
        out.push_str(value);
        out.push_str(french[index + 1]);
    }
    remaining.is_empty().then_some(out)
}

fn localize_error_line(line: &str) -> String {
    let indent = &line[..line.len() - line.trim_start().len()];
    let body = line.trim_start();
    let (prefix, rest) = match body.strip_prefix("error: ") {
        Some(rest) => ("error: ", rest),
        None => ("", body),
    };
    let (tip, text) = match rest.strip_prefix("tip: ") {
        Some(after) => ("astuce : ", after),
        None => ("", rest),
    };
    if let Some(value) = unexpected_negative_number(text) {
        return format!(
            "{indent}{prefix}{tip}argument inattendu '{value}' : les valeurs négatives ne sont pas admises"
        );
    }
    let translated = ERROR_PATTERNS
        .iter()
        .find_map(|(english, french)| apply_pattern(text, english, french))
        .map(|text| localize_reason(&text));
    if translated.is_none() && tip.is_empty() {
        return line.to_owned();
    }
    format!("{indent}{prefix}{tip}{}", translated.as_deref().unwrap_or(text))
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory;

    use super::*;
    use crate::cli::Cli;

    /// Mots anglais qu'une page d'aide complète ne doit plus contenir.
    const ENGLISH: [&str; 13] = [
        "Possible values:",
        "Usage:",
        "Commands:",
        "Print help",
        "Print version",
        "Print this message",
        "[default:",
        "[possible values:",
        "[env:",
        "[alias:",
        "[aliases:",
        "For more information",
        "subcommand(s)",
    ];

    #[test]
    fn clap_words_become_french_and_the_rest_is_untouched() {
        let help = "Assistant\n\nUsage: nemo year [OPTIONS] <COMMAND>\n\nCommands:\n  help  Print this message or the help of the given subcommand(s)\n\nOptions:\n  -h, --help     Print help\n  -V, --version  Print version\n      --x <X>    Un réglage [default: 3] [possible values: a, b]\n";
        let french = localize(help);
        assert!(french.contains("Utilisation : nemo year [OPTIONS] <COMMAND>"), "{french}");
        assert!(french.contains("\nCommandes :\n"), "{french}");
        assert!(french.contains("\nOptions :\n"), "{french}");
        assert!(french.contains("Affiche l'aide\n"), "{french}");
        assert!(french.contains("Affiche la version"), "{french}");
        assert!(french.contains("Affiche ce message ou l'aide des sous-commandes données"));
        assert!(french.contains("[défaut : 3] [valeurs possibles : a, b]"), "{french}");
        assert!(french.contains("Un réglage"), "{french}");
        assert_eq!(
            localize("  Débruiteur\n\n          Possible values:\n          - a: x"),
            "  Débruiteur\n\n          Valeurs possibles :\n          - a: x"
        );
    }

    /// Chaque page d'aide de chaque commande, `help` compris, est rendue sans mot anglais de clap.
    #[test]
    fn argument_errors_are_french_except_the_error_prefix() {
        use clap::Parser;
        let cases: [(&[&str], &[&str]); 4] = [
            (&["nemo", "bogus"], &["sous-commande inconnue 'bogus'", "astuce : "]),
            (&["nemo", "course", "end"], &["les arguments suivants sont requis :"]),
            (&["nemo", "--bogus"], &["argument inattendu '--bogus'"]),
            (&["nemo", "year", "new", "--timezone"], &["une valeur est requise pour"]),
        ];
        for (args, expected) in cases {
            let Err(error) = Cli::try_parse_from(args) else {
                panic!("{args:?} doit être refusé")
            };
            let text = localize(error.to_string().trim_end());
            for word in expected {
                assert!(text.contains(word), "{args:?} : « {word} » absent :\n{text}");
            }
            for english in [
                "unrecognized",
                "unexpected argument",
                "requires a subcommand",
                "were not provided",
                "is required for",
                "tip:",
                "[subcommands:",
            ] {
                assert!(!text.contains(english), "{args:?} : « {english} » :\n{text}");
            }
        }
    }

    #[test]
    fn value_errors_and_standard_parser_messages_are_french() {
        use clap::Parser;
        let cases: [(&[&str], &str); 6] = [
            (
                &["nemo", "build", "--format", "zzz"],
                "valeur invalide 'zzz' pour '--format <FORMAT>'",
            ),
            (
                &["nemo", "config", "providers", "set-retry", "p", "--max-attempts", "abc"],
                "ce n'est pas un nombre entier",
            ),
            (
                &["nemo", "config", "providers", "set-retry", "p", "--max-attempts", ""],
                "la valeur est vide, un nombre entier est attendu",
            ),
            (
                &[
                    "nemo",
                    "config",
                    "providers",
                    "set-retry",
                    "p",
                    "--max-attempts",
                    "99999999999999999999",
                ],
                "le nombre est trop grand",
            ),
            (
                &["nemo", "config", "providers", "set-retry", "p", "--max-attempts=-1"],
                "-1 n'est pas compris entre 0 et 255",
            ),
            (
                &["nemo", "config", "providers", "set-retry", "p", "--max-attempts", "-1"],
                "argument inattendu '-1' : les valeurs négatives ne sont pas admises",
            ),
        ];
        for (args, expected) in cases {
            let Err(error) = Cli::try_parse_from(args) else {
                panic!("{args:?} doit être refusé")
            };
            let text = localize(error.to_string().trim_end());
            assert!(text.contains(expected), "{args:?} : « {expected} » absent :\n{text}");
            for english in [
                "invalid value",
                "invalid digit",
                "too large",
                "empty string",
                "is not in",
                "unexpected argument",
                "tip:",
            ] {
                assert!(!text.contains(english), "{args:?} : « {english} » :\n{text}");
            }
            assert!(!text.contains("\n\n\n"), "{text}");
        }
    }

    #[test]
    fn bounds_and_standard_messages_are_translated_one_by_one() {
        for (english, french) in [
            (
                "error: invalid value '1' for '--x <X>': 1 is not in 2..",
                "est inférieur au minimum 2",
            ),
            ("error: invalid value '9' for '--x <X>': 9 is not in ..=5", "dépasse le maximum 5"),
            (
                "error: invalid value 'a' for '--x <X>': invalid float literal",
                "ce n'est pas un nombre décimal",
            ),
            (
                "error: invalid value 'a' for '--x <X>': number would be negative",
                "un nombre négatif n'est pas admis",
            ),
            ("error: the argument '--a' cannot be used with:", "ne peut pas être utilisé avec :"),
            ("error: a similar value exists: 'pdf'", "une valeur proche existe : 'pdf'"),
            (
                "error: unrecognized subcommand 'stat'\n\n  tip: some similar subcommands exist: 'iterate', 'stats'",
                "des sous-commandes proches existent : 'iterate', 'stats'",
            ),
            (
                "  tip: some similar arguments exist: '--a', '--b'",
                "des arguments proches existent : '--a', '--b'",
            ),
            (
                "  tip: a similar subcommand exists: 'usage'",
                "une sous-commande proche existe : 'usage'",
            ),
        ] {
            let text = localize(english);
            assert!(text.contains(french), "{english} -> {text}");
        }
    }

    #[test]
    fn the_missing_subcommand_sentence_is_french() {
        assert_eq!(
            localize(
                "error: 'nemo year' requires a subcommand but one was not provided\n  [subcommands: new, list]"
            ),
            "error: 'nemo year' exige une sous-commande, aucune n'est donnée\n  [sous-commandes : new, list]"
        );
    }

    #[test]
    fn every_help_page_is_free_of_clap_english() {
        fn visit(command: &mut clap::Command, path: &mut Vec<String>, checked: &mut usize) {
            let rendered = localize(&command.render_long_help().to_string());
            for word in ENGLISH {
                assert!(
                    !rendered.contains(word),
                    "`{}` contient « {word} » :\n{rendered}",
                    path.join(" ")
                );
            }
            *checked += 1;
            let names: Vec<String> =
                command.get_subcommands().map(|sub| sub.get_name().to_owned()).collect();
            for name in names {
                if let Some(sub) = command.find_subcommand_mut(&name) {
                    path.push(name);
                    visit(sub, path, checked);
                    path.pop();
                }
            }
        }
        let mut command = Cli::command();
        command.build();
        let mut checked = 0;
        visit(&mut command, &mut vec!["nemo".to_owned()], &mut checked);
        assert!(checked > 100, "seulement {checked} pages vérifiées");
    }

    /// Identifiants des options communes à toutes les commandes : `docs/cli-reference.md` les
    /// décrit une seule fois, dans « Options globales », et ne les répète pas dans chaque bloc.
    const GLOBAL_OPTION_IDS: [&str; 9] =
        ["vault", "json", "quiet", "info", "debug", "no_interactive", "yes", "help", "version"];

    /// Contenu de l'aide d'une commande tel que la reproduit la référence : sans les options
    /// globales ni la sous-commande `help`, et sans la mise en page (retours à la ligne et
    /// retraits, que clap choisit selon la largeur et que la référence fixe à la main).
    fn reference_content(command: &clap::Command) -> String {
        let mut command = command.clone();
        for id in GLOBAL_OPTION_IDS {
            if command.get_arguments().any(|argument| argument.get_id() == id) {
                command = command.mut_arg(id, |argument| argument.hide(true));
            }
        }
        if command.find_subcommand("help").is_some() {
            command = command.mut_subcommand("help", |help| help.hide(true));
        }
        content_of(&localize(&command.render_long_help().to_string()))
    }

    /// Texte réduit à ses mots, hors titre du programme et marque `[OPTIONS]` : la référence et
    /// l'aide réelle se comparent sur leur contenu.
    fn content_of(text: &str) -> String {
        let text = text.trim_start().strip_prefix("Nemo").unwrap_or(text);
        text.split_whitespace().filter(|word| *word != "[OPTIONS]").collect::<Vec<_>>().join(" ")
    }

    /// L'aide visible parle de « jetons », jamais de « tokens » ni de
    /// « tokenizer » (les noms d'options, eux, restent tels quels).
    #[test]
    fn the_help_text_has_no_english_token_vocabulary() {
        fn visit(command: &clap::Command, path: &str, found: &mut Vec<String>) {
            let mut texts = vec![
                command.get_about().map(ToString::to_string).unwrap_or_default(),
                command.get_long_about().map(ToString::to_string).unwrap_or_default(),
            ];
            for argument in command.get_arguments() {
                texts.push(argument.get_help().map(ToString::to_string).unwrap_or_default());
                texts.push(argument.get_long_help().map(ToString::to_string).unwrap_or_default());
            }
            for text in texts {
                let lower = text.to_lowercase();
                if ["tokens", "tokenizer"].iter().any(|word| {
                    lower.split(|c: char| !c.is_alphanumeric() && c != '-').any(|w| w == *word)
                }) {
                    found.push(format!("{path} : {text}"));
                }
            }
            for sub in command.get_subcommands() {
                visit(sub, &format!("{path} {}", sub.get_name()), found);
            }
        }
        let mut command = Cli::command();
        command.build();
        let mut found = Vec::new();
        visit(&command, "nemo", &mut found);
        assert!(found.is_empty(), "anglicismes dans l'aide :\n{}", found.join("\n"));
    }

    /// Les blocs d'aide de `docs/cli-reference.md` sont des copies de l'aide réelle : chaque
    /// commande documentée y figure telle que clap la rend, et aucune n'a été oubliée.
    #[test]
    fn the_cli_reference_matches_the_real_help_of_every_command() {
        let reference = include_str!("../../../../docs/cli-reference.md");
        let mut blocks: std::collections::BTreeMap<String, String> =
            std::collections::BTreeMap::new();
        let mut lines = reference.lines();
        while let Some(line) = lines.next() {
            let Some(name) = line.strip_prefix("## `").and_then(|rest| rest.strip_suffix('`'))
            else {
                continue;
            };
            if !name.starts_with("nemo ") && name != "nemo" {
                continue;
            }
            let mut body = String::new();
            let mut inside = false;
            for line in lines.by_ref() {
                if line == "```text" {
                    inside = true;
                } else if inside && line == "```" {
                    break;
                } else if inside {
                    body.push_str(line);
                    body.push('\n');
                }
            }
            blocks.insert(name.to_owned(), body.trim_end().to_owned());
        }
        fn visit(
            command: &mut clap::Command,
            path: &mut Vec<String>,
            blocks: &std::collections::BTreeMap<String, String>,
            mismatches: &mut Vec<String>,
            seen: &mut usize,
        ) {
            let name = path.join(" ");
            if let Some(block) = blocks.get(&name) {
                *seen += 1;
                let real = reference_content(command);
                if real != content_of(block) {
                    mismatches
                        .push(format!("--- {name}\nréférence :\n{block}\naide réelle :\n{real}"));
                }
            }
            let names: Vec<String> =
                command.get_subcommands().map(|sub| sub.get_name().to_owned()).collect();
            for sub_name in names {
                if let Some(sub) = command.find_subcommand_mut(&sub_name) {
                    path.push(sub_name);
                    visit(sub, path, blocks, mismatches, seen);
                    path.pop();
                }
            }
        }
        let mut command = Cli::command();
        command.build();
        let mut mismatches = Vec::new();
        let mut seen = 0;
        visit(&mut command, &mut vec!["nemo".to_owned()], &blocks, &mut mismatches, &mut seen);
        assert!(seen > 100, "seulement {seen} blocs de la référence retrouvés");
        assert!(
            mismatches.is_empty(),
            "{} bloc(s) de docs/cli-reference.md diffèrent de l'aide réelle :\n{}",
            mismatches.len(),
            mismatches.join("\n")
        );
    }
}
