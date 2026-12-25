use nemo_fs::ReadablePath;
use std::{
    fs::{self, File},
    io::{Read, Write},
    path::{Component, Path, PathBuf},
};

use chrono::{NaiveDate, Utc};
use chrono_tz::Tz;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::{VaultConfig, VaultError};

mod files;
mod scratch;

pub use scratch::{SCRATCH_RELATIVE, is_scratch_path};

const CONFIG_FILE: &str = "nemo-vault.toml";
/// Issue d'un `nemo-vault.toml` abîmé : le fichier ne se reconstruit pas, il se restaure.
const CONFIG_REMEDY: &str = "restaure le fichier depuis une sauvegarde \
     (`nemo backup list`, puis `nemo restore <sauvegarde> --to <dossier>`)";
const GITIGNORE: &str = "# Généré par Nemo.\n.nemo/\n**/*.partial\n.env\n.env.*\n!.env.example\n**/materials/**/original.*\n**/materials/**/extracted/\n**/materials/**/derived/audio/\nmodels/\n.cache/\n";
const GITATTRIBUTES: &str = "* text=auto eol=lf\n*.png binary\n*.jpg binary\n*.jpeg binary\n*.m4a binary\n*.wav binary\n*.mp3 binary\n*.mp4 binary\n*.pdf binary\n";

/// Empreinte SHA-256 et taille d'un fichier.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileFingerprint {
    pub sha256: String,
    pub size_bytes: u64,
}

/// Racine portable d'un ensemble de données Nemo.
#[derive(Debug, Clone)]
pub struct Vault {
    root: PathBuf,
    config: VaultConfig,
    timezone: Tz,
}

impl Vault {
    /// Repère une racine de vault à partir de ses fichiers de signature, sans
    /// lire ni ouvrir la configuration ou la base SQLite.
    #[must_use]
    pub fn has_vault_signature(path: impl AsRef<Path>) -> bool {
        let root = path.as_ref();
        let Ok(root_metadata) = fs::symlink_metadata(root) else {
            return false;
        };
        if !root_metadata.is_dir() || root_metadata.file_type().is_symlink() {
            return false;
        }

        let config = root.join(CONFIG_FILE);
        if is_regular_file_without_following_link(&config) {
            return true;
        }

        let state_directory = root.join(".nemo");
        let Ok(state_metadata) = fs::symlink_metadata(&state_directory) else {
            return false;
        };
        if !state_metadata.is_dir() || state_metadata.file_type().is_symlink() {
            return false;
        }
        is_regular_file_without_following_link(&state_directory.join("state.sqlite3"))
    }

