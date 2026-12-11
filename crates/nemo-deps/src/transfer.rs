//! Transferts HTTP partagés : HTTPS obligatoire, redirections bornées,
//! téléchargement en flux, reprise contrôlée et vérification avant publication.

use reqwest::blocking::{Client, Response};
use reqwest::header::{CONTENT_RANGE, HeaderMap, RANGE, RETRY_AFTER};
use reqwest::{StatusCode, Url};
use serde::{Deserialize, Serialize};
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::error::{Cancellation, DepsError, ErrorKind, Result};
use crate::integrity::{Digest, verify_file};

const USER_AGENT: &str = concat!("nemo-deps/", env!("CARGO_PKG_VERSION"));
const MAX_REDIRECTS: usize = 10;

/// Client HTTP du gestionnaire de ressources.
#[derive(Debug, Clone)]
pub struct HttpClient {
    api: Client,
    download: Client,
    allow_loopback_http: bool,
}

/// Fichier à télécharger.
#[derive(Debug, Clone)]
pub struct DownloadRequest<'a> {
    pub url: &'a str,
    /// Fichier final ; le transfert passe par `<destination>.partial`.
    pub destination: &'a Path,
    pub digest: &'a Digest,
    pub size: Option<u64>,
    /// Taille maximale acceptée quand la taille exacte est inconnue.
    pub max_size: u64,
    /// En-têtes supplémentaires (par exemple `Accept`).
    pub accept: Option<&'a str>,
}

/// Progression d'un transfert.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TransferProgress {
    pub received: u64,
    pub total: Option<u64>,
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
struct PartialMeta {
    url: String,
    digest: Digest,
    size: Option<u64>,
}

impl HttpClient {
    /// Client de production : HTTPS uniquement.
    pub fn new() -> Result<Self> {
        Self::build(false)
    }

    /// Client de test : accepte aussi `http://127.0.0.1`.
    pub fn allowing_loopback_http() -> Result<Self> {
        Self::build(true)
    }

    fn build(allow_loopback_http: bool) -> Result<Self> {
        let builder = |timeout: Duration| {
            Client::builder()
                .connect_timeout(Duration::from_secs(30))
                .timeout(timeout)
                .redirect(redirect_policy(allow_loopback_http))
                .user_agent(USER_AGENT)
                .build()
                .map_err(|error| {
                    DepsError::new(ErrorKind::Io, format!("configuration du client HTTP : {error}"))
                })
        };
        // Le client bloquant applique ce délai à l'attente des en-têtes et à
        // chaque lecture, pas au transfert entier : un serveur muet est coupé
        // vite (erreur réseau temporaire, retentée avec reprise), et une
        // annulation n'attend jamais plus que ce délai.
        Ok(Self {
            api: builder(Duration::from_secs(60))?,
            download: builder(Duration::from_secs(30))?,
            allow_loopback_http,
        })
    }

    fn checked_url(&self, url: &str) -> Result<Url> {
        let parsed = Url::parse(url).map_err(|error| {
            DepsError::new(ErrorKind::InvalidCatalog, format!("URL invalide {url} : {error}"))
        })?;
        if url_allowed(&parsed, self.allow_loopback_http) {
            Ok(parsed)
        } else {
            Err(DepsError::new(
                ErrorKind::SourceUnavailable,
                format!("{url} refusée : seules les URL HTTPS sont autorisées"),
            ))
        }
    }

    /// Récupère un petit document (API, fichier de sommes), taille bornée.
    pub fn get_bytes(&self, url: &str, accept: Option<&str>, max_bytes: u64) -> Result<Vec<u8>> {
        let parsed = self.checked_url(url)?;
        let mut request = self.api.get(parsed);
        if let Some(accept) = accept {
            request = request.header(reqwest::header::ACCEPT, accept);
        }
        let response = request.send().map_err(|error| request_error(url, &error))?;
        let response = ensure_success(url, response)?;
        let mut body = Vec::new();
        response.take(max_bytes.saturating_add(1)).read_to_end(&mut body).map_err(|error| {
            DepsError::new(ErrorKind::TransientNetwork, format!("lecture de {url} : {error}"))
        })?;
        if u64::try_from(body.len()).unwrap_or(u64::MAX) > max_bytes {
            return Err(DepsError::new(
                ErrorKind::SourceUnavailable,
                format!("{url} dépasse la taille maximale attendue ({max_bytes} octets)"),
            ));
        }
        Ok(body)
    }

