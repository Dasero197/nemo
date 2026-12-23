//! Catalogue logique et résolution locale des artefacts ASR.
//!
//! Le catalogue décrit les deux représentations physiques sans les confondre :
//! répertoire CTranslate2 pour faster-whisper et fichier GGML pour whisper.cpp.
//! Les artefacts sont épinglés à des révisions Hugging Face immuables. Le catalogue
//! décrit les fichiers attendus ; leurs tailles et empreintes sont résolues depuis
//! l'arbre de cette révision, puis vérifiées avant publication atomique.

use nemo_fs::ReadablePath;
use std::{fs, path::Path};

use serde::Serialize;

use nemo_core::{
    AsrEngineId, AsrModelId, CoreError, CoreResult, ModelArtifactFormat, ResolvedModelArtifact,
};

const CT2_REQUIRED_FILES: &[&str] =
    &["config.json", "model.bin", "tokenizer.json", "vocabulary.txt"];
const CT2_LARGE_V3_REQUIRED_FILES: &[&str] =
    &["config.json", "model.bin", "preprocessor_config.json", "tokenizer.json", "vocabulary.json"];
const NO_REQUIRED_CHILD_FILES: &[&str] = &[];
const WHISPER_CPP_REVISION: &str = "5359861c739e955e79d9a303bcbc70fb988958b1";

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
    /// SHA-256 optionnel d'un manifeste statique. Les métadonnées upstream sont
    /// résolues depuis l'arbre de la révision immuable au moment du téléchargement.
    pub manifest_sha256: Option<&'static str>,
    /// Taille totale optionnelle, si elle est fixée dans un manifeste embarqué.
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
    /// Construit le chemin sous la racine des modèles (`resources/asr-models`).
    ///
    /// Les deux formats sont placés sous un sous-dossier portant la révision immuable
    /// afin qu'une mise à jour upstream ne remplace jamais un modèle déjà installé.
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

    /// Valide la structure locale minimale. L'intégrité cryptographique complète
    /// est assurée par `nemo deps asr-models verify`, qui compare les fichiers
    /// à la révision upstream épinglée.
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
                        path.readable()
                    ))
                })?;
                if !metadata.is_dir() || metadata.file_type().is_symlink() {
                    return Err(model_error(format!(
                        "le modèle CTranslate2 doit être un répertoire réel, non symbolique : {}",
                        path.readable()
                    )));
                }
                for required in self.required_files {
                    validate_regular_nonempty_file(&path.join(required), required)?;
                }
                Ok(())
            }
        }
    }

    /// Refuse explicitement tout téléchargement sans source et révision immuables.
    /// La liste et les empreintes de fichiers viennent ensuite de l'API de cette révision.
    pub fn require_download_ready(self) -> CoreResult<()> {
        let file_manifest_complete = match self.format {
            ModelArtifactFormat::Ctranslate2Directory => {
                self.required_files.contains(&"config.json")
                    && self.required_files.contains(&"model.bin")
                    && self.required_files.contains(&"tokenizer.json")
                    && self
                        .required_files
                        .iter()
                        .all(|name| !name.contains('/') && !name.contains('\\'))
            }
            ModelArtifactFormat::GgmlFile => {
                self.artifact_name.starts_with("ggml-") && self.artifact_name.ends_with(".bin")
            }
        };
        let complete = self.qualification == ArtifactQualification::DownloadReady
            && self.repository.is_some()
            && self.repository_url.is_some()
            && self.revision.is_some_and(is_pinned_revision)
            && self.manifest_sha256.is_none_or(is_sha256)
            && self.expected_size_bytes.is_none_or(|size| size > 0)
            && file_manifest_complete;
        if complete {
            Ok(())
        } else {
            Err(model_error(format!(
                "l'artefact {} / {} n'a pas de source et de révision Hugging Face immuables qualifiées",
                self.engine, self.model
            )))
        }
    }
}

const fn ctranslate2(
    model: AsrModelId,
    repository: Option<&'static str>,
    repository_url: Option<&'static str>,
    revision: Option<&'static str>,
    name: &'static str,
    required_files: &'static [&'static str],
) -> ModelArtifactDescriptor {
    ModelArtifactDescriptor {
        engine: AsrEngineId::FasterWhisper,
        model,
        format: ModelArtifactFormat::Ctranslate2Directory,
        language_family: "multilingual",
        repository,
        repository_url,
        revision,
        manifest_sha256: None,
        expected_size_bytes: None,
        required_files,
        artifact_name: name,
        quantization: "float16-weights",
        license: "MIT",
        minimum_engine_version: None,
        qualification: if repository.is_some() && revision.is_some() {
            ArtifactQualification::DownloadReady
        } else {
            ArtifactQualification::CataloguedOnly
        },
    }
}