    /// Crée le layout sans écraser une configuration existante.
    pub fn initialize(path: impl AsRef<Path>, timezone: &str) -> Result<Self, VaultError> {
        let requested = path.as_ref();
        nemo_fs::create_dir_all_private(requested).map_err(|source| io_error(requested, source))?;
        let root = fs::canonicalize(requested).map_err(|source| io_error(requested, source))?;
        let restore_marker = root.join(".nemo-restore-in-progress");
        match fs::symlink_metadata(&restore_marker) {
            Ok(_) => return Err(VaultError::RestoreInProgress(restore_marker)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(source) => return Err(io_error(&restore_marker, source)),
        }
        let config_path = root.join(CONFIG_FILE);
        if config_path.exists() {
            return Err(VaultError::AlreadyInitialized(root));
        }
        let parsed_timezone = Self::parse_timezone(timezone)?;
        for relative in [
            ".nemo",
            ".nemo/logs",
            "academic-years",
            "prompts",
            "schemas",
            "glossary",
            "backups-manifests",
        ] {
            let directory = root.join(relative);
            nemo_fs::create_dir_all_private(&directory)
                .map_err(|source| io_error(&directory, source))?;
        }
        let config = VaultConfig {
            schema_version: VaultConfig::CURRENT_SCHEMA_VERSION,
            vault_id: Uuid::now_v7().to_string(),
            timezone: timezone.trim().to_owned(),
            initialized_at: Utc::now(),
        };
        let serialized =
            toml::to_string_pretty(&config).map_err(|error| VaultError::Toml(error.to_string()))?;
        write_new_file(&config_path, serialized.as_bytes())?;
        write_if_absent(&root.join(".gitignore"), GITIGNORE.as_bytes())?;
        write_if_absent(&root.join(".gitattributes"), GITATTRIBUTES.as_bytes())?;
        Ok(Self { root, config, timezone: parsed_timezone })
    }

    /// Ouvre un vault et valide la version de configuration.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, VaultError> {
        let requested = path.as_ref();
        let root = fs::canonicalize(requested).map_err(|source| io_error(requested, source))?;
        let restore_marker = root.join(".nemo-restore-in-progress");
        match fs::symlink_metadata(&restore_marker) {
            Ok(_) => return Err(VaultError::RestoreInProgress(restore_marker)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(source) => return Err(io_error(&restore_marker, source)),
        }
        let config_path = root.join(CONFIG_FILE);
        let raw = fs::read_to_string(&config_path).map_err(|source| {
            if source.kind() == std::io::ErrorKind::InvalidData {
                VaultError::InvalidConfig(format!(
                    "{CONFIG_FILE} illisible : le fichier n'est pas du texte UTF-8 ; {CONFIG_REMEDY}"
                ))
            } else {
                io_error(&config_path, source)
            }
        })?;
        let config: VaultConfig = toml::from_str(&raw)
            .map_err(|error| VaultError::InvalidConfig(describe_toml_error(&raw, &error)))?;
        if Uuid::parse_str(&config.vault_id).is_err() {
            return Err(VaultError::InvalidConfig(format!(
                "{CONFIG_FILE} : `vault_id` doit être un identifiant UUID (reçu `{}`)",
                config.vault_id
            )));
        }
        if config.schema_version != VaultConfig::CURRENT_SCHEMA_VERSION {
            return Err(VaultError::InvalidConfig(format!(
                "version {} non prise en charge (attendue {})",
                config.schema_version,
                VaultConfig::CURRENT_SCHEMA_VERSION
            )));
        }
        // Le fuseau vient du fichier de configuration : l'erreur désigne ce fichier.
        let timezone = Self::parse_timezone(&config.timezone)
            .map_err(|error| VaultError::InvalidConfig(error.to_string()))?;
        Ok(Self { root, config, timezone })
    }

    /// Racine canonique du vault.
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Chemin à montrer à l'utilisateur : sous Windows, la racine canonique porte le préfixe
    /// `\\?\`, qu'il ne doit pas voir. Les opérations sur fichiers gardent [`Vault::root`].
    #[must_use]
    pub fn readable_path(&self, path: &Path) -> PathBuf {
        nemo_fs::without_verbatim_prefix(path)
    }

    /// Racine du vault, lisible (voir [`Vault::readable_path`]).
    #[must_use]
    pub fn display_root(&self) -> PathBuf {
        self.readable_path(&self.root)
    }

    /// Configuration non secrète.
    #[must_use]
    pub const fn config(&self) -> &VaultConfig {
        &self.config
    }

    /// Date courante dans le fuseau IANA configuré pour ce vault.
    #[must_use]
    pub fn local_date(&self) -> NaiveDate {
        Utc::now().with_timezone(&self.timezone).date_naive()
    }

    /// Date courante dans le fuseau IANA donné ; un fuseau inconnu retombe sur celui du vault.
    #[must_use]
    pub fn local_date_in(&self, timezone: &str) -> NaiveDate {
        let zone = Self::parse_timezone(timezone).unwrap_or(self.timezone);
        Utc::now().with_timezone(&zone).date_naive()
    }

    /// Valide un identifiant de fuseau IANA avant de le persister.
    pub fn validate_timezone(value: &str) -> Result<(), VaultError> {
        Self::parse_timezone(value).map(|_| ())
    }

    fn parse_timezone(value: &str) -> Result<Tz, VaultError> {
        value.trim().parse::<Tz>().map_err(|_| VaultError::UnknownTimezone(value.trim().to_owned()))
    }

    /// Chemin de la base SQLite active, exclue de Git.
    #[must_use]
    pub fn database_path(&self) -> PathBuf {
        self.root.join(".nemo").join("state.sqlite3")
    }

    /// Témoin écrit une fois la base créée : les années, cours et séances n'existent
    /// que dans la base, donc ni fichier ni dossier ne prouvent qu'un vault a servi.
    #[must_use]
    pub fn database_witness_path(&self) -> PathBuf {
        self.root.join(".nemo").join("database-created")
    }

    /// Note que la base de ce vault existe. Sans effet si le témoin est déjà là.
    pub fn record_database_witness(&self) -> Result<(), VaultError> {
        let path = self.database_witness_path();
        if path.exists() {
            return Ok(());
        }
        nemo_fs::write_atomic(
            &path,
            "La base state.sqlite3 de ce vault a été créée ; sa disparition n'est jamais un état normal.\n"
            .as_bytes(),
            nemo_fs::Mode::Private,
        )
        .map_err(|source| io_error(&path, source))
    }

    /// Indique si le vault a déjà eu une base ou contient autre chose que son
    /// squelette : le témoin de base, ou au moins un
    /// fichier ou dossier (année, cours...) hors configuration, `.gitignore`, `.gitattributes`, dépôt Git et
    /// dossier interne `.nemo` (dont seules les sauvegardes comptent).
    ///
    /// Un vault qui n'a jamais reçu de contenu peut recréer sa base sans risque ;
    /// un vault qui en a ne doit jamais repartir d'une base vide en silence.
    pub fn holds_content(&self) -> Result<bool, VaultError> {
        if self.database_witness_path().exists() {
            return Ok(true);
        }
        fn walk(directory: &Path, root: &Path) -> Result<bool, VaultError> {
            for entry in fs::read_dir(directory).map_err(|source| io_error(directory, source))? {
                let entry = entry.map_err(|source| io_error(directory, source))?;
                let path = entry.path();
                let relative = path.strip_prefix(root).unwrap_or(&path);
                let top = relative.components().next().and_then(|part| part.as_os_str().to_str());
                let depth = relative.components().count();
                if depth == 1
                    && matches!(
                        top,
                        Some(CONFIG_FILE | ".gitignore" | ".gitattributes" | ".git" | ".nemo")
                    )
                {
                    // `.nemo` n'est exploré que pour ses sauvegardes, plus bas.
                    continue;
                }
                let file_type = entry.file_type().map_err(|source| io_error(&path, source))?;
                // Les années, cours et séances n'existent d'abord que dans la base :
                // leurs dossiers, même vides, sont déjà du contenu. Seuls les dossiers
                // du squelette créés par `initialize`, eux-mêmes vides, n'en sont pas.
                let skeleton_directory = depth == 1
                    && file_type.is_dir()
                    && matches!(
                        top,
                        Some(
                            "academic-years"
                                | "prompts"
                                | "schemas"
                                | "glossary"
                                | "backups-manifests"
                        )
                    );
                if !skeleton_directory || walk(&path, root)? {
                    return Ok(true);
                }
            }
            Ok(false)
        }
        if walk(&self.root, &self.root)? {
            return Ok(true);
        }
        let backups = self.root.join(".nemo").join("backups");
        match fs::read_dir(&backups) {
            Ok(mut entries) => Ok(entries.next().is_some()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(source) => Err(io_error(&backups, source)),
        }
    }

    /// Résout un chemin relatif en rejetant `..`, les chemins absolus et les symlinks.
    pub fn resolve_relative(&self, relative: impl AsRef<Path>) -> Result<PathBuf, VaultError> {
        let relative = relative.as_ref();
        if relative.is_absolute() {
            return Err(VaultError::UnsafePath(relative.readable()));
        }
        let mut candidate = self.root.clone();
        for component in relative.components() {
            match component {
                Component::Normal(part) => candidate.push(part),
                Component::CurDir => continue,
                _ => return Err(VaultError::UnsafePath(relative.readable())),
            }
            match fs::symlink_metadata(&candidate) {
                Ok(metadata) if metadata.file_type().is_symlink() => {
                    return Err(VaultError::VaultSymlink(relative.readable()));
                }
                Ok(_) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(source) => return Err(io_error(&candidate, source)),
            }
        }
        Ok(candidate)
    }

    /// Crée un répertoire interne après validation de tous ses segments.
    pub fn ensure_directory(&self, relative: impl AsRef<Path>) -> Result<PathBuf, VaultError> {
        let directory = self.resolve_relative(relative)?;
        nemo_fs::create_dir_all_private(&directory)
            .map_err(|source| io_error(&directory, source))?;
        Ok(directory)
    }

    /// Supprime un fichier relatif au vault après revalidation du chemin.
    pub fn remove_file(&self, relative: impl AsRef<Path>) -> Result<(), VaultError> {
        let path = self.resolve_relative(relative)?;
        match fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(source) => Err(io_error(&path, source)),
        }
    }

    /// Retire le dossier `relative` s'il est vide, sans jamais toucher à son contenu ; un
    /// dossier absent ou qui contient encore quelque chose reste tel quel. Sert à un
    /// traitement échoué ou annulé, qui ne laisse alors aucun dossier de run vide.
    pub fn remove_empty_directory(&self, relative: impl AsRef<Path>) -> Result<bool, VaultError> {
        let path = self.resolve_relative(relative)?;
        // Absent, non vide ou refusé : le dossier reste, ce n'est pas une erreur.
        Ok(fs::remove_dir(&path).is_ok())
    }

    /// Calcule SHA-256 et taille sans altérer le fichier.
    pub fn fingerprint_file(path: impl AsRef<Path>) -> Result<FileFingerprint, VaultError> {
        let path = path.as_ref();
        let metadata = fs::symlink_metadata(path).map_err(|source| io_error(path, source))?;
        if !metadata.is_file() || metadata.file_type().is_symlink() {
            return Err(VaultError::refused_vault_file(path, &metadata));
        }
        let mut file = File::open(path).map_err(|source| io_error(path, source))?;
        let mut hasher = Sha256::new();
        let mut size_bytes = 0_u64;
        let mut buffer = [0_u8; 64 * 1024];
        loop {
            let count = file.read(&mut buffer).map_err(|source| io_error(path, source))?;
            if count == 0 {
                break;
            }
            hasher.update(&buffer[..count]);
            size_bytes = size_bytes.saturating_add(count as u64);
        }
        Ok(FileFingerprint { sha256: hex::encode(hasher.finalize()), size_bytes })
    }

    /// Vérifie que `.nemo` est inscriptible.
    pub fn writable_probe(&self) -> Result<(), VaultError> {
        let probe = self.root.join(".nemo").join(format!("doctor-{}.tmp", Uuid::now_v7()));
        write_new_file(&probe, b"nemo-doctor")?;
        fs::remove_file(&probe).map_err(|source| io_error(&probe, source))
    }

    /// Espace disponible pour les écritures sur le volume du vault.
    pub fn available_space_bytes(&self) -> Result<u64, VaultError> {
        Self::available_space_at(&self.root)
    }

    /// Refuse une écriture dont la taille estimée dépasse l'espace disponible.
    pub fn ensure_available_space(&self, required_bytes: u64) -> Result<(), VaultError> {
        Self::ensure_available_space_at(&self.root, required_bytes)
    }

    /// Espace disponible sur le volume contenant un chemin existant.
    pub fn available_space_at(path: impl AsRef<Path>) -> Result<u64, VaultError> {
        let path = path.as_ref();
        nemo_fs::available_space(path).map_err(|source| io_error(path, source))
    }

    /// Vérifie un prérequis d'écriture sur le volume contenant `path`.
    pub fn ensure_available_space_at(
        path: impl AsRef<Path>,
        required_bytes: u64,
    ) -> Result<(), VaultError> {
        if required_bytes == 0 {
            return Ok(());
        }
        let path = path.as_ref();
        let available_bytes = Self::available_space_at(path)?;
        if required_bytes > available_bytes {
            return Err(VaultError::InsufficientSpace {
                path: path.to_path_buf(),
                required_bytes,
                available_bytes,
            });
        }
        Ok(())
    }
}

fn is_regular_file_without_following_link(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .is_ok_and(|metadata| metadata.is_file() && !metadata.file_type().is_symlink())
}

fn write_if_absent(path: &Path, contents: &[u8]) -> Result<(), VaultError> {
    if path.exists() {
        return Ok(());
    }
    write_new_file(path, contents)
}
fn write_new_file(path: &Path, contents: &[u8]) -> Result<(), VaultError> {
    let mut file =
        nemo_fs::private_create_new().open(path).map_err(|source| io_error(path, source))?;
    file.write_all(contents).map_err(|source| io_error(path, source))?;
    file.sync_all().map_err(|source| io_error(path, source))
}

fn io_error(path: &Path, source: std::io::Error) -> VaultError {
    VaultError::Io { path: path.to_path_buf(), source }
}

/// Erreur de lecture de `nemo-vault.toml` en français, avec le fichier, la ligne et la
/// colonne : le texte du crate `toml` est en anglais et sur plusieurs lignes.
fn describe_toml_error(raw: &str, error: &toml::de::Error) -> String {
    let issue = nemo_config::describe_toml_error(raw, error);
    match issue.position() {
        Some((line, column)) => format!(
            "{CONFIG_FILE} illisible (ligne {line}, colonne {column}) : {} ; {CONFIG_REMEDY}",
            issue.cause()
        ),
        None => format!("{CONFIG_FILE} illisible : {} ; {CONFIG_REMEDY}", issue.cause()),
    }
}

#[cfg(test)]
mod tests {
    use super::{Vault, VaultError};
    use std::{fs, path::Path};

