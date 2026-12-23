//! Extraction sécurisée intégrée (ZIP, TAR, TAR.GZ, TAR.XZ) : aucun outil
//! externe, aucun chemin hors de la racine, aucun écrasement, tailles bornées.

use nemo_fs::ReadablePath;
use std::fs::{File, OpenOptions};
use std::io::{self, BufReader, Read, Write};
use std::path::{Component, Path, PathBuf};

use crate::error::{DepsError, ErrorKind, Result};
use crate::model::ArchiveFormat;

/// Limites contre les archives piégées.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExtractLimits {
    pub max_entries: u64,
    pub max_total_bytes: u64,
}

impl Default for ExtractLimits {
    fn default() -> Self {
        Self { max_entries: 200_000, max_total_bytes: 8 * 1024 * 1024 * 1024 }
    }
}

/// Extrait `archive` dans `destination`, dossier vide existant.
pub fn extract(
    archive: &Path,
    format: ArchiveFormat,
    destination: &Path,
    limits: ExtractLimits,
) -> Result<()> {
    ensure_empty_directory(destination)?;
    match format {
        ArchiveFormat::Raw => Err(DepsError::new(
            ErrorKind::InvalidCatalog,
            "un fichier brut ne s'extrait pas ; il est installé tel quel",
        )),
        ArchiveFormat::Zip => extract_zip(archive, destination, limits),
        ArchiveFormat::Tar => {
            let file = open(archive)?;
            extract_tar(BufReader::new(file), destination, limits)
        }
        ArchiveFormat::TarGz => {
            let file = open(archive)?;
            extract_tar(
                flate2::read::MultiGzDecoder::new(BufReader::new(file)),
                destination,
                limits,
            )
        }
        ArchiveFormat::TarXz => {
            // lzma-rs décompresse vers un `Write` : on passe par un TAR
            // temporaire borné, situé hors de la destination.
            let staging =
                tempfile::NamedTempFile::new_in(destination.parent().unwrap_or(destination))
                    .map_err(|error| {
                        DepsError::io("fichier temporaire de décompression", &error)
                    })?;
            {
                let mut input = BufReader::new(open(archive)?);
                let mut output = LimitedWriter {
                    inner: io::BufWriter::new(staging.as_file()),
                    written: 0,
                    limit: limits.max_total_bytes,
                };
                lzma_rs::xz_decompress(&mut input, &mut output).map_err(|error| {
                    if output.written > limits.max_total_bytes {
                        too_large(limits)
                    } else {
                        DepsError::new(
                            ErrorKind::InvalidArchive,
                            format!("archive XZ illisible : {error}"),
                        )
                    }
                })?;
                output
                    .inner
                    .flush()
                    .map_err(|error| DepsError::io("écriture du TAR décompressé", &error))?;
            }
            let file = open(staging.path())?;
            extract_tar(BufReader::new(file), destination, limits)
        }
    }
}

fn open(path: &Path) -> Result<File> {
    File::open(path)
        .map_err(|error| DepsError::io(format!("ouverture de {}", path.readable()), &error))
}

fn too_large(limits: ExtractLimits) -> DepsError {
    DepsError::new(
        ErrorKind::UnsafeArchive,
        format!("contenu décompressé supérieur à la limite de {} octets", limits.max_total_bytes),
    )
}

struct LimitedWriter<W> {
    inner: W,
    written: u64,
    limit: u64,
}