    /// Télécharge un fichier, le vérifie puis le publie à `destination`.
    /// Un `.partial` laissé par une interruption est repris seulement s'il
    /// correspond à la même URL, la même empreinte et la même taille.
    pub fn download(
        &self,
        request: &DownloadRequest<'_>,
        progress: &mut dyn FnMut(TransferProgress),
        cancel: &dyn Cancellation,
    ) -> Result<()> {
        let parsed = self.checked_url(request.url)?;
        let partial = sibling_with_suffix(request.destination, ".partial");
        let meta_path = sibling_with_suffix(request.destination, ".partial.json");
        let meta = PartialMeta {
            url: request.url.to_owned(),
            digest: request.digest.clone(),
            size: request.size,
        };
        ensure_absent_or_regular(request.destination)?;
        let mut offset = resumable_offset(&partial, &meta_path, &meta, request.size)?;
        if offset == 0 {
            write_meta(&meta_path, &meta)?;
        }

        let complete = request.size.is_some_and(|size| offset == size);
        if !complete {
            let mut http = self.download.get(parsed);
            if let Some(accept) = request.accept {
                http = http.header(reqwest::header::ACCEPT, accept);
            }
            if offset > 0 {
                http = http.header(RANGE, format!("bytes={offset}-"));
            }
            let response = http.send().map_err(|error| request_error(request.url, &error))?;
            let status = response.status();
            if offset > 0 && status == StatusCode::RANGE_NOT_SATISFIABLE {
                // Le fichier partiel est déjà complet ou n'est plus valable.
                remove_partial(&partial, &meta_path)?;
                write_meta(&meta_path, &meta)?;
                return Err(DepsError::new(
                    ErrorKind::TransientNetwork,
                    format!("reprise refusée par le serveur pour {}", request.url),
                ));
            }
            let response = ensure_success(request.url, response)?;
            let partial_content = response.status() == StatusCode::PARTIAL_CONTENT;
            let resumed = offset > 0
                && partial_content
                && content_range_start(response.headers()) == Some(offset);
            if partial_content && !resumed {
                // Une portion qui ne commence pas où la reprise l'attend ne peut
                // être ni ajoutée ni prise pour le fichier entier : on repart de zéro.
                remove_partial(&partial, &meta_path)?;
                write_meta(&meta_path, &meta)?;
                return Err(DepsError::new(
                    ErrorKind::TransientNetwork,
                    format!(
                        "reprise incohérente pour {} ; nouvel essai depuis le début",
                        request.url
                    ),
                ));
            }
            if !resumed {
                offset = 0;
            }
            let total = request
                .size
                .or_else(|| response.content_length().map(|length| length.saturating_add(offset)));
            let mut file = open_partial(&partial, resumed)?;
            if let Err(error) =
                stream_body(response, &mut file, offset, total, request, progress, cancel)
            {
                // Un fichier trop gros ne sera jamais valable : il n'est pas gardé
                // pour une reprise. Une coupure ou une annulation le garde.
                if error.kind == ErrorKind::IntegrityMismatch {
                    drop(file);
                    remove_partial(&partial, &meta_path)?;
                }
                return Err(error);
            }
            file.sync_all().map_err(|error| {
                DepsError::io(format!("synchronisation de {}", partial.display()), &error)
            })?;
        }

        if let Err(error) = verify_file(&partial, request.digest, request.size) {
            remove_partial(&partial, &meta_path)?;
            return Err(error);
        }
        std::fs::rename(&partial, request.destination).map_err(|error| {
            DepsError::io(format!("publication de {}", request.destination.display()), &error)
        })?;
        let _ = std::fs::remove_file(&meta_path);
        Ok(())
    }
}

