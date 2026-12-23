//! DeepFilterNet3 : l'exécutable `deep-filter`, qui embarque son modèle.
//!
//! L'exécutable est une ressource du catalogue `nemo-deps` (`deep_filter`) :
//! il est localisé comme par `nemo deps` (variable `NEMO_DEEP_FILTER_BIN`,
//! version gérée du magasin, `~/.local/bin`, puis `PATH`), avec la version
//! minimale du catalogue. Son empreinte est relevée à chaque vérification :
//! elle identifie exactement le débruiteur dans la trace d'une normalisation.
//!
//! La copie installée par Nemo est vérifiée contre la version et l'empreinte
//! épinglées du catalogue : une copie remplacée, même si elle répond à
//! `--version`, est refusée. Un exécutable fourni par l'utilisateur
//! (`NEMO_DEEP_FILTER_BIN`, `~/.local/bin`, `PATH`) reste accepté dès que sa
//! version suffit, comme FFmpeg ; il est alors présenté comme non épinglé et
//! cette origine est consignée avec son empreinte.

use nemo_fs::ReadablePath;
use std::path::{Path, PathBuf};

use nemo_core::{CoreError, CoreResult, DeepFilterSettings, VoiceEnhancementTool};
use nemo_deps::{
    CommandRunner, Environment, Inspector, ManagedVerification, Origin, ResourceId, ResourceLease,
    ResourceState, ResourceStore, SystemRunner,
    integrity::{DigestAlgorithm, hash_file},
    resource_key,
};
use serde::Serialize;

/// Commande qui installe `deep-filter`.
pub const DEEP_FILTER_INSTALL_COMMAND: &str = "nemo deps voice-enhancement install deep-filter";

/// Commande qui installe la copie épinglée de Nemo, même si un `deep-filter`
/// du système est déjà présent.
pub const DEEP_FILTER_INSTALL_MANAGED_COMMAND: &str =
    "nemo deps voice-enhancement install deep-filter --managed";

/// Fréquence de travail de DeepFilterNet.
pub const DEEP_FILTER_SAMPLE_RATE_HZ: u32 = 48_000;

/// D'où vient le `deep-filter` utilisé : seule la copie installée par Nemo est
/// vérifiée contre l'épingle du catalogue.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DeepFilterOrigin {
    /// Copie installée par Nemo dans son magasin, conforme à l'épingle.
    Managed,
    /// Chemin imposé par la variable `NEMO_DEEP_FILTER_BIN`.
    Override,
    /// Chemin imposé par l'appelant (tests, configuration).
    Explicit,
    /// Exécutable de l'utilisateur ou du système (`~/.local/bin`, `PATH`…).
    System,
}

impl DeepFilterOrigin {
    /// Vrai pour la seule copie vérifiée contre l'épingle.
    #[must_use]
    pub const fn is_pinned(self) -> bool {
        matches!(self, Self::Managed)
    }

    /// Qualificatif d'une copie non épinglée, pour l'affichage et la trace.
    #[must_use]
    pub const fn unpinned_label(self) -> &'static str {
        match self {
            Self::Managed => "épinglé",
            Self::Override => "variable NEMO_DEEP_FILTER_BIN",
            Self::Explicit => "chemin imposé",
            Self::System => "fourni par le système",
        }
    }

    fn of(origin: &Origin) -> Self {
        match origin {
            Origin::Managed { .. } => Self::Managed,
            Origin::Override { .. } => Self::Override,
            _ => Self::System,
        }
    }
}

/// `deep-filter` vérifié : chemin, version annoncée, empreinte et origine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeepFilterProgram {
    /// Chemin de l'exécutable.
    pub program: PathBuf,
    /// Première ligne de `deep-filter --version`, par exemple `deep_filter 0.5.6`.
    pub version: String,
    /// Empreinte SHA-256 de l'exécutable, en hexadécimal.
    pub sha256: String,
    /// Origine de l'exécutable.
    pub origin: DeepFilterOrigin,
}

impl DeepFilterProgram {
    /// Version consignée dans la trace : version annoncée et empreinte, suivies
    /// de l'origine quand la copie n'est pas celle épinglée. Elle ne dépend que
    /// du programme, jamais d'une seconde résolution.
    #[must_use]
    pub fn provenance(&self) -> String {
        if self.origin.is_pinned() {
            format!("{} sha256:{}", self.version, self.sha256)
        } else {
            format!(
                "{} sha256:{} (non épinglé : {})",
                self.version,
                self.sha256,
                self.origin.unpinned_label()
            )
        }
    }

    /// Outil consigné dans la trace d'une normalisation. Aperçu avant le job
    /// et exécution le construisent ici : la comparaison des deux porte sur
    /// des valeurs fabriquées de la même façon.
    #[must_use]
    pub fn tool(&self) -> VoiceEnhancementTool {
        VoiceEnhancementTool {
            name: "deepfilternet3 (deep-filter)".to_owned(),
            version: self.provenance(),
        }
    }
}

