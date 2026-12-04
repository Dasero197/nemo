//! Catalogue logique et résolution locale des artefacts ASR.
//!
//! Le catalogue décrit les deux représentations physiques sans les confondre :
//! répertoire CTranslate2 pour faster-whisper et fichier GGML pour whisper.cpp.
//! Les entrées restent en lecture seule tant qu'une révision immuable, les tailles
//! et les empreintes exhaustives de tous les fichiers ne sont pas qualifiées.

use std::{fs, path::Path};

use serde::Serialize;

use nemo_core::{
    AsrEngineId, AsrModelId, CoreError, CoreResult, ModelArtifactFormat, ResolvedModelArtifact,
};

const CT2_REQUIRED_FILES: &[&str] = &["config.json", "model.bin"];
const NO_REQUIRED_CHILD_FILES: &[&str] = &[];

/// État de qualification du manifeste d'un artefact.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ArtifactQualification {
    /// Référence candidate seulement ; révision, taille et empreintes restent à qualifier.
    CataloguedOnly,
    /// Révision immuable, tailles, checksums exhaustifs et tests de compatibilité qualifiés.
    DownloadReady,
}

/// Métadonnées d'un artefact propre à un moteur pour un ID logique donné.
///
/// `repository_url` est un lien informatif, pas une URL de téléchargement. Aucune
/// résolution de branche `main` ou de tag mutable n'est faite par ce catalogue.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct ModelArtifactDescriptor {
    pub engine: AsrEngineId,
    pub model: AsrModelId,
    pub format: ModelArtifactFormat,
    pub language_family: &'static str,
    pub repository: Option<&'static str>,
    pub repository_url: Option<&'static str>,
    pub revision: Option<&'static str>,
    /// SHA-256 d'un manifeste contrôlé couvrant chacun des fichiers de l'artefact.
    pub manifest_sha256: Option<&'static str>,
    /// Taille totale qualifiée lorsque la source fournit une valeur stable.
    pub expected_size_bytes: Option<u64>,
    /// Fichiers nécessaires sous le chemin résolu (le GGML lui-même est `artifact_name`).
    pub required_files: &'static [&'static str],
    pub artifact_name: &'static str,
    /// Quantification des poids embarqués, distincte du `compute_type` à l'inférence.
    pub quantization: &'static str,
    pub license: &'static str,
    pub minimum_engine_version: Option<&'static str>,
    pub qualification: ArtifactQualification,
}

impl ModelArtifactDescriptor {
    /// Construit le chemin sous la racine dédiée `<cache>/models/asr`.
    ///
    /// Les fichiers GGML non encore épinglés utilisent le sous-dossier `unqualified` ;
    /// les répertoires CTranslate2 utilisent le nom de source comme variante provisoire.
    #[must_use]
    pub fn resolve_path(self, asr_cache_root: &Path) -> ResolvedModelArtifact {
        let variant = self.revision.unwrap_or("unqualified");
        match self.format {
            ModelArtifactFormat::Ctranslate2Directory => ResolvedModelArtifact::Directory {
                path: asr_cache_root
                    .join(self.engine.as_str())
                    .join(self.model.as_str())
                    .join(self.revision.unwrap_or(self.artifact_name)),
                format: self.format,
            },
            ModelArtifactFormat::GgmlFile => ResolvedModelArtifact::File {
                path: asr_cache_root
                    .join(self.engine.as_str())
                    .join(self.model.as_str())
                    .join(variant)
                    .join(self.artifact_name),
                format: self.format,
            },
        }
    }

    /// Valide la structure locale minimale sans prétendre vérifier la provenance.
    ///
    /// Cette méthode ne remplace pas `verify` cryptographique : la présence de fichiers
    /// réguliers ne prouve ni leur origine, ni leur intégrité.
    pub fn validate_local_structure(self, asr_cache_root: &Path) -> CoreResult<()> {
        let resolved = self.resolve_path(asr_cache_root);
        match resolved {
            ResolvedModelArtifact::File { path, .. }
            | ResolvedModelArtifact::Directory { path, .. } => self.validate_path(&path),
        }
    }

    /// Valide un chemin fourni explicitement par l'utilisateur contre le format du moteur.
    ///
    /// Cette variante ne suppose pas le layout du cache et n'autorise aucun lien symbolique
    /// sur la racine ou les fichiers requis. Elle ne télécharge ni ne modifie l'artefact.
    pub fn validate_path(self, path: &Path) -> CoreResult<()> {
        match self.format {
            ModelArtifactFormat::GgmlFile => validate_regular_nonempty_file(path, "artefact GGML"),
            ModelArtifactFormat::Ctranslate2Directory => {
                let metadata = fs::symlink_metadata(path).map_err(|error| {
                    model_error(format!(
                        "répertoire CTranslate2 absent ou inaccessible {} : {error}",
                        path.display()
                    ))
                })?;
                if !metadata.is_dir() || metadata.file_type().is_symlink() {
                    return Err(model_error(format!(
                        "le modèle CTranslate2 doit être un répertoire réel, non symbolique : {}",
                        path.display()
                    )));
                }
                for required in self.required_files {
                    validate_regular_nonempty_file(&path.join(required), required)?;
                }
                Ok(())
            }
        }
    }