fn stream_body(
    mut response: Response,
    file: &mut File,
    mut received: u64,
    total: Option<u64>,
    request: &DownloadRequest<'_>,
    progress: &mut dyn FnMut(TransferProgress),
    cancel: &dyn Cancellation,
) -> Result<()> {
    let limit = request.size.unwrap_or(request.max_size);
    let mut buffer = vec![0_u8; 256 * 1024];
    progress(TransferProgress { received, total });
    loop {
        if cancel.is_cancelled() {
            return Err(DepsError::cancelled());
        }
        let read = response.read(&mut buffer).map_err(|error| {
            DepsError::new(
                ErrorKind::TransientNetwork,
                format!("transfert de {} interrompu : {error}", request.url),
            )
        })?;
        if read == 0 {
            break;
        }
        let chunk = buffer.get(..read).unwrap_or_default();
        received = received.saturating_add(u64::try_from(read).unwrap_or(u64::MAX));
        if received > limit {
            return Err(DepsError::new(
                ErrorKind::IntegrityMismatch,
                format!("{} dépasse la taille attendue ({limit} octets)", request.url),
            ));
        }
        file.write_all(chunk)
            .map_err(|error| DepsError::io("écriture du téléchargement", &error))?;
        progress(TransferProgress { received, total });
    }
    if let Some(size) = request.size {
        if received < size {
            return Err(DepsError::new(
                ErrorKind::TransientNetwork,
                format!("transfert de {} incomplet ({received}/{size} octets)", request.url),
            ));
        }
    }
    Ok(())
}

fn redirect_policy(allow_loopback_http: bool) -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(move |attempt| {
        if attempt.previous().len() >= MAX_REDIRECTS {
            attempt.error("trop de redirections")
        } else if url_allowed(attempt.url(), allow_loopback_http) {
            attempt.follow()
        } else {
            attempt.error("redirection vers une URL non HTTPS refusée")
        }
    })
}

fn url_allowed(url: &Url, allow_loopback_http: bool) -> bool {
    match url.scheme() {
        "https" => true,
        "http" => {
            allow_loopback_http
                && matches!(url.host_str(), Some("127.0.0.1" | "localhost" | "[::1]"))
        }
        _ => false,
    }
}

fn request_error(url: &str, error: &reqwest::Error) -> DepsError {
    if error.is_redirect() {
        return DepsError::new(
            ErrorKind::SourceUnavailable,
            format!("{url} : redirection refusée ({error})"),
        );
    }
    if error.is_builder() {
        return DepsError::new(
            ErrorKind::InvalidCatalog,
            format!("{url} : requête invalide ({error})"),
        );
    }
    DepsError::new(ErrorKind::TransientNetwork, format!("{url} : {error}"))
}

fn ensure_success(url: &str, response: Response) -> Result<Response> {
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    let headers = response.headers();
    let rate_limited = headers
        .get("x-ratelimit-remaining")
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.trim() == "0");
    let retry_after =
        retry_after(headers).or_else(|| rate_limited.then(|| rate_limit_reset(headers)).flatten());
    let kind = match status.as_u16() {
        401 | 403 if rate_limited => ErrorKind::TransientNetwork,
        408 | 425 | 429 | 500..=599 => ErrorKind::TransientNetwork,
        _ => ErrorKind::SourceUnavailable,
    };
    Err(DepsError::new(kind, format!("{url} : HTTP {status}")).with_retry_after(retry_after))
}

fn retry_after(headers: &HeaderMap) -> Option<Duration> {
    headers.get(RETRY_AFTER)?.to_str().ok()?.trim().parse::<u64>().ok().map(Duration::from_secs)
}

fn rate_limit_reset(headers: &HeaderMap) -> Option<Duration> {
    let reset = headers.get("x-ratelimit-reset")?.to_str().ok()?.trim().parse::<u64>().ok()?;
    let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs();
    Some(Duration::from_secs(reset.saturating_sub(now)))
}

fn content_range_start(headers: &HeaderMap) -> Option<u64> {
    let value = headers.get(CONTENT_RANGE)?.to_str().ok()?;
    let range = value.strip_prefix("bytes ")?;
    range.split_once('-')?.0.trim().parse().ok()
}

