//! Téléchargement et vérification des snapshots de modèles ASR.
//!
//! Les révisions sont épinglées dans `model_catalog`. Les métadonnées de fichiers
//! sont lues depuis l'API Hugging Face pour cette révision exacte : les objets LFS
//! sont contrôlés en SHA-256, les petits blobs Git en SHA-1 Git. Aucun alias
//! `main`, tag mutable ou fichier non répertorié n'est téléchargé.

use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Component, Path, PathBuf},
    time::Duration,
};

use nemo_core::{
    AsrModelId, CoreError, CoreResult, ExecutionProgress, ModelArtifactFormat, ProgressCallback,
    ResolvedModelArtifact,
};
use reqwest::{
    StatusCode,
    blocking::{Client, Response},
    header::{CONTENT_RANGE, RANGE},
};
use serde::{Deserialize, Serialize};
use sha1::Sha1;
use sha2::{Digest, Sha256};

use crate::{AsrModelLock, ModelArtifactDescriptor};

const MANIFEST_SCHEMA_VERSION: u32 = 1;
const MAX_MODEL_BYTES: u64 = 8 * 1024 * 1024 * 1024;
const COPY_BUFFER_BYTES: usize = 128 * 1024;
const RECEIPT_NAME: &str = ".nemo-model-manifest.json";

/// Résultat d'un téléchargement ou d'une vérification complète.
#[derive(Debug, Clone, Serialize)]
pub struct ModelDownloadReport {
    pub engine: String,
    pub model: String,
    pub repository: String,
    pub revision: String,
    pub path: PathBuf,
    pub total_size_bytes: u64,
    pub manifest_sha256: String,
    pub files: Vec<String>,
    pub integrity_verified: bool,
    pub status: &'static str,
}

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
enum DigestKind {
    GitBlobSha1,
    LfsSha256,
}

#[derive(Debug, Clone, Serialize)]
struct ManifestFile {
    name: String,
    size: u64,
    digest: String,
    digest_kind: DigestKind,
}

#[derive(Debug, Serialize)]
struct ManifestReceipt {
    schema_version: u32,
    engine: String,
    model: String,
    repository: String,
    revision: String,
    total_size_bytes: u64,
    manifest_sha256: String,
    files: Vec<ManifestFile>,
}

struct ResolvedManifest {
    files: Vec<ManifestFile>,
    total_size_bytes: u64,
    sha256: String,
}

/// Télécharge un snapshot épinglé, vérifie chaque fichier et publie l'artefact
/// uniquement après validation complète. Les `.partial` sont conservés après
/// une erreur réseau afin que la prochaine tentative puisse reprendre le transfert.
pub fn download_model(
    descriptor: ModelArtifactDescriptor,
    cache_root: &Path,
) -> CoreResult<ModelDownloadReport> {
    let mut discard_progress = |_event: ExecutionProgress| {};
    download_model_with_progress(descriptor, cache_root, &mut discard_progress)
}