    /// Refuse explicitement tout téléchargement sans manifeste complètement qualifié.
    pub fn require_download_ready(self) -> CoreResult<()> {
        let file_manifest_complete = match self.format {
            ModelArtifactFormat::Ctranslate2Directory => !self.required_files.is_empty(),
            ModelArtifactFormat::GgmlFile => true,
        };
        let complete = self.qualification == ArtifactQualification::DownloadReady
            && self.repository_url.is_some()
            && self.revision.is_some_and(|revision| !revision.trim().is_empty())
            && self.manifest_sha256.is_some_and(is_sha256)
            && self.expected_size_bytes.is_some_and(|size| size > 0)
            && file_manifest_complete;
        if complete {
            Ok(())
        } else {
            Err(model_error(format!(
                "l'artefact {} / {} est catalogué mais pas qualifié pour le téléchargement ; révision immuable, taille et SHA-256 exhaustif requis",
                self.engine, self.model
            )))
        }
    }
}

const fn ctranslate2(
    model: AsrModelId,
    repository: Option<&'static str>,
    repository_url: Option<&'static str>,
    name: &'static str,
) -> ModelArtifactDescriptor {
    ModelArtifactDescriptor {
        engine: AsrEngineId::FasterWhisper,
        model,
        format: ModelArtifactFormat::Ctranslate2Directory,
        language_family: "multilingual",
        repository,
        repository_url,
        revision: None,
        manifest_sha256: None,
        expected_size_bytes: None,
        required_files: CT2_REQUIRED_FILES,
        artifact_name: name,
        quantization: "float16-weights",
        license: "MIT",
        minimum_engine_version: None,
        qualification: ArtifactQualification::CataloguedOnly,
    }
}

const fn ggml(model: AsrModelId, filename: &'static str, quantization: &'static str) -> ModelArtifactDescriptor {
    ModelArtifactDescriptor {
        engine: AsrEngineId::WhisperCpp,
        model,
        format: ModelArtifactFormat::GgmlFile,
        language_family: "multilingual",
        repository: Some("ggerganov/whisper.cpp"),
        repository_url: Some("https://huggingface.co/ggerganov/whisper.cpp"),
        revision: None,
        manifest_sha256: None,
        expected_size_bytes: None,
        required_files: NO_REQUIRED_CHILD_FILES,
        artifact_name: filename,
        quantization,
        license: "MIT",
        minimum_engine_version: None,
        qualification: ArtifactQualification::CataloguedOnly,
    }
}

/// Catalogue initial des six IDs logiques pour les deux familles d'artefacts.
pub const MODEL_ARTIFACTS: [ModelArtifactDescriptor; 12] = [
    ctranslate2(
        AsrModelId::Tiny,
        Some("Systran/faster-whisper-tiny"),
        Some("https://huggingface.co/Systran/faster-whisper-tiny"),
        "faster-whisper-tiny",
    ),
    ctranslate2(
        AsrModelId::Base,
        Some("Systran/faster-whisper-base"),
        Some("https://huggingface.co/Systran/faster-whisper-base"),
        "faster-whisper-base",
    ),
    ctranslate2(
        AsrModelId::Small,
        Some("Systran/faster-whisper-small"),
        Some("https://huggingface.co/Systran/faster-whisper-small"),
        "faster-whisper-small",
    ),
    ctranslate2(
        AsrModelId::Medium,
        Some("Systran/faster-whisper-medium"),
        Some("https://huggingface.co/Systran/faster-whisper-medium"),
        "faster-whisper-medium",
    ),
    ctranslate2(
        AsrModelId::LargeV3,
        Some("Systran/faster-whisper-large-v3"),
        Some("https://huggingface.co/Systran/faster-whisper-large-v3"),
        "faster-whisper-large-v3",
    ),
    // Aucun repository Turbo CTranslate2 n'est activé sans qualification explicite.
    ctranslate2(AsrModelId::LargeV3Turbo, None, None, "faster-whisper-large-v3-turbo"),
    ggml(AsrModelId::Tiny, "ggml-tiny-q5_1.bin", "Q5_1"),
    ggml(AsrModelId::Base, "ggml-base-q5_1.bin", "Q5_1"),
    ggml(AsrModelId::Small, "ggml-small-q5_1.bin", "Q5_1"),
    ggml(AsrModelId::Medium, "ggml-medium-q5_0.bin", "Q5_0"),
    ggml(AsrModelId::LargeV3, "ggml-large-v3-q5_0.bin", "Q5_0"),
    ggml(AsrModelId::LargeV3Turbo, "ggml-large-v3-turbo-q5_0.bin", "Q5_0"),
];