fn sibling_with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.file_name().map(std::ffi::OsStr::to_os_string).unwrap_or_default();
    name.push(suffix);
    path.with_file_name(name)
}

fn ensure_absent_or_regular(path: &Path) -> Result<()> {
    match std::fs::symlink_metadata(path) {
        Ok(_) => Err(DepsError::new(
            ErrorKind::Conflict,
            format!("{} existe déjà ; aucun fichier n'est écrasé", path.display()),
        )),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(DepsError::io(format!("inspection de {}", path.display()), &error)),
    }
}

fn resumable_offset(
    partial: &Path,
    meta_path: &Path,
    meta: &PartialMeta,
    size: Option<u64>,
) -> Result<u64> {
    let partial_metadata = match std::fs::symlink_metadata(partial) {
        Ok(metadata) => Some(metadata),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => {
            return Err(DepsError::io(format!("inspection de {}", partial.display()), &error));
        }
    };
    let Some(metadata) = partial_metadata else {
        let _ = std::fs::remove_file(meta_path);
        return Ok(0);
    };
    if !metadata.file_type().is_file() {
        return Err(DepsError::new(
            ErrorKind::Conflict,
            format!(
                "{} n'est pas un fichier ordinaire ; supprime-le puis recommence",
                partial.display()
            ),
        ));
    }
    let same_resource = std::fs::read(meta_path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<PartialMeta>(&bytes).ok())
        .is_some_and(|previous| previous == *meta);
    let length = metadata.len();
    if same_resource && size.is_none_or(|size| length <= size) {
        Ok(length)
    } else {
        remove_partial(partial, meta_path)?;
        Ok(0)
    }
}

fn write_meta(meta_path: &Path, meta: &PartialMeta) -> Result<()> {
    let bytes = serde_json::to_vec(meta).map_err(|error| {
        DepsError::new(ErrorKind::Io, format!("métadonnées de reprise : {error}"))
    })?;
    std::fs::write(meta_path, bytes)
        .map_err(|error| DepsError::io(format!("écriture de {}", meta_path.display()), &error))
}

fn open_partial(partial: &Path, append: bool) -> Result<File> {
    let mut options = OpenOptions::new();
    if append {
        options.append(true);
    } else {
        options.write(true).create(true).truncate(true);
    }
    // Un téléchargement en cours reste privé ; l'installation fixe ensuite les
    // droits du fichier publié.
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options
        .open(partial)
        .map_err(|error| DepsError::io(format!("ouverture de {}", partial.display()), &error))
}

