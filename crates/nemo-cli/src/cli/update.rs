use std::{
    fs,
    path::PathBuf,
    process::{Command as ProcessCommand, ExitCode, Stdio},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result, bail};
use nemo_core::BadgeTone;
use semver::Version;
use serde::{Deserialize, Serialize};

const RELEASE_API_URL: &str = "https://api.github.com/repos/Dasero197/nemo/releases/latest";
const INSTALL_SH_URL: &str =
    "https://raw.githubusercontent.com/Dasero197/nemo/main/scripts/install.sh";
const INSTALL_PS1_URL: &str =
    "https://raw.githubusercontent.com/Dasero197/nemo/main/scripts/install.ps1";
const CHECK_INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);
const FAILED_CHECK_INTERVAL: Duration = Duration::from_secs(60 * 60);
const MAX_RESPONSE_BYTES: u64 = 1024 * 1024;

#[derive(Debug, Deserialize, Serialize)]
struct UpdateCache {
    checked_at: u64,
    latest_version: Option<String>,
}

#[derive(Debug, Deserialize)]
struct LatestRelease {
    tag_name: String,
}

pub(super) fn notify_if_available(json: bool) -> Result<()> {
    if !automatic_check_enabled() {
        return Ok(());
    }

    let latest = match latest_version(false) {
        Ok(Some(version)) => version,
        Ok(None) => return Ok(()),
        Err(error) => {
            tracing::debug!(%error, "échec de la vérification des mises à jour Nemo");
            return Ok(());
        }
    };
    let current =
        Version::parse(env!("CARGO_PKG_VERSION")).context("version courante de Nemo invalide")?;
    if latest <= current || json {
        return Ok(());
    }

    let message = format!(
        "Nemo {latest} est disponible (version actuelle : {current}). Lance `nemo upgrade` pour installer la dernière version."
    );
    super::output::emit_notice_to_stderr(
        false,
        super::output::PresentationEventClass::Notification,
        &message,
        "Mise à jour",
        BadgeTone::Info,
    )
}

fn automatic_check_enabled() -> bool {
    if std::env::var("NEMO_NO_UPDATE_CHECK").is_ok_and(|value| !value.is_empty() && value != "0") {
        return false;
    }
    let defaults = match super::load_defaults(&match super::defaults_config_path() {
        Ok(path) => path,
        Err(error) => {
            tracing::debug!(%error, "lecture des préférences de mise à jour impossible");
            return false;
        }
    }) {
        Ok(defaults) => defaults,
        Err(error) => {
            tracing::debug!(%error, "lecture des préférences de mise à jour impossible");
            return false;
        }
    };
    configured_check_enabled(defaults.values.get("update.check").map(String::as_str))
}

fn configured_check_enabled(value: Option<&str>) -> bool {
    match value {
        Some("false") => false,
        Some("true") | None => true,
        Some(value) => {
            tracing::debug!(value, "valeur update.check invalide");
            false
        }
    }
}

fn latest_version(force_online: bool) -> Result<Option<Version>> {
    let timeout = if force_online { Duration::from_secs(30) } else { Duration::from_secs(2) };
    let client = http_client(timeout)?;
    let cache_path = cache_path();
    latest_version_from(force_online, cache_path.as_deref(), RELEASE_API_URL, &client)
}

fn latest_version_from(
    force_online: bool,
    cache_path: Option<&std::path::Path>,
    release_url: &str,
    client: &reqwest::blocking::Client,
) -> Result<Option<Version>> {
    let now =
        SystemTime::now().duration_since(UNIX_EPOCH).context("horloge système invalide")?.as_secs();
    if !force_online
        && let Some(path) = cache_path
        && let Some(cache) = read_cache(path)
        && cache.checked_at <= now
        && now - cache.checked_at
            < if cache.latest_version.is_some() {
                CHECK_INTERVAL.as_secs()
            } else {
                FAILED_CHECK_INTERVAL.as_secs()
            }
    {
        match cache.latest_version {
            None => return Ok(None),
            Some(tag) => match parse_version_tag(&tag) {
                Ok(version) => return Ok(Some(version)),
                Err(error) => {
                    tracing::debug!(%error, "tag en cache de la release Nemo invalide");
                }
            },
        }
    }

    let release = match fetch_latest_release_from(release_url, client) {
        Ok(release) => release,
        Err(error) => {
            if let Some(path) = cache_path {
                if let Err(cache_error) = write_cache(path, now, None) {
                    tracing::debug!(%cache_error, "impossible de mettre en cache l'échec de vérification");
                }
            }
            return Err(error);
        }
    };
    let version = parse_version_tag(&release.tag_name)
        .with_context(|| format!("tag de release Nemo invalide : {}", release.tag_name))?;

    if let Some(path) = cache_path {
        if let Err(error) = write_cache(path, now, Some(&release.tag_name)) {
            tracing::debug!(%error, "impossible de mettre en cache la vérification des mises à jour");
        }
    }
    Ok(Some(version))
}

