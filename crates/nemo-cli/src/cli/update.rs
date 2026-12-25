use nemo_fs::ReadablePath;
use std::{
    fs,
    path::PathBuf,
    process::{Command as ProcessCommand, ExitCode, Stdio},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result, bail};
use nemo_core::BadgeTone;
use nemo_deps::NeverCancelled;
use nemo_deps::github::GithubApi;
use nemo_deps::model::{ArchiveFormat, AssetName, GithubRelease, Layout, Release};
use nemo_deps::transfer::{DownloadRequest, HttpClient};
use semver::Version;
use serde::{Deserialize, Serialize};

const RELEASE_API_URL: &str = "https://api.github.com/repos/Dasero197/nemo/releases/latest";
/// Installateur publié comme asset de chaque release, listé dans ses sommes
/// SHA-256 : `nemo upgrade` exécute celui de la release visée, jamais celui
/// d'une branche, et seulement après vérification de son empreinte.
const INSTALLER_NAME: &str = if cfg!(windows) { "install.ps1" } else { "install.sh" };
const INSTALLER: GithubRelease = GithubRelease {
    repository: "Dasero197/nemo",
    release: Release::Latest,
    asset: AssetName::Exact { name: INSTALLER_NAME },
    checksums_asset: Some("SHA256SUMS.txt"),
    format: ArchiveFormat::Raw,
    layout: Layout::Executable { path: INSTALLER_NAME, file_name: INSTALLER_NAME },
};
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
    #[serde(default)]
    assets: Vec<LatestReleaseAsset>,
}

#[derive(Debug, Deserialize)]
struct LatestReleaseAsset {
    name: String,
}

/// Dernier asset joint par le workflow de release : tant qu'il manque, la release est
/// publiée mais pas encore installable.
const RELEASE_COMPLETE_ASSET: &str = "SHA256SUMS.txt";

pub(super) fn notify_if_available(json: bool) -> Result<()> {
    // En JSON, l'avis n'est jamais affiché : la requête réseau serait un délai sans effet.
    if json || !automatic_check_enabled() {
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
    if latest <= current {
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
            tracing::warn!(%error, "préférences de mise à jour illisibles ; vérification désactivée");
            return false;
        }
    }) {
        Ok(defaults) => defaults,
        Err(error) => {
            tracing::warn!(error = %crate::cli::support::error_text(&error), "préférences de mise à jour illisibles ; vérification désactivée");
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
            tracing::warn!(value, "valeur update.check invalide ; vérification désactivée");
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
            if let Some(path) = cache_path
                && let Err(cache_error) = write_cache(path, now, None)
            {
                tracing::debug!(%cache_error, "impossible de mettre en cache l'échec de vérification");
            }
            return Err(error);
        }
    };
    let version = match parse_version_tag(&release.tag_name) {
        Ok(version) => version,
        Err(error) => {
            // Un tag non semver est mis en cache comme un échec : pas de requête à chaque
            // commande jusqu'à l'expiration du cache.
            if let Some(path) = cache_path
                && let Err(cache_error) = write_cache(path, now, None)
            {
                tracing::debug!(%cache_error, "impossible de mettre en cache l'échec de vérification");
            }
            return Err(error)
                .with_context(|| format!("tag de release Nemo invalide : {}", release.tag_name));
        }
    };

    if !release.assets.iter().any(|asset| asset.name == RELEASE_COMPLETE_ASSET) {
        // Release en cours de construction : ne rien annoncer que `nemo upgrade` ne
        // pourrait pas installer. Mis en cache comme un échec, donc revérifié plus tôt.
        if let Some(path) = cache_path
            && let Err(cache_error) = write_cache(path, now, None)
        {
            tracing::debug!(%cache_error, "impossible de mettre en cache la vérification");
        }
        return Ok(None);
    }

    if let Some(path) = cache_path
        && let Err(error) = write_cache(path, now, Some(&release.tag_name))
    {
        tracing::debug!(%error, "impossible de mettre en cache la vérification des mises à jour");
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
        bail!("`nemo upgrade` n'est pas compatible avec `--json`");
    }
    let current =
        Version::parse(env!("CARGO_PKG_VERSION")).context("version courante de Nemo invalide")?;
    let http = HttpClient::new().context("création du client HTTP Nemo")?;
    let installer = fetch_release_installer(&GithubApi::default(), &http)?;
    if installer.version <= current {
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
            "Mise à jour de Nemo {current} vers {}. Installateur de la release téléchargé et vérifié (SHA-256).",
            installer.version
        ),
        "Mise à jour",
        BadgeTone::Info,
    )?;
    run_installer(installer)?;
    Ok(ExitCode::SUCCESS)
}

