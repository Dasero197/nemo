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

mod client;
mod download;
#[cfg(test)]
pub(crate) mod test_server;

#[cfg(test)]
mod tests {
    use super::download::{sibling_with_suffix, write_meta};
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
