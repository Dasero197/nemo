//! Localisation des exécutables ASR par le gestionnaire de ressources.
//!
//! Le diagnostic, l'installation et les adaptateurs passent par la même
//! résolution `nemo-deps` : variable d'override, version gérée dans le magasin
//! de ressources, binaire voisin de Nemo, `~/.local/bin`, puis `PATH`.

use nemo_fs::ReadablePath;
use std::path::{Path, PathBuf};
use std::time::Duration;

use nemo_core::{CoreError, CoreResult, TranscriptionEngine};
use nemo_deps::{
    Environment, HealthCheck, Inspector, Origin, ResourceId, ResourceStore, SystemRunner,
};

use crate::FasterWhisperEngine;

/// Dossier des modèles ASR dans le magasin de ressources.
pub const MODELS_DIRECTORY: &str = "asr-models";

/// Délai maximal des sondes du worker pendant un diagnostic.
const WORKER_PROBE_TIMEOUT: Duration = Duration::from_secs(15);

/// Magasin des ressources gérées par Nemo, s'il peut être déterminé.
#[must_use]
pub fn resource_store() -> Option<ResourceStore> {
    nemo_config::user_resources_directory().ok().map(ResourceStore::new)
}

/// Contrôles de santé propres aux ressources ASR, à enregistrer sur un
/// [`Inspector`] : le contrat du worker (version, capacités, protocole,
/// diagnostics natifs) est connu de `nemo-asr`, pas de `nemo-deps`.
#[must_use]
pub fn health_checks() -> [(ResourceId, HealthCheck); 1] {
    [(ResourceId::FasterWhisperWorker, faster_whisper_worker_health)]
}

/// Vérifie qu'un worker faster-whisper respecte le protocole de Nemo.
pub fn faster_whisper_worker_health(program: &Path) -> Result<String, String> {
    FasterWhisperEngine::with_program(program.as_os_str(), WORKER_PROBE_TIMEOUT)
        .version()
        .map_err(|error| error.to_string())
}

/// Chemin de l'exécutable principal d'une ressource ASR, sans l'exécuter.
/// `None` si elle n'est trouvée nulle part (ni gérée, ni dans le `PATH`).
#[must_use]
pub fn locate_program(id: ResourceId) -> Option<PathBuf> {
    let environment = Environment::detect().ok()?;
    let store = resource_store();
    let runner = SystemRunner::default();
    let inspector = Inspector::new(&environment, &runner, store.as_ref());
    let located = inspector.locate(id)?;
    let found = located.origin != Origin::Path || located.program.is_absolute();
    found.then_some(located.program)
}

/// Racine des modèles ASR : `<données>/resources/asr-models`, dans le magasin
/// de ressources. Calcul pur : ne crée ni ne déplace rien.
pub fn models_root() -> CoreResult<PathBuf> {
    Ok(nemo_config::user_resources_directory()
        .map_err(|error| CoreError::Conflict(error.to_string()))?
        .join(MODELS_DIRECTORY))
}

/// Phrase qui refuse un dossier des modèles ASR qui n'est pas un répertoire
/// réel (lien symbolique, fichier) et dit comment s'en sortir. Une seule
/// formulation pour tous les refus.
#[must_use]
pub fn models_root_refusal_message(root: &Path) -> String {
    format!(
        "le dossier des modèles ASR doit être un répertoire réel, non symbolique : {}. \
         Remplace le lien par un vrai dossier (déplace-y le contenu) ou monte le disque \
         directement à cet emplacement",
        root.readable()
    )
}

/// Refus du dossier des modèles ASR s'il existe sans être un répertoire réel
/// (lien symbolique vers un autre disque, par exemple). `None` s'il est réel
/// ou absent.
#[must_use]
pub fn models_root_refusal(root: &Path) -> Option<String> {
    let metadata = std::fs::symlink_metadata(root).ok()?;
    (metadata.file_type().is_symlink() || !metadata.is_dir())
        .then(|| models_root_refusal_message(root))
}

/// Ancien dossier des modèles (`<cache>/models/asr`), s'il existe encore.
pub fn legacy_models_directory() -> Option<PathBuf> {
    let legacy = nemo_config::user_cache_directory().ok()?.join("models").join("asr");
    is_real_directory(&legacy).then_some(legacy)
}