/// Même téléchargement que [`download_model`], avec des événements mesurés
/// à partir des octets réellement reçus. Le pourcentage global couvre tous les
/// fichiers du snapshot et tient compte des téléchargements partiels repris.
pub fn download_model_with_progress(
    descriptor: ModelArtifactDescriptor,
    cache_root: &Path,
    progress: &mut ProgressCallback<'_>,
) -> CoreResult<ModelDownloadReport> {
    descriptor.require_download_ready()?;
    validate_catalog_descriptor(descriptor)?;
    let _activity = nemo_shutdown::activity("téléchargement du modèle ASR");
    let _lease = AsrModelLock::try_lock_exclusive(cache_root, descriptor.engine, descriptor.model)?;
    set_private_directory_permissions(cache_root)?;

    let client = http_client()?;
    let repository = descriptor.repository.ok_or_else(|| model_error("dépôt du modèle absent"))?;
    let revision = descriptor.revision.ok_or_else(|| model_error("révision du modèle absente"))?;
    progress(ExecutionProgress::step_started(format!(
        "Lecture du manifeste épinglé pour {}/{}",
        descriptor.engine, descriptor.model
    )));
    let manifest = resolve_manifest(&client, descriptor)?;
    let target_directory = target_directory(descriptor, cache_root)?;
    progress(ExecutionProgress::activity(format!(
        "Manifeste chargé : {} de données à récupérer pour {}/{}",
        format_bytes(manifest.total_size_bytes),
        descriptor.engine,
        descriptor.model
    )));

    // Une installation existante n'est jamais remplacée. Elle est réutilisée
    // seulement si chaque fichier correspond exactement au manifeste upstream.
    if path_exists_no_follow(&target_directory)? {
        progress(ExecutionProgress::activity(format!(
            "Le modèle {}/{} existe déjà ; vérification de son intégrité",
            descriptor.engine, descriptor.model
        )));
        validate_cache_directory(cache_root, &target_directory)?;
        for file in &manifest.files {
            verify_file(&target_directory.join(&file.name), file)?;
        }
        descriptor.validate_local_structure(cache_root)?;
        progress(ExecutionProgress::percentage(
            100,
            format!("Modèle {}/{} déjà installé et vérifié", descriptor.engine, descriptor.model),
        ));
        progress(ExecutionProgress::informational(format!(
            "Modèle {}/{} déjà installé ; intégrité confirmée",
            descriptor.engine, descriptor.model
        )));
        return Ok(report_for(descriptor, cache_root, manifest, "already_installed"));
    }
    let staging_root = cache_root.join(".staging");
    ensure_directory_tree(cache_root, &staging_root)?;
    let staging = staging_root.join(format!(
        "{}-{}-{}",
        descriptor.engine.as_str(),
        descriptor.model.as_str(),
        revision
    ));
    ensure_directory_tree(cache_root, &staging)?;

    let download_context = DownloadContext {
        client: &client,
        repository,
        revision,
        engine: descriptor.engine.as_str(),
        model: descriptor.model.as_str(),
        total_size: manifest.total_size_bytes,
    };
    let mut completed_bytes = 0_u64;
    for file in &manifest.files {
        let destination = staging.join(&file.name);
        download_one(&download_context, file, &destination, completed_bytes, progress)?;
        completed_bytes = completed_bytes
            .checked_add(file.size)
            .ok_or_else(|| model_error("compteur global de téléchargement hors limites"))?;
    }

    progress(ExecutionProgress::activity(format!(
        "Tous les fichiers de {}/{} sont reçus ; publication atomique en cours",
        descriptor.engine, descriptor.model
    )));

    let receipt = ManifestReceipt {
        schema_version: MANIFEST_SCHEMA_VERSION,
        engine: descriptor.engine.as_str().to_owned(),
        model: descriptor.model.as_str().to_owned(),
        repository: repository.to_owned(),
        revision: revision.to_owned(),
        total_size_bytes: manifest.total_size_bytes,
        manifest_sha256: manifest.sha256.clone(),
        files: manifest.files.clone(),
    };
    // Reçu puis publication atomique : la fin de l'installation n'est pas coupée.
    let _publishing = nemo_shutdown::protect("installation du modèle ASR");
    write_receipt(&staging, &receipt)?;

    let staged_artifact = match descriptor.format {
        ModelArtifactFormat::Ctranslate2Directory => staging.clone(),
        ModelArtifactFormat::GgmlFile => staging.join(descriptor.artifact_name),
    };
    descriptor.validate_path(&staged_artifact)?;
    let target_parent = target_directory
        .parent()
        .ok_or_else(|| model_error("le répertoire parent de l'artefact ASR est absent"))?;
    ensure_directory_tree(cache_root, target_parent)?;
    if path_exists_no_follow(&target_directory)? {
        return Err(model_error(format!(
            "la destination a été créée pendant le téléchargement : {}",
            target_directory.display()
        )));
    }
    fs::rename(&staging, &target_directory).map_err(|error| {
        CoreError::Persistence(format!(
            "publication atomique du modèle {} / {} vers {} : {error}",
            descriptor.engine,
            descriptor.model,
            target_directory.display()
        ))
    })?;

    progress(ExecutionProgress::informational(format!(
        "Modèle {}/{} téléchargé, empreintes vérifiées et installé",
        descriptor.engine, descriptor.model
    )));
    let path = resolved_path(descriptor, cache_root);
    Ok(ModelDownloadReport {
        engine: descriptor.engine.as_str().to_owned(),
        model: descriptor.model.as_str().to_owned(),
        repository: repository.to_owned(),
        revision: revision.to_owned(),
        path,
        total_size_bytes: manifest.total_size_bytes,
        manifest_sha256: manifest.sha256,
        files: manifest.files.into_iter().map(|file| file.name).collect(),
        integrity_verified: true,
        status: "downloaded",
    })
}