fn fetch_latest_release_from(
    url: &str,
    client: &reqwest::blocking::Client,
) -> Result<LatestRelease> {
    let response = client
        .get(url)
        .header(reqwest::header::ACCEPT, "application/vnd.github+json")
        .send()
        .context("requête de la dernière release GitHub")?
        .error_for_status()
        .context("réponse GitHub invalide pour la dernière release")?;
    if response.content_length().is_some_and(|length| length > MAX_RESPONSE_BYTES) {
        bail!("réponse de la release GitHub trop volumineuse");
    }
    let body = response.bytes().context("lecture de la réponse GitHub")?;
    if body.len() as u64 > MAX_RESPONSE_BYTES {
        bail!("réponse de la release GitHub trop volumineuse");
    }
    let release: LatestRelease =
        serde_json::from_slice(&body).context("décodage de la dernière release GitHub")?;
    Ok(release)
}

fn http_client(timeout: Duration) -> Result<reqwest::blocking::Client> {
    reqwest::blocking::Client::builder()
        .user_agent(concat!("nemo-cli/", env!("CARGO_PKG_VERSION")))
        .timeout(timeout)
        .build()
        .context("création du client HTTP Nemo")
}

pub(super) fn upgrade(json: bool) -> Result<ExitCode> {
    if json {
        bail!("nemo upgrade n'est pas compatible avec --json");
    }
    let current =
        Version::parse(env!("CARGO_PKG_VERSION")).context("version courante de Nemo invalide")?;
    let latest =
        latest_version(true)?.context("aucune release Nemo valide n'a été trouvée sur GitHub")?;
    if latest <= current {
        super::output::emit_notice_to_stderr(
            false,
            super::output::PresentationEventClass::Result,
            &format!("Nemo {current} est déjà à jour."),
            "À jour",
            BadgeTone::Success,
        )?;
        return Ok(ExitCode::SUCCESS);
    }

    super::output::emit_notice_to_stderr(
        false,
        super::output::PresentationEventClass::Notification,
        &format!(
            "Mise à jour de Nemo {current} vers {latest}. Téléchargement de l'installateur officiel…"
        ),
        "Mise à jour",
        BadgeTone::Info,
    )?;
    let installer = fetch_installer_script()?;
    run_installer(&installer)?;
    Ok(ExitCode::SUCCESS)
}

fn fetch_installer_script() -> Result<String> {
    let url = if cfg!(windows) { INSTALL_PS1_URL } else { INSTALL_SH_URL };
    let client = http_client(Duration::from_secs(30))?;
    fetch_installer_script_from(url, &client)
}

fn fetch_installer_script_from(url: &str, client: &reqwest::blocking::Client) -> Result<String> {
    let response = client
        .get(url)
        .send()
        .with_context(|| format!("téléchargement de l'installateur depuis {url}"))?
        .error_for_status()
        .context("GitHub a refusé le téléchargement de l'installateur")?;
    if response.content_length().is_some_and(|length| length > MAX_RESPONSE_BYTES) {
        bail!("installateur Nemo téléchargé trop volumineux");
    }
    let body = response.bytes().context("lecture de l'installateur téléchargé")?;
    if body.is_empty() || body.len() as u64 > MAX_RESPONSE_BYTES {
        bail!("installateur Nemo vide ou trop volumineux");
    }
    let script = String::from_utf8(body.to_vec()).context("installateur Nemo non UTF-8")?;
    if !script.contains("Dasero197/nemo") || !script.contains("SHA256SUMS.txt") {
        bail!("installateur téléchargé invalide ou sans vérification SHA-256");
    }
    Ok(script)
}

