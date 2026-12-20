//! Modèle Silero VAD de whisper.cpp : artefact auxiliaire épinglé du catalogue ASR.
//!
//! faster-whisper embarque Silero VAD dans son runtime ; whisper.cpp exige un
//! fichier GGML distinct, passé par `--vad-model`. Ce fichier unique est épinglé
//! (dépôt et révision Hugging Face immuable, taille, SHA-256) et publié dans le
//! magasin des modèles ASR sous `whisper.cpp/silero-vad/<révision>/`, avec le
//! même reçu que les modèles Whisper. Il fait moins d'un Mio : sa vérification
//! complète reste instantanée et précède chaque usage.

use std::{
    fs,
    path::{Path, PathBuf},
};

use nemo_core::{AsrEngineId, CoreError, CoreResult, ExecutionProgress, ProgressCallback};
use nemo_deps::{
    Target,
    store::{ResourceKey, ResourceStore},
};
use serde::Serialize;

use crate::{
    model_download::{
        DownloadContext, MANIFEST_SCHEMA_VERSION, deps_error, download_one, http_client,
        hugging_face_source, model_error,
    },
    model_fs::{
        ensure_directory_tree, path_exists_no_follow, set_private_directory_permissions,
        validate_cache_directory,
    },
    model_manifest::{
        DigestKind, ManifestFile, ManifestReceipt, manifest_sha256, verify_file, write_receipt,
    },
};

/// Dépôt Hugging Face des modèles VAD GGML publiés par le projet whisper.cpp.
pub const WHISPER_CPP_VAD_REPOSITORY: &str = "ggml-org/whisper-vad";
/// Révision immuable du dépôt ; jamais `main`.
pub const WHISPER_CPP_VAD_REVISION: &str = "9ffd54a1e1ee413ddf265af9913beaf518d1639b";
/// Fichier GGML de Silero VAD v6.2.0 (licence MIT).
pub const WHISPER_CPP_VAD_FILE: &str = "ggml-silero-v6.2.0.bin";
const WHISPER_CPP_VAD_SIZE_BYTES: u64 = 885_098;
const WHISPER_CPP_VAD_SHA256: &str =
    "2aa269b785eeb53a82983a20501ddf7c1d9c48e33ab63a41391ac6c9f7fb6987";
/// Segment du magasin propre au modèle VAD, à côté des IDs logiques Whisper.
const VAD_ARTIFACT: &str = "silero-vad";

/// Résultat de l'installation ou de la vérification du modèle VAD.
#[derive(Debug, Clone, Serialize)]
pub struct VadModelReport {
    pub repository: &'static str,
    pub revision: &'static str,
    pub path: PathBuf,
    pub size_bytes: u64,
    pub sha256: &'static str,
    /// `downloaded` ou `already_installed`.
    pub status: &'static str,
}

fn manifest_file() -> ManifestFile {
    ManifestFile {
        name: WHISPER_CPP_VAD_FILE.to_owned(),
        size: WHISPER_CPP_VAD_SIZE_BYTES,
        digest: WHISPER_CPP_VAD_SHA256.to_owned(),
        digest_kind: DigestKind::LfsSha256,
    }
}

fn vad_directory(models_root: &Path) -> PathBuf {
    models_root
        .join(AsrEngineId::WhisperCpp.as_str())
        .join(VAD_ARTIFACT)
        .join(WHISPER_CPP_VAD_REVISION)
}

/// Chemin attendu du modèle VAD de whisper.cpp. Calcul pur, sans accès disque.
#[must_use]
pub fn whisper_cpp_vad_model_path(models_root: &Path) -> PathBuf {
    vad_directory(models_root).join(WHISPER_CPP_VAD_FILE)
}

/// Vérifie le modèle VAD installé (répertoires réels, fichier régulier, taille
/// et SHA-256 épinglés) et retourne son chemin. L'erreur indique la commande
/// d'installation.
pub fn verify_whisper_cpp_vad_model(models_root: &Path) -> CoreResult<PathBuf> {
    let path = whisper_cpp_vad_model_path(models_root);
    validate_cache_directory(models_root, &vad_directory(models_root))
        .and_then(|()| verify_file(&path, &manifest_file()))
        .map_err(|error| {
            CoreError::Conflict(format!(
                "modèle VAD de whisper.cpp absent ou invalide ({error}) ; installe-le avec \
                 `nemo config asr local model download <modèle> --engine whisper.cpp`"
            ))
        })?;
    Ok(path)
}

