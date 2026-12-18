//! Ce que Nemo sait de l'intégrité d'un modèle installé, et son enregistrement
//! après une vérification complète.

use std::path::Path;

use nemo_core::{CoreResult, ModelArtifactFormat};
use nemo_deps::Target;

use crate::{
    ModelArtifactDescriptor,
    model_download::{
        MANIFEST_SCHEMA_VERSION, deps_error, hugging_face_source, model_error, model_store,
    },
    model_fs::target_directory,
    model_manifest::{ManifestReceipt, ResolvedManifest, write_receipt},
};

/// État d'un modèle installé, lu sans réseau et sans recalculer d'empreinte.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstalledModelState {
    /// Chaque fichier a été vérifié contre le manifeste de la révision épinglée
    /// (au téléchargement ou par `verify`), et il est toujours présent à la
    /// taille enregistrée.
    Verified { revision: String, manifest_sha256: Option<String> },
    /// Vérifié, mais un fichier manque ou a changé de taille depuis.
    Altered { problems: Vec<String> },
    /// Complet, mais jamais vérifié par Nemo (copie manuelle, ancien cache).
    Unverified,
    /// Absent ou incomplet.
    Missing { reason: String },
}

/// Lit l'état du modèle : reçu du magasin, présence et taille de ses fichiers.
/// Lecture seule et rapide ; `verify_model` reste le contrôle complet.
pub fn inspect_installed_model(
    descriptor: ModelArtifactDescriptor,
    models_root: &Path,
) -> CoreResult<InstalledModelState> {
    // Sans révision épinglée, rien ne peut avoir été vérifié : seule compte la
    // structure locale.
    let Some(revision) = descriptor.revision else {
        return Ok(structural_state(descriptor, models_root));
    };
    let (store, key) = model_store(descriptor, models_root)?;
    match store.current(&key) {
        Err(error) => {
            return Ok(InstalledModelState::Altered { problems: vec![error.to_string()] });
        }
        Ok(Some(installed)) if installed.version == revision => {
            let mut problems = store
                .check(&key)
                .map_err(deps_error)?
                .map(|report| report.problems)
                .unwrap_or_default();
            if let Err(error) = descriptor.validate_local_structure(models_root) {
                problems.push(error.to_string());
            }
            if !problems.is_empty() {
                return Ok(InstalledModelState::Altered { problems });
            }
            let manifest_sha256 = installed
                .receipt
                .source
                .digest
                .as_deref()
                .and_then(|digest| digest.strip_prefix("sha256:"))
                .map(str::to_owned);
            return Ok(InstalledModelState::Verified {
                revision: installed.version,
                manifest_sha256,
            });
        }
        // Sans reçu, ou avec le reçu d'une autre révision : seul compte le
        // dossier de la révision épinglée.
        Ok(_) => {}
    }
    Ok(structural_state(descriptor, models_root))
}

/// État d'un modèle que Nemo n'a pas enregistré : complet ou absent.
fn structural_state(
    descriptor: ModelArtifactDescriptor,
    models_root: &Path,
) -> InstalledModelState {
    match descriptor.validate_local_structure(models_root) {
        Ok(()) => InstalledModelState::Unverified,
        Err(error) => InstalledModelState::Missing { reason: error.to_string() },
    }
}

