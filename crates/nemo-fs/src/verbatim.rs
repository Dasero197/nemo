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

/// Affichage d'un chemin à l'utilisateur : le préfixe verbatim de `canonicalize` n'y figure pas.
///
/// Les messages, avertissements et vues du produit passent par `readable()` plutôt que par
/// `Path::display`, pour qu'un chemin dérivé de la racine canonique du vault ne montre jamais
/// `\\?\C:\…` sous Windows. Seul l'affichage change : les opérations sur fichiers et les
/// contrôles d'appartenance gardent le chemin canonique.
pub trait ReadablePath {
    /// Le chemin tel qu'on le montre à l'utilisateur.
    fn readable(&self) -> String;
}

impl ReadablePath for Path {
    fn readable(&self) -> String {
        without_verbatim_prefix(self).display().to_string()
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
    fn readable_hides_the_verbatim_prefix_of_any_path_type() {
        assert_eq!(Path::new(r"\\?\C:\a").readable(), r"C:\a");
        assert_eq!(PathBuf::from(r"\\?\UNC\h\s").readable(), r"\\h\s");
        assert_eq!(Path::new("/a/b").readable(), "/a/b");
    }

    #[test]
    fn an_ordinary_path_is_left_alone() {
        assert_eq!(without_verbatim_prefix(Path::new("/a/b")), PathBuf::from("/a/b"));
        assert_eq!(without_verbatim_prefix(Path::new(r"C:\a")), PathBuf::from(r"C:\a"));
    }
}
