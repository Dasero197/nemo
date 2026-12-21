//! Gestion des ressources externes de Nemo.
//!
//! `nemo-deps` est une crate primitive : elle ne dépend d'aucune autre crate
//! `nemo-*`. Elle décrit, dans un catalogue compilé, où trouver chaque
//! ressource selon la plateforme (gestionnaires de paquets, releases GitHub,
//! téléchargements directs épinglés, compilations depuis une source épinglée,
//! installation guidée), résout le graphe des prérequis, puis installe de
//! façon vérifiée : empreinte contrôlée avant publication, extraction sûre et
//! publication atomique dans un magasin versionné.
//!
//! Aucun script n'est exécuté : chaque action est un appel de programme direct
//! aux arguments structurés.

pub mod archive;
pub mod catalog;
pub mod detect;
pub mod error;
pub mod github;
pub mod install;
pub mod integrity;
pub mod managers;
pub mod model;
pub mod plan;
pub mod process;
pub mod store;
pub mod target;
pub mod transfer;

pub use catalog::{PinnedDownload, RESOURCE_CATALOG, find, find_by_executable, pinned_download};
pub use detect::{
    Environment, HealthCheck, Inspector, Located, ManagedVerification, Origin, ResourceState,
    resource_key,
};
pub use error::{Cancellation, DepsError, ErrorKind, NeverCancelled, Result, RetryPolicy};
pub use managers::PackageManager;
pub use model::{Feature, Importance, ResourceId, ResourceSpec, Source};
pub use plan::{CandidateReport, CandidateStatus, Decision, InstallPlan, PlanNode, Root, plan};
pub use process::{CommandRunner, CommandSpec, ProbeOutput, SystemRunner};
pub use store::{
    Installed, Receipt, Removal, ResourceKey, ResourceLease, ResourceStore, VerifyReport,
};
pub use target::{Abi, Arch, Os, Target, TargetSelector};