/// Enregistre dans le magasin un modèle que l'appelant vient de vérifier en
/// entier contre `manifest` et qui n'y figurait pas encore (copie manuelle,
/// ancien cache) : il est ensuite reconnu comme vérifié. Les fichiers du modèle
/// ne sont ni déplacés ni modifiés ; seuls ses reçus sont ajoutés. Renvoie
/// `false` quand il n'y a rien à enregistrer.
pub(crate) fn record_verified_model(
    descriptor: ModelArtifactDescriptor,
    cache_root: &Path,
    manifest: &ResolvedManifest,
) -> CoreResult<bool> {
    let revision = descriptor.revision.ok_or_else(|| model_error("révision du modèle absente"))?;
    let repository = descriptor.repository.ok_or_else(|| model_error("dépôt du modèle absent"))?;
    let (store, key) = model_store(descriptor, cache_root)?;
    if store.current(&key).map_err(deps_error)?.is_some() {
        return Ok(false);
    }
    let lock = store.lock(&key).map_err(deps_error)?;
    // Un autre `verify`, sous le même verrou partagé du modèle, a pu
    // l'enregistrer entre-temps.
    if store.current(&key).map_err(deps_error)?.is_some() {
        return Ok(false);
    }
    let directory = target_directory(descriptor, cache_root)?;
    // Seul le dossier de la révision, à sa place dans le magasin, est enregistré.
    if directory != lock.directory().join(revision) {
        return Ok(false);
    }
    let _recording = nemo_shutdown::protect("enregistrement du modèle ASR");
    write_receipt(
        &directory,
        &ManifestReceipt {
            schema_version: MANIFEST_SCHEMA_VERSION,
            engine: descriptor.engine.as_str().to_owned(),
            model: descriptor.model.as_str().to_owned(),
            repository: repository.to_owned(),
            revision: revision.to_owned(),
            total_size_bytes: manifest.total_size_bytes,
            manifest_sha256: manifest.sha256.clone(),
            files: manifest.files.clone(),
        },
    )?;
    let entry_point = match descriptor.format {
        ModelArtifactFormat::Ctranslate2Directory => None,
        ModelArtifactFormat::GgmlFile => Some(descriptor.artifact_name),
    };
    let target =
        Target::current().map_or_else(|_| "unknown".to_owned(), |target| target.to_string());
    store
        .record_in_place(
            &lock,
            revision,
            &target,
            hugging_face_source(repository, revision, &manifest.sha256),
            entry_point,
        )
        .map_err(deps_error)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use nemo_core::{AsrEngineId, AsrModelId};

    use super::*;
    use crate::{
        artifact_for,
        model_manifest::{DigestKind, ManifestFile},
    };

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn descriptor(engine: AsrEngineId) -> Result<ModelArtifactDescriptor, &'static str> {
        artifact_for(engine, AsrModelId::Tiny).ok_or("modèle absent du catalogue")
    }

    /// Place les fichiers exigés par le descripteur et renvoie leur manifeste.
    fn install_files(
        descriptor: ModelArtifactDescriptor,
        models_root: &Path,
    ) -> Result<ResolvedManifest, Box<dyn std::error::Error>> {
        let directory = target_directory(descriptor, models_root)?;
        fs::create_dir_all(&directory)?;
        let names: Vec<&str> = match descriptor.format {
            ModelArtifactFormat::Ctranslate2Directory => descriptor.required_files.to_vec(),
            ModelArtifactFormat::GgmlFile => vec![descriptor.artifact_name],
        };
        let mut files = Vec::new();
        for name in names {
            fs::write(directory.join(name), name.as_bytes())?;
            files.push(ManifestFile {
                name: name.to_owned(),
                size: name.len() as u64,
                digest: String::new(),
                digest_kind: DigestKind::LfsSha256,
            });
        }
        let total_size_bytes = files.iter().map(|file| file.size).sum();
        Ok(ResolvedManifest { files, total_size_bytes, sha256: "ab".repeat(32) })
    }

    #[test]
    fn a_complete_model_without_receipt_is_unverified_until_recorded() -> TestResult {
        let directory = tempfile::tempdir()?;
        let root = directory.path().join("resources").join("asr-models");
        let descriptor = descriptor(AsrEngineId::FasterWhisper)?;
        assert!(matches!(
            inspect_installed_model(descriptor, &root)?,
            InstalledModelState::Missing { .. }
        ));

        let manifest = install_files(descriptor, &root)?;
        assert_eq!(inspect_installed_model(descriptor, &root)?, InstalledModelState::Unverified);

        assert!(record_verified_model(descriptor, &root, &manifest)?);
        assert_eq!(
            inspect_installed_model(descriptor, &root)?,
            InstalledModelState::Verified {
                revision: descriptor.revision.unwrap_or_default().to_owned(),
                manifest_sha256: Some("ab".repeat(32)),
            }
        );
        // Déjà enregistré : rien à refaire.
        assert!(!record_verified_model(descriptor, &root, &manifest)?);
        Ok(())
    }

    #[test]
    fn a_recorded_model_whose_files_change_size_or_vanish_is_altered() -> TestResult {
        let directory = tempfile::tempdir()?;
        let root = directory.path().join("resources").join("asr-models");
        let descriptor = descriptor(AsrEngineId::FasterWhisper)?;
        let manifest = install_files(descriptor, &root)?;
        record_verified_model(descriptor, &root, &manifest)?;
        let model_directory = target_directory(descriptor, &root)?;

        fs::write(model_directory.join("model.bin"), b"tronque")?;
        assert!(matches!(
            inspect_installed_model(descriptor, &root)?,
            InstalledModelState::Altered { problems } if problems.len() == 1
        ));
        fs::remove_file(model_directory.join("model.bin"))?;
        assert!(matches!(
            inspect_installed_model(descriptor, &root)?,
            InstalledModelState::Altered { .. }
        ));
        Ok(())
    }

    #[test]
    fn a_ggml_file_is_recorded_with_its_entry_point() -> TestResult {
        let directory = tempfile::tempdir()?;
        let root = directory.path().join("resources").join("asr-models");
        let descriptor = descriptor(AsrEngineId::WhisperCpp)?;
        let manifest = install_files(descriptor, &root)?;
        assert!(record_verified_model(descriptor, &root, &manifest)?);
        assert!(matches!(
            inspect_installed_model(descriptor, &root)?,
            InstalledModelState::Verified { .. }
        ));
        let receipt = target_directory(descriptor, &root)?.join(".nemo-model-manifest.json");
        assert!(receipt.is_file(), "le manifeste du modèle est écrit comme au téléchargement");
        Ok(())
    }
}
