//! Lecture de `defaults.toml`, partagée par la CLI et l'application.
//!
//! Un seul chargeur, un seul message : quel que soit le problème (fichier
//! illisible, TOML invalide, valeur refusée), l'utilisateur apprend quel fichier
//! corriger et comment repartir des valeurs livrées.

use std::path::{Path, PathBuf};

use thiserror::Error;

use crate::DefaultsRegistry;

/// Taille maximale lue : le fichier ne contient que quelques dizaines de clés.
pub const MAX_USER_DEFAULTS_BYTES: u64 = 1024 * 1024;

/// `defaults.toml` ne peut pas être utilisé.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum UserDefaultsFileError {
    /// Fichier inaccessible, trop gros, non UTF-8 ou TOML invalide.
    #[error(
        "le fichier de préférences {} est illisible ({detail}). Corrige-le, ou repars des valeurs livrées avec `nemo config defaults reset` (une copie de l'ancien fichier est conservée).",
        path.display()
    )]
    Unreadable {
        /// Fichier en cause.
        path: PathBuf,
        /// Cause, sur une ligne.
        detail: String,
    },
    /// Lien symbolique ou fichier non régulier : `nemo config defaults reset`
    /// refuse aussi ce fichier, le remplacer est la seule réparation.
    #[error(
        "le fichier de préférences {} doit être un fichier régulier, pas un lien symbolique ni un autre type de fichier. Remplace-le par un fichier régulier (par exemple une copie du fichier visé), puis relance la commande.",
        path.display()
    )]
    NotRegular {
        /// Fichier en cause.
        path: PathBuf,
    },
    /// Écrit par une version plus récente de Nemo.
    #[error(
        "le fichier de préférences {} vient d'une version plus récente de Nemo (format {version}, cette version lit le format {expected}). Mets Nemo à jour, ou repars des valeurs livrées avec `nemo config defaults reset` (une copie de l'ancien fichier est conservée).",
        path.display()
    )]
    NewerVersion {
        /// Fichier en cause.
        path: PathBuf,
        /// Format du fichier.
        version: u32,
        /// Format que cette version lit.
        expected: u32,
    },
    /// Lisible, mais une clé ou une valeur est refusée.
    #[error(
        "le fichier de préférences {} contient une valeur refusée : {detail}. Corrige-la, retire la clé avec `nemo config defaults reset <clé>`, ou repars des valeurs livrées avec `nemo config defaults reset` (une copie de l'ancien fichier est conservée).",
        path.display()
    )]
    Invalid {
        /// Fichier en cause.
        path: PathBuf,
        /// Clé et valeurs acceptées.
        detail: String,
    },
}

/// Contenu brut du fichier ; `None` s'il n'existe pas.
fn read_text(path: &Path) -> Result<Option<String>, UserDefaultsFileError> {
    nemo_fs::read_bounded_to_string(path, MAX_USER_DEFAULTS_BYTES).map_err(|error| {
        if error.kind() == std::io::ErrorKind::InvalidInput {
            return UserDefaultsFileError::NotRegular { path: path.to_path_buf() };
        }
        // `nemo_fs` nomme déjà le fichier : le détail n'a pas à le répéter.
        let text = error.to_string();
        let shown = path.display().to_string();
        let detail = text.strip_prefix(&shown).map_or(text.as_str(), str::trim_start);
        unreadable(path, detail.to_owned())
    })
}

fn unreadable(path: &Path, detail: String) -> UserDefaultsFileError {
    UserDefaultsFileError::Unreadable { path: path.to_path_buf(), detail }
}

/// Erreur TOML sur une ligne : message et numéro de ligne, sans l'extrait
/// multiligne que `Display` ajoute.
fn toml_detail(text: &str, error: &toml::de::Error) -> String {
    match error.span() {
        Some(span) => {
            let line = text.get(..span.start).map_or(1, |before| before.matches('\n').count() + 1);
            format!("ligne {line} : {}", error.message())
        }
        None => error.message().to_owned(),
    }
}

/// Vérifie seulement que le fichier est un TOML lisible. La migration ASR relit
/// le fichier à sa façon : l'appeler d'abord donne le bon message pour une
/// simple faute de syntaxe.
pub fn check_user_defaults_syntax(path: &Path) -> Result<(), UserDefaultsFileError> {
    let Some(text) = read_text(path)? else {
        return Ok(());
    };
    toml::from_str::<toml::Table>(&text)
        .map(|_| ())
        .map_err(|error| unreadable(path, toml_detail(&text, &error)))
}

