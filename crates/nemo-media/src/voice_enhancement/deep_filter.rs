//! DeepFilterNet3 : l'exécutable `deep-filter`, qui embarque son modèle.
//!
//! L'exécutable est une ressource du catalogue `nemo-deps` (`deep_filter`) :
//! il est localisé comme par `nemo deps` (variable `NEMO_DEEP_FILTER_BIN`,
//! version gérée du magasin, `~/.local/bin`, puis `PATH`), avec la version
//! minimale du catalogue. Son empreinte est relevée à chaque vérification :
//! elle identifie exactement le débruiteur dans la trace d'une normalisation.

use std::path::{Path, PathBuf};

use nemo_core::{CoreError, CoreResult, DeepFilterSettings};
use nemo_deps::{
    Environment, Inspector, ResourceId, ResourceState, ResourceStore, SystemRunner,
    integrity::{DigestAlgorithm, hash_file},
};

/// Commande qui installe `deep-filter`.
pub const DEEP_FILTER_INSTALL_COMMAND: &str = "nemo deps voice-enhancement install deep-filter";

/// Fréquence de travail de DeepFilterNet.
pub const DEEP_FILTER_SAMPLE_RATE_HZ: u32 = 48_000;

/// `deep-filter` vérifié : chemin, version annoncée et empreinte.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeepFilterProgram {
    /// Chemin de l'exécutable.
    pub program: PathBuf,
    /// Première ligne de `deep-filter --version`, par exemple `deep_filter 0.5.6`.
    pub version: String,
    /// Empreinte SHA-256 de l'exécutable, en hexadécimal.
    pub sha256: String,
}

impl DeepFilterProgram {
    /// Version consignée dans la trace : version annoncée et empreinte.
    #[must_use]
    pub fn provenance(&self) -> String {
        format!("{} sha256:{}", self.version, self.sha256)
    }
}

/// État de `deep-filter` sur cette machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeepFilterState {
    /// Trouvé et vérifié.
    Ready(DeepFilterProgram),
    /// Introuvable : ni variable d'override, ni version gérée, ni `PATH`.
    Missing,
    /// Présent mais inutilisable (version trop ancienne, ne répond pas).
    Unusable(String),
}

/// Localise et vérifie `deep-filter`. `program` impose un exécutable précis
/// (tests, configuration) ; sinon la résolution de `nemo-deps` s'applique,
/// avec le magasin `resources_root`. Lecture seule.
pub fn inspect_deep_filter(
    program: Option<&Path>,
    resources_root: &Path,
) -> CoreResult<DeepFilterState> {
    let environment = Environment::detect().map_err(|error| {
        CoreError::Conflict(format!("plateforme non prise en charge par deep-filter : {error}"))
    })?;
    let store = ResourceStore::new(resources_root.to_path_buf());
    let runner = SystemRunner::default();
    let inspector = Inspector::new(&environment, &runner, Some(&store));
    let (program, version) = match program {
        Some(program) => match inspector.verify_program(ResourceId::DeepFilter, program) {
            Ok(version) => (program.to_path_buf(), version),
            Err(reason) => return Ok(DeepFilterState::Unusable(reason)),
        },
        None => match inspector.inspect(ResourceId::DeepFilter) {
            ResourceState::Present { program: Some(program), detail, .. } => (program, detail),
            ResourceState::Unhealthy { reason, .. } => {
                return Ok(DeepFilterState::Unusable(reason));
            }
            ResourceState::Present { program: None, .. } | ResourceState::Missing => {
                return Ok(DeepFilterState::Missing);
            }
        },
    };
    let sha256 = hash_file(&program, DigestAlgorithm::Sha256).map_err(|error| {
        CoreError::Conflict(format!("empreinte de {} : {error}", program.display()))
    })?;
    Ok(DeepFilterState::Ready(DeepFilterProgram { program, version, sha256 }))
}

/// Comme [`inspect_deep_filter`], mais un `deep-filter` absent ou
/// inutilisable est une erreur qui donne la commande d'installation.
pub fn verify_deep_filter(
    program: Option<&Path>,
    resources_root: &Path,
) -> CoreResult<DeepFilterProgram> {
    match inspect_deep_filter(program, resources_root)? {
        DeepFilterState::Ready(program) => Ok(program),
        DeepFilterState::Missing => Err(CoreError::Conflict(format!(
            "deep-filter (DeepFilterNet) est introuvable ; installe-le avec \
             `{DEEP_FILTER_INSTALL_COMMAND}`"
        ))),
        DeepFilterState::Unusable(reason) => Err(CoreError::Conflict(format!(
            "deep-filter (DeepFilterNet) est inutilisable : {reason} ; réinstalle-le avec \
             `{DEEP_FILTER_INSTALL_COMMAND}`"
        ))),
    }
}

/// Arguments de `deep-filter` pour ces réglages, avant le dossier de sortie
/// et le fichier : délai compensé (la sortie reste alignée sur l'original),
/// limite d'atténuation toujours explicite, post-filtre sur demande.
#[must_use]
pub fn deep_filter_arguments(settings: DeepFilterSettings) -> Vec<String> {
    let mut arguments =
        vec!["-D".to_owned(), "-a".to_owned(), settings.attenuation_limit_db.to_string()];
    if settings.post_filter {
        arguments.push("--pf".to_owned());
    }
    arguments
}
