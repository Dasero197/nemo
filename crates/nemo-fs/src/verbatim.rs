use std::path::{Path, PathBuf};

/// Retire le préfixe verbatim (`\\?\` ou `\\?\UNC\`) que `canonicalize` produit
/// sous Windows, pour afficher ou enregistrer un chemin lisible. Le travail porte
/// sur le texte du chemin : sans ce préfixe, le chemin est rendu tel quel.
#[must_use]
pub fn without_verbatim_prefix(path: &Path) -> PathBuf {
    let text = path.to_string_lossy();
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{rest}"));
    }
    match text.strip_prefix(r"\\?\") {
        Some(rest) => PathBuf::from(rest),
        None => path.to_path_buf(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_verbatim_prefix_is_removed() {
        assert_eq!(without_verbatim_prefix(Path::new(r"\\?\C:\a")), PathBuf::from(r"C:\a"));
    }

    #[test]
    fn a_verbatim_unc_prefix_becomes_a_plain_unc_path() {
        assert_eq!(without_verbatim_prefix(Path::new(r"\\?\UNC\h\s")), PathBuf::from(r"\\h\s"));
    }

    #[test]
    fn an_ordinary_path_is_left_alone() {
        assert_eq!(without_verbatim_prefix(Path::new("/a/b")), PathBuf::from("/a/b"));
        assert_eq!(without_verbatim_prefix(Path::new(r"C:\a")), PathBuf::from(r"C:\a"));
    }
}