/// Lit `defaults.toml` sans valider ses valeurs : un reset doit pouvoir réparer
/// un fichier dont une valeur est refusée. Fichier absent : registre vide.
pub fn read_user_defaults(path: &Path) -> Result<DefaultsRegistry, UserDefaultsFileError> {
    let Some(text) = read_text(path)? else {
        return Ok(DefaultsRegistry::default());
    };
    let registry: DefaultsRegistry =
        toml::from_str(&text).map_err(|error| unreadable(path, toml_detail(&text, &error)))?;
    let expected = DefaultsRegistry::CURRENT_SCHEMA_VERSION;
    if registry.schema_version > expected {
        return Err(UserDefaultsFileError::NewerVersion {
            path: path.to_path_buf(),
            version: registry.schema_version,
            expected,
        });
    }
    if registry.schema_version < expected {
        return Err(unreadable(
            path,
            format!("format {} que cette version ne lit plus", registry.schema_version),
        ));
    }
    Ok(registry)
}

/// Lit et valide `defaults.toml`.
pub fn load_user_defaults(path: &Path) -> Result<DefaultsRegistry, UserDefaultsFileError> {
    let registry = read_user_defaults(path)?;
    registry.validate().map_err(|error| UserDefaultsFileError::Invalid {
        path: path.to_path_buf(),
        detail: match error {
            crate::UserDefaultsError::Invalid(detail)
            | crate::UserDefaultsError::NotFound(detail) => detail,
        },
    })?;
    Ok(registry)
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn a_missing_file_is_an_empty_registry() -> TestResult {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("defaults.toml");
        check_user_defaults_syntax(&path)?;
        assert_eq!(load_user_defaults(&path)?, DefaultsRegistry::default());
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn a_symbolic_link_is_not_sent_to_a_reset_that_refuses_it() -> TestResult {
        let directory = tempfile::tempdir()?;
        let target = directory.path().join("dotfiles.toml");
        std::fs::write(&target, "schema_version = 2\n")?;
        let path = directory.path().join("defaults.toml");
        std::os::unix::fs::symlink(&target, &path)?;
        for error in [
            load_user_defaults(&path).err().ok_or("erreur attendue")?,
            check_user_defaults_syntax(&path).err().ok_or("erreur attendue")?,
        ] {
            assert!(matches!(error, UserDefaultsFileError::NotRegular { .. }), "{error}");
            let message = error.to_string();
            assert!(!message.contains("defaults reset"), "{message}");
            assert!(message.contains("lien symbolique"), "{message}");
        }
        Ok(())
    }

    #[test]
    fn the_unreadable_detail_does_not_repeat_the_path() -> TestResult {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("defaults.toml");
        std::fs::write(&path, vec![b' '; usize::try_from(MAX_USER_DEFAULTS_BYTES)? + 1])?;
        let message = load_user_defaults(&path).err().ok_or("erreur attendue")?.to_string();
        assert!(message.contains("dépasse la limite"), "{message}");
        assert_eq!(message.matches(&path.display().to_string()).count(), 1, "{message}");
        Ok(())
    }

    #[test]
    fn a_syntax_error_gives_one_line_with_the_recovery_command() -> TestResult {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("defaults.toml");
        std::fs::write(&path, "schema_version = 2\n[values\nquiz.count = \"5\"\n")?;
        let error = check_user_defaults_syntax(&path).err().ok_or("erreur attendue")?;
        let message = error.to_string();
        assert!(!message.contains('\n'), "{message}");
        assert!(message.contains("ligne 2"), "{message}");
        assert!(message.contains("nemo config defaults reset"), "{message}");
        assert!(matches!(load_user_defaults(&path), Err(UserDefaultsFileError::Unreadable { .. })));
        Ok(())
    }

    #[test]
    fn a_newer_format_and_a_refused_value_are_told_apart() -> TestResult {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("defaults.toml");
        std::fs::write(&path, "schema_version = 3\n[values]\n")?;
        assert!(matches!(
            load_user_defaults(&path),
            Err(UserDefaultsFileError::NewerVersion { version: 3, expected: 2, .. })
        ));
        std::fs::write(&path, "schema_version = 2\n[values]\n\"quiz.count\" = \"500\"\n")?;
        assert!(read_user_defaults(&path).is_ok());
        let error = load_user_defaults(&path).err().ok_or("erreur attendue")?;
        assert!(matches!(error, UserDefaultsFileError::Invalid { .. }));
        assert!(error.to_string().contains("quiz.count"));
        Ok(())
    }
}