impl<W: Write> Write for LimitedWriter<W> {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        let length = u64::try_from(buffer.len()).unwrap_or(u64::MAX);
        self.written = self.written.saturating_add(length);
        if self.written > self.limit {
            return Err(io::Error::other("limite de décompression dépassée"));
        }
        self.inner.write(buffer)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

fn ensure_empty_directory(path: &Path) -> Result<()> {
    let metadata = std::fs::symlink_metadata(path)
        .map_err(|error| DepsError::io(format!("inspection de {}", path.readable()), &error))?;
    if !metadata.is_dir() {
        return Err(DepsError::new(
            ErrorKind::Conflict,
            format!("{} n'est pas un dossier", path.readable()),
        ));
    }
    let mut entries = std::fs::read_dir(path)
        .map_err(|error| DepsError::io(format!("lecture de {}", path.readable()), &error))?;
    if entries.next().is_some() {
        return Err(DepsError::new(
            ErrorKind::Conflict,
            format!("{} n'est pas vide", path.readable()),
        ));
    }
    Ok(())
}

/// Valide un chemin d'archive et le rend relatif à la racine.
pub fn safe_relative_path(name: &str) -> Result<PathBuf> {
    let unsafe_path =
        || DepsError::new(ErrorKind::UnsafeArchive, format!("chemin d'archive refusé : {name:?}"));
    if name.is_empty() || name.contains(['\0', '\\', ':']) || name.starts_with('/') {
        return Err(unsafe_path());
    }
    let mut relative = PathBuf::new();
    for component in Path::new(name).components() {
        match component {
            // Sous Windows, un nom de périphérique (`NUL`, `COM1`…) ou un nom
            // finissant par un point ou une espace désigne autre chose que le
            // fichier attendu.
            Component::Normal(part) if cfg!(windows) && windows_unsafe_name(part) => {
                return Err(unsafe_path());
            }
            Component::Normal(part) => relative.push(part),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(unsafe_path());
            }
        }
    }
    if relative.as_os_str().is_empty() {
        return Err(unsafe_path());
    }
    Ok(relative)
}

/// Nom réservé par Windows, avec ou sans extension, ou nom que Windows
/// tronquerait (point ou espace final).
pub(crate) fn windows_unsafe_name(part: &std::ffi::OsStr) -> bool {
    let name = part.to_string_lossy();
    if name.ends_with(['.', ' ']) {
        return true;
    }
    let stem = name.split('.').next().unwrap_or_default().trim_end().to_ascii_uppercase();
    match stem.as_str() {
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$" => true,
        _ => {
            let (Some(prefix), Some(digit)) = (stem.get(..3), stem.get(3..)) else {
                return false;
            };
            matches!(prefix, "COM" | "LPT")
                && digit.chars().count() == 1
                && digit.chars().all(|character| matches!(character, '1'..='9' | '¹' | '²' | '³'))
        }
    }
}

/// Crée les dossiers parents d'une entrée sans jamais traverser un lien.
fn ensure_parents(root: &Path, relative: &Path) -> Result<()> {
    let mut current = root.to_path_buf();
    let mut components = relative.components().peekable();
    while let Some(component) = components.next() {
        if components.peek().is_none() {
            break;
        }
        current.push(component);
        ensure_directory(&current)?;
    }
    Ok(())
}

fn ensure_directory(path: &Path) -> Result<()> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_dir() => Ok(()),
        Ok(_) => Err(DepsError::new(
            ErrorKind::UnsafeArchive,
            format!("{} traverse un lien ou un fichier de l'archive", path.readable()),
        )),
        Err(error) if error.kind() == io::ErrorKind::NotFound => nemo_fs::create_dir_private(path)
            .map_err(|error| DepsError::io(format!("création de {}", path.readable()), &error)),
        Err(error) => Err(DepsError::io(format!("inspection de {}", path.readable()), &error)),
    }
}

struct Budget {
    limits: ExtractLimits,
    entries: u64,
    bytes: u64,
}

impl Budget {
    fn entry(&mut self) -> Result<()> {
        self.entries = self.entries.saturating_add(1);
        if self.entries > self.limits.max_entries {
            return Err(DepsError::new(
                ErrorKind::UnsafeArchive,
                format!("plus de {} entrées dans l'archive", self.limits.max_entries),
            ));
        }
        Ok(())
    }
}

