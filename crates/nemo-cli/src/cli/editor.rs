//! Résolution et analyse de la commande de l'éditeur externe (`NEMO_EDITOR`, `VISUAL`, `EDITOR`).

use super::*;

fn parse_editor_command(specification: &str) -> Result<Vec<String>> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut quote = None;
    // Suite d'antislashs en attente entre guillemets doubles. Comme sous Windows, seule une
    // suite suivie d'un guillemet est interprétée (2n antislashs et `"` donnent n antislashs
    // et ferment le guillemet, 2n+1 donnent n antislashs et un guillemet littéral) ; ailleurs
    // les antislashs restent tels quels, pour que `C:\Program Files` ou un chemin réseau
    // `\\serveur\partage` gardent leurs séparateurs.
    let mut backslashes = 0_usize;
    let mut started = false;
    for character in specification.chars() {
        if character == '\\' && quote == Some('"') {
            backslashes += 1;
            started = true;
            continue;
        }
        if backslashes > 0 {
            if character == '"' && quote == Some('"') {
                current.extend(std::iter::repeat_n('\\', backslashes / 2));
                if backslashes % 2 == 1 {
                    current.push('"');
                    backslashes = 0;
                    continue;
                }
                backslashes = 0;
            } else {
                current.extend(std::iter::repeat_n('\\', backslashes));
                backslashes = 0;
            }
        }
        match character {
            '\'' | '"' if quote.is_none() => {
                quote = Some(character);
                started = true;
            }
            '\'' | '"' if quote == Some(character) => quote = None,
            character if character.is_whitespace() && quote.is_none() => {
                if started {
                    parts.push(std::mem::take(&mut current));
                    started = false;
                }
            }
            _ => {
                current.push(character);
                started = true;
            }
        }
    }
    current.extend(std::iter::repeat_n('\\', backslashes));
    if quote.is_some() {
        bail!("spécification d'éditeur incomplète : guillemet ou échappement non fermé");
    }
    if started {
        parts.push(current);
    }
    if parts.is_empty() || parts[0].trim().is_empty() {
        bail!("spécification d'éditeur vide");
    }
    Ok(parts)
}

/// Désigne le fichier à lancer pour un éditeur : un nom simple est cherché dans le `PATH`
/// avec les suffixes de `PATHEXT` sous Windows (`code` trouve `code.cmd`) ; un chemin doit
/// exister. Un éditeur introuvable donne une erreur qui dit où le corriger.
pub(super) fn locate_editor_program(program: &OsString) -> Result<OsString> {
    let missing = || {
        anyhow::anyhow!(
            "éditeur « {} » introuvable : vérifie NEMO_EDITOR, VISUAL ou EDITOR (ou passe --editor) ; \
             sous Windows, un script s'écrit avec son suffixe, par exemple « code.cmd --wait »",
            program.to_string_lossy()
        )
    };
    let Some(name) = program.to_str() else {
        return Ok(program.clone());
    };
    let has_separator = name.contains('/') || (cfg!(windows) && name.contains('\\'));
    if has_separator {
        let path = Path::new(name);
        if path.is_file() {
            return Ok(program.clone());
        }
        // Sous Windows, un chemin écrit sans suffixe (`C:\\Windows\\notepad`) se complète
        // avec ceux de `PATHEXT`, comme le fait le lancement d'un programme.
        return path_with_executable_extension(path)
            .map(PathBuf::into_os_string)
            .ok_or_else(missing);
    }
    nemo_deps::process::find_in_path(name).map(PathBuf::into_os_string).ok_or_else(missing)
}

/// Cherche le chemin complété par un suffixe exécutable de Windows (`PATHEXT`) ; toujours
/// vide ailleurs, où le suffixe fait partie du nom.
fn path_with_executable_extension(path: &Path) -> Option<PathBuf> {
    if !cfg!(windows) || path.extension().is_some() {
        return None;
    }
    let extensions = std::env::var("PATHEXT").unwrap_or_else(|_| ".EXE;.CMD;.BAT".to_owned());
    extensions.split(';').filter(|extension| !extension.is_empty()).find_map(|extension| {
        let mut candidate = path.as_os_str().to_owned();
        candidate.push(extension.to_ascii_lowercase());
        let candidate = PathBuf::from(candidate);
        candidate.is_file().then_some(candidate)
    })
}