/// Installateur de la dernière release, vérifié contre l'empreinte publiée.
struct ReleaseInstaller {
    tag: String,
    version: Version,
    path: PathBuf,
    directory: tempfile::TempDir,
}

fn fetch_release_installer(api: &GithubApi, http: &HttpClient) -> Result<ReleaseInstaller> {
    let asset = api
        .resolve(http, &INSTALLER)
        .context("recherche de l'installateur de la dernière release Nemo")?;
    let version = parse_version_tag(&asset.tag)
        .with_context(|| format!("tag de release Nemo invalide : {}", asset.tag))?;
    let directory = nemo_fs::private_tempdir("nemo-installateur-")
        .context("création du répertoire temporaire d'installation")?;
    let path = directory.path().join(INSTALLER_NAME);
    http.download(
        &DownloadRequest {
            url: &asset.url,
            destination: &path,
            digest: &asset.digest,
            size: Some(asset.size),
            max_size: MAX_RESPONSE_BYTES,
            accept: Some("application/octet-stream"),
        },
        &mut |_| {},
        &NeverCancelled,
    )
    .context("téléchargement vérifié de l'installateur Nemo")?;
    Ok(ReleaseInstaller { tag: asset.tag, version, path, directory })
}

fn run_installer(installer: ReleaseInstaller) -> Result<()> {
    #[cfg(unix)]
    {
        use nemo_shutdown::process::ChildOutcome;
        let mut command = ProcessCommand::new("bash");
        command
            .arg(&installer.path)
            .arg("--version")
            .arg(&installer.tag)
            .stdin(Stdio::inherit())
            .stdout(Stdio::inherit())
            .stderr(Stdio::inherit());
        nemo_shutdown::process::scrub_secrets(&mut command);
        // Au premier plan : Ctrl+C appartient à l'installateur, qui sait se
        // nettoyer ; Nemo attend sa fin.
        match nemo_shutdown::process::foreground_child("installateur Nemo", &mut command)
            .context("lancement de l'installateur Nemo avec bash")?
        {
            ChildOutcome::Success => {}
            ChildOutcome::Interrupted => {
                crate::nemo_eprintln!(
                    "Mise à jour interrompue : relance `nemo upgrade` quand tu veux."
                );
                return Err(nemo_shutdown::Interrupted.into());
            }
            ChildOutcome::Failed(code) => {
                bail!("l'installateur Nemo a échoué avec le code {code}");
            }
        }
        drop(installer.directory);
    }
    #[cfg(windows)]
    {
        let wrapper_path = installer.directory.path().join("run-after-exit.ps1");
        fs::write(
            &wrapper_path,
            r#"param([int]$ParentProcessId, [string]$InstallerPath, [string]$Version, [string]$TemporaryDirectory)
$ErrorActionPreference = "Stop"
try {
    Wait-Process -Id $ParentProcessId -ErrorAction SilentlyContinue
    & $InstallerPath -Version $Version
} finally {
    Remove-Item -LiteralPath $TemporaryDirectory -Recurse -Force -ErrorAction SilentlyContinue
}
"#,
        )
        .context("écriture du lanceur temporaire Windows")?;
        let mut powershell = ProcessCommand::new("powershell.exe");
        nemo_shutdown::process::scrub_secrets(&mut powershell);
        let child = powershell
            .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
            .arg(&wrapper_path)
            .arg("-ParentProcessId")
            .arg(std::process::id().to_string())
            .arg("-InstallerPath")
            .arg(&installer.path)
            .arg("-Version")
            .arg(&installer.tag)
            .arg("-TemporaryDirectory")
            .arg(installer.directory.path())
            .stdin(Stdio::inherit())
            .stdout(Stdio::inherit())
            .stderr(Stdio::inherit())
            .spawn()
            .context("lancement différé de l'installateur Nemo avec PowerShell")?;
        drop(child);
        let _temporary_path = installer.directory.keep();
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
        let _ = installer;
        bail!("mise à jour non prise en charge sur cette plateforme");
    }
    Ok(())
}

fn cache_path() -> Option<PathBuf> {
    nemo_config::user_cache_directory().ok().map(|directory| directory.join("update-check.json"))
}