fn run_installer(script: &str) -> Result<()> {
    let temporary_directory =
        tempfile::tempdir().context("création du répertoire temporaire d'installation")?;
    #[cfg(unix)]
    {
        let script_path = temporary_directory.path().join("install.sh");
        fs::write(&script_path, script).context("écriture de l'installateur temporaire")?;
        let status = ProcessCommand::new("bash")
            .arg(&script_path)
            .stdin(Stdio::inherit())
            .stdout(Stdio::inherit())
            .stderr(Stdio::inherit())
            .status()
            .context("lancement de l'installateur Nemo avec bash")?;
        if !status.success() {
            bail!("l'installateur Nemo a échoué avec le statut {status}");
        }
    }
    #[cfg(windows)]
    {
        let script_path = temporary_directory.path().join("install.ps1");
        let wrapper_path = temporary_directory.path().join("run-after-exit.ps1");
        fs::write(&script_path, script).context("écriture de l'installateur temporaire")?;
        fs::write(
            &wrapper_path,
            r#"param([int]$ParentProcessId, [string]$InstallerPath, [string]$TemporaryDirectory)
$ErrorActionPreference = "Stop"
try {
    Wait-Process -Id $ParentProcessId -ErrorAction SilentlyContinue
    & $InstallerPath
} finally {
    Remove-Item -LiteralPath $TemporaryDirectory -Recurse -Force -ErrorAction SilentlyContinue
}
"#,
        )
        .context("écriture du lanceur temporaire Windows")?;
        let child = ProcessCommand::new("powershell.exe")
            .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
            .arg(&wrapper_path)
            .arg("-ParentProcessId")
            .arg(std::process::id().to_string())
            .arg("-InstallerPath")
            .arg(&script_path)
            .arg("-TemporaryDirectory")
            .arg(temporary_directory.path())
            .stdin(Stdio::inherit())
            .stdout(Stdio::inherit())
            .stderr(Stdio::inherit())
            .spawn()
            .context("lancement différé de l'installateur Nemo avec PowerShell")?;
        drop(child);
        let _temporary_path = temporary_directory.keep();
        super::output::emit_notice_to_stderr(
            false,
            super::output::PresentationEventClass::Result,
            "L'installateur est lancé ; il remplacera Nemo après la fermeture de cette commande.",
            "Installateur lancé",
            BadgeTone::Success,
        )?;
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (script, temporary_directory);
        bail!("mise à jour non prise en charge sur cette plateforme");
    }
    Ok(())
}

fn cache_path() -> Option<PathBuf> {
    directories::ProjectDirs::from("org", "Nemo", "Nemo")
        .map(|directories| directories.cache_dir().join("update-check.json"))
}

fn read_cache(path: &std::path::Path) -> Option<UpdateCache> {
    let contents = match fs::read(path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return None,
        Err(error) => {
            tracing::debug!(%error, path = %path.display(), "lecture du cache des mises à jour impossible");
            return None;
        }
    };
    match serde_json::from_slice(&contents) {
        Ok(cache) => Some(cache),
        Err(error) => {
            tracing::debug!(%error, path = %path.display(), "cache des mises à jour invalide");
            None
        }
    }
}

fn write_cache(
    path: &std::path::Path,
    checked_at: u64,
    latest_version: Option<&str>,
) -> Result<()> {
    let parent = path.parent().context("répertoire du cache des mises à jour absent")?;
    fs::create_dir_all(parent).context("création du répertoire du cache des mises à jour")?;
    let mut temporary = tempfile::NamedTempFile::new_in(parent)
        .context("création du fichier temporaire du cache des mises à jour")?;
    serde_json::to_writer(
        &mut temporary,
        &UpdateCache { checked_at, latest_version: latest_version.map(str::to_owned) },
    )
    .context("écriture du cache des mises à jour")?;
    temporary
        .persist(path)
        .map_err(|error| error.error)
        .context("publication du cache des mises à jour")?;
    Ok(())
}

fn parse_version_tag(tag: &str) -> Result<Version> {
    Version::parse(tag.strip_prefix('v').unwrap_or(tag)).context("version sémantique invalide")
}

#[cfg(test)]
mod tests {
    use std::{
        io::{Read, Write},
        net::TcpListener,
        thread::{self, JoinHandle},
        time::{Duration, SystemTime, UNIX_EPOCH},
    };

    use reqwest::blocking::Client;