    #[test]
    fn vault_signature_uses_metadata_without_opening_the_database()
    -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let config_only = directory.path().join("config-only");
        fs::create_dir(&config_only)?;
        fs::write(config_only.join("nemo-vault.toml"), b"invalid config is still a signature")?;
        assert!(Vault::has_vault_signature(&config_only));

        let state_only = directory.path().join("state-only");
        fs::create_dir_all(state_only.join(".nemo"))?;
        fs::write(state_only.join(".nemo/state.sqlite3"), b"not opened")?;
        assert!(Vault::has_vault_signature(&state_only));

        let unrelated = directory.path().join("unrelated");
        fs::create_dir(&unrelated)?;
        assert!(!Vault::has_vault_signature(&unrelated));
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn vault_signature_does_not_follow_symlinked_markers() -> Result<(), Box<dyn std::error::Error>>
    {
        use std::os::unix::fs::symlink;

        let directory = tempfile::tempdir()?;
        let actual = directory.path().join("actual");
        fs::create_dir(&actual)?;
        fs::write(actual.join("nemo-vault.toml"), b"signature")?;
        let link = directory.path().join("link");
        symlink(&actual, &link)?;
        assert!(!Vault::has_vault_signature(link));

        let state_link_root = directory.path().join("state-link");
        fs::create_dir(&state_link_root)?;
        symlink(actual.join("nemo-vault.toml"), state_link_root.join("nemo-vault.toml"))?;
        assert!(!Vault::has_vault_signature(state_link_root));
        Ok(())
    }