fn remove_partial(partial: &Path, meta_path: &Path) -> Result<()> {
    for path in [partial, meta_path] {
        match std::fs::remove_file(path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(DepsError::io(format!("suppression de {}", path.display()), &error));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod test_server {
    //! Serveur HTTP minimal pour les tests (boucle locale, sans TLS).
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};
    use std::thread::JoinHandle;

    /// Réponse préparée : statut, en-têtes et corps.
    #[derive(Clone)]
    pub struct Canned {
        pub status: u16,
        pub headers: Vec<(String, String)>,
        pub body: Vec<u8>,
        /// Répondre aux requêtes `Range: bytes=N-` avec 206.
        pub honour_range: bool,
    }

    impl Canned {
        pub fn ok(body: impl Into<Vec<u8>>) -> Self {
            Self { status: 200, headers: Vec::new(), body: body.into(), honour_range: false }
        }

        pub fn status(status: u16) -> Self {
            Self { status, headers: Vec::new(), body: Vec::new(), honour_range: false }
        }
    }

    /// Chemin demandé et en-tête `Range` éventuel.
    pub type Request = (String, Option<String>);

    pub struct Server {
        pub base: String,
        pub requests: Arc<Mutex<Vec<Request>>>,
        handle: Option<JoinHandle<()>>,
    }

    impl Server {
        /// Sert les routes données, chacune répondue dans l'ordre (la dernière
        /// réponse est réutilisée), jusqu'à `max_requests` requêtes.
        pub fn start(
            routes: Vec<(String, Vec<Canned>)>,
            max_requests: usize,
        ) -> std::io::Result<Self> {
            let listener = TcpListener::bind("127.0.0.1:0")?;
            let base = format!("http://{}", listener.local_addr()?);
            let requests = Arc::new(Mutex::new(Vec::new()));
            let log = Arc::clone(&requests);
            let routes = Arc::new(Mutex::new(routes));
            let own_base = base.clone();
            let handle = std::thread::spawn(move || {
                for stream in listener.incoming().take(max_requests) {
                    let Ok(mut stream) = stream else { continue };
                    let mut reader = BufReader::new(match stream.try_clone() {
                        Ok(clone) => clone,
                        Err(_) => continue,
                    });
                    let mut request_line = String::new();
                    if reader.read_line(&mut request_line).is_err() {
                        continue;
                    }
                    let path = request_line.split_whitespace().nth(1).unwrap_or("/").to_owned();
                    let mut range = None;
                    loop {
                        let mut line = String::new();
                        if reader.read_line(&mut line).is_err() || line.trim().is_empty() {
                            break;
                        }
                        if let Some((name, value)) = line.split_once(':') {
                            if name.eq_ignore_ascii_case("range") {
                                range = Some(value.trim().to_owned());
                            }
                        }
                    }
                    if let Ok(mut log) = log.lock() {
                        log.push((path.clone(), range.clone()));
                    }
                    let canned = routes.lock().ok().and_then(|mut routes| {
                        routes.iter_mut().find(|(route, _)| *route == path).and_then(
                            |(_, responses)| {
                                if responses.len() > 1 {
                                    Some(responses.remove(0))
                                } else {
                                    responses.first().cloned()
                                }
                            },
                        )
                    });
                    let mut canned = canned.unwrap_or_else(|| Canned::status(404));
                    // `@BASE@` dans un corps désigne l'adresse du serveur.
                    if let Ok(text) = String::from_utf8(canned.body.clone()) {
                        canned.body = text.replace("@BASE@", &own_base).into_bytes();
                    }
                    let (status, body, extra) = match (canned.honour_range, range.as_deref()) {
                        (true, Some(value)) => {
                            let start = value
                                .strip_prefix("bytes=")
                                .and_then(|rest| rest.strip_suffix('-'))
                                .and_then(|start| start.parse::<usize>().ok())
                                .unwrap_or(0);
                            let total = canned.body.len();
                            let body = canned.body.get(start..).unwrap_or_default().to_vec();
                            let end = total.saturating_sub(1);
                            (
                                206,
                                body,
                                vec![(
                                    "Content-Range".to_owned(),
                                    format!("bytes {start}-{end}/{total}"),
                                )],
                            )
                        }
                        _ => (canned.status, canned.body.clone(), Vec::new()),
                    };
                    let mut head = format!(
                        "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n",
                        body.len()
                    );
                    for (name, value) in canned.headers.iter().chain(extra.iter()) {
                        head.push_str(&format!("{name}: {value}\r\n"));
                    }
                    head.push_str("\r\n");
                    let _ = stream.write_all(head.as_bytes());
                    let _ = stream.write_all(&body);
                    let _ = stream.flush();
                }
            });
            Ok(Self { base, requests, handle: Some(handle) })
        }

        pub fn url(&self, path: &str) -> String {
            format!("{}{path}", self.base)
        }
    }

    impl Drop for Server {
        fn drop(&mut self) {
            // Le fil se termine après `max_requests` requêtes ; on ne l'attend
            // pas pour ne pas bloquer un test qui en a envoyé moins.
            drop(self.handle.take());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::test_server::{Canned, Server};
    use super::*;
    use crate::error::NeverCancelled;
    use crate::integrity::{DigestAlgorithm, Hasher};

    type TestResult = std::result::Result<(), Box<dyn std::error::Error>>;

    fn sha256_of(bytes: &[u8]) -> Result<Digest> {
        let mut hasher = Hasher::new(DigestAlgorithm::Sha256, None)?;
        hasher.update(bytes);
        Digest::sha256(&hasher.finish())
    }

    fn request<'a>(
        url: &'a str,
        destination: &'a Path,
        digest: &'a Digest,
        size: Option<u64>,
    ) -> DownloadRequest<'a> {
        DownloadRequest { url, destination, digest, size, max_size: 1024 * 1024, accept: None }
    }

    #[test]
    fn downloads_verify_digest_before_publication() -> TestResult {
        let body = b"contenu de test".to_vec();
        let digest = sha256_of(&body)?;
        let server = Server::start(vec![("/a".to_owned(), vec![Canned::ok(body.clone())])], 4)?;
        let client = HttpClient::allowing_loopback_http()?;
        let directory = tempfile::tempdir()?;
        let destination = directory.path().join("a.bin");
        let url = server.url("/a");
        let mut last = None;
        client.download(
            &request(&url, &destination, &digest, Some(15)),
            &mut |p| last = Some(p),
            &NeverCancelled,
        )?;
        assert_eq!(std::fs::read(&destination)?, body);
        assert_eq!(last.map(|progress| progress.received), Some(15));
        assert!(!sibling_with_suffix(&destination, ".partial").exists());
        // Aucun écrasement d'un fichier déjà publié.
        let again = client.download(
            &request(&url, &destination, &digest, Some(15)),
            &mut |_| {},
            &NeverCancelled,
        );
        assert_eq!(again.map_err(|error| error.kind), Err(ErrorKind::Conflict));
        Ok(())
    }

    #[test]
    fn digest_mismatch_is_a_security_stop_and_leaves_nothing() -> TestResult {
        let server =
            Server::start(vec![("/a".to_owned(), vec![Canned::ok(b"falsifie".to_vec())])], 2)?;
        let client = HttpClient::allowing_loopback_http()?;
        let directory = tempfile::tempdir()?;
        let destination = directory.path().join("a.bin");
        let digest = sha256_of(b"original")?;
        let url = server.url("/a");
        let error = client
            .download(&request(&url, &destination, &digest, None), &mut |_| {}, &NeverCancelled)
            .err()
            .map(|error| error.kind);
        assert_eq!(error, Some(ErrorKind::IntegrityMismatch));
        assert!(!destination.exists());
        assert!(!sibling_with_suffix(&destination, ".partial").exists());
        Ok(())
    }

    #[test]
    fn an_oversized_download_is_never_kept_for_resumption() -> TestResult {
        let body = b"bien plus long que prevu".to_vec();
        let digest = sha256_of(b"abcd")?;
        let server = Server::start(vec![("/o".to_owned(), vec![Canned::ok(body)])], 2)?;
        let client = HttpClient::allowing_loopback_http()?;
        let directory = tempfile::tempdir()?;
        let destination = directory.path().join("o.bin");
        let url = server.url("/o");
        let error = client
            .download(&request(&url, &destination, &digest, Some(4)), &mut |_| {}, &NeverCancelled)
            .err()
            .map(|error| error.kind);
        assert_eq!(error, Some(ErrorKind::IntegrityMismatch));
        assert!(!sibling_with_suffix(&destination, ".partial").exists());
        assert!(!sibling_with_suffix(&destination, ".partial.json").exists());
        Ok(())
    }

    #[test]
    fn interrupted_download_resumes_with_a_range_request() -> TestResult {
        let body = b"0123456789abcdef".to_vec();
        let digest = sha256_of(&body)?;
        let mut canned = Canned::ok(body.clone());
        canned.honour_range = true;
        let server = Server::start(vec![("/f".to_owned(), vec![canned])], 2)?;
        let client = HttpClient::allowing_loopback_http()?;
        let directory = tempfile::tempdir()?;
        let destination = directory.path().join("f.bin");
        let url = server.url("/f");
        // État laissé par une interruption : 6 premiers octets et métadonnées.
        std::fs::write(
            sibling_with_suffix(&destination, ".partial"),
            body.get(..6).unwrap_or_default(),
        )?;
        write_meta(
            &sibling_with_suffix(&destination, ".partial.json"),
            &PartialMeta { url: url.clone(), digest: digest.clone(), size: Some(16) },
        )?;
        client.download(
            &request(&url, &destination, &digest, Some(16)),
            &mut |_| {},
            &NeverCancelled,
        )?;
        assert_eq!(std::fs::read(&destination)?, body);
        let requests = server.requests.lock().map_err(|_| "verrou")?.clone();
        assert_eq!(
            requests.first().and_then(|(_, range)| range.clone()),
            Some("bytes=6-".to_owned())
        );
        Ok(())
    }

    #[test]
    fn stale_partial_from_another_resource_is_discarded() -> TestResult {
        let body = b"nouveau".to_vec();
        let digest = sha256_of(&body)?;
        let server = Server::start(vec![("/n".to_owned(), vec![Canned::ok(body.clone())])], 2)?;
        let client = HttpClient::allowing_loopback_http()?;
        let directory = tempfile::tempdir()?;
        let destination = directory.path().join("n.bin");
        std::fs::write(sibling_with_suffix(&destination, ".partial"), b"ancien contenu sans meta")?;
        let url = server.url("/n");
        client.download(
            &request(&url, &destination, &digest, None),
            &mut |_| {},
            &NeverCancelled,
        )?;
        assert_eq!(std::fs::read(&destination)?, body);
        let requests = server.requests.lock().map_err(|_| "verrou")?.clone();
        assert_eq!(requests.first().and_then(|(_, range)| range.clone()), None);
        Ok(())
    }

    #[test]
    fn http_statuses_are_classified() -> TestResult {
        let mut limited = Canned::status(403);
        limited.headers.push(("x-ratelimit-remaining".to_owned(), "0".to_owned()));
        let mut retry = Canned::status(429);
        retry.headers.push(("Retry-After".to_owned(), "7".to_owned()));
        let server = Server::start(
            vec![
                ("/missing".to_owned(), vec![Canned::status(404)]),
                ("/busy".to_owned(), vec![Canned::status(503)]),
                ("/limited".to_owned(), vec![limited]),
                ("/forbidden".to_owned(), vec![Canned::status(403)]),
                ("/retry".to_owned(), vec![retry]),
            ],
            5,
        )?;
        let client = HttpClient::allowing_loopback_http()?;
        let kind = |path: &str| {
            client
                .get_bytes(&server.url(path), None, 1024)
                .err()
                .map(|error| (error.kind, error.retry_after))
        };
        assert_eq!(kind("/missing"), Some((ErrorKind::SourceUnavailable, None)));
        assert_eq!(kind("/busy"), Some((ErrorKind::TransientNetwork, None)));
        assert_eq!(kind("/limited").map(|(kind, _)| kind), Some(ErrorKind::TransientNetwork));
        assert_eq!(kind("/forbidden"), Some((ErrorKind::SourceUnavailable, None)));
        assert_eq!(
            kind("/retry"),
            Some((ErrorKind::TransientNetwork, Some(Duration::from_secs(7))))
        );
        Ok(())
    }

    #[test]
    fn plain_http_is_refused_outside_tests() -> TestResult {
        let client = HttpClient::new()?;
        let error =
            client.get_bytes("http://example.com/x", None, 10).err().map(|error| error.kind);
        assert_eq!(error, Some(ErrorKind::SourceUnavailable));
        let loopback = HttpClient::allowing_loopback_http()?;
        let error =
            loopback.get_bytes("http://example.com/x", None, 10).err().map(|error| error.kind);
        assert_eq!(error, Some(ErrorKind::SourceUnavailable));
        Ok(())
    }

    #[test]
    fn oversized_documents_are_rejected() -> TestResult {
        let server =
            Server::start(vec![("/big".to_owned(), vec![Canned::ok(vec![b'x'; 100])])], 1)?;
        let client = HttpClient::allowing_loopback_http()?;
        let error = client.get_bytes(&server.url("/big"), None, 10).err().map(|error| error.kind);
        assert_eq!(error, Some(ErrorKind::SourceUnavailable));
        Ok(())
    }
}
