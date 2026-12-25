//! Mesure en lecture seule de l’occupation d’un ou plusieurs arbres.

use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
};

/// Mesures cumulées d’un arbre de fichiers.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TreeUsage {
    /// Nombre de fichiers ordinaires distincts comptés.
    pub files: u64,
    /// Taille apparente des fichiers, liens durs dédupliqués quand le système expose leur identité.
    pub apparent_bytes: u64,
    /// Blocs alloués; absent quand la plateforme ne les expose pas sans API non sûre.
    pub allocated_bytes: Option<u64>,
    /// Entrées de répertoire ou métadonnées que le processus n’a pas pu lire.
    pub inaccessible_entries: u64,
    /// Liens symboliques laissés hors du parcours.
    pub skipped_symlinks: u64,
}

/// Accumulateur partageable entre plusieurs racines pour éviter de recompter
/// un fichier accessible par plusieurs chemins canoniques ou liens durs connus.
#[derive(Debug, Default)]
pub struct UsageWalker {
    usage: TreeUsage,
    seen: HashSet<FileIdentity>,
    allocation_available: bool,
}

impl UsageWalker {
    /// Crée un accumulateur vide.
    #[must_use]
    pub fn new() -> Self {
        Self { allocation_available: true, ..Self::default() }
    }

    /// Ajoute un fichier ou parcourt un répertoire, sans suivre de liens symboliques.
    /// Les erreurs locales sont comptées et n’interrompent pas les autres racines.
    pub fn add_root(&mut self, root: impl AsRef<Path>) {
        let mut pending = vec![root.as_ref().to_path_buf()];
        while let Some(path) = pending.pop() {
            let metadata = match fs::symlink_metadata(&path) {
                Ok(metadata) => metadata,
                Err(_) => {
                    self.usage.inaccessible_entries =
                        self.usage.inaccessible_entries.saturating_add(1);
                    continue;
                }
            };
            if metadata.file_type().is_symlink() {
                self.usage.skipped_symlinks = self.usage.skipped_symlinks.saturating_add(1);
                continue;
            }
            if metadata.is_file() {
                self.add_file(&path, &metadata);
            } else if metadata.is_dir() {
                let entries = match fs::read_dir(&path) {
                    Ok(entries) => entries,
                    Err(_) => {
                        self.usage.inaccessible_entries =
                            self.usage.inaccessible_entries.saturating_add(1);
                        continue;
                    }
                };
                for entry in entries {
                    match entry {
                        Ok(entry) => pending.push(entry.path()),
                        Err(_) => {
                            self.usage.inaccessible_entries =
                                self.usage.inaccessible_entries.saturating_add(1);
                        }
                    }
                }
            }
        }
    }

    /// Renvoie les mesures cumulées.
    #[must_use]
    pub fn finish(mut self) -> TreeUsage {
        if !self.allocation_available {
            self.usage.allocated_bytes = None;
        }
        self.usage
    }

    fn add_file(&mut self, path: &Path, metadata: &fs::Metadata) {
        if let Some(identity) = file_identity(path, metadata)
            && !self.seen.insert(identity)
        {
            return;
        }
        self.usage.files = self.usage.files.saturating_add(1);
        self.usage.apparent_bytes = self.usage.apparent_bytes.saturating_add(metadata.len());
        if let Some(bytes) = allocated_bytes(metadata) {
            self.usage.allocated_bytes =
                Some(self.usage.allocated_bytes.unwrap_or_default().saturating_add(bytes));
        } else {
            self.allocation_available = false;
        }
    }
}

/// Mesure une racine en lecture seule, sans suivre les liens symboliques.
#[must_use]
pub fn measure_tree(root: impl AsRef<Path>) -> TreeUsage {
    let mut walker = UsageWalker::new();
    walker.add_root(root);
    walker.finish()
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum FileIdentity {
    #[cfg(unix)]
    Unix {
        device: u64,
        inode: u64,
    },
    Canonical(PathBuf),
}

fn file_identity(path: &Path, metadata: &fs::Metadata) -> Option<FileIdentity> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let inode = metadata.ino();
        if inode != 0 {
            return Some(FileIdentity::Unix { device: metadata.dev(), inode });
        }
    }
    #[cfg(not(unix))]
    let _ = metadata;
    fs::canonicalize(path).ok().map(FileIdentity::Canonical)
}

fn allocated_bytes(metadata: &fs::Metadata) -> Option<u64> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Some(metadata.blocks().saturating_mul(512))
    }
    #[cfg(not(unix))]
    {
        let _ = metadata;
        None
    }
}

#[cfg(test)]
mod tests {
    use super::{UsageWalker, measure_tree};
    use std::fs;
    use tempfile::tempdir;

    #[cfg(unix)]
    #[test]
    fn counts_regular_files_once_across_hard_links_and_roots() -> std::io::Result<()> {
        let directory = tempdir()?;
        let first = directory.path().join("first");
        let second = directory.path().join("second");
        fs::write(&first, b"nemo")?;
        fs::hard_link(&first, &second)?;

        let mut walker = UsageWalker::new();
        walker.add_root(&first);
        walker.add_root(&second);
        let usage = walker.finish();
        assert_eq!(usage.files, 1);
        assert_eq!(usage.apparent_bytes, 4);
        #[cfg(unix)]
        assert!(usage.allocated_bytes.is_some());
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn counts_the_same_canonical_path_once_across_roots() -> std::io::Result<()> {
        let directory = tempdir()?;
        let file = directory.path().join("same-file");
        fs::write(&file, b"nemo")?;

        let mut walker = UsageWalker::new();
        walker.add_root(&file);
        walker.add_root(&file);
        let usage = walker.finish();
        assert_eq!(usage.files, 1);
        assert_eq!(usage.apparent_bytes, 4);
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn does_not_follow_symbolic_links() -> std::io::Result<()> {
        use std::os::unix::fs::symlink;

        let directory = tempdir()?;
        let root = directory.path().join("root");
        let outside = directory.path().join("outside");
        fs::create_dir(&root)?;
        fs::create_dir(&outside)?;
        fs::write(outside.join("secret.bin"), b"not counted")?;
        symlink(&outside, root.join("linked"))?;

        let usage = measure_tree(&root);
        assert_eq!(usage.files, 0);
        assert_eq!(usage.skipped_symlinks, 1);
        Ok(())
    }

    #[test]
    fn missing_roots_are_reported_without_failing() -> std::io::Result<()> {
        let directory = tempdir()?;
        let usage = measure_tree(directory.path().join("missing"));
        assert_eq!(usage.inaccessible_entries, 1);
        assert_eq!(usage.files, 0);
        Ok(())
    }
}
