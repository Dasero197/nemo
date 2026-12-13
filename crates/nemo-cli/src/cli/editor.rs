//! Résolution et analyse de la commande de l'éditeur externe (`NEMO_EDITOR`, `VISUAL`, `EDITOR`).

use super::*;

fn parse_editor_command(specification: &str) -> Result<Vec<String>> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut quote = None;
    let mut escaped = false;
    let mut started = false;
    for character in specification.chars() {
        if escaped {
            // Dans une variable d'environnement Windows, `C:\Program Files` doit
            // conserver ses antislashs. Seuls `\\` et `\"` sont des échappements
            // dans une chaîne entre guillemets doubles.
            if character != '\\' && character != '"' {
                current.push('\\');
            }
            current.push(character);
            escaped = false;
            started = true;
            continue;
        }
        match character {
            '\\' if quote == Some('"') => {
                escaped = true;
                started = true;
            }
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
    if escaped || quote.is_some() {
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
}
