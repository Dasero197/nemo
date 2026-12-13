use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

use anyhow::{Context, Result, bail};
use chrono::{NaiveDate, Utc};
use directories::ProjectDirs;
use tracing_subscriber::{
    EnvFilter,
    layer::{Layer, SubscriberExt},
    util::SubscriberInitExt,
};

use super::Cli;

const LOG_FILE_PREFIX: &str = "nemo-";
const MAX_LOG_FILE_BYTES: u64 = 10 * 1024 * 1024;
const LOG_RETENTION: Duration = Duration::from_secs(14 * 24 * 60 * 60);

/// Initialise la journalisation technique vers les seuls fichiers rotatifs.
/// Les messages destinés à l'utilisateur sont émis séparément par le renderer.
pub(super) fn initialize(cli: &Cli, vault_path: Option<&Path>) -> Result<()> {
    let log_directory = resolve_log_directory(vault_path)?;
    // Un ancien journal impossible à supprimer ne doit pas couper la journalisation :
    // l'échec est consigné dans le journal du jour une fois le subscriber installé.
    let prune_error = prune_expired_logs(&log_directory).err();
    open_daily_log(&log_directory).context("création du fichier journal Nemo")?;

    let file_filter = if cli.debug {
        EnvFilter::new("debug")
    } else if cli.info {
        EnvFilter::new("info")
    } else if std::env::var_os("RUST_LOG").is_some() {
        EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("warn"))
    } else {
        EnvFilter::new("warn")
    };

    let file_layer = tracing_subscriber::fmt::layer()
        .with_ansi(false)
        .with_target(true)
        .with_writer(daily_log_writer(log_directory))
        .with_filter(file_filter);

    tracing_subscriber::registry()
        .with(file_layer)
        .try_init()
        .context("initialisation du système de journalisation")?;
    if let Some(error) = prune_error {
        tracing::warn!(error = %format!("{error:#}"), "nettoyage des anciens journaux impossible");
    }
    Ok(())
}

fn resolve_log_directory(vault_path: Option<&Path>) -> Result<PathBuf> {
    if let Some(configured) = std::env::var_os("NEMO_LOG_DIR") {
        return ensure_directory(&PathBuf::from(configured));
    }

    if let Some(vault_path) = vault_path {
        if let Some(directory) = vault_log_directory(vault_path)? {
            return Ok(directory);
        }
    }

    let directories = ProjectDirs::from("org", "Nemo", "Nemo")
        .context("impossible de déterminer le répertoire de données utilisateur pour les logs")?;
    ensure_directory(&directories.data_dir().join("logs"))
}

fn vault_log_directory(vault_path: &Path) -> Result<Option<PathBuf>> {
    let root = match fs::canonicalize(vault_path) {
        Ok(root) => root,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(error).with_context(|| {
                format!("résolution du vault pour les logs : {}", vault_path.display())
            });
        }
    };
    let metadata_directory = root.join(".nemo");
    let metadata = match fs::symlink_metadata(&metadata_directory) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error).with_context(|| metadata_directory.display().to_string()),
    };
    if metadata.file_type().is_symlink() {
        bail!("le répertoire .nemo ne peut pas être un lien symbolique pour la journalisation");
    }
    if !metadata.is_dir() {
        return Ok(None);
    }

    ensure_directory(&metadata_directory.join("logs")).map(Some)
}

/// Prépare le répertoire de logs. Seul un répertoire créé ici est restreint à son
/// propriétaire : un répertoire existant (par exemple fourni par `NEMO_LOG_DIR`) garde
/// ses droits, les journaux eux-mêmes étant toujours créés en 0600.
fn ensure_directory(path: &Path) -> Result<PathBuf> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            bail!("le répertoire de logs ne peut pas être un lien symbolique : {}", path.display());
        }
        Ok(metadata) if !metadata.is_dir() => {
            bail!("le chemin des logs n'est pas un dossier : {}", path.display());
        }
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            fs::create_dir_all(path)
                .with_context(|| format!("création du répertoire de logs {}", path.display()))?;
            let metadata = fs::symlink_metadata(path)
                .with_context(|| format!("inspection du répertoire de logs {}", path.display()))?;
            if metadata.file_type().is_symlink() || !metadata.is_dir() {
                bail!("le répertoire de logs a changé pendant sa création : {}", path.display());
            }
            restrict_to_owner(path)?;
        }
        Err(error) => {
            return Err(error)
                .with_context(|| format!("inspection du répertoire de logs {}", path.display()));
        }
    }

    fs::canonicalize(path)
        .with_context(|| format!("résolution du répertoire de logs {}", path.display()))
}