/// Vérifie un artefact installé contre les empreintes publiées dans sa révision
/// Hugging Face épinglée. La vérification est en ligne et ne modifie aucun fichier.
pub fn verify_model(
    descriptor: ModelArtifactDescriptor,
    cache_root: &Path,
) -> CoreResult<ModelDownloadReport> {
    descriptor.require_download_ready()?;
    validate_catalog_descriptor(descriptor)?;
    let _lease = AsrModelLock::lock_shared(cache_root, descriptor.engine, descriptor.model)?;
    let client = http_client()?;
    let manifest = resolve_manifest(&client, descriptor)?;
    let directory = target_directory(descriptor, cache_root)?;
    validate_cache_directory(cache_root, &directory)?;

    for file in &manifest.files {
        let path = directory.join(&file.name);
        verify_file(&path, file)?;
    }
    descriptor.validate_local_structure(cache_root)?;

    let repository = descriptor.repository.ok_or_else(|| model_error("dépôt du modèle absent"))?;
    let revision = descriptor.revision.ok_or_else(|| model_error("révision du modèle absente"))?;
    Ok(ModelDownloadReport {
        engine: descriptor.engine.as_str().to_owned(),
        model: descriptor.model.as_str().to_owned(),
        repository: repository.to_owned(),
        revision: revision.to_owned(),
        path: resolved_path(descriptor, cache_root),
        total_size_bytes: manifest.total_size_bytes,
        manifest_sha256: manifest.sha256,
        files: manifest.files.into_iter().map(|file| file.name).collect(),
        integrity_verified: true,
        status: "verified",
    })
}

fn validate_catalog_descriptor(descriptor: ModelArtifactDescriptor) -> CoreResult<()> {
    let revision = descriptor.revision.ok_or_else(|| model_error("révision du modèle absente"))?;
    if revision.len() != 40 || !revision.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(model_error(
            "la révision du modèle doit être un SHA Git complet de 40 caractères",
        ));
    }
    let expected_revision = match descriptor.format {
        ModelArtifactFormat::Ctranslate2Directory => match descriptor.model {
            AsrModelId::Tiny => "d90ca5fe260221311c53c58e660288d3deb8d356",
            AsrModelId::Base => "ebe41f70d5b6dfa9166e2c581c45c9c0cfc57b66",
            AsrModelId::Small => "536b0662742c02347bc0e980a01041f333bce120",
            AsrModelId::Medium => "08e178d48790749d25932bbc082711ddcfdfbc4f",
            AsrModelId::LargeV3 => "edaa852ec7e145841d8ffdb056a99866b5f0a478",
        },
        ModelArtifactFormat::GgmlFile => "5359861c739e955e79d9a303bcbc70fb988958b1",
    };
    if revision != expected_revision {
        return Err(model_error(
            "la révision du descripteur ne correspond pas au pin ASR livré par Nemo",
        ));
    }

    let (repository, repository_url, expected_filename) = match descriptor.format {
        ModelArtifactFormat::Ctranslate2Directory => {
            if descriptor.engine != nemo_core::AsrEngineId::FasterWhisper {
                return Err(model_error(
                    "un répertoire CTranslate2 exige le moteur faster-whisper",
                ));
            }
            let repository = format!("Systran/faster-whisper-{}", descriptor.model.as_str());
            let repository_url = format!("https://huggingface.co/{repository}");
            let filename = format!("faster-whisper-{}", descriptor.model.as_str());
            (repository, repository_url, filename)
        }
        ModelArtifactFormat::GgmlFile => {
            if descriptor.engine != nemo_core::AsrEngineId::WhisperCpp {
                return Err(model_error("un fichier GGML exige le moteur whisper.cpp"));
            }
            let suffix = match descriptor.model {
                AsrModelId::Tiny | AsrModelId::Base | AsrModelId::Small => "q5_1",
                AsrModelId::Medium | AsrModelId::LargeV3 => "q5_0",
            };
            let filename = format!("ggml-{}-{suffix}.bin", descriptor.model.as_str());
            (
                "ggerganov/whisper.cpp".to_owned(),
                "https://huggingface.co/ggerganov/whisper.cpp".to_owned(),
                filename,
            )
        }
    };
    if descriptor.repository != Some(repository.as_str())
        || descriptor.repository_url != Some(repository_url.as_str())
        || descriptor.artifact_name != expected_filename
    {
        return Err(model_error(
            "le dépôt, l'URL ou le nom de fichier ne correspond pas au catalogue ASR officiel",
        ));
    }

    if descriptor.format == ModelArtifactFormat::Ctranslate2Directory {
        let expected_files: &[&str] = if descriptor.model == AsrModelId::LargeV3 {
            &[
                "config.json",
                "model.bin",
                "preprocessor_config.json",
                "tokenizer.json",
                "vocabulary.json",
            ]
        } else {
            &["config.json", "model.bin", "tokenizer.json", "vocabulary.txt"]
        };
        if descriptor.required_files != expected_files {
            return Err(model_error(
                "la liste de fichiers CTranslate2 ne correspond pas au manifeste qualifié",
            ));
        }
    }
    Ok(())
}