fn write_file(
    root: &Path,
    relative: &Path,
    reader: &mut dyn Read,
    executable: bool,
    budget: &mut Budget,
) -> Result<()> {
    ensure_parents(root, relative)?;
    let path = root.join(relative);
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(if executable { 0o755 } else { 0o644 });
    }
    #[cfg(not(unix))]
    let _ = executable;
    let file = options.open(&path).map_err(|error| {
        if error.kind() == io::ErrorKind::AlreadyExists {
            DepsError::new(
                ErrorKind::InvalidArchive,
                format!("entrée en double dans l'archive : {}", relative.readable()),
            )
        } else {
            DepsError::io(format!("création de {}", path.readable()), &error)
        }
    })?;
    let remaining = budget.limits.max_total_bytes.saturating_sub(budget.bytes);
    let mut writer = io::BufWriter::new(file);
    let copied =
        io::copy(&mut reader.take(remaining.saturating_add(1)), &mut writer).map_err(|error| {
            DepsError::new(
                ErrorKind::InvalidArchive,
                format!("lecture de {} : {error}", relative.readable()),
            )
        })?;
    budget.bytes = budget.bytes.saturating_add(copied);
    if budget.bytes > budget.limits.max_total_bytes {
        return Err(too_large(budget.limits));
    }
    writer
        .flush()
        .map_err(|error| DepsError::io(format!("écriture de {}", path.readable()), &error))
}

fn extract_tar(reader: impl Read, root: &Path, limits: ExtractLimits) -> Result<()> {
    let invalid = |error: io::Error| {
        DepsError::new(ErrorKind::InvalidArchive, format!("archive TAR illisible : {error}"))
    };
    let mut archive = tar::Archive::new(reader);
    let mut budget = Budget { limits, entries: 0, bytes: 0 };
    for entry in archive.entries().map_err(invalid)? {
        let mut entry = entry.map_err(invalid)?;
        let kind = entry.header().entry_type();
        if kind.is_pax_global_extensions()
            || kind.is_pax_local_extensions()
            || kind.is_gnu_longname()
            || kind.is_gnu_longlink()
        {
            continue;
        }
        budget.entry()?;
        let raw_path = entry.path().map_err(invalid)?;
        let name = raw_path.to_str().ok_or_else(|| {
            DepsError::new(ErrorKind::UnsafeArchive, "chemin d'archive non UTF-8 refusé")
        })?;
        let relative = safe_relative_path(name)?;
        let mode = entry.header().mode().unwrap_or(0o644);
        if kind.is_dir() {
            ensure_parents(root, &relative)?;
            ensure_directory(&root.join(&relative))?;
        } else if kind.is_file() || kind.is_contiguous() {
            write_file(root, &relative, &mut entry, mode & 0o111 != 0, &mut budget)?;
        } else if kind.is_symlink() {
            let target = entry.link_name().map_err(invalid)?.ok_or_else(|| {
                DepsError::new(ErrorKind::InvalidArchive, "lien symbolique sans cible")
            })?;
            create_confined_symlink(root, &relative, &target)?;
        } else if kind.is_hard_link() {
            let target = entry.link_name().map_err(invalid)?.ok_or_else(|| {
                DepsError::new(ErrorKind::InvalidArchive, "lien physique sans cible")
            })?;
            let target_name = target.to_str().ok_or_else(|| {
                DepsError::new(ErrorKind::UnsafeArchive, "cible de lien non UTF-8 refusée")
            })?;
            let source = root.join(safe_relative_path(target_name)?);
            ensure_confined(root, &source)?;
            let metadata = std::fs::symlink_metadata(&source).map_err(|_| {
                DepsError::new(
                    ErrorKind::InvalidArchive,
                    format!("lien physique vers une entrée absente : {target_name}"),
                )
            })?;
            if !metadata.is_file() {
                return Err(DepsError::new(
                    ErrorKind::UnsafeArchive,
                    format!("lien physique vers {target_name} refusé"),
                ));
            }
            // Copie plutôt que lien : chaque fichier installé reste indépendant.
            let mut reader = open(&source)?;
            let executable = is_executable(&metadata);
            write_file(root, &relative, &mut reader, executable, &mut budget)?;
        } else {
            return Err(DepsError::new(
                ErrorKind::UnsafeArchive,
                format!("type d'entrée interdit dans l'archive : {}", relative.readable()),
            ));
        }
    }
    verify_symlinks(root, root)
}

/// Le chemin réel (liens résolus) reste dans la racine.
fn ensure_confined(root: &Path, path: &Path) -> Result<()> {
    let escaped = || {
        DepsError::new(ErrorKind::UnsafeArchive, format!("{} sort de l'archive", path.readable()))
    };
    let canonical_root = std::fs::canonicalize(root)
        .map_err(|error| DepsError::io("résolution de la racine", &error))?;
    let canonical = std::fs::canonicalize(path).map_err(|_| escaped())?;
    if canonical.starts_with(&canonical_root) { Ok(()) } else { Err(escaped()) }
}

