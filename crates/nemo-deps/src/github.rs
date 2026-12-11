//! Résolution des releases GitHub : choix de l'asset pour la cible et
//! lecture de son empreinte publiée.

use serde::Deserialize;

use crate::error::{DepsError, ErrorKind, Result};
use crate::integrity::{Digest, digest_from_checksums};
use crate::model::{GithubRelease, Release};
use crate::transfer::HttpClient;

const API_ACCEPT: &str = "application/vnd.github+json";

/// Point d'accès à l'API GitHub (remplaçable dans les tests).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GithubApi {
    pub base_url: String,
}

impl Default for GithubApi {
    fn default() -> Self {
        Self { base_url: "https://api.github.com".to_owned() }
    }
}

/// Asset retenu, prêt à être téléchargé.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedAsset {
    pub tag: String,
    pub name: String,
    pub url: String,
    pub size: u64,
    pub digest: Digest,
}

impl ResolvedAsset {
    /// Version installée : le tag de la release.
    #[must_use]
    pub fn version(&self) -> &str {
        &self.tag
    }
}

#[derive(Debug, Deserialize)]
struct ApiRelease {
    tag_name: String,
    #[serde(default)]
    draft: bool,
    assets: Vec<ApiAsset>,
}

#[derive(Debug, Deserialize)]
struct ApiAsset {
    name: String,
    size: u64,
    browser_download_url: String,
    #[serde(default)]
    digest: Option<String>,
}

impl GithubApi {
    fn release_url(&self, release: &GithubRelease) -> Result<String> {
        let mut parts = release.repository.split('/');
        let (Some(owner), Some(name), None) = (parts.next(), parts.next(), parts.next()) else {
            return Err(DepsError::new(
                ErrorKind::InvalidCatalog,
                format!("dépôt GitHub invalide : {}", release.repository),
            ));
        };
        let base = self.base_url.trim_end_matches('/');
        Ok(match release.release {
            Release::Latest => format!("{base}/repos/{owner}/{name}/releases/latest"),
            Release::Tag(tag) => format!("{base}/repos/{owner}/{name}/releases/tags/{tag}"),
        })
    }