    #[test]
    fn readable_path_hides_the_windows_verbatim_prefix() -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let vault = Vault::initialize(directory.path().join("v"), "Europe/Paris")?;
        assert_eq!(vault.readable_path(Path::new(r"\\?\C:\vault")), Path::new(r"C:\vault"));
        assert_eq!(vault.readable_path(Path::new(r"\\?\UNC\srv\p")), Path::new(r"\\srv\p"));
        assert_eq!(vault.display_root(), nemo_fs::without_verbatim_prefix(vault.root()));
        Ok(())
    }

    #[test]
    fn vault_layout_and_init_safety() -> Result<(), Box<dyn std::error::Error>> {
        let temp = tempfile::tempdir()?;
        let vault = Vault::initialize(temp.path().join("vault"), "Africa/Porto-Novo")?;
        assert!(vault.database_path().parent().is_some_and(Path::exists));
        assert!(vault.root().join("academic-years").is_dir());
        assert!(matches!(
            Vault::initialize(vault.root(), "Africa/Porto-Novo"),
            Err(VaultError::AlreadyInitialized(_))
        ));
        Ok(())
    }

    #[test]
    fn rejects_unknown_timezone() -> Result<(), Box<dyn std::error::Error>> {
        let temp = tempfile::tempdir()?;
        assert!(Vault::initialize(temp.path().join("vault"), "Mars/Olympus").is_err());
        Ok(())
    }

