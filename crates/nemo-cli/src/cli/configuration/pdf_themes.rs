use super::*;

pub(crate) fn pdf_themes_directory() -> Result<PathBuf> {
    let directories = directories::ProjectDirs::from("org", "Nemo", "Nemo")
        .context("impossible de déterminer le répertoire de configuration utilisateur")?;
    Ok(pdf_export::themes_directory(directories.config_dir()))
}

pub(crate) fn run_pdf_theme_command(command: PdfCommand, json_output: bool) -> Result<()> {
    let PdfCommand::Theme { command } = command;
    let directory = pdf_themes_directory()?;
    match command {
        PdfThemeCommand::List => {
            let themes = pdf_export::list_themes(&directory)?;
            if json_output {
                emit(
                    true,
                    &serde_json::json!({
                        "status": "themes_listed",
                        "themes": themes,
                    }),
                )?;
            } else if themes.is_empty() {
                crate::nemo_println!("Aucun thème PDF installé.");
            } else {
                for theme in themes {
                    crate::nemo_println!("{theme}");
                }
            }
        }
        PdfThemeCommand::Init { name } => {
            pdf_export::initialize_theme(&directory, &name)?;
            let path = directory.join(&name);
            if json_output {
                emit(
                    true,
                    &serde_json::json!({
                        "status": "theme_created",
                        "name": name,
                        "path": path,
                    }),
                )?;
            } else {
                crate::nemo_println!("Thème créé : {}", path.display());
            }
        }
        PdfThemeCommand::Validate { name } => {
            pdf_export::validate_theme(&directory, &name)?;
            if json_output {
                emit(
                    true,
                    &serde_json::json!({
                        "status": "theme_validated",
                        "name": name,
                    }),
                )?;
            } else {
                crate::nemo_println!("Thème valide et compilé : {name}");
            }
        }
    }
    Ok(())
}

pub(crate) fn read_pdf_theme_file(path: &Path) -> Result<PdfTheme> {
    let metadata = fs::symlink_metadata(path)
        .with_context(|| format!("lecture des métadonnées du thème PDF {}", path.display()))?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        bail!(
            "le thème PDF doit être un fichier régulier, pas un lien symbolique : {}",
            path.display()
        );
    }
    if metadata.len() > MAX_THEME_TOML_BYTES as u64 {
        bail!("le thème PDF dépasse la limite de {MAX_THEME_TOML_BYTES} octets");
    }
    let source = fs::read_to_string(path)
        .with_context(|| format!("lecture UTF-8 du thème PDF {}", path.display()))?;
    PdfTheme::from_toml(&source)
        .with_context(|| format!("analyse et validation du thème PDF {}", path.display()))
}