/// Après extraction, chaque lien doit se résoudre dans la racine : la
/// validation lexicale ne suffit pas quand un lien en traverse un autre.
fn verify_symlinks(root: &Path, directory: &Path) -> Result<()> {
    let entries = std::fs::read_dir(directory)
        .map_err(|error| DepsError::io(format!("lecture de {}", directory.readable()), &error))?;
    for entry in entries {
        let entry =
            entry.map_err(|error| DepsError::io("lecture de l'arborescence extraite", &error))?;
        let path = entry.path();
        let file_type = entry
            .file_type()
            .map_err(|error| DepsError::io(format!("inspection de {}", path.readable()), &error))?;
        if file_type.is_symlink() {
            ensure_confined(root, &path)?;
        } else if file_type.is_dir() {
            verify_symlinks(root, &path)?;
        }
    }
    Ok(())
}

#[cfg(unix)]
fn is_executable(metadata: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    metadata.permissions().mode() & 0o111 != 0
}

#[cfg(not(unix))]
fn is_executable(_metadata: &std::fs::Metadata) -> bool {
    false
}

/// Lien symbolique relatif dont la cible reste dans la racine.
fn create_confined_symlink(root: &Path, relative: &Path, target: &Path) -> Result<()> {
    let refused = || {
        DepsError::new(
            ErrorKind::UnsafeArchive,
            format!(
                "lien {} -> {} hors de l'archive refusé",
                relative.readable(),
                target.readable()
            ),
        )
    };
    let target_name = target.to_str().ok_or_else(refused)?;
    if target_name.is_empty()
        || target_name.starts_with('/')
        || target_name.contains(['\\', ':', '\0'])
    {
        return Err(refused());
    }
    // Résolution lexicale depuis le dossier du lien.
    let mut depth: Vec<&std::ffi::OsStr> =
        relative.parent().map(|parent| parent.iter().collect()).unwrap_or_default();
    for component in Path::new(target_name).components() {
        match component {
            Component::Normal(part) => depth.push(part),
            Component::CurDir => {}
            Component::ParentDir => {
                if depth.pop().is_none() {
                    return Err(refused());
                }
            }
            Component::RootDir | Component::Prefix(_) => return Err(refused()),
        }
    }
    ensure_parents(root, relative)?;
    symlink(target, &root.join(relative))
}

#[cfg(unix)]
fn symlink(target: &Path, link: &Path) -> Result<()> {
    std::os::unix::fs::symlink(target, link).map_err(|error| {
        if error.kind() == io::ErrorKind::AlreadyExists {
            DepsError::new(
                ErrorKind::InvalidArchive,
                format!("entrée en double dans l'archive : {}", link.readable()),
            )
        } else {
            DepsError::io(format!("création du lien {}", link.readable()), &error)
        }
    })
}

#[cfg(not(unix))]
fn symlink(_target: &Path, link: &Path) -> Result<()> {
    Err(DepsError::new(
        ErrorKind::UnsafeArchive,
        format!("liens symboliques non pris en charge sur cette plateforme : {}", link.readable()),
    ))
}