fn http_client() -> CoreResult<Client> {
    Client::builder()
        .connect_timeout(Duration::from_secs(30))
        .timeout(Duration::from_secs(24 * 60 * 60))
        .redirect(reqwest::redirect::Policy::limited(10))
        .user_agent(concat!("nemo-asr/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|error| model_error(format!("configuration du client Hugging Face : {error}")))
}

fn resolve_manifest(
    client: &Client,
    descriptor: ModelArtifactDescriptor,
) -> CoreResult<ResolvedManifest> {
    let repository = descriptor.repository.ok_or_else(|| model_error("dépôt du modèle absent"))?;
    let revision = descriptor.revision.ok_or_else(|| model_error("révision du modèle absente"))?;
    let url =
        format!("https://huggingface.co/api/models/{repository}/revision/{revision}?blobs=true");
    let response = client.get(url).send().map_err(|error| {
        model_error(format!(
            "lecture des métadonnées Hugging Face de {repository}@{revision} : {error}"
        ))
    })?;
    ensure_https_response(&response)?;
    let info = response
        .error_for_status()
        .map_err(|error| {
            model_error(format!(
                "réponse Hugging Face invalide pour {repository}@{revision} : {error}"
            ))
        })?
        .json::<HubModelInfo>()
        .map_err(|error| {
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
    let canonical = files
        .iter()
        .map(|file| {
            format!("{}\0{}\0{:?}\0{}\n", file.name, file.size, file.digest_kind, file.digest)
        })
        .collect::<String>();
    let sha256 = hex::encode(Sha256::digest(canonical.as_bytes()));
    Ok(ResolvedManifest { files, total_size_bytes, sha256 })
}

struct DownloadContext<'a> {
    client: &'a Client,
    repository: &'a str,
    revision: &'a str,
    engine: &'a str,
    model: &'a str,
    total_size: u64,
}

fn download_one(
    context: &DownloadContext<'_>,
    expected: &ManifestFile,
    destination: &Path,
    completed_before: u64,
    progress: &mut ProgressCallback<'_>,
) -> CoreResult<()> {
    let parent =
        destination.parent().ok_or_else(|| model_error("dossier de téléchargement absent"))?;
    ensure_directory_tree(parent, parent)?;
    if path_exists_no_follow(destination)? {
        progress(ExecutionProgress::activity(format!(
            "Vérification du fichier déjà présent {}",
            expected.name
        )));
        if verify_file(destination, expected).is_ok() {
            report_download_progress(
                progress,
                context.engine,
                context.model,
                expected,
                expected.size,
                completed_before,
                context.total_size,
            );
            return Ok(());
        }
        remove_regular_file(destination)?;
    }

    let partial = destination.with_file_name(format!("{}.partial", expected.name));
    let mut offset = match fs::symlink_metadata(&partial) {
        Ok(metadata) if metadata.is_file() && !metadata.file_type().is_symlink() => metadata.len(),
        Ok(_) => {
            return Err(model_error(format!(
                "fichier partiel non régulier refusé : {}",
                partial.display()
            )));
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => 0,
        Err(error) => {
            return Err(model_error(format!(
                "inspection du téléchargement partiel {} : {error}",
                partial.display()
            )));
        }
    };
    if offset == expected.size {
        progress(ExecutionProgress::activity(format!(
            "Vérification du téléchargement partiel terminé : {}",
            expected.name
        )));
        if verify_file(&partial, expected).is_ok() {
            fs::rename(&partial, destination).map_err(|error| {
                model_error(format!("finalisation de {} : {error}", destination.display()))
            })?;
            report_download_progress(
                progress,
                context.engine,
                context.model,
                expected,
                expected.size,
                completed_before,
                context.total_size,
            );
            return Ok(());
        }
        remove_regular_file(&partial)?;
        offset = 0;
    } else if offset > expected.size {
        remove_regular_file(&partial)?;
        offset = 0;
    }

    let url = format!(
        "https://huggingface.co/{}/resolve/{}/{}",
        context.repository, context.revision, expected.name
    );
    let mut request = context.client.get(url);
    if offset > 0 {
        request = request.header(RANGE, format!("bytes={offset}-"));
    }
    progress(ExecutionProgress::activity(format!(
        "Connexion au dépôt pour télécharger {} ({})",
        expected.name,
        format_bytes(expected.size)
    )));
    let mut response = request
        .send()
        .map_err(|error| model_error(format!("téléchargement de {} : {error}", expected.name)))?;
    ensure_https_response(&response)?;
    let status = response.status();
    let append = if offset > 0 && status == StatusCode::PARTIAL_CONTENT {
        let content_range = response
            .headers()
            .get(CONTENT_RANGE)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_owned();
        let expected_content_range =
            format!("bytes {}-{}/{}", offset, expected.size - 1, expected.size);
        if content_range != expected_content_range {
            return Err(model_error(format!("réponse Range incohérente pour {}", expected.name)));
        }
        true
    } else if status == StatusCode::OK {
        offset = 0;
        false
    } else {
        return Err(model_error(format!(
            "réponse HTTP {status} pendant le téléchargement de {}",
            expected.name
        )));
    };

    let mut output_options = OpenOptions::new();
    output_options.create(true).write(true).append(append).truncate(!append);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        output_options.mode(0o600);
    }
    let mut output = output_options
        .open(&partial)
        .map_err(|error| model_error(format!("création de {} : {error}", partial.display())))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        output.set_permissions(fs::Permissions::from_mode(0o600)).map_err(|error| {
            model_error(format!("protection du fichier partiel {} : {error}", partial.display()))
        })?;
    }
    let mut downloaded = offset;
    let mut last_reported_percent = progress_percent(downloaded, expected.size);
    report_download_progress(
        progress,
        context.engine,
        context.model,
        expected,
        downloaded,
        completed_before,
        context.total_size,
    );
    let mut buffer = vec![0_u8; COPY_BUFFER_BYTES];
    loop {
        if nemo_shutdown::token().is_requested() {
            // Le fichier `.partial` est conservé : la prochaine commande reprend
            // le téléchargement à cet octet.
            let _sync_partial = output.sync_all();
            return Err(model_error(format!(
                "arrêt demandé : téléchargement de {} suspendu à {downloaded} / {} octets ; relance la commande pour reprendre",
                expected.name, expected.size
            )));
        }
        let count = match response.read(&mut buffer) {
            Ok(count) => count,
            Err(error) => {
                let _sync_partial = output.sync_all();
                return Err(model_error(format!("lecture HTTP de {} : {error}", expected.name)));
            }
        };
        if count == 0 {
            break;
        }
        downloaded = downloaded
            .checked_add(count as u64)
            .ok_or_else(|| model_error("compteur de téléchargement hors limites"))?;
        if downloaded > expected.size {
            let _sync_partial = output.sync_all();
            drop(output);
            remove_regular_file(&partial)?;
            return Err(model_error(format!(
                "le serveur a dépassé la taille annoncée pour {}",
                expected.name
            )));
        }
        output
            .write_all(&buffer[..count])
            .map_err(|error| model_error(format!("écriture de {} : {error}", partial.display())))?;
        let current_percent = progress_percent(downloaded, expected.size);
        if current_percent != last_reported_percent {
            report_download_progress(
                progress,
                context.engine,
                context.model,
                expected,
                downloaded,
                completed_before,
                context.total_size,
            );
            last_reported_percent = current_percent;
        }
    }
    output.sync_all().map_err(|error| {
        model_error(format!("synchronisation de {} : {error}", partial.display()))
    })?;
    drop(output);

    if downloaded != expected.size {
        return Err(model_error(format!(
            "téléchargement incomplet pour {} : {downloaded} / {} octets ; relance la commande pour reprendre",
            expected.name, expected.size
        )));
    }
    progress(ExecutionProgress::activity(format!(
        "Téléchargement de {} terminé ; vérification de son empreinte",
        expected.name
    )));
    verify_file(&partial, expected)?;
    fs::rename(&partial, destination).map_err(|error| {
        model_error(format!("publication de {} : {error}", destination.display()))
    })?;
    report_download_progress(
        progress,
        context.engine,
        context.model,
        expected,
        expected.size,
        completed_before,
        context.total_size,
    );
    Ok(())
}

fn report_download_progress(
    progress: &mut ProgressCallback<'_>,
    engine: &str,
    model: &str,
    file: &ManifestFile,
    file_downloaded: u64,
    completed_before: u64,
    total_size: u64,
) {
    let overall_downloaded = completed_before.saturating_add(file_downloaded).min(total_size);
    let percent = progress_percent(overall_downloaded, total_size);
    progress(ExecutionProgress::percentage(
        percent,
        format!(
            "Téléchargement {engine}/{model} — {} : {} / {} (ensemble : {} / {})",
            file.name,
            format_bytes(file_downloaded),
            format_bytes(file.size),
            format_bytes(overall_downloaded),
            format_bytes(total_size),
        ),
    ));
}

fn progress_percent(completed: u64, total: u64) -> u8 {
    if total == 0 {
        return 100;
    }
    let completed = completed.min(total);
    ((u128::from(completed) * 100) / u128::from(total)) as u8
}

fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["o", "Kio", "Mio", "Gio", "Tio"];
    let mut divisor = 1_u128;
    let mut unit = 0_usize;
    while u128::from(bytes) / divisor >= 1024 && unit < UNITS.len() - 1 {
        divisor *= 1024;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} {}", UNITS[unit])
    } else {
        let tenths = (u128::from(bytes) * 10) / divisor;
        format!("{}.{} {}", tenths / 10, tenths % 10, UNITS[unit])
    }
}