const fn ggml(
    model: AsrModelId,
    filename: &'static str,
    quantization: &'static str,
) -> ModelArtifactDescriptor {
    ModelArtifactDescriptor {
        engine: AsrEngineId::WhisperCpp,
        model,
        format: ModelArtifactFormat::GgmlFile,
        language_family: "multilingual",
        repository: Some("ggerganov/whisper.cpp"),
        repository_url: Some("https://huggingface.co/ggerganov/whisper.cpp"),
        revision: Some(WHISPER_CPP_REVISION),
        manifest_sha256: None,
        expected_size_bytes: None,
        required_files: NO_REQUIRED_CHILD_FILES,
        artifact_name: filename,
        quantization,
        license: "MIT",
        minimum_engine_version: None,
        qualification: ArtifactQualification::DownloadReady,
    }
}

fn is_pinned_revision(value: &str) -> bool {
    value.len() == 40 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// Catalogue de cinq IDs logiques pour les deux familles d'artefacts.
pub const MODEL_ARTIFACTS: [ModelArtifactDescriptor; 10] = [
    ctranslate2(
        AsrModelId::Tiny,
        Some("Systran/faster-whisper-tiny"),
        Some("https://huggingface.co/Systran/faster-whisper-tiny"),
        Some("d90ca5fe260221311c53c58e660288d3deb8d356"),
        "faster-whisper-tiny",
        CT2_REQUIRED_FILES,
    ),
    ctranslate2(
        AsrModelId::Base,
        Some("Systran/faster-whisper-base"),
        Some("https://huggingface.co/Systran/faster-whisper-base"),
        Some("ebe41f70d5b6dfa9166e2c581c45c9c0cfc57b66"),
        "faster-whisper-base",
        CT2_REQUIRED_FILES,
    ),
    ctranslate2(
        AsrModelId::Small,
        Some("Systran/faster-whisper-small"),
        Some("https://huggingface.co/Systran/faster-whisper-small"),
        Some("536b0662742c02347bc0e980a01041f333bce120"),
        "faster-whisper-small",
        CT2_REQUIRED_FILES,
    ),
    ctranslate2(
        AsrModelId::Medium,
        Some("Systran/faster-whisper-medium"),
        Some("https://huggingface.co/Systran/faster-whisper-medium"),
        Some("08e178d48790749d25932bbc082711ddcfdfbc4f"),
        "faster-whisper-medium",
        CT2_REQUIRED_FILES,
    ),
    ctranslate2(
        AsrModelId::LargeV3,
        Some("Systran/faster-whisper-large-v3"),
        Some("https://huggingface.co/Systran/faster-whisper-large-v3"),
        Some("edaa852ec7e145841d8ffdb056a99866b5f0a478"),
        "faster-whisper-large-v3",
        CT2_LARGE_V3_REQUIRED_FILES,
    ),
    ggml(AsrModelId::Tiny, "ggml-tiny-q5_1.bin", "Q5_1"),
    ggml(AsrModelId::Base, "ggml-base-q5_1.bin", "Q5_1"),
    ggml(AsrModelId::Small, "ggml-small-q5_1.bin", "Q5_1"),
    ggml(AsrModelId::Medium, "ggml-medium-q5_0.bin", "Q5_0"),
    ggml(AsrModelId::LargeV3, "ggml-large-v3-q5_0.bin", "Q5_0"),
];

/// Renvoie le descriptor exact ; aucun fallback de moteur n'est effectué.
#[must_use]
pub fn artifact_for(engine: AsrEngineId, model: AsrModelId) -> Option<ModelArtifactDescriptor> {
    MODEL_ARTIFACTS
        .iter()
        .copied()
        .find(|artifact| artifact.engine == engine && artifact.model == model)
}

/// Liste stable des modèles logiques, indépendamment des formats supportés.
#[must_use]
pub const fn logical_models() -> [AsrModelId; 5] {
    AsrModelId::ALL
}

/// Rôle d'un artefact auxiliaire dans une transcription.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AuxiliaryPurpose {
    /// Détection de la parole avant le décodage.
    Vad,
}

/// Fichier épinglé dont un moteur a besoin à côté de ses modèles Whisper, partagé
/// par tous les modèles de ce moteur.
///
/// Contrairement à un modèle, il n'a pas d'ID logique : son identifiant est un
/// nom de catalogue (`silero-vad`), qui sert aussi de segment de magasin et de
/// verrou. Sa taille et son SHA-256 sont figés dans le binaire.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct AuxiliaryArtifact {
    pub id: &'static str,
    pub engine: AsrEngineId,
    pub purpose: AuxiliaryPurpose,
    /// Libellé court en français, pour les listes et les diagnostics.
    pub description: &'static str,
    pub repository: &'static str,
    /// Révision Hugging Face immuable ; jamais `main`.
    pub revision: &'static str,
    pub file: &'static str,
    pub size_bytes: u64,
    pub sha256: &'static str,
    pub license: &'static str,
}