/// Retire les droits groupe/autres d'un répertoire de logs que Nemo vient de créer.
fn restrict_to_owner(path: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut permissions = fs::metadata(path)?.permissions();
        let private_mode = permissions.mode() & !0o077;
        if permissions.mode() != private_mode {
            permissions.set_mode(private_mode);
            fs::set_permissions(path, permissions)
                .with_context(|| format!("protection du répertoire de logs {}", path.display()))?;
        }
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

fn daily_log_path(directory: &Path, date: NaiveDate, max_bytes: u64) -> io::Result<PathBuf> {
    let stem = format!("{LOG_FILE_PREFIX}{}", date.format("%Y-%m-%d"));
    for index in 0_u16..=999 {
        let filename =
            if index == 0 { format!("{stem}.log") } else { format!("{stem}.{index}.log") };
        let path = directory.join(filename);
        match fs::symlink_metadata(&path) {
            Ok(metadata) => {
                if metadata.file_type().is_symlink() || !metadata.is_file() {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("fichier journal non régulier : {}", path.display()),
                    ));
                }
                if metadata.len() < max_bytes {
                    return Ok(path);
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(path),
            Err(error) => return Err(error),
        }
    }

    Err(io::Error::other("trop de segments de journal pour la journée courante"))
}

fn open_daily_log(directory: &Path) -> io::Result<File> {
    let date = Utc::now().date_naive();
    let path = daily_log_path(directory, date, MAX_LOG_FILE_BYTES)?;
    let mut options = OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options.open(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(fs::Permissions::from_mode(0o600))?;
    }
    Ok(file)
}

fn daily_log_writer(
    directory: PathBuf,
) -> impl Fn() -> Box<dyn Write + Send> + Send + Sync + 'static {
    move || match open_daily_log(&directory) {
        Ok(file) => Box::new(file) as Box<dyn Write + Send>,
        // L'ouverture initiale est vérifiée avant l'installation du subscriber. En cas
        // d'erreur transitoire ultérieure, ne jamais rediriger les logs vers stdout/stderr.
        Err(_) => Box::new(io::sink()),
    }
}

fn prune_expired_logs(directory: &Path) -> Result<()> {
    let now = SystemTime::now();
    for entry in fs::read_dir(directory)
        .with_context(|| format!("lecture du répertoire de logs {}", directory.display()))?
    {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if !name.starts_with(LOG_FILE_PREFIX) || !name.ends_with(".log") {
            continue;
        }
        let path = entry.path();
        let metadata = fs::symlink_metadata(&path)?;
        if metadata.file_type().is_symlink() || !metadata.is_file() {
            continue;
        }
        let Ok(modified) = metadata.modified() else { continue };
        if now.duration_since(modified).unwrap_or_default() > LOG_RETENTION {
            fs::remove_file(&path)
                .with_context(|| format!("suppression d'un ancien journal {}", path.display()))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{daily_log_path, ensure_directory, vault_log_directory};
    use chrono::NaiveDate;
    use std::fs;

    #[test]
    fn daily_logs_rotate_by_date_and_size() -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let date = NaiveDate::from_ymd_opt(2026, 11, 26).ok_or("date invalide")?;
        let first = daily_log_path(directory.path(), date, 4)?;
        fs::write(&first, b"1234")?;
        let second = daily_log_path(directory.path(), date, 4)?;
        assert_eq!(
            second.file_name().and_then(|name| name.to_str()),
            Some("nemo-2026-11-26.1.log")
        );

        let next_day = NaiveDate::from_ymd_opt(2026, 11, 27).ok_or("date invalide")?;
        let next_day_path = daily_log_path(directory.path(), next_day, 4)?;
        assert_eq!(
            next_day_path.file_name().and_then(|name| name.to_str()),
            Some("nemo-2026-11-27.log")
        );
        Ok(())
    }

    #[test]
    fn active_vault_logs_are_stored_under_nemo_metadata_directory()
    -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        fs::create_dir(directory.path().join(".nemo"))?;
        let path = vault_log_directory(directory.path())?.ok_or("répertoire de logs absent")?;
        assert_eq!(path, fs::canonicalize(directory.path().join(".nemo/logs"))?);
        assert!(path.is_dir());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(&path)?.permissions().mode() & 0o777, 0o700);
        }
        Ok(())
    }

    #[test]
    fn log_directory_rejects_a_symlink() -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let target = directory.path().join("target");
        fs::create_dir(&target)?;
        let link = directory.path().join("logs");
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&target, &link)?;
            assert!(ensure_directory(&link).is_err());
        }
        #[cfg(not(unix))]
        {
            let _ = link;
        }
        Ok(())
    }
}