/// Issue du déplacement des anciens modèles.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LegacyModels {
    /// Aucun ancien dossier.
    Absent,
    /// L'ancien dossier est devenu la racine des modèles.
    Moved { from: PathBuf, to: PathBuf },
    /// La racine existe déjà : l'ancien dossier est laissé tel quel, sans fusion.
    LeftBehind { legacy: PathBuf, root: PathBuf },
}

/// Déplace une fois les modèles de l'ancien cache vers le magasin de
/// ressources. Appelé explicitement par les usages de l'ASR, jamais par un
/// diagnostic.
pub fn migrate_legacy_models() -> CoreResult<LegacyModels> {
    let Some(legacy) = legacy_models_directory() else {
        return Ok(LegacyModels::Absent);
    };
    let root = models_root()?;
    if move_legacy_models(&legacy, &root)? {
        Ok(LegacyModels::Moved { from: legacy, to: root })
    } else {
        Ok(LegacyModels::LeftBehind { legacy, root })
    }
}

fn is_real_directory(path: &Path) -> bool {
    std::fs::symlink_metadata(path)
        .is_ok_and(|metadata| metadata.is_dir() && !metadata.file_type().is_symlink())
}

/// Déplace l'ancien dossier des modèles vers la nouvelle racine si celle-ci
/// n'existe pas encore, et indique s'il a été déplacé. Un renommage ne copie
/// rien : en cas d'échec (autre volume), l'ancien dossier reste intact et
/// l'erreur indique quoi faire.
fn move_legacy_models(legacy: &Path, root: &Path) -> CoreResult<bool> {
    if !is_real_directory(legacy) || std::fs::symlink_metadata(root).is_ok() {
        return Ok(false);
    }
    if let Some(parent) = root.parent() {
        nemo_fs::create_dir_all_private(parent).map_err(|error| {
            CoreError::Persistence(format!("création de {} : {error}", parent.readable()))
        })?;
    }
    nemo_fs::rename_retrying(legacy, root).map_err(|error| {
        CoreError::Persistence(format!(
            "déplacement des modèles ASR de {} vers {} impossible : {error} ; déplace ce dossier manuellement",
            legacy.readable(),
            root.readable()
        ))
    })?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::move_legacy_models;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn legacy_models_are_moved_once_without_merging() -> TestResult {
        let directory = tempfile::tempdir()?;
        let legacy = directory.path().join("cache/models/asr");
        let model = legacy.join("faster-whisper/small/rev");
        std::fs::create_dir_all(&model)?;
        std::fs::write(model.join("model.bin"), b"weights")?;
        let root = directory.path().join("data/resources/asr-models");

        assert!(move_legacy_models(&legacy, &root)?);
        assert!(root.join("faster-whisper/small/rev/model.bin").is_file());
        assert!(!legacy.exists());

        // Une racine déjà présente n'est jamais fusionnée avec un ancien dossier.
        std::fs::create_dir_all(legacy.join("whisper.cpp"))?;
        assert!(!move_legacy_models(&legacy, &root)?);
        assert!(legacy.join("whisper.cpp").is_dir());
        assert!(!root.join("whisper.cpp").exists());
        Ok(())
    }

    #[test]
    fn nothing_happens_without_a_legacy_directory() -> TestResult {
        let directory = tempfile::tempdir()?;
        let root = directory.path().join("resources/asr-models");
        assert!(!move_legacy_models(&directory.path().join("absent"), &root)?);
        assert!(!root.exists());
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn a_symlinked_models_root_is_refused_with_the_way_out() -> TestResult {
        let directory = tempfile::tempdir()?;
        let real = directory.path().join("disque");
        std::fs::create_dir_all(&real)?;
        let root = directory.path().join("asr-models");
        assert_eq!(super::models_root_refusal(&root), None);
        std::os::unix::fs::symlink(&real, &root)?;
        let refusal = super::models_root_refusal(&root).ok_or("lien non refusé")?;
        assert!(refusal.contains("répertoire réel, non symbolique"), "{refusal}");
        assert!(refusal.contains("Remplace le lien par un vrai dossier"), "{refusal}");
        assert!(refusal.contains("monte le disque"), "{refusal}");
        std::fs::remove_file(&root)?;
        std::fs::create_dir(&root)?;
        assert_eq!(super::models_root_refusal(&root), None);
        Ok(())
    }
}