fn extract_zip(archive: &Path, root: &Path, limits: ExtractLimits) -> Result<()> {
    let invalid = |error: zip::result::ZipError| {
        DepsError::new(ErrorKind::InvalidArchive, format!("archive ZIP illisible : {error}"))
    };
    let mut zip = zip::ZipArchive::new(BufReader::new(open(archive)?)).map_err(invalid)?;
    let mut budget = Budget { limits, entries: 0, bytes: 0 };
    for index in 0..zip.len() {
        let mut entry = zip.by_index(index).map_err(invalid)?;
        budget.entry()?;
        let name = entry.name().map_err(invalid)?.into_owned();
        let mode = entry.unix_mode();
        if mode.is_some_and(|mode| mode & 0o170_000 == 0o120_000) {
            return Err(DepsError::new(
                ErrorKind::UnsafeArchive,
                format!("lien symbolique refusé dans l'archive ZIP : {name}"),
            ));
        }
        let trimmed = name.trim_end_matches('/');
        let relative = safe_relative_path(trimmed)?;
        if entry.is_dir() {
            ensure_parents(root, &relative)?;
            ensure_directory(&root.join(&relative))?;
            continue;
        }
        if entry.size() > limits.max_total_bytes.saturating_sub(budget.bytes) {
            return Err(too_large(limits));
        }
        let executable = mode.is_some_and(|mode| mode & 0o111 != 0);
        write_file(root, &relative, &mut entry, executable, &mut budget)?;
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod fixtures {
    //! Construction d'archives de test.
    use std::io::Write;
    use std::path::Path;

    pub enum Item<'a> {
        File(&'a str, &'a [u8], u32),
        Dir(&'a str),
        Symlink(&'a str, &'a str),
        HardLink(&'a str, &'a str),
    }

    pub fn tar_bytes(items: &[Item<'_>]) -> std::io::Result<Vec<u8>> {
        let mut builder = tar::Builder::new(Vec::new());
        for item in items {
            let mut header = tar::Header::new_gnu();
            match item {
                Item::File(path, content, mode) => {
                    header.set_entry_type(tar::EntryType::Regular);
                    header.set_size(u64::try_from(content.len()).unwrap_or(0));
                    header.set_mode(*mode);
                    set_raw_path(&mut header, path);
                    header.set_cksum();
                    builder.append(&header, *content)?;
                }
                Item::Dir(path) => {
                    header.set_entry_type(tar::EntryType::Directory);
                    header.set_size(0);
                    header.set_mode(0o755);
                    set_raw_path(&mut header, path);
                    header.set_cksum();
                    builder.append(&header, std::io::empty())?;
                }
                Item::Symlink(path, target) | Item::HardLink(path, target) => {
                    header.set_entry_type(if matches!(item, Item::Symlink(..)) {
                        tar::EntryType::Symlink
                    } else {
                        tar::EntryType::Link
                    });
                    header.set_size(0);
                    header.set_mode(0o777);
                    set_raw_path(&mut header, path);
                    header.set_link_name(target)?;
                    header.set_cksum();
                    builder.append(&header, std::io::empty())?;
                }
            }
        }
        builder.into_inner()
    }

    /// Écrit le nom brut sans la validation de `tar` (qui refuse `..`).
    fn set_raw_path(header: &mut tar::Header, path: &str) {
        let bytes = path.as_bytes();
        if let Some(gnu) = header.as_gnu_mut() {
            let length = bytes.len().min(gnu.name.len());
            if let (Some(target), Some(source)) = (gnu.name.get_mut(..length), bytes.get(..length))
            {
                target.copy_from_slice(source);
            }
        }
    }

    pub fn write_tar_gz(path: &Path, items: &[Item<'_>]) -> std::io::Result<()> {
        let tar = tar_bytes(items)?;
        let file = std::fs::File::create(path)?;
        let mut encoder = flate2::write::GzEncoder::new(file, flate2::Compression::fast());
        encoder.write_all(&tar)?;
        encoder.finish()?;
        Ok(())
    }

    pub fn write_zip(path: &Path, files: &[(&str, &[u8], u32)]) -> std::io::Result<()> {
        let file = std::fs::File::create(path)?;
        let mut writer = zip::ZipWriter::new(file);
        for (name, content, mode) in files {
            let options = zip::write::SimpleFileOptions::default().unix_permissions(*mode);
            writer.start_file(*name, options).map_err(std::io::Error::other)?;
            writer.write_all(content)?;
        }
        writer.finish().map_err(std::io::Error::other)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::fixtures::{Item, tar_bytes, write_tar_gz, write_zip};
    use super::*;

    type TestResult = std::result::Result<(), Box<dyn std::error::Error>>;

    fn extract_items(
        items: &[Item<'_>],
    ) -> std::result::Result<(tempfile::TempDir, Result<()>), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let archive = directory.path().join("a.tar.gz");
        write_tar_gz(&archive, items)?;
        let destination = directory.path().join("out");
        std::fs::create_dir(&destination)?;
        let result =
            extract(&archive, ArchiveFormat::TarGz, &destination, ExtractLimits::default());
        Ok((directory, result))
    }

    #[cfg(unix)]
    #[test]
    fn bundle_tree_is_extracted_with_permissions_and_inner_links() -> TestResult {
        let (directory, result) = extract_items(&[
            Item::Dir("bundle/"),
            Item::File("bundle/bin/worker", b"#!launcher", 0o755),
            Item::File("bundle/runtime/lib/libx.so.1", b"lib", 0o644),
            Item::Symlink("bundle/runtime/lib/libx.so", "libx.so.1"),
            Item::HardLink("bundle/runtime/lib/copy.so", "bundle/runtime/lib/libx.so.1"),
        ])?;
        result?;
        let out = directory.path().join("out/bundle");
        assert_eq!(std::fs::read(out.join("bin/worker"))?, b"#!launcher");
        assert_eq!(std::fs::read(out.join("runtime/lib/copy.so"))?, b"lib");
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(out.join("bin/worker"))?.permissions().mode() & 0o777, 0o755);
        assert_eq!(
            std::fs::metadata(out.join("runtime/lib/libx.so.1"))?.permissions().mode() & 0o777,
            0o644
        );
        assert_eq!(std::fs::read(out.join("runtime/lib/libx.so"))?, b"lib");
        Ok(())
    }

    /// Hors Unix, un lien symbolique d'archive est refusé proprement, sans rien
    /// laisser de partiel hors de la destination.
    #[cfg(not(unix))]
    #[test]
    fn inner_links_are_refused_where_symlinks_are_unsupported() -> TestResult {
        let (_directory, result) = extract_items(&[
            Item::Dir("bundle/"),
            Item::File("bundle/lib/libx.so.1", b"lib", 0o644),
            Item::Symlink("bundle/lib/libx.so", "libx.so.1"),
        ])?;
        assert_eq!(result.err().map(|error| error.kind), Some(ErrorKind::UnsafeArchive));
        Ok(())
    }

    #[test]
    fn windows_device_names_are_recognised() {
        for name in ["CON", "nul", "Aux.txt", "com1", "LPT9.log", "COM²", "bin.", "lib "] {
            assert!(windows_unsafe_name(std::ffi::OsStr::new(name)), "{name}");
        }
        for name in ["console", "auxiliary.c", "com10", "LPT0", "nul_file", "a.b", "été", "co"] {
            assert!(!windows_unsafe_name(std::ffi::OsStr::new(name)), "{name}");
        }
    }

    #[test]
    fn traversal_absolute_paths_and_escaping_links_are_refused() -> TestResult {
        for items in [
            vec![Item::File("../evil", b"x", 0o644)],
            vec![Item::File("a/../../evil", b"x", 0o644)],
            vec![Item::File("/etc/evil", b"x", 0o644)],
            vec![Item::File("c:/evil", b"x", 0o644)],
            vec![Item::File("a\\..\\evil", b"x", 0o644)],
            vec![Item::Symlink("link", "../outside")],
            vec![Item::Symlink("link", "/etc/passwd")],
            vec![Item::Dir("d/"), Item::Symlink("d/link", "../../x")],
            // Écrire à travers un lien interne qui pointe vers un dossier.
            vec![
                Item::Dir("real/"),
                Item::Symlink("alias", "real"),
                Item::File("alias/f", b"x", 0o644),
            ],
            vec![Item::HardLink("h", "../../etc/passwd")],
            // Chaque lien est confiné seul, mais leur combinaison sort de la racine.
            vec![Item::Symlink("l1", "."), Item::Symlink("x", "l1/..")],
        ] {
            let (_directory, result) = extract_items(&items)?;
            assert_eq!(result.map_err(|error| error.kind), Err(ErrorKind::UnsafeArchive));
        }
        Ok(())
    }

    #[test]
    fn duplicate_entries_never_overwrite() -> TestResult {
        let (directory, result) = extract_items(&[
            Item::File("same", b"first", 0o644),
            Item::File("same", b"second", 0o644),
        ])?;
        assert_eq!(result.map_err(|error| error.kind), Err(ErrorKind::InvalidArchive));
        assert_eq!(std::fs::read(directory.path().join("out/same"))?, b"first");
        Ok(())
    }

    #[test]
    fn size_and_entry_limits_stop_archive_bombs() -> TestResult {
        let directory = tempfile::tempdir()?;
        let archive = directory.path().join("bomb.tar");
        std::fs::write(&archive, tar_bytes(&[Item::File("big", &[0_u8; 4096], 0o644)])?)?;
        let destination = directory.path().join("out");
        std::fs::create_dir(&destination)?;
        let limits = ExtractLimits { max_entries: 10, max_total_bytes: 1024 };
        let result = extract(&archive, ArchiveFormat::Tar, &destination, limits);
        assert_eq!(result.map_err(|error| error.kind), Err(ErrorKind::UnsafeArchive));

        let many = directory.path().join("many.tar");
        std::fs::write(
            &many,
            tar_bytes(&[Item::File("a", b"1", 0o644), Item::File("b", b"2", 0o644)])?,
        )?;
        let destination = directory.path().join("out2");
        std::fs::create_dir(&destination)?;
        let limits = ExtractLimits { max_entries: 1, max_total_bytes: 1024 };
        let result = extract(&many, ArchiveFormat::Tar, &destination, limits);
        assert_eq!(result.map_err(|error| error.kind), Err(ErrorKind::UnsafeArchive));
        Ok(())
    }

    #[test]
    fn zip_archives_are_extracted_and_traversal_refused() -> TestResult {
        let directory = tempfile::tempdir()?;
        let archive = directory.path().join("a.zip");
        write_zip(
            &archive,
            &[
                ("typst-x86_64-pc-windows-msvc/typst.exe", b"MZ", 0o755),
                ("typst-x86_64-pc-windows-msvc/LICENSE", b"Apache", 0o644),
            ],
        )?;
        let destination = directory.path().join("out");
        std::fs::create_dir(&destination)?;
        extract(&archive, ArchiveFormat::Zip, &destination, ExtractLimits::default())?;
        assert_eq!(
            std::fs::read(destination.join("typst-x86_64-pc-windows-msvc/typst.exe"))?,
            b"MZ"
        );

        let evil = directory.path().join("evil.zip");
        write_zip(&evil, &[("../evil.txt", b"x", 0o644)])?;
        let destination = directory.path().join("out2");
        std::fs::create_dir(&destination)?;
        let result = extract(&evil, ArchiveFormat::Zip, &destination, ExtractLimits::default());
        assert_eq!(result.map_err(|error| error.kind), Err(ErrorKind::UnsafeArchive));
        assert!(!directory.path().join("evil.txt").exists());
        Ok(())
    }

    #[test]
    fn xz_tarballs_are_decompressed_in_rust() -> TestResult {
        let directory = tempfile::tempdir()?;
        let tar = tar_bytes(&[Item::File("typst-x86_64-unknown-linux-musl/typst", b"ELF", 0o755)])?;
        let mut compressed = Vec::new();
        lzma_rs::xz_compress(&mut std::io::Cursor::new(tar), &mut compressed)?;
        let archive = directory.path().join("t.tar.xz");
        std::fs::write(&archive, compressed)?;
        let destination = directory.path().join("out");
        std::fs::create_dir(&destination)?;
        extract(&archive, ArchiveFormat::TarXz, &destination, ExtractLimits::default())?;
        assert_eq!(
            std::fs::read(destination.join("typst-x86_64-unknown-linux-musl/typst"))?,
            b"ELF"
        );
        Ok(())
    }

    #[test]
    fn destination_must_be_an_empty_directory() -> TestResult {
        let directory = tempfile::tempdir()?;
        let archive = directory.path().join("a.tar");
        std::fs::write(&archive, tar_bytes(&[Item::File("a", b"1", 0o644)])?)?;
        std::fs::write(directory.path().join("occupied"), b"")?;
        let result =
            extract(&archive, ArchiveFormat::Tar, directory.path(), ExtractLimits::default());
        assert_eq!(result.map_err(|error| error.kind), Err(ErrorKind::Conflict));
        Ok(())
    }
}