/// Renvoie le descriptor exact ; aucun fallback de moteur n'est effectué.
#[must_use]
pub fn artifact_for(engine: AsrEngineId, model: AsrModelId) -> Option<ModelArtifactDescriptor> {
    MODEL_ARTIFACTS.iter().copied().find(|artifact| artifact.engine == engine && artifact.model == model)
}

/// Liste stable des modèles logiques, indépendamment des formats supportés.
#[must_use]
pub const fn logical_models() -> [AsrModelId; 6] {
    AsrModelId::ALL
}

fn validate_regular_nonempty_file(path: &Path, label: &str) -> CoreResult<()> {
    let metadata = fs::symlink_metadata(path).map_err(|error| {
        model_error(format!("fichier {label} absent ou inaccessible {} : {error}", path.display()))
    })?;
    if !metadata.is_file() || metadata.file_type().is_symlink() || metadata.len() == 0 {
        return Err(model_error(format!(
            "le fichier {label} doit être régulier, non symbolique et non vide : {}",
            path.display()
        )));
    }
    Ok(())
}

fn is_sha256(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn model_error(message: impl Into<String>) -> CoreError {
    CoreError::Conflict(message.into())
}

#[cfg(test)]
mod tests {
    use std::fs;

    use nemo_core::{AsrEngineId, AsrModelId, ModelArtifactFormat, ResolvedModelArtifact};

    use super::{ArtifactQualification, MODEL_ARTIFACTS, artifact_for, logical_models};

    #[test]
    fn catalog_contains_six_logical_models_and_twelve_engine_artifacts() {
        assert_eq!(logical_models().len(), 6);
        assert_eq!(MODEL_ARTIFACTS.len(), 12);
        assert!(artifact_for(AsrEngineId::FasterWhisper, AsrModelId::Small).is_some_and(|item| {
            item.format == ModelArtifactFormat::Ctranslate2Directory
        }));
        assert!(artifact_for(AsrEngineId::WhisperCpp, AsrModelId::Small).is_some_and(|item| {
            item.format == ModelArtifactFormat::GgmlFile && item.quantization == "Q5_1"
        }));
    }

    #[test]
    fn no_artifact_is_downloadable_without_a_pinned_complete_manifest() {
        assert!(MODEL_ARTIFACTS.iter().all(|item| item.qualification == ArtifactQualification::CataloguedOnly));
        for item in MODEL_ARTIFACTS {
            assert!(item.require_download_ready().is_err());
        }
    }

    #[test]
    fn local_ct2_structure_requires_regular_config_and_weights() -> Result<(), Box<dyn std::error::Error>> {
        let temp = tempfile::tempdir()?;
        let descriptor = artifact_for(AsrEngineId::FasterWhisper, AsrModelId::Small)
            .ok_or("descriptor small/faster-whisper absent")?;
        let ResolvedModelArtifact::Directory { path, .. } = descriptor.resolve_path(temp.path()) else {
            return Err("format CTranslate2 attendu".into());
        };
        fs::create_dir_all(&path)?;
        fs::write(path.join("config.json"), b"{}")?;
        fs::write(path.join("model.bin"), b"weights")?;
        assert!(descriptor.validate_local_structure(temp.path()).is_ok());
        fs::remove_file(path.join("model.bin"))?;
        assert!(descriptor.validate_local_structure(temp.path()).is_err());
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn local_ggml_validation_rejects_symlinks() -> Result<(), Box<dyn std::error::Error>> {
        use std::os::unix::fs::symlink;
        let temp = tempfile::tempdir()?;
        let descriptor = artifact_for(AsrEngineId::WhisperCpp, AsrModelId::Small)
            .ok_or("descriptor small/whisper.cpp absent")?;
        let ResolvedModelArtifact::File { path, .. } = descriptor.resolve_path(temp.path()) else {
            return Err("format GGML attendu".into());
        };
        fs::create_dir_all(path.parent().ok_or("parent absent")?)?;
        let real = temp.path().join("model.bin");
        fs::write(&real, b"weights")?;
        symlink(&real, &path)?;
        assert!(descriptor.validate_local_structure(temp.path()).is_err());
        Ok(())
    }
}
