//! Manifeste d'un snapshot de modèle : métadonnées Hugging Face, empreintes et reçu.

use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::Path,
};

use nemo_core::{CoreResult, ModelArtifactFormat};
use nemo_deps::{RetryPolicy, integrity::Digest as ResourceDigest, transfer::HttpClient};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{
    ModelArtifactDescriptor,
    model_download::{deps_error, model_error},
    model_fs::{path_exists_no_follow, remove_regular_file, validate_file_name},
};

const MAX_MODEL_BYTES: u64 = 8 * 1024 * 1024 * 1024;
const MAX_MANIFEST_BYTES: u64 = 8 * 1024 * 1024;
const RECEIPT_NAME: &str = ".nemo-model-manifest.json";

#[derive(Debug, Deserialize)]
struct HubModelInfo {
    sha: String,
    siblings: Vec<HubSibling>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct HubSibling {
    rfilename: String,
    #[serde(default)]
    size: Option<u64>,
    #[serde(default)]
    blob_id: Option<String>,
    #[serde(default)]
    lfs: Option<HubLfs>,
}

#[derive(Debug, Deserialize)]
struct HubLfs {
    sha256: String,
    size: u64,
}

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum DigestKind {
    GitBlobSha1,
    LfsSha256,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct ManifestFile {
    pub(crate) name: String,
    pub(crate) size: u64,
    pub(crate) digest: String,
    pub(crate) digest_kind: DigestKind,
}

#[derive(Debug, Serialize)]
pub(crate) struct ManifestReceipt {
    pub(crate) schema_version: u32,
    pub(crate) engine: String,
    pub(crate) model: String,
    pub(crate) repository: String,
    pub(crate) revision: String,
    pub(crate) total_size_bytes: u64,
    pub(crate) manifest_sha256: String,
    pub(crate) files: Vec<ManifestFile>,
}

pub(crate) struct ResolvedManifest {
    pub(crate) files: Vec<ManifestFile>,
    pub(crate) total_size_bytes: u64,
    pub(crate) sha256: String,
}

pub(crate) fn resolve_manifest(
    http: &HttpClient,
    descriptor: ModelArtifactDescriptor,
) -> CoreResult<ResolvedManifest> {
    let repository = descriptor.repository.ok_or_else(|| model_error("dépôt du modèle absent"))?;
    let revision = descriptor.revision.ok_or_else(|| model_error("révision du modèle absente"))?;
    let url =
        format!("https://huggingface.co/api/models/{repository}/revision/{revision}?blobs=true");
    // L'arrêt demandé par l'utilisateur interrompt aussi les nouvelles tentatives.
    let shutdown = nemo_shutdown::token();
    let cancel = || shutdown.is_requested();
    let body = RetryPolicy::default()
        .run(
            &cancel,
            |_, _, _| {},
            || http.get_bytes(&url, Some("application/json"), MAX_MANIFEST_BYTES),
        )
        .map_err(|error| {
            model_error(format!(
                "lecture des métadonnées Hugging Face de {repository}@{revision} : {error}"
            ))
        })?;
    let info = serde_json::from_slice::<HubModelInfo>(&body).map_err(|error| {
        model_error(format!(
            "analyse des métadonnées Hugging Face de {repository}@{revision} : {error}"
        ))
    })?;

    if info.sha != revision {
        return Err(model_error(format!(
            "la révision Hugging Face de {repository} a changé : attendue {revision}, reçue {}",
            info.sha
        )));
    }

    let required_names: Vec<&str> = match descriptor.format {
        ModelArtifactFormat::Ctranslate2Directory => descriptor.required_files.to_vec(),
        ModelArtifactFormat::GgmlFile => vec![descriptor.artifact_name],
    };
    if required_names.is_empty() {
        return Err(model_error("la liste des fichiers requis du modèle est vide"));
    }

    let mut files = Vec::with_capacity(required_names.len());
    let mut total_size_bytes = 0_u64;
    for name in required_names {
        validate_file_name(name)?;
        let sibling =
            info.siblings.iter().find(|item| item.rfilename == name).ok_or_else(|| {
                model_error(format!("fichier `{name}` absent de la révision {revision}"))
            })?;
        let (size, digest, digest_kind) = match &sibling.lfs {
            Some(lfs) => (lfs.size, lfs.sha256.to_ascii_lowercase(), DigestKind::LfsSha256),
            None => (
                sibling
                    .size
                    .ok_or_else(|| model_error(format!("taille du blob Git `{name}` absente")))?,
                sibling
                    .blob_id
                    .clone()
                    .ok_or_else(|| model_error(format!("blobId Git `{name}` absent")))?
                    .to_ascii_lowercase(),
                DigestKind::GitBlobSha1,
            ),
        };
        let expected_digest_length = match digest_kind {
            DigestKind::GitBlobSha1 => 40,
            DigestKind::LfsSha256 => 64,
        };
        if size == 0
            || size > MAX_MODEL_BYTES
            || digest.len() != expected_digest_length
            || !digest.bytes().all(|byte| byte.is_ascii_hexdigit())
        {
            return Err(model_error(format!("métadonnées d'intégrité invalides pour `{name}`")));
        }
        total_size_bytes = total_size_bytes
            .checked_add(size)
            .ok_or_else(|| model_error("taille totale du modèle hors limites"))?;
        if total_size_bytes > MAX_MODEL_BYTES {
            return Err(model_error(format!(
                "le modèle dépasse la limite de {MAX_MODEL_BYTES} octets"
            )));
        }
        files.push(ManifestFile { name: name.to_owned(), size, digest, digest_kind });
    }

    if descriptor.expected_size_bytes.is_some_and(|expected| expected != total_size_bytes) {
        return Err(model_error(format!(
            "taille totale du modèle inattendue : {total_size_bytes} octets"
        )));
    }
    files.sort_by(|left, right| left.name.cmp(&right.name));
    let sha256 = manifest_sha256(&files);
    Ok(ResolvedManifest { files, total_size_bytes, sha256 })
}

/// Empreinte canonique d'un manifeste, triée par nom de fichier.
pub(crate) fn manifest_sha256(files: &[ManifestFile]) -> String {
    let canonical = files
        .iter()
        .map(|file| {
            format!("{}\0{}\0{:?}\0{}\n", file.name, file.size, file.digest_kind, file.digest)
        })
        .collect::<String>();
    hex::encode(Sha256::digest(canonical.as_bytes()))
}

pub(crate) fn expected_digest(expected: &ManifestFile) -> CoreResult<ResourceDigest> {
    match expected.digest_kind {
        DigestKind::LfsSha256 => ResourceDigest::sha256(&expected.digest),
        DigestKind::GitBlobSha1 => ResourceDigest::git_blob_sha1(&expected.digest),
    }
    .map_err(deps_error)
}

pub(crate) fn verify_file(path: &Path, expected: &ManifestFile) -> CoreResult<()> {
    let metadata = fs::symlink_metadata(path).map_err(|error| {
        model_error(format!("fichier {} absent ou inaccessible : {error}", path.display()))
    })?;
    if !metadata.is_file() || metadata.file_type().is_symlink() || metadata.len() != expected.size {
        return Err(model_error(format!(
            "taille ou type de fichier invalide : {}",
            path.display()
        )));
    }
    nemo_deps::integrity::verify_file(path, &expected_digest(expected)?, Some(expected.size))
        .map_err(|_| model_error(format!("empreinte invalide pour {}", path.display())))
}

pub(crate) fn write_receipt(directory: &Path, receipt: &ManifestReceipt) -> CoreResult<()> {
    let path = directory.join(RECEIPT_NAME);
    if path_exists_no_follow(&path)? {
        remove_regular_file(&path)?;
    }
    let temporary = directory.join(format!("{RECEIPT_NAME}.tmp"));
    if path_exists_no_follow(&temporary)? {
        remove_regular_file(&temporary)?;
    }
    let bytes = serde_json::to_vec_pretty(receipt)
        .map_err(|error| model_error(format!("sérialisation du reçu de modèle : {error}")))?;
    let mut receipt_options = OpenOptions::new();
    receipt_options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        receipt_options.mode(0o600);
    }
    let mut file = receipt_options
        .open(&temporary)
        .map_err(|error| model_error(format!("création du reçu de modèle : {error}")))?;
    file.write_all(&bytes)
        .map_err(|error| model_error(format!("écriture du reçu de modèle : {error}")))?;
    file.sync_all()
        .map_err(|error| model_error(format!("synchronisation du reçu de modèle : {error}")))?;
    fs::rename(&temporary, &path)
        .map_err(|error| model_error(format!("publication du reçu de modèle : {error}")))?;
    Ok(())
}