    /// Choisit l'asset et son empreinte. Sans empreinte publiée par GitHub ni
    /// fichier de sommes, l'installation automatique est refusée.
    pub fn resolve(&self, http: &HttpClient, release: &GithubRelease) -> Result<ResolvedAsset> {
        let url = self.release_url(release)?;
        let body = http.get_bytes(&url, Some(API_ACCEPT), 4 * 1024 * 1024)?;
        let api: ApiRelease = serde_json::from_slice(&body).map_err(|error| {
            DepsError::new(
                ErrorKind::SourceUnavailable,
                format!("réponse GitHub illisible pour {} : {error}", release.repository),
            )
        })?;
        if api.draft {
            return Err(DepsError::new(
                ErrorKind::SourceUnavailable,
                "release GitHub en brouillon ignorée",
            ));
        }
        if let Release::Tag(tag) = release.release {
            if api.tag_name != tag {
                return Err(DepsError::new(
                    ErrorKind::SourceUnavailable,
                    format!("GitHub a répondu {} au lieu du tag {tag}", api.tag_name),
                ));
            }
        }
        let mut matching = api.assets.iter().filter(|asset| release.asset.matches(&asset.name));
        let asset = matching.next().ok_or_else(|| {
            DepsError::new(
                ErrorKind::SourceUnavailable,
                format!(
                    "aucun asset adapté à cette cible dans {}@{}",
                    release.repository, api.tag_name
                ),
            )
        })?;
        if matching.next().is_some() {
            return Err(DepsError::new(
                ErrorKind::SourceUnavailable,
                format!(
                    "plusieurs assets correspondent dans {}@{} ; sélection ambiguë",
                    release.repository, api.tag_name
                ),
            ));
        }
        // Empreinte GitHub (un format inconnu est ignoré) et fichier de sommes
        // déclaré : quand les deux existent, ils doivent concorder ; l'asset doit
        // alors figurer dans le fichier. Sans aucune empreinte, refus.
        let published =
            asset.digest.as_deref().and_then(|value| Digest::parse_prefixed(value).ok());
        let checksums = release
            .checksums_asset
            .and_then(|name| api.assets.iter().find(|candidate| candidate.name == name));
        let listed = match checksums {
            Some(checksums) => {
                let text = http.get_bytes(&checksums.browser_download_url, None, 1024 * 1024)?;
                let text = String::from_utf8(text).map_err(|_| {
                    DepsError::new(
                        ErrorKind::IntegrityUnavailable,
                        format!("{} n'est pas du texte", checksums.name),
                    )
                })?;
                Some(digest_from_checksums(&text, &asset.name)?)
            }
            None => None,
        };
        let digest = match (published, listed) {
            (Some(published), Some(listed)) if published != listed => {
                return Err(DepsError::new(
                    ErrorKind::IntegrityMismatch,
                    format!(
                        "l'empreinte GitHub de {} ne correspond pas à celle de son fichier de sommes",
                        asset.name
                    ),
                ));
            }
            (Some(digest), _) | (None, Some(digest)) => digest,
            (None, None) => {
                return Err(DepsError::new(
                    ErrorKind::IntegrityUnavailable,
                    format!(
                        "{} n'a pas d'empreinte publiée dans {}@{} ; installation automatique refusée",
                        asset.name, release.repository, api.tag_name
                    ),
                ));
            }
        };
        Ok(ResolvedAsset {
            tag: api.tag_name.clone(),
            name: asset.name.clone(),
            url: asset.browser_download_url.clone(),
            size: asset.size,
            digest,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{ArchiveFormat, AssetName, Layout};
    use crate::transfer::test_server::{Canned, Server};

    type TestResult = std::result::Result<(), Box<dyn std::error::Error>>;

    fn worker_release(checksums: Option<&'static str>) -> GithubRelease {
        GithubRelease {
            repository: "owner/worker",
            release: Release::Latest,
            asset: AssetName::Affixes { prefix: "worker-v", suffix: "-linux-x86_64.tar.gz" },
            checksums_asset: checksums,
            format: ArchiveFormat::TarGz,
            layout: Layout::Bundle { root: "worker", entry_point: "bin/worker" },
        }
    }

    fn release_json(with_digest: bool) -> String {
        let digest = if with_digest {
            format!(r#","digest":"sha256:{}""#, "a".repeat(64))
        } else {
            String::new()
        };
        format!(
            r#"{{"tag_name":"v0.2.0","draft":false,"assets":[
              {{"name":"worker-v0.2.0-linux-x86_64.tar.gz","size":10,"browser_download_url":"@BASE@/dl/linux"{digest}}},
              {{"name":"worker-v0.2.0-macos-x86_64.tar.gz","size":10,"browser_download_url":"@BASE@/dl/macos"}},
              {{"name":"SHA256SUMS.txt","size":100,"browser_download_url":"@BASE@/dl/sums"}}
            ]}}"#
        )
    }

    const LATEST: &str = "/repos/owner/worker/releases/latest";

    #[test]
    fn github_digest_is_preferred() -> TestResult {
        let server =
            Server::start(vec![(LATEST.to_owned(), vec![Canned::ok(release_json(true))])], 1)?;
        let api = GithubApi { base_url: server.base.clone() };
        let asset = api.resolve(&HttpClient::allowing_loopback_http()?, &worker_release(None))?;
        assert_eq!(asset.tag, "v0.2.0");
        assert_eq!(asset.name, "worker-v0.2.0-linux-x86_64.tar.gz");
        assert_eq!(asset.url, server.url("/dl/linux"));
        assert_eq!(asset.digest.hex, "a".repeat(64));
        Ok(())
    }

    #[test]
    fn checksums_file_is_used_when_github_has_no_digest() -> TestResult {
        let sums = format!("{}  worker-v0.2.0-linux-x86_64.tar.gz\n", "b".repeat(64));
        let server = Server::start(
            vec![
                (LATEST.to_owned(), vec![Canned::ok(release_json(false))]),
                ("/dl/sums".to_owned(), vec![Canned::ok(sums)]),
            ],
            2,
        )?;
        let api = GithubApi { base_url: server.base.clone() };
        let asset = api.resolve(
            &HttpClient::allowing_loopback_http()?,
            &worker_release(Some("SHA256SUMS.txt")),
        )?;
        assert_eq!(asset.digest.hex, "b".repeat(64));
        Ok(())
    }

    #[test]
    fn diverging_github_and_checksums_digests_are_a_security_stop() -> TestResult {
        let sums = format!("{}  worker-v0.2.0-linux-x86_64.tar.gz\n", "b".repeat(64));
        let server = Server::start(
            vec![
                (LATEST.to_owned(), vec![Canned::ok(release_json(true))]),
                ("/dl/sums".to_owned(), vec![Canned::ok(sums)]),
            ],
            2,
        )?;
        let api = GithubApi { base_url: server.base.clone() };
        let error = api
            .resolve(
                &HttpClient::allowing_loopback_http()?,
                &worker_release(Some("SHA256SUMS.txt")),
            )
            .err()
            .map(|error| error.kind);
        assert_eq!(error, Some(ErrorKind::IntegrityMismatch));
        Ok(())
    }

    #[test]
    fn an_unknown_github_digest_format_falls_back_to_the_checksums_file() -> TestResult {
        let body = release_json(false).replace(
            r#""browser_download_url":"@BASE@/dl/linux""#,
            r#""browser_download_url":"@BASE@/dl/linux","digest":"sha512:abc""#,
        );
        let sums = format!("{}  worker-v0.2.0-linux-x86_64.tar.gz\n", "c".repeat(64));
        let server = Server::start(
            vec![
                (LATEST.to_owned(), vec![Canned::ok(body)]),
                ("/dl/sums".to_owned(), vec![Canned::ok(sums)]),
            ],
            2,
        )?;
        let api = GithubApi { base_url: server.base.clone() };
        let asset = api.resolve(
            &HttpClient::allowing_loopback_http()?,
            &worker_release(Some("SHA256SUMS.txt")),
        )?;
        assert_eq!(asset.digest.hex, "c".repeat(64));
        Ok(())
    }

    #[test]
    fn absence_of_any_published_digest_fails_closed() -> TestResult {
        let server =
            Server::start(vec![(LATEST.to_owned(), vec![Canned::ok(release_json(false))])], 1)?;
        let api = GithubApi { base_url: server.base.clone() };
        let error = api
            .resolve(&HttpClient::allowing_loopback_http()?, &worker_release(None))
            .err()
            .map(|error| error.kind);
        assert_eq!(error, Some(ErrorKind::IntegrityUnavailable));
        Ok(())
    }

    #[test]
    fn missing_or_ambiguous_assets_are_unavailable_sources() -> TestResult {
        let body = r#"{"tag_name":"v1","assets":[{"name":"other.zip","size":1,"browser_download_url":"x","digest":null}]}"#;
        let server = Server::start(
            vec![("/repos/owner/worker/releases/latest".to_owned(), vec![Canned::ok(body)])],
            1,
        )?;
        let api = GithubApi { base_url: server.base.clone() };
        let error = api
            .resolve(&HttpClient::allowing_loopback_http()?, &worker_release(None))
            .err()
            .map(|error| error.kind);
        assert_eq!(error, Some(ErrorKind::SourceUnavailable));
        Ok(())
    }

    #[test]
    fn pinned_tags_use_the_tag_endpoint() -> TestResult {
        let api = GithubApi::default();
        let mut release = worker_release(None);
        release.release = Release::Tag("v0.15.1");
        assert_eq!(
            api.release_url(&release)?,
            "https://api.github.com/repos/owner/worker/releases/tags/v0.15.1"
        );
        release.repository = "owner/worker/extra";
        assert!(api.release_url(&release).is_err());
        Ok(())
    }
}