fn read_cache(path: &std::path::Path) -> Option<UpdateCache> {
    let contents = match fs::read(path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return None,
        Err(error) => {
            tracing::debug!(%error, path = %path.readable(), "lecture du cache des mises à jour impossible");
            return None;
        }
    };
    match serde_json::from_slice(&contents) {
        Ok(cache) => Some(cache),
        Err(error) => {
            tracing::debug!(%error, path = %path.readable(), "cache des mises à jour invalide");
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
    nemo_fs::create_dir_all_private(parent)
        .context("création du répertoire du cache des mises à jour")?;
    let bytes = serde_json::to_vec(&UpdateCache {
        checked_at,
        latest_version: latest_version.map(str::to_owned),
    })
    .context("écriture du cache des mises à jour")?;
    nemo_fs::write_atomic(path, &bytes, nemo_fs::Mode::Private)
        .context("publication du cache des mises à jour")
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
        Version, configured_check_enabled, fetch_release_installer, latest_version_from,
        parse_version_tag, read_cache, write_cache,
    };
    use nemo_deps::github::GithubApi;
    use nemo_deps::transfer::HttpClient;
    use sha2::{Digest, Sha256};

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
    fn update_cache_lives_in_the_nemo_cache_directory() -> Result<(), Box<dyn std::error::Error>> {
        let expected = nemo_config::user_cache_directory()?.join("update-check.json");
        assert_eq!(super::cache_path(), Some(expected));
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

        let (base_url, server) =
            serve_once(r#"{"tag_name":"v0.4.0","assets":[{"name":"SHA256SUMS.txt"}]}"#)?;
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
    fn release_without_its_checksums_asset_is_not_announced()
    -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let cache_path = directory.path().join("update-check.json");
        let (base_url, server) = serve_once(r#"{"tag_name":"v9.0.0","assets":[]}"#)?;
        let client = local_http_client()?;
        let latest = latest_version_from(
            true,
            Some(&cache_path),
            &format!("{base_url}/releases/latest"),
            &client,
        )?;

        assert_eq!(latest, None);
        assert_eq!(read_cache(&cache_path).and_then(|cache| cache.latest_version), None);
        join_server(server)?;
        Ok(())
    }

    /// Sert les réponses dans l'ordre, une connexion par réponse ; `@BASE@`
    /// est remplacé par l'adresse du serveur.
    fn serve_sequence(bodies: Vec<Vec<u8>>) -> Result<MockServer, Box<dyn std::error::Error>> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let base = format!("http://{}", listener.local_addr()?);
        let base_for_server = base.clone();
        let server = thread::spawn(move || {
            for body in bodies {
                let body = String::from_utf8_lossy(&body).replace("@BASE@", &base_for_server);
                let (mut stream, _) = listener.accept()?;
                let mut request = [0; 4096];
                let _bytes_read = stream.read(&mut request)?;
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(response.as_bytes())?;
                stream.flush()?;
            }
            Ok(())
        });
        Ok((base, server))
    }

    fn release_with_installer(script: &str, digest: &str) -> Vec<u8> {
        format!(
            r#"{{"tag_name":"v9.0.0","draft":false,"assets":[{{"name":"{}","size":{},"browser_download_url":"@BASE@/download/installer","digest":"sha256:{digest}"}}]}}"#,
            super::INSTALLER_NAME,
            script.len()
        )
        .into_bytes()
    }

    #[test]
    fn runs_the_verified_installer_of_the_release_with_its_tag()
    -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let marker = directory.path().join("installer-ran");
        let marker = marker.to_string_lossy().replace('\'', "'\\''");
        let script = format!("#!/bin/sh\nprintf '%s ' \"$@\" > '{marker}'\n");
        let digest = hex::encode(Sha256::digest(script.as_bytes()));
        let (base_url, server) =
            serve_sequence(vec![release_with_installer(&script, &digest), script.into_bytes()])?;
        let installer = fetch_release_installer(
            &GithubApi { base_url },
            &HttpClient::allowing_loopback_http()?,
        )?;
        assert_eq!(installer.version, Version::new(9, 0, 0));

        #[cfg(unix)]
        {
            run_installer(installer)?;
            assert_eq!(
                std::fs::read_to_string(directory.path().join("installer-ran"))?,
                "--version v9.0.0 "
            );
        }
        join_server(server)?;
        Ok(())
    }

    #[test]
    fn an_installer_that_does_not_match_its_published_digest_is_refused()
    -> Result<(), Box<dyn std::error::Error>> {
        let script = "#!/bin/sh\nprintf unsafe\n";
        let (base_url, server) = serve_sequence(vec![
            release_with_installer(script, &"0".repeat(64)),
            script.as_bytes().to_vec(),
        ])?;
        let result = fetch_release_installer(
            &GithubApi { base_url },
            &HttpClient::allowing_loopback_http()?,
        );
        assert!(result.is_err());
        join_server(server)?;
        Ok(())
    }
}