    #[test]
    fn an_unknown_timezone_names_the_value_and_an_example_without_blaming_the_vault() {
        let message = Vault::validate_timezone("europe/paris")
            .err()
            .map(|error| error.to_string())
            .unwrap_or_default();
        assert!(
            message.contains("`europe/paris`") && message.contains("Europe/Paris"),
            "{message}"
        );
        assert!(!message.contains("configuration du vault"), "{message}");
    }

    #[test]
    fn refuses_to_open_a_vault_with_an_incomplete_restore_marker()
    -> Result<(), Box<dyn std::error::Error>> {
        let temp = tempfile::tempdir()?;
        let vault = Vault::initialize(temp.path().join("vault"), "Africa/Porto-Novo")?;
        let marker = vault.root().join(".nemo-restore-in-progress");
        std::fs::write(&marker, b"restore-id")?;
        assert!(matches!(Vault::open(vault.root()), Err(VaultError::RestoreInProgress(_))));
        std::fs::remove_file(marker)?;
        assert!(Vault::open(vault.root()).is_ok());

        let incomplete = temp.path().join("incomplete");
        std::fs::create_dir(&incomplete)?;
        std::fs::write(incomplete.join(".nemo-restore-in-progress"), b"restore-id")?;
        assert!(matches!(
            Vault::initialize(&incomplete, "Africa/Porto-Novo"),
            Err(VaultError::RestoreInProgress(_))
        ));
        Ok(())
    }