/// Installe le modèle VAD s'il manque : téléchargement épinglé et vérifié, puis
/// publication atomique. Un modèle déjà présent est seulement revérifié.
pub fn download_whisper_cpp_vad_model_with_progress(
    models_root: &Path,
    progress: &mut ProgressCallback<'_>,
) -> CoreResult<VadModelReport> {
    let _activity = nemo_shutdown::activity("téléchargement du modèle VAD de whisper.cpp");
    set_private_directory_permissions(models_root)?;
    if path_exists_no_follow(&vad_directory(models_root))? {
        let path = verify_whisper_cpp_vad_model(models_root)?;
        progress(ExecutionProgress::informational(
            "Modèle VAD de whisper.cpp déjà installé ; intégrité confirmée",
        ));
        return Ok(report(path, "already_installed"));
    }

    let (store, key) = vad_store(models_root)?;
    ensure_directory_tree(models_root, &models_root.join(AsrEngineId::WhisperCpp.as_str()))?;
    let lock = store.lock(&key).map_err(deps_error)?;
    let downloads = store.downloads(&lock).map_err(deps_error)?.join(WHISPER_CPP_VAD_REVISION);
    ensure_directory_tree(models_root, &downloads)?;

    let http = http_client()?;
    let expected = manifest_file();
    let context = DownloadContext {
        http: &http,
        repository: WHISPER_CPP_VAD_REPOSITORY,
        revision: WHISPER_CPP_VAD_REVISION,
        engine: AsrEngineId::WhisperCpp.as_str(),
        model: VAD_ARTIFACT,
        total_size: WHISPER_CPP_VAD_SIZE_BYTES,
    };
    download_one(&context, &expected, &downloads.join(WHISPER_CPP_VAD_FILE), 0, progress)?;

    let files = vec![expected];
    let manifest_digest = manifest_sha256(&files);
    let receipt = ManifestReceipt {
        schema_version: MANIFEST_SCHEMA_VERSION,
        engine: AsrEngineId::WhisperCpp.as_str().to_owned(),
        model: VAD_ARTIFACT.to_owned(),
        repository: WHISPER_CPP_VAD_REPOSITORY.to_owned(),
        revision: WHISPER_CPP_VAD_REVISION.to_owned(),
        total_size_bytes: WHISPER_CPP_VAD_SIZE_BYTES,
        manifest_sha256: manifest_digest.clone(),
        files,
    };
    // Reçu puis publication atomique : la fin de l'installation n'est pas coupée.
    let _publishing = nemo_shutdown::protect("installation du modèle VAD de whisper.cpp");
    let staging = store.staging(&lock).map_err(deps_error)?;
    let staged = staging.path().join(WHISPER_CPP_VAD_FILE);
    fs::rename(downloads.join(WHISPER_CPP_VAD_FILE), &staged)
        .map_err(|error| model_error(format!("préparation de {WHISPER_CPP_VAD_FILE} : {error}")))?;
    write_receipt(staging.path(), &receipt)?;
    verify_file(&staged, &receipt.files[0])?;
    if path_exists_no_follow(&vad_directory(models_root))? {
        return Err(model_error(
            "le modèle VAD de whisper.cpp a été installé pendant le téléchargement",
        ));
    }
    let target =
        Target::current().map_or_else(|_| "unknown".to_owned(), |target| target.to_string());
    let source =
        hugging_face_source(WHISPER_CPP_VAD_REPOSITORY, WHISPER_CPP_VAD_REVISION, &manifest_digest);
    store
        .publish(
            &lock,
            staging,
            WHISPER_CPP_VAD_REVISION,
            &target,
            source,
            Some(WHISPER_CPP_VAD_FILE),
        )
        .map_err(|error| {
            CoreError::Persistence(format!("publication du modèle VAD de whisper.cpp : {error}"))
        })?;
    store.prune(&lock).map_err(deps_error)?;
    let _ = fs::remove_dir_all(&downloads);

    let path = verify_whisper_cpp_vad_model(models_root)?;
    progress(ExecutionProgress::informational(
        "Modèle VAD de whisper.cpp téléchargé, empreinte vérifiée et installé",
    ));
    Ok(report(path, "downloaded"))
}

fn vad_store(models_root: &Path) -> CoreResult<(ResourceStore, ResourceKey)> {
    let (Some(store_root), Some(prefix)) =
        (models_root.parent(), models_root.file_name().and_then(|name| name.to_str()))
    else {
        return Err(model_error("racine des modèles ASR invalide"));
    };
    let key =
        ResourceKey::new(&format!("{prefix}/{}/{VAD_ARTIFACT}", AsrEngineId::WhisperCpp.as_str()))
            .map_err(deps_error)?;
    Ok((ResourceStore::new(store_root), key))
}

fn report(path: PathBuf, status: &'static str) -> VadModelReport {
    VadModelReport {
        repository: WHISPER_CPP_VAD_REPOSITORY,
        revision: WHISPER_CPP_VAD_REVISION,
        path,
        size_bytes: WHISPER_CPP_VAD_SIZE_BYTES,
        sha256: WHISPER_CPP_VAD_SHA256,
        status,
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::{
        WHISPER_CPP_VAD_FILE, WHISPER_CPP_VAD_REVISION, verify_whisper_cpp_vad_model,
        whisper_cpp_vad_model_path,
    };

    #[test]
    fn the_vad_model_lives_beside_the_whisper_cpp_models_under_its_pinned_revision() {
        let root = std::path::Path::new("/data/resources/asr-models");
        assert_eq!(
            whisper_cpp_vad_model_path(root),
            root.join("whisper.cpp")
                .join("silero-vad")
                .join(WHISPER_CPP_VAD_REVISION)
                .join(WHISPER_CPP_VAD_FILE)
        );
    }

    #[test]
    fn a_missing_or_altered_vad_model_is_refused_with_the_install_command()
    -> Result<(), Box<dyn std::error::Error>> {
        let root = tempfile::tempdir()?;
        let missing = verify_whisper_cpp_vad_model(root.path())
            .err()
            .ok_or("un modèle absent doit être refusé")?;
        assert!(missing.to_string().contains("--engine whisper.cpp"));

        let path = whisper_cpp_vad_model_path(root.path());
        fs::create_dir_all(path.parent().ok_or("parent")?)?;
        fs::write(&path, b"not a silero model")?;
        assert!(verify_whisper_cpp_vad_model(root.path()).is_err());
        Ok(())
    }
}
