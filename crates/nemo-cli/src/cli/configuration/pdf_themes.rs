use super::*;
use nemo_fs::ReadablePath;

pub(crate) fn pdf_themes_directory() -> Result<PathBuf> {
    Ok(pdf_export::themes_directory(&user_config_directory()?))
}

/// `nemo config pdf theme`.
pub(crate) fn run_pdf_theme_command(command: PdfThemeCommand, json_output: bool) -> Result<()> {
    let directory = pdf_themes_directory()?;
    match command {
        PdfThemeCommand::List => {
            let listing = pdf_export::list_themes(&directory)?;
            let themes = listing.themes;
            // Un nom hors UTF-8 ne se sérialise pas : on le rend avec remplacement.
            let ignored: Vec<String> =
                listing.ignored.iter().map(|path| path.to_string_lossy().into_owned()).collect();
            let incomplete: Vec<String> =
                listing.incomplete.iter().map(|path| path.to_string_lossy().into_owned()).collect();
            if json_output {
                emit(
                    true,
                    &serde_json::json!({
                        "status": "themes_listed",
                        "themes": themes,
                        "ignored": ignored,
                        "incomplete": incomplete,
                    }),
                )?;
            } else if themes.is_empty() {
                crate::nemo_println!("Aucun thème PDF installé.");
            } else {
                for theme in themes {
                    crate::nemo_println!("{theme}");
                }
            }
            if !json_output {
                for path in &listing.ignored {
                    crate::nemo_eprintln!(
                        "Avertissement : {} n'est pas un thème utilisable (nom hors lettres, chiffres, `-` et `_`, ou lien symbolique) ; renomme-le ou supprime-le.",
                        path.readable()
                    );
                }
                for path in &listing.incomplete {
                    crate::nemo_eprintln!(
                        "Avertissement : {} n'est pas un thème complet (theme.toml absent) ; supprime ce dossier, puis recrée le thème avec `nemo config pdf theme init <nom>`.",
                        path.readable()
                    );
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
                crate::nemo_println!("Thème créé : {}", path.readable());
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
        PdfThemeCommand::Demo { name, output, open } => {
            let theme_bundle = name
                .as_deref()
                .map(|theme_name| pdf_export::load_theme(&directory, theme_name))
                .transpose()?;
            let theme =
                theme_bundle.as_ref().map(|bundle| bundle.theme.clone()).unwrap_or_default();
            let document = pdf_export::demo_document()?;
            let default_name = name
                .as_deref()
                .map(|theme_name| format!("nemo-theme-demo-{theme_name}.pdf"))
                .unwrap_or_else(|| "nemo-theme-demo.pdf".to_owned());
            let output = output.unwrap_or_else(|| PathBuf::from(default_name));
            let manifest = pdf_export::compile_pdf_document(
                &document,
                &theme,
                theme_bundle.as_ref(),
                &output,
            )?;
            let output = fs::canonicalize(&output).with_context(|| {
                format!("résolution du PDF de démonstration {}", output.readable())
            })?;
            let manifest = fs::canonicalize(&manifest)
                .with_context(|| format!("résolution du manifeste PDF {}", manifest.readable()))?;
            if open {
                open_in_system_app(&output)?;
            }
            let item_count =
                document.sections.iter().map(|section| section.items.len()).sum::<usize>();
            let payload = serde_json::json!({
                "status": "theme_demo_created",
                "theme": name.as_deref().unwrap_or("built_in"),
                "path": output,
                "manifest_path": manifest,
                "item_count": item_count,
                "category_count": document.selected_categories.len(),
                "opened": open,
            });
            let mut model = presentation_from_data("Aperçu du template Typst", &payload)?;
            let mut details = KeyValueGroup::with_title("Fichiers générés");
            details.add("PDF", output.readable()).add("Manifeste", manifest.readable()).add(
                "Dataset",
                format!(
                    "{} · {}",
                    crate::cli::handlers::count_noun(
                        document.selected_categories.len() as u64,
                        "catégorie",
                        "catégories"
                    ),
                    crate::cli::handlers::count_noun(item_count as u64, "élément", "éléments"),
                ),
            );
            model.add_key_values(details);
            emit_presentation(json_output, &model)?;
        }
    }
    Ok(())
}

pub(crate) fn read_pdf_theme_file(path: &Path) -> Result<PdfTheme> {
    let metadata = fs::symlink_metadata(path)
        .with_context(|| format!("lecture des métadonnées du thème PDF {}", path.readable()))?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        bail!(
            "le thème PDF doit être un fichier régulier, pas un lien symbolique : {}",
            path.readable()
        );
    }
    if metadata.len() > MAX_THEME_TOML_BYTES as u64 {
        bail!("le thème PDF dépasse la limite de {MAX_THEME_TOML_BYTES} octets");
    }
    let source = fs::read_to_string(path)
        .with_context(|| format!("lecture UTF-8 du thème PDF {}", path.readable()))?;
    PdfTheme::from_toml(&source)
        .with_context(|| format!("analyse et validation du thème PDF {}", path.readable()))
}

#[cfg(test)]
mod directory_tests {
    use super::*;

    #[test]
    fn pdf_themes_live_under_the_nemo_config_directory() -> Result<()> {
        let expected = pdf_export::themes_directory(&nemo_config::user_config_directory()?);
        assert_eq!(pdf_themes_directory()?, expected);
        Ok(())
    }
}