    #[test]
    fn rejects_path_traversal() -> Result<(), Box<dyn std::error::Error>> {
        let temp = tempfile::tempdir()?;
        let vault = Vault::initialize(temp.path().join("vault"), "Africa/Porto-Novo")?;
        assert!(vault.resolve_relative("../outside").is_err());
        assert!(vault.resolve_relative("/etc/passwd").is_err());
        Ok(())
    }

    #[test]
    #[cfg(unix)]
    fn a_symlink_inside_the_vault_is_named_with_a_remedy() -> Result<(), Box<dyn std::error::Error>>
    {
        let temp = tempfile::tempdir()?;
        let vault = Vault::initialize(temp.path().join("vault"), "Africa/Porto-Novo")?;
        std::fs::write(temp.path().join("outside.txt"), b"x")?;
        std::os::unix::fs::symlink(temp.path().join("outside.txt"), vault.root().join("l.txt"))?;
        let message = vault.resolve_relative("l.txt").err().ok_or("lien accepté")?.to_string();
        assert!(message.contains("lien symbolique"), "{message}");
        assert!(message.contains("nemo backup list"), "{message}");
        let message =
            Vault::fingerprint_file(vault.root().join("l.txt")).err().ok_or("lien")?.to_string();
        assert!(
            message.contains("lien symbolique") && message.contains("nemo restore"),
            "{message}"
        );
        let traversal = vault.resolve_relative("../x").err().ok_or("..")?.to_string();
        assert!(
            traversal.contains("chemin non sûr") && !traversal.contains("relatif"),
            "{traversal}"
        );
        Ok(())
    }

    #[test]
    fn atomic_write_fingerprint_is_consistent() -> Result<(), Box<dyn std::error::Error>> {
        let temp = tempfile::tempdir()?;
        let vault = Vault::initialize(temp.path().join("vault"), "Africa/Porto-Novo")?;
        vault.write_atomic("notes/test.md", b"Nemo")?;
        let fingerprint = Vault::fingerprint_file(vault.root().join("notes/test.md"))?;
        assert_eq!(fingerprint.size_bytes, 4);
        assert_eq!(fingerprint.sha256.len(), 64);
        Ok(())
    }