/// Bail partagé sur `deep-filter` dans le magasin géré, tenu pendant toute une
/// normalisation : `install` et `remove` refusent de modifier la copie qui
/// s'exécute. `None` quand `program` impose un exécutable (la copie gérée n'est
/// alors pas utilisée) ou quand le magasin ne gère pas `deep-filter` : rien à
/// protéger. L'origine réelle (override d'environnement, copie gérée, `PATH`)
/// n'est connue qu'après vérification : dès qu'un dossier géré existe, le bail
/// est pris aussi pour une exécution qui n'utilisera pas cette copie.
pub fn lease_deep_filter(
    program: Option<&Path>,
    resources_root: &Path,
) -> CoreResult<Option<ResourceLease>> {
    if program.is_some() {
        return Ok(None);
    }
    ResourceStore::new(resources_root)
        .lease(&resource_key(ResourceId::DeepFilter))
        .map_err(|error| CoreError::Conflict(error.to_string()))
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
    /// La variable d'override (`NEMO_DEEP_FILTER_BIN`) désigne un exécutable
    /// inutilisable. Installer une copie ne change rien tant qu'elle prime :
    /// il faut la corriger ou la retirer.
    Overridden {
        /// Nom de la variable d'environnement.
        variable: String,
        /// Pourquoi l'exécutable est refusé.
        reason: String,
    },
    /// Copie installée par Nemo qui n'est plus celle épinglée (octets
    /// remplacés, version ou reçu incohérent) : `install` la remplace.
    Damaged(String),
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
    inspect_deep_filter_with(&environment, &SystemRunner::default(), program, resources_root)
}

/// Cœur de [`inspect_deep_filter`] avec un environnement et un lanceur donnés.
pub(crate) fn inspect_deep_filter_with(
    environment: &Environment,
    runner: &dyn CommandRunner,
    program: Option<&Path>,
    resources_root: &Path,
) -> CoreResult<DeepFilterState> {
    let store = ResourceStore::new(resources_root.to_path_buf());
    let inspector = Inspector::new(environment, runner, Some(&store));
    let (program, version, origin, known_sha256) = match program {
        Some(program) => match inspector.verify_program(ResourceId::DeepFilter, program) {
            Ok(version) => (program.to_path_buf(), version, DeepFilterOrigin::Explicit, None),
            Err(reason) => return Ok(DeepFilterState::Unusable(reason)),
        },
        None => match inspector.inspect(ResourceId::DeepFilter) {
            ResourceState::Present { origin, program: Some(program), detail } => {
                let origin = DeepFilterOrigin::of(&origin);
                let mut known_sha256 = None;
                if origin.is_pinned() {
                    match inspector.verify_managed(ResourceId::DeepFilter) {
                        ManagedVerification::Verified { sha256, .. } => known_sha256 = sha256,
                        ManagedVerification::Mismatch { reasons } => {
                            return Ok(DeepFilterState::Damaged(format!(
                                "la copie installée par Nemo ne correspond plus à la version \
                                 épinglée : {}",
                                reasons.join(" ; ")
                            )));
                        }
                        ManagedVerification::NotManaged => {
                            return Ok(DeepFilterState::Damaged(
                                "la copie installée par Nemo n'a plus de reçu d'installation"
                                    .to_owned(),
                            ));
                        }
                    }
                }
                (program, detail, origin, known_sha256)
            }
            ResourceState::Unhealthy { origin: Origin::Managed { .. }, reason, .. } => {
                return Ok(DeepFilterState::Damaged(format!(
                    "la copie installée par Nemo est inutilisable : {reason}"
                )));
            }
            ResourceState::Unhealthy { origin: Origin::Override { variable }, reason, .. } => {
                return Ok(DeepFilterState::Overridden { variable, reason });
            }
            ResourceState::Unhealthy { reason, .. } => {
                return Ok(DeepFilterState::Unusable(reason));
            }
            ResourceState::Present { program: None, .. } | ResourceState::Missing => {
                return Ok(DeepFilterState::Missing);
            }
        },
    };
    // L'empreinte d'une copie gérée vient du reçu, déjà recalculé fichier par
    // fichier : l'exécutable n'est pas relu une seconde fois.
    let sha256 = match known_sha256 {
        Some(sha256) => sha256,
        None => hash_file(&program, DigestAlgorithm::Sha256).map_err(|error| {
            CoreError::Conflict(format!(
                "calcul de l'empreinte de {} impossible : {error}",
                program.readable()
            ))
        })?,
    };
    Ok(DeepFilterState::Ready(DeepFilterProgram { program, version, sha256, origin }))
}

/// Comme [`inspect_deep_filter`], mais un `deep-filter` absent, inutilisable
/// ou altéré est une erreur qui donne la commande d'installation.
pub fn verify_deep_filter(
    program: Option<&Path>,
    resources_root: &Path,
) -> CoreResult<DeepFilterProgram> {
    ready_or_error(inspect_deep_filter(program, resources_root)?)
}

/// Ce que fait l'utilisateur quand l'override désigne un exécutable refusé.
pub fn override_guidance(variable: &str, reason: &str) -> String {
    format!(
        "{variable} désigne un binaire inutilisable ({reason}) ; corrige ou retire cette variable"
    )
}

pub(crate) fn ready_or_error(state: DeepFilterState) -> CoreResult<DeepFilterProgram> {
    match state {
        DeepFilterState::Ready(program) => Ok(program),
        DeepFilterState::Missing => Err(CoreError::Conflict(format!(
            "deep-filter (DeepFilterNet) est introuvable ; installe-le avec \
             `{DEEP_FILTER_INSTALL_COMMAND}`"
        ))),
        DeepFilterState::Unusable(reason) => Err(CoreError::Conflict(format!(
            "deep-filter (DeepFilterNet) est inutilisable : {reason} ; réinstalle-le avec \
             `{DEEP_FILTER_INSTALL_COMMAND}`"
        ))),
        DeepFilterState::Overridden { variable, reason } => Err(CoreError::Conflict(format!(
            "deep-filter (DeepFilterNet) est inutilisable : {}",
            override_guidance(&variable, &reason)
        ))),
        DeepFilterState::Damaged(reason) => Err(CoreError::Conflict(format!(
            "deep-filter (DeepFilterNet) est altéré : {reason} ; réinstalle-le avec \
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