pub(super) fn resolve_transcript_editor(
    explicit_program: Option<PathBuf>,
    explicit_arguments: Vec<String>,
) -> Result<Option<(OsString, Vec<OsString>)>> {
    if let Some(program) = explicit_program {
        return Ok(Some((
            program.into_os_string(),
            explicit_arguments.into_iter().map(OsString::from).collect(),
        )));
    }
    // Une variable définie mais vide (`EDITOR=`) ne désigne aucun éditeur :
    // on passe à la suivante au lieu d'échouer sur une spécification vide.
    let configured_editor =
        |name: &str| std::env::var(name).ok().filter(|value| !value.trim().is_empty()).ok_or(());
    let configured = configured_editor("NEMO_EDITOR")
        .or_else(|_| configured_editor("VISUAL"))
        .or_else(|_| configured_editor("EDITOR"));
    match configured {
        Ok(specification) => {
            let mut parts = parse_editor_command(&specification)?;
            let program = OsString::from(parts.remove(0));
            parts.extend(explicit_arguments);
            Ok(Some((program, parts.into_iter().map(OsString::from).collect())))
        }
        Err(_) if explicit_arguments.is_empty() => Ok(None),
        Err(_) => bail!("--editor-arg nécessite également --editor"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_editor_commands_with_quoted_paths_and_wait_arguments()
    -> Result<(), Box<dyn std::error::Error>> {
        let parsed =
            parse_editor_command(r#""C:\Program Files\Microsoft VS Code\Code.exe" --wait"#)?;
        assert_eq!(parsed[0], r#"C:\Program Files\Microsoft VS Code\Code.exe"#);
        assert_eq!(parsed[1], "--wait");
        Ok(())
    }

    #[test]
    fn parses_simple_editor_commands_without_a_shell() -> Result<(), Box<dyn std::error::Error>> {
        assert_eq!(
            parse_editor_command("zed --wait")?,
            vec!["zed".to_owned(), "--wait".to_owned()]
        );
        assert_eq!(parse_editor_command("nano")?, vec!["nano".to_owned()]);
        Ok(())
    }

    #[test]
    fn keeps_backslashes_literal_inside_double_quotes_except_before_a_quote()
    -> Result<(), Box<dyn std::error::Error>> {
        assert_eq!(
            parse_editor_command(r#""\\srv\partage\ed.exe" -w"#)?[0],
            r"\\srv\partage\ed.exe"
        );
        assert_eq!(parse_editor_command(r#"ed "a\"b" c"#)?, vec!["ed", r#"a"b"#, "c"]);
        assert_eq!(parse_editor_command(r#"ed "x\\\"b""#)?[1], r#"x\"b"#);
        assert_eq!(parse_editor_command(r#"ed "C:\dir\\" c"#)?, vec!["ed", r"C:\dir\", "c"]);
        Ok(())
    }

    #[test]
    fn a_missing_editor_names_the_variables_and_the_cmd_suffix() {
        let message = locate_editor_program(&OsString::from("nemo-editeur-inexistant-xyz"))
            .err()
            .map(|error| error.to_string())
            .unwrap_or_default();
        assert!(message.contains("NEMO_EDITOR") && message.contains("code.cmd"), "{message}");
        assert!(locate_editor_program(&OsString::from("/nemo/absent/ed")).is_err());
    }

    #[test]
    fn an_existing_editor_path_is_kept() -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let editor = directory.path().join("ed");
        std::fs::write(&editor, "")?;
        let program = editor.clone().into_os_string();
        assert_eq!(locate_editor_program(&program)?, program);
        Ok(())
    }
}