fn verify_file(path: &Path, expected: &ManifestFile) -> CoreResult<()> {
    let metadata = fs::symlink_metadata(path).map_err(|error| {
        model_error(format!("fichier {} absent ou inaccessible : {error}", path.display()))
    })?;
    if !metadata.is_file() || metadata.file_type().is_symlink() || metadata.len() != expected.size {
        return Err(model_error(format!(
            "taille ou type de fichier invalide : {}",
            path.display()
        )));
    }
    let mut file = File::open(path)
        .map_err(|error| model_error(format!("ouverture de {} : {error}", path.display())))?;
    let digest = match expected.digest_kind {
        DigestKind::LfsSha256 => {
            let mut hasher = Sha256::new();
            hash_into(&mut file, &mut hasher)?;
            hex::encode(hasher.finalize())
        }
        DigestKind::GitBlobSha1 => {
            let mut hasher = Sha1::new();
            hasher.update(format!("blob {}\0", expected.size).as_bytes());
            hash_into(&mut file, &mut hasher)?;
            hex::encode(hasher.finalize())
        }
    };
    let final_size = file
        .metadata()
        .map_err(|error| {
            model_error(format!("inspection après empreinte de {} : {error}", path.display()))
        })?
        .len();
    let path_metadata = fs::symlink_metadata(path).map_err(|error| {
        model_error(format!("inspection finale de {} : {error}", path.display()))
    })?;
    if !path_metadata.is_file()
        || path_metadata.file_type().is_symlink()
        || final_size != expected.size
        || path_metadata.len() != expected.size
        || digest != expected.digest
    {
        return Err(model_error(format!("empreinte invalide pour {}", path.display())));
    }
    Ok(())
}