    #[test]
    fn write_new_publishes_a_complete_file_once() -> Result<(), Box<dyn std::error::Error>> {
        let temp = tempfile::tempdir()?;
        let vault = Vault::initialize(temp.path().join("vault"), "Africa/Porto-Novo")?;
        let written = vault.write_new("runs/r1/manifest.json", b"{}")?;
        assert_eq!(std::fs::read(&written)?, b"{}");
        assert!(matches!(
            vault.write_new("runs/r1/manifest.json", b"[]"),
            Err(VaultError::FileExists(_))
        ));
        assert_eq!(std::fs::read(&written)?, b"{}");
        let leftovers = std::fs::read_dir(written.parent().ok_or("parent absent")?)?
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().ends_with(".partial"))
            .count();
        assert_eq!(leftovers, 0);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&written)?.permissions().mode() & 0o777, 0o600);
        }
        Ok(())
    }

    #[test]
    fn no_clobber_copy_and_hard_link_never_replace_a_file() -> Result<(), Box<dyn std::error::Error>>
    {
        let temp = tempfile::tempdir()?;
        let vault = Vault::initialize(temp.path().join("vault"), "Africa/Porto-Novo")?;
        let source = temp.path().join("source.txt");
        std::fs::write(&source, b"contenu importe")?;
        let copied = vault.copy_file_new(&source, "a/copie.txt")?;
        assert_eq!(copied.size_bytes, 15);
        vault.write_atomic("a/local.txt", b"local")?;
        assert!(matches!(
            vault.copy_file_new(&source, "a/local.txt"),
            Err(VaultError::FileExists(_))
        ));
        assert_eq!(std::fs::read(vault.root().join("a/local.txt"))?, b"local");
        if vault.link_file_new("a/copie.txt", "b/lien.txt")? {
            assert_eq!(std::fs::read(vault.root().join("b/lien.txt"))?, b"contenu importe");
        }
        assert!(matches!(
            vault.link_file_new("a/copie.txt", "a/local.txt"),
            Err(VaultError::FileExists(_))
        ));
        assert_eq!(std::fs::read(vault.root().join("a/local.txt"))?, b"local");
        let leftovers = std::fs::read_dir(vault.root().join("a"))?
            .flatten()
            .filter(|entry| entry.file_name().to_string_lossy().ends_with(".partial"))
            .count();
        assert_eq!(leftovers, 0);
        Ok(())
    }

    #[test]
    fn reports_available_space_and_rejects_an_impossible_write()
    -> Result<(), Box<dyn std::error::Error>> {
        let temp = tempfile::tempdir()?;
        let vault = Vault::initialize(temp.path().join("vault"), "Africa/Porto-Novo")?;
        assert!(vault.available_space_bytes()? > 0);
        assert!(matches!(
            vault.ensure_available_space(u64::MAX),
            Err(VaultError::InsufficientSpace { .. })
        ));
        Ok(())
    }

    #[test]
    fn a_fresh_vault_holds_no_content_until_a_file_or_a_backup_appears()
    -> Result<(), Box<dyn std::error::Error>> {
        let temp = tempfile::tempdir()?;
        let vault = Vault::initialize(temp.path().join("vault"), "Africa/Porto-Novo")?;
        std::fs::write(vault.database_path(), b"base")?;
        assert!(!vault.holds_content()?, "la base et le squelette ne sont pas du contenu");

        vault.record_database_witness()?;
        assert!(vault.holds_content()?, "une base déjà créée est un contenu à protéger");
        std::fs::remove_file(vault.database_witness_path())?;

        std::fs::create_dir_all(vault.root().join(".nemo/backups/une-sauvegarde"))?;
        assert!(vault.holds_content()?);
        std::fs::remove_dir_all(vault.root().join(".nemo/backups"))?;
        assert!(!vault.holds_content()?);

        std::fs::create_dir_all(vault.root().join("academic-years/2026-2027/maths"))?;
        assert!(vault.holds_content()?, "une année et un cours vides sont déjà du contenu");
        std::fs::remove_dir_all(vault.root().join("academic-years/2026-2027"))?;
        assert!(!vault.holds_content()?);

        let document = vault.root().join("academic-years/2026/cours/note.txt");
        std::fs::create_dir_all(document.parent().ok_or("parent")?)?;
        std::fs::write(&document, "contenu")?;
        assert!(vault.holds_content()?);
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn everything_the_vault_creates_is_private_whatever_the_umask()
    -> Result<(), Box<dyn std::error::Error>> {
        use std::os::unix::fs::PermissionsExt;
        let temp = tempfile::tempdir()?;
        let vault = Vault::initialize(temp.path().join("nouveau/vault"), "UTC")?;
        vault.write_atomic("academic-years/a/notes/n.md", b"note")?;
        vault.write_new("academic-years/a/notes/m.md", b"note")?;
        let source = temp.path().join("source.txt");
        std::fs::write(&source, b"original")?;
        std::fs::set_permissions(&source, std::fs::Permissions::from_mode(0o644))?;
        vault.copy_file_new(&source, "academic-years/a/materials/original.txt")?;
        vault.copy_file_atomic(&source, "academic-years/a/materials/second.txt")?;
        let mut entries = Vec::new();
        let mut pending = vec![vault.root().to_path_buf()];
        while let Some(path) = pending.pop() {
            let mode = std::fs::metadata(&path)?.permissions().mode() & 0o777;
            entries.push((path.clone(), mode));
            if path.is_dir() {
                for entry in std::fs::read_dir(&path)? {
                    pending.push(entry?.path());
                }
            }
        }
        assert!(entries.len() > 10);
        for (path, mode) in entries {
            let expected = if path.is_dir() { 0o700 } else { 0o600 };
            assert_eq!(mode, expected, "{}", path.display());
        }
        // Les dossiers que Nemo crée au-dessus du vault le sont aussi.
        let parent = temp.path().join("nouveau");
        assert_eq!(std::fs::metadata(parent)?.permissions().mode() & 0o777, 0o700);
        Ok(())
    }

    #[test]
    fn a_broken_vault_config_is_explained_in_french() -> Result<(), Box<dyn std::error::Error>> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().join("vault");
        Vault::initialize(&root, "UTC")?;
        let config = root.join("nemo-vault.toml");
        let good = std::fs::read_to_string(&config)?;

        let broken_date = good
            .lines()
            .map(|line| {
                if line.starts_with("initialized_at") {
                    "initialized_at = \"hier\"".to_owned()
                } else {
                    line.to_owned()
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
        std::fs::write(&config, broken_date)?;
        let message = Vault::open(&root).err().ok_or("ouverture acceptée")?.to_string();
        assert!(message.contains("nemo-vault.toml illisible (ligne"), "{message}");
        assert!(!message.contains("TOML parse error"), "{message}");
        assert!(!message.contains('\n'), "{message}");

        std::fs::write(&config, [0xff_u8, 0xfe])?;
        let message = Vault::open(&root).err().ok_or("ouverture acceptée")?.to_string();
        assert!(message.contains("nemo-vault.toml illisible"), "{message}");
        assert!(message.contains("n'est pas du texte UTF-8"), "{message}");
        assert!(message.contains("nemo restore"), "{message}");
        assert!(!message.contains("stream did not contain"), "{message}");

        std::fs::write(&config, "")?;
        let message = Vault::open(&root).err().ok_or("ouverture acceptée")?.to_string();
        assert!(message.contains("le champ `schema_version` est absent"), "{message}");
        assert!(!message.contains("missing field"), "{message}");

        let bad_id = good.replace(
            good.lines().find(|line| line.starts_with("vault_id")).ok_or("vault_id")?,
            "vault_id = \"pas-un-uuid\"",
        );
        std::fs::write(&config, bad_id)?;
        let message = Vault::open(&root).err().ok_or("ouverture acceptée")?.to_string();
        assert!(message.contains("`vault_id` doit être un identifiant UUID"), "{message}");
        Ok(())
    }
}
