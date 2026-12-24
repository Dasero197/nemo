//! Téléchargement et vérification des snapshots de modèles ASR.
//!
//! Les révisions sont épinglées dans `model_catalog`. Les métadonnées de fichiers
//! sont lues depuis l'API Hugging Face pour cette révision exacte : les objets LFS
//! sont contrôlés en SHA-256, les petits blobs Git en SHA-1 Git. Aucun alias
//! `main`, tag mutable ou fichier non répertorié n'est téléchargé.

use nemo_fs::ReadablePath;
use std::{
    cell::RefCell,
    fs,
    path::{Path, PathBuf},
};

use nemo_core::{
    AsrModelId, CoreError, CoreResult, ExecutionProgress, ModelArtifactFormat, ProgressCallback,
};
use nemo_deps::store::{ReceiptSource, ResourceKey, ResourceLock, ResourceStore};
use nemo_deps::transfer::{DownloadRequest, HttpClient, TransferProgress};
use nemo_deps::{DepsError, ErrorKind, RetryPolicy, Target};
use serde::Serialize;

use crate::{
    AsrModelLock, ModelArtifactDescriptor,
    model_fs::{
        ensure_directory_tree, path_exists_no_follow, remove_regular_file, resolved_path,
        set_private_directory_permissions, target_directory, validate_cache_directory,
    },
    model_manifest::{
        ManifestFile, ManifestReceipt, ResolvedManifest, expected_digest, resolve_manifest,
        verify_file, write_receipt,
    },
};

pub(crate) const MANIFEST_SCHEMA_VERSION: u32 = 1;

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

    let http = http_client()?;
    let repository = descriptor.repository.ok_or_else(|| model_error("dépôt du modèle absent"))?;
    let revision = descriptor.revision.ok_or_else(|| model_error("révision du modèle absente"))?;
    progress(ExecutionProgress::step_started(format!(
        "Lecture du manifeste épinglé pour {}/{}",
        descriptor.engine, descriptor.model
    )));
    let manifest = resolve_manifest(&http, descriptor)?;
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
        verify_existing_directory(descriptor, cache_root, &target_directory, &manifest)?;
        record_after_verification(descriptor, cache_root, &manifest);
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
    // Le modèle est une ressource du magasin `nemo-deps` : clé
    // `<racine>/<moteur>/<modèle>`, version = révision épinglée.
    let (store, key) = model_store(descriptor, cache_root)?;
    ensure_directory_tree(cache_root, &cache_root.join(descriptor.engine.as_str()))?;
    let lock = store.lock(&key).map_err(deps_error)?;
    // Les fichiers reçus restent dans `.downloads/<révision>` entre deux
    // tentatives : un `.partial` interrompu y est repris.
    let downloads = store.downloads(&lock).map_err(deps_error)?.join(revision);
    ensure_directory_tree(cache_root, &downloads)?;

    let download_context = DownloadContext {
        base_url: HUGGING_FACE,
        http: &http,
        repository,
        revision,
        engine: descriptor.engine.as_str(),
        model: descriptor.model.as_str(),
        total_size: manifest.total_size_bytes,
    };
    let mut completed_bytes = 0_u64;
    for file in &manifest.files {
        let destination = downloads.join(&file.name);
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
    publish_model(&PublishedModel {
        descriptor,
        store: &store,
        lock: &lock,
        downloads: &downloads,
        receipt: &receipt,
        target_directory: &target_directory,
    })?;
    let _ = fs::remove_dir_all(&downloads);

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
/// Hugging Face épinglée. La vérification est en ligne et ne modifie aucun
/// fichier du modèle ; un modèle complet que Nemo n'avait pas encore enregistré
/// (copie manuelle, ancien cache) l'est alors, par l'ajout de ses reçus.
pub fn verify_model(
    descriptor: ModelArtifactDescriptor,
    cache_root: &Path,
) -> CoreResult<ModelDownloadReport> {
    descriptor.require_download_ready()?;
    validate_catalog_descriptor(descriptor)?;
    let _lease = AsrModelLock::lock_shared(cache_root, descriptor.engine, descriptor.model)?;
    let http = http_client()?;
    let manifest = resolve_manifest(&http, descriptor)?;
    let directory = target_directory(descriptor, cache_root)?;
    validate_cache_directory(cache_root, &directory)?;
    verify_existing_directory(descriptor, cache_root, &directory, &manifest)?;
    let recorded = record_after_verification(descriptor, cache_root, &manifest);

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
        status: if recorded { "recorded" } else { "verified" },
    })
}

/// Vérifie chaque fichier d'un dossier de modèle déjà présent. Un dossier
/// incomplet, vide ou tronqué n'est jamais remplacé en place : l'erreur dit
/// comment le retirer puis le télécharger de nouveau.
fn verify_existing_directory(
    descriptor: ModelArtifactDescriptor,
    cache_root: &Path,
    directory: &Path,
    manifest: &ResolvedManifest,
) -> CoreResult<()> {
    let check = || -> CoreResult<()> {
        for file in &manifest.files {
            verify_file(&directory.join(&file.name), file)?;
        }
        descriptor.validate_local_structure(cache_root)
    };
    check().map_err(|error| {
        let (model, engine) = (descriptor.model, descriptor.engine);
        model_error(format!(
            "{error}. Le dossier du modèle est incomplet ou altéré : retire-le avec \
             `nemo deps asr-models remove {model} --engine {engine}`, puis télécharge-le de \
             nouveau avec `nemo deps asr-models download {model} --engine {engine}`"
        ))
    })
}