    #[cfg(unix)]
    use super::run_installer;
    use super::{
        Version, configured_check_enabled, fetch_installer_script_from, latest_version_from,
        parse_version_tag, read_cache, write_cache,
    };

    type MockServer = (String, JoinHandle<std::io::Result<()>>);

    fn serve_once(body: &str) -> Result<MockServer, Box<dyn std::error::Error>> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let address = listener.local_addr()?;
        let body = body.to_owned();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept()?;
            let mut request = [0; 4096];
            let _bytes_read = stream.read(&mut request)?;
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            stream.write_all(response.as_bytes())?;
            stream.flush()
        });
        Ok((format!("http://{address}"), server))
    }

    fn join_server(
        server: JoinHandle<std::io::Result<()>>,
    ) -> Result<(), Box<dyn std::error::Error>> {
        server
            .join()
            .map_err(|_| std::io::Error::other("serveur HTTP local de test interrompu"))??;
        Ok(())
    }

    fn local_http_client() -> Result<Client, Box<dyn std::error::Error>> {
        Ok(Client::builder().no_proxy().timeout(Duration::from_secs(5)).build()?)
    }

    #[test]
    fn parses_release_tags_with_or_without_v_prefix() -> Result<(), Box<dyn std::error::Error>> {
        assert_eq!(parse_version_tag("v1.2.3")?, Version::new(1, 2, 3));
        assert_eq!(parse_version_tag("1.2.3")?, Version::new(1, 2, 3));
        Ok(())
    }

    #[test]
    fn prerelease_is_not_newer_than_its_stable_release() -> Result<(), Box<dyn std::error::Error>> {
        let prerelease = parse_version_tag("v1.2.3-rc.1")?;
        let stable = parse_version_tag("v1.2.3")?;
        assert!(prerelease < stable);
        Ok(())
    }

    #[test]
    fn update_check_defaults_to_enabled_but_can_be_disabled() {
        assert!(configured_check_enabled(None));
        assert!(configured_check_enabled(Some("true")));
        assert!(!configured_check_enabled(Some("false")));
        assert!(!configured_check_enabled(Some("invalid")));
    }

    #[test]
    fn forced_release_check_ignores_cache_and_refreshes_it()
    -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let cache_path = directory.path().join("update-check.json");
        let checked_at = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
        write_cache(&cache_path, checked_at, Some("v9.9.9"))?;

        let (base_url, server) = serve_once(r#"{"tag_name":"v0.4.0"}"#)?;
        let client = local_http_client()?;
        let latest = latest_version_from(
            true,
            Some(&cache_path),
            &format!("{base_url}/releases/latest"),
            &client,
        )?;

        assert_eq!(latest, Some(Version::new(0, 4, 0)));
        assert_eq!(
            read_cache(&cache_path).and_then(|cache| cache.latest_version),
            Some("v0.4.0".to_owned())
        );
        join_server(server)?;
        Ok(())
    }

    #[test]
    fn downloads_and_executes_a_local_installer_fixture() -> Result<(), Box<dyn std::error::Error>>
    {
        let directory = tempfile::tempdir()?;
        let marker = directory.path().join("installer-ran");
        let marker = marker.to_string_lossy().replace('\'', "'\\''");
        let script = format!(
            "#!/bin/sh\n# https://github.com/Dasero197/nemo\n# SHA256SUMS.txt\nprintf 'ran' > '{marker}'\n"
        );
        let (base_url, server) = serve_once(&script)?;
        let downloaded =
            fetch_installer_script_from(&format!("{base_url}/install.sh"), &local_http_client()?)?;

        #[cfg(unix)]
        {
            run_installer(&downloaded)?;
            assert_eq!(std::fs::read_to_string(directory.path().join("installer-ran"))?, "ran");
        }
        #[cfg(windows)]
        assert!(downloaded.contains("SHA256SUMS.txt"));

        join_server(server)?;
        Ok(())
    }

    #[test]
    fn rejects_installer_scripts_without_the_release_checksum_contract()
    -> Result<(), Box<dyn std::error::Error>> {
        let (base_url, server) = serve_once("#!/bin/sh\nprintf unsafe\n")?;
        let result =
            fetch_installer_script_from(&format!("{base_url}/install.sh"), &local_http_client()?);
        assert!(result.is_err());
        join_server(server)?;
        Ok(())
    }
}