fn hash_into<D: Digest>(reader: &mut File, hasher: &mut D) -> CoreResult<()> {
    let mut buffer = vec![0_u8; COPY_BUFFER_BYTES];
    loop {
        let count = reader.read(&mut buffer).map_err(|error| {
            model_error(format!("lecture pendant le calcul du checksum : {error}"))
        })?;
        if count == 0 {
            return Ok(());
        }
        hasher.update(&buffer[..count]);
    }
}

fn write_receipt(directory: &Path, receipt: &ManifestReceipt) -> CoreResult<()> {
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

fn report_for(
    descriptor: ModelArtifactDescriptor,
    cache_root: &Path,
    manifest: ResolvedManifest,
    status: &'static str,
) -> ModelDownloadReport {
    ModelDownloadReport {
        engine: descriptor.engine.as_str().to_owned(),
        model: descriptor.model.as_str().to_owned(),
        repository: descriptor.repository.unwrap_or_default().to_owned(),
        revision: descriptor.revision.unwrap_or_default().to_owned(),
        path: resolved_path(descriptor, cache_root),
        total_size_bytes: manifest.total_size_bytes,
        manifest_sha256: manifest.sha256,
        files: manifest.files.into_iter().map(|file| file.name).collect(),
        integrity_verified: true,
        status,
    }
}

fn target_directory(descriptor: ModelArtifactDescriptor, cache_root: &Path) -> CoreResult<PathBuf> {
    match descriptor.resolve_path(cache_root) {
        ResolvedModelArtifact::Directory { path, .. } => Ok(path),
        ResolvedModelArtifact::File { path, .. } => path
            .parent()
            .map(Path::to_path_buf)
            .ok_or_else(|| model_error("chemin du fichier GGML sans répertoire parent")),
    }
}

fn resolved_path(descriptor: ModelArtifactDescriptor, cache_root: &Path) -> PathBuf {
    match descriptor.resolve_path(cache_root) {
        ResolvedModelArtifact::File { path, .. }
        | ResolvedModelArtifact::Directory { path, .. } => path,
    }
}

fn validate_cache_directory(root: &Path, target: &Path) -> CoreResult<()> {
    let relative = target
        .strip_prefix(root)
        .map_err(|_| model_error("le répertoire du modèle sort du cache ASR"))?;
    let root_metadata = fs::symlink_metadata(root).map_err(|error| {
        model_error(format!("inspection du cache ASR {} : {error}", root.display()))
    })?;
    if !root_metadata.is_dir() || root_metadata.file_type().is_symlink() {
        return Err(model_error(format!("cache ASR non sûr : {}", root.display())));
    }
    let mut current = root.to_path_buf();
    for component in relative.components() {
        let Component::Normal(part) = component else {
            return Err(model_error("composant de chemin non autorisé dans le cache ASR"));
        };
        current.push(part);
        let metadata = fs::symlink_metadata(&current).map_err(|error| {
            model_error(format!("inspection du répertoire ASR {} : {error}", current.display()))
        })?;
        if !metadata.is_dir() || metadata.file_type().is_symlink() {
            return Err(model_error(format!("répertoire ASR non sûr : {}", current.display())));
        }
    }
    Ok(())
}

fn ensure_directory_tree(root: &Path, target: &Path) -> CoreResult<()> {
    let relative = target
        .strip_prefix(root)
        .map_err(|_| model_error("création de répertoire hors du cache ASR refusée"))?;
    let root_metadata = fs::symlink_metadata(root).map_err(|error| {
        model_error(format!("inspection du cache ASR {} : {error}", root.display()))
    })?;
    if !root_metadata.is_dir() || root_metadata.file_type().is_symlink() {
        return Err(model_error(format!(
            "cache ASR non répertoire ou symbolique : {}",
            root.display()
        )));
    }
    let mut current = root.to_path_buf();
    for component in relative.components() {
        let Component::Normal(part) = component else {
            return Err(model_error("composant de chemin non autorisé dans le cache ASR"));
        };
        current.push(part);
        match fs::symlink_metadata(&current) {
            Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {}
            Ok(_) => {
                return Err(model_error(format!(
                    "répertoire non sûr dans le cache ASR : {}",
                    current.display()
                )));
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                fs::create_dir(&current).map_err(|create_error| {
                    model_error(format!("création de {} : {create_error}", current.display()))
                })?;
                set_private_directory_permissions(&current)?;
            }
            Err(error) => {
                return Err(model_error(format!("inspection de {} : {error}", current.display())));
            }
        }
    }
    Ok(())
}

fn set_private_directory_permissions(path: &Path) -> CoreResult<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).map_err(|error| {
            model_error(format!("protection du répertoire {} : {error}", path.display()))
        })?;
    }
    Ok(())
}