/// Enregistre un modèle qui vient d'être vérifié en entier. Un échec ne remet
/// pas en cause la vérification : il est journalisé, et le diagnostic
/// continuera de demander une vérification.
fn record_after_verification(
    descriptor: ModelArtifactDescriptor,
    cache_root: &Path,
    manifest: &ResolvedManifest,
) -> bool {
    match crate::model_state::record_verified_model(descriptor, cache_root, manifest) {
        Ok(recorded) => recorded,
        Err(error) => {
            tracing::warn!(
                engine = descriptor.engine.as_str(),
                model = descriptor.model.as_str(),
                %error,
                "modèle vérifié mais non enregistré"
            );
            false
        }
    }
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

pub(crate) fn http_client() -> CoreResult<HttpClient> {
    HttpClient::new().map_err(deps_error)
}

/// Magasin et clé d'un modèle : la racine des modèles est elle-même une
/// sous-arborescence du magasin de ressources.
pub(crate) fn model_store(
    descriptor: ModelArtifactDescriptor,
    models_root: &Path,
) -> CoreResult<(ResourceStore, ResourceKey)> {
    let (Some(store_root), Some(prefix)) =
        (models_root.parent(), models_root.file_name().and_then(|name| name.to_str()))
    else {
        return Err(model_error("racine des modèles ASR invalide"));
    };
    let key = ResourceKey::new(&format!(
        "{prefix}/{}/{}",
        descriptor.engine.as_str(),
        descriptor.model.as_str()
    ))
    .map_err(deps_error)?;
    Ok((ResourceStore::new(store_root), key))
}

struct PublishedModel<'a> {
    descriptor: ModelArtifactDescriptor,
    store: &'a ResourceStore,
    lock: &'a ResourceLock,
    downloads: &'a Path,
    receipt: &'a ManifestReceipt,
    target_directory: &'a Path,
}

/// Déplace les fichiers vérifiés dans une préparation, puis la publie comme
/// version courante avec son reçu.
fn publish_model(model: &PublishedModel<'_>) -> CoreResult<()> {
    let descriptor = model.descriptor;
    let staging = model.store.staging(model.lock).map_err(deps_error)?;
    for file in &model.receipt.files {
        nemo_fs::rename_retrying(
            &model.downloads.join(&file.name),
            &staging.path().join(&file.name),
        )
        .map_err(|error| model_error(format!("préparation de {} : {error}", file.name)))?;
    }
    write_receipt(staging.path(), model.receipt)?;
    let (staged_artifact, entry_point) = match descriptor.format {
        ModelArtifactFormat::Ctranslate2Directory => (staging.path().to_path_buf(), None),
        ModelArtifactFormat::GgmlFile => {
            (staging.path().join(descriptor.artifact_name), Some(descriptor.artifact_name))
        }
    };
    descriptor.validate_path(&staged_artifact)?;
    if path_exists_no_follow(model.target_directory)? {
        return Err(model_error(format!(
            "la destination a été créée pendant le téléchargement : {}",
            model.target_directory.readable()
        )));
    }
    let target =
        Target::current().map_or_else(|_| "unknown".to_owned(), |target| target.to_string());
    let source = hugging_face_source(
        &model.receipt.repository,
        &model.receipt.revision,
        &model.receipt.manifest_sha256,
    );
    model
        .store
        .publish(model.lock, staging, &model.receipt.revision, &target, source, entry_point)
        .map_err(|error| {
            CoreError::Persistence(format!(
                "publication du modèle {} / {} : {error}",
                descriptor.engine, descriptor.model
            ))
        })?;
    // Le modèle publié a été validé avant publication : une révision
    // précédente peut être retirée.
    model.store.prune(model.lock).map_err(deps_error)?;
    Ok(())
}

/// Origine enregistrée dans le reçu : la révision Hugging Face épinglée et
/// l'empreinte de son manifeste.
pub(crate) fn hugging_face_source(
    repository: &str,
    revision: &str,
    manifest_sha256: &str,
) -> ReceiptSource {
    ReceiptSource {
        kind: "hugging_face".to_owned(),
        location: format!("https://huggingface.co/{repository}@{revision}"),
        digest: Some(format!("sha256:{manifest_sha256}")),
    }
}

/// Vrai si le magasin détient une révision de ce modèle (courante ou périmée)
/// ou un pointeur de version, même quand la révision épinglée actuelle est absente.
#[must_use]
pub fn model_is_managed(descriptor: ModelArtifactDescriptor, models_root: &Path) -> bool {
    model_store(descriptor, models_root).is_ok_and(|(store, key)| store.is_managed(&key))
}