/// Silero VAD v6.2.0 au format GGML, exigé par whisper.cpp quand le Transcribe
/// Set active le VAD ; faster-whisper embarque le sien dans son runtime.
pub const SILERO_VAD: AuxiliaryArtifact = AuxiliaryArtifact {
    id: "silero-vad",
    engine: AsrEngineId::WhisperCpp,
    purpose: AuxiliaryPurpose::Vad,
    description: "VAD partagé des modèles whisper.cpp",
    repository: "ggml-org/whisper-vad",
    revision: "9ffd54a1e1ee413ddf265af9913beaf518d1639b",
    file: "ggml-silero-v6.2.0.bin",
    size_bytes: 885_098,
    sha256: "2aa269b785eeb53a82983a20501ddf7c1d9c48e33ab63a41391ac6c9f7fb6987",
    license: "MIT",
};

/// Tous les artefacts auxiliaires que Nemo sait installer.
pub const AUXILIARY_ARTIFACTS: [AuxiliaryArtifact; 1] = [SILERO_VAD];

/// Artefact auxiliaire par identifiant exact.
#[must_use]
pub fn auxiliary_artifact(id: &str) -> Option<AuxiliaryArtifact> {
    AUXILIARY_ARTIFACTS.iter().copied().find(|artifact| artifact.id == id)
}

/// Artefact auxiliaire d'un moteur pour un rôle donné.
#[must_use]
pub fn auxiliary_for(engine: AsrEngineId, purpose: AuxiliaryPurpose) -> Option<AuxiliaryArtifact> {
    AUXILIARY_ARTIFACTS
        .iter()
        .copied()
        .find(|artifact| artifact.engine == engine && artifact.purpose == purpose)
}

fn validate_regular_nonempty_file(path: &Path, label: &str) -> CoreResult<()> {
    let metadata = fs::symlink_metadata(path).map_err(|error| {
        model_error(format!("fichier {label} absent ou inaccessible {} : {error}", path.readable()))
    })?;
    if !metadata.is_file() || metadata.file_type().is_symlink() || metadata.len() == 0 {
        return Err(model_error(format!(
            "le fichier {label} doit être régulier, non symbolique et non vide : {}",
            path.readable()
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

    use super::{MODEL_ARTIFACTS, artifact_for, logical_models};

    #[test]
    fn catalog_contains_five_logical_models_and_ten_engine_artifacts() {
        assert_eq!(logical_models().len(), 5);
        assert_eq!(MODEL_ARTIFACTS.len(), 10);
        assert!(MODEL_ARTIFACTS.iter().all(|item| item.require_download_ready().is_ok()));
        for model in logical_models() {
            assert!(
                artifact_for(AsrEngineId::FasterWhisper, model).is_some_and(|item| {
                    item.format == ModelArtifactFormat::Ctranslate2Directory
                })
            );
            assert!(
                artifact_for(AsrEngineId::WhisperCpp, model)
                    .is_some_and(|item| { item.format == ModelArtifactFormat::GgmlFile })
            );
        }
    }

    #[test]
    fn local_ct2_structure_requires_regular_config_and_weights()
    -> Result<(), Box<dyn std::error::Error>> {
        let temp = tempfile::tempdir()?;
        let descriptor = artifact_for(AsrEngineId::FasterWhisper, AsrModelId::Small)
            .ok_or("descriptor small/faster-whisper absent")?;
        let ResolvedModelArtifact::Directory { path, .. } = descriptor.resolve_path(temp.path())
        else {
            return Err("format CTranslate2 attendu".into());
        };
        fs::create_dir_all(&path)?;
        for required in ["config.json", "model.bin", "tokenizer.json", "vocabulary.txt"] {
            fs::write(path.join(required), b"model-fixture")?;
        }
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

    #[test]
    fn every_auxiliary_artifact_is_pinned() {
        for artifact in super::AUXILIARY_ARTIFACTS {
            assert!(super::is_sha256(artifact.sha256), "{} : SHA-256 invalide", artifact.id);
            assert!(
                artifact.revision.len() == 40
                    && artifact.revision.bytes().all(|byte| byte.is_ascii_hexdigit()),
                "{} : la révision doit être un commit immuable",
                artifact.id
            );
            assert!(artifact.size_bytes > 0, "{} : taille nulle", artifact.id);
            assert!(
                logical_models().iter().all(|model| model.as_str() != artifact.id),
                "{} : l'identifiant ne doit pas masquer un modèle logique",
                artifact.id
            );
            assert_eq!(super::auxiliary_artifact(artifact.id), Some(artifact));
        }
    }
}