fn path_exists_no_follow(path: &Path) -> CoreResult<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(model_error(format!("inspection de {} : {error}", path.display()))),
    }
}

fn remove_regular_file(path: &Path) -> CoreResult<()> {
    let metadata = fs::symlink_metadata(path)
        .map_err(|error| model_error(format!("inspection de {} : {error}", path.display())))?;
    if !metadata.is_file() || metadata.file_type().is_symlink() {
        return Err(model_error(format!(
            "refus de supprimer un fichier non régulier : {}",
            path.display()
        )));
    }
    fs::remove_file(path)
        .map_err(|error| model_error(format!("suppression de {} : {error}", path.display())))
}

fn validate_file_name(name: &str) -> CoreResult<()> {
    if name.is_empty()
        || name == "."
        || name == ".."
        || name.contains('/')
        || name.contains('\\')
        || name.chars().any(char::is_control)
    {
        return Err(model_error(format!("nom de fichier de modèle non autorisé : `{name}`")));
    }
    Ok(())
}

fn ensure_https_response(response: &Response) -> CoreResult<()> {
    if response.url().scheme() != "https" {
        return Err(model_error("le serveur Hugging Face a quitté HTTPS pendant la requête"));
    }
    Ok(())
}

fn model_error(message: impl Into<String>) -> CoreError {
    CoreError::Conflict(message.into())
}