/// Retire un modèle publié dans le magasin (révision, reçu et téléchargements
/// interrompus). Renvoie `false` s'il n'y était pas enregistré.
pub fn remove_model(descriptor: ModelArtifactDescriptor, models_root: &Path) -> CoreResult<bool> {
    let (store, key) = model_store(descriptor, models_root)?;
    store.remove(&key).map(|removed| removed.is_some()).map_err(deps_error)
}

/// Origine des téléchargements ; les tests la remplacent par un serveur local.
pub(crate) const HUGGING_FACE: &str = "https://huggingface.co";

pub(crate) struct DownloadContext<'a> {
    pub(crate) base_url: &'a str,
    pub(crate) http: &'a HttpClient,
    pub(crate) repository: &'a str,
    pub(crate) revision: &'a str,
    pub(crate) engine: &'a str,
    pub(crate) model: &'a str,
    pub(crate) total_size: u64,
}

pub(crate) fn download_one(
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

    let url = format!(
        "{}/{}/resolve/{}/{}",
        context.base_url, context.repository, context.revision, expected.name
    );
    let digest = expected_digest(expected)?;
    let request = DownloadRequest {
        url: &url,
        destination,
        digest: &digest,
        size: Some(expected.size),
        max_size: expected.size,
        accept: None,
    };
    progress(ExecutionProgress::activity(format!(
        "Connexion au dépôt pour télécharger {} ({})",
        expected.name,
        format_bytes(expected.size)
    )));
    let shutdown = nemo_shutdown::token();
    let cancel = || shutdown.is_requested();
    // Le rappel de progression sert à la fois aux octets reçus et aux
    // nouveaux essais, jamais en même temps.
    let progress = RefCell::new(progress);
    let mut last_reported_percent = None;
    let result = RetryPolicy::default().run(
        &cancel,
        |attempt, error, delay| {
            (progress.borrow_mut())(ExecutionProgress::activity(format!(
                "Nouvel essai {attempt} pour {} dans {} s : {error}",
                expected.name,
                delay.as_secs()
            )));
        },
        || {
            context.http.download(
                &request,
                &mut |TransferProgress { received, .. }| {
                    let percent = progress_percent(received, expected.size);
                    if last_reported_percent != Some(percent) {
                        last_reported_percent = Some(percent);
                        report_download_progress(
                            &mut **progress.borrow_mut(),
                            context.engine,
                            context.model,
                            expected,
                            received,
                            completed_before,
                            context.total_size,
                        );
                    }
                },
                &cancel,
            )
        },
    );
    match result {
        Ok(()) => Ok(()),
        // Le `.partial` est conservé : la prochaine commande reprend le transfert.
        Err(error) if error.kind == ErrorKind::Cancelled => Err(model_error(format!(
            "arrêt demandé : téléchargement de {} suspendu ; relance la commande pour reprendre",
            expected.name
        ))),
        Err(error) => Err(model_error(format!("téléchargement de {} : {error}", expected.name))),
    }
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
    nemo_core::format_size_bytes(bytes)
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

pub(crate) fn model_error(message: impl Into<String>) -> CoreError {
    CoreError::Conflict(message.into())
}

pub(crate) fn deps_error(error: DepsError) -> CoreError {
    model_error(error.to_string())
}

#[cfg(test)]
mod tests {
    use std::{fs, path::Path};

    use super::{
        format_bytes, progress_percent, report_download_progress, verify_existing_directory,
    };
    use crate::{
        model_fs::validate_file_name,
        model_manifest::{DigestKind, ManifestFile, verify_file},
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
        assert_eq!(format_bytes(1024), "1 Kio");
        assert_eq!(format_bytes(1024 * 1024 * 3 / 2), "1,5 Mio");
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

    #[test]
    fn an_incomplete_model_directory_names_the_remove_then_download_commands()
    -> Result<(), Box<dyn std::error::Error>> {
        let descriptor = crate::MODEL_ARTIFACTS
            .iter()
            .copied()
            .find(|descriptor| descriptor.revision.is_some())
            .ok_or("aucun modèle épinglé")?;
        let root = tempfile::tempdir()?;
        let directory = root.path().join("dossier");
        fs::create_dir_all(&directory)?;
        fs::write(directory.join("config.json"), b"{}")?;
        let manifest = crate::model_manifest::ResolvedManifest {
            files: vec![ManifestFile {
                name: "config.json".to_owned(),
                size: 100,
                digest: "0".repeat(40),
                digest_kind: DigestKind::GitBlobSha1,
            }],
            total_size_bytes: 100,
            sha256: String::new(),
        };
        let error = verify_existing_directory(descriptor, root.path(), &directory, &manifest)
            .err()
            .ok_or("le dossier incomplet doit être refusé")?
            .to_string();
        let (model, engine) = (descriptor.model, descriptor.engine);
        assert!(
            error.contains(&format!("`nemo deps asr-models remove {model} --engine {engine}`")),
            "{error}"
        );
        assert!(
            error.contains(&format!("`nemo deps asr-models download {model} --engine {engine}`")),
            "{error}"
        );
        Ok(())
    }
}