#[cfg(test)]
mod tests {
    use std::{fs, path::Path};

    use super::{
        DigestKind, ManifestFile, format_bytes, progress_percent, report_download_progress,
        validate_file_name, verify_file,
    };

    #[test]
    fn reports_bounded_download_percentages_without_integer_overflow() {
        assert_eq!(progress_percent(0, 100), 0);
        assert_eq!(progress_percent(1, 4), 25);
        assert_eq!(progress_percent(3, 4), 75);
        assert_eq!(progress_percent(4, 4), 100);
        assert_eq!(progress_percent(5, 4), 100);
        assert_eq!(progress_percent(u64::MAX, u64::MAX), 100);
        assert_eq!(progress_percent(0, 0), 100);
    }

    #[test]
    fn formats_download_sizes_in_binary_units() {
        assert_eq!(format_bytes(0), "0 o");
        assert_eq!(format_bytes(1024), "1.0 Kio");
        assert_eq!(format_bytes(1024 * 1024), "1.0 Mio");
    }

    #[test]
    fn reports_file_progress_against_the_complete_snapshot() {
        let file = ManifestFile {
            name: "model.bin".to_owned(),
            size: 100,
            digest: String::new(),
            digest_kind: DigestKind::LfsSha256,
        };
        let mut events = Vec::new();
        report_download_progress(
            &mut |event| events.push(event),
            "faster-whisper",
            "small",
            &file,
            25,
            50,
            200,
        );
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].percent, Some(37));
        assert!(events[0].message.contains("25 o / 100 o"));
        assert!(events[0].message.contains("75 o / 200 o"));
    }

    #[test]
    fn validates_only_simple_manifest_file_names() {
        assert!(validate_file_name("model.bin").is_ok());
        assert!(validate_file_name("config.json").is_ok());
        assert!(validate_file_name("../outside.bin").is_err());
        assert!(validate_file_name("nested/model.bin").is_err());
        assert!(validate_file_name("nested\\model.bin").is_err());
    }

    #[test]
    fn verifies_git_blob_sha1_with_git_object_header() -> Result<(), Box<dyn std::error::Error>> {
        let temporary = tempfile::tempdir()?;
        let path = temporary.path().join("config.json");
        fs::write(&path, b"hello")?;
        let expected = ManifestFile {
            name: "config.json".to_owned(),
            size: 5,
            digest: "b6fc4c620b67d95f953a5c1c1230aaab5db5a1b0".to_owned(),
            digest_kind: DigestKind::GitBlobSha1,
        };
        verify_file(Path::new(&path), &expected)?;
        Ok(())
    }

    #[test]
    fn rejects_wrong_size_and_wrong_sha256() -> Result<(), Box<dyn std::error::Error>> {
        let temporary = tempfile::tempdir()?;
        let path = temporary.path().join("model.bin");
        fs::write(&path, b"weights")?;
        let expected = ManifestFile {
            name: "model.bin".to_owned(),
            size: 7,
            digest: "0".repeat(64),
            digest_kind: DigestKind::LfsSha256,
        };
        assert!(verify_file(&path, &expected).is_err());
        let wrong_size = ManifestFile { size: 8, ..expected };
        assert!(verify_file(&path, &wrong_size).is_err());
        Ok(())
    }
}
