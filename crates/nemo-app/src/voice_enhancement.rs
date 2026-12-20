//! Débruiteurs vocaux neuronaux : état et installation de leurs ressources.
//!
//! Ces opérations ne touchent aucun vault : les modèles et exécutables vivent
//! dans le magasin de ressources de l'utilisateur. Le débruitage lui-même passe
//! par la normalisation audio, à la demande explicite de l'utilisateur.
//!
//! RNNoise ne demande que ses modèles, épinglés par `nemo-media`. DeepFilterNet3
//! demande l'exécutable `deep-filter`, ressource du catalogue `nemo-deps` : son
//! installation passe par l'installateur commun, limité à cette ressource.

use std::path::PathBuf;

use nemo_core::{CoreError, ExecutionProgress, ProgressCallback, VoiceEnhancementMethod};
use nemo_deps::install::{FallbackRequest, InstallEvent, InstallObserver, Installer, StepOutcome};
use nemo_deps::transfer::HttpClient;
use nemo_deps::{Decision, DepsError, Importance, ResourceId, Root, resource_key};
use nemo_media::voice_enhancement::{
    DEEP_FILTER_INSTALL_COMMAND, DeepFilterProgram, DeepFilterState, RNNOISE_INSTALL_COMMAND,
    RNNOISE_MODELS_REPOSITORY, RNNOISE_MODELS_REVISION, inspect_deep_filter,
    install_rnnoise_models, rnnoise_models_directory, rnnoise_models_present, user_resources_root,
    verify_rnnoise_models,
};
use serde::Serialize;

use crate::AppError;
use crate::external_resources::ResourceContext;

pub use nemo_media::voice_enhancement::RnnoiseModelsReport;

/// Méthodes de débruitage vocal disponibles.
pub const VOICE_ENHANCEMENT_METHODS: [VoiceEnhancementMethod; 2] =
    [VoiceEnhancementMethod::Rnnoise, VoiceEnhancementMethod::DeepFilter];

/// État des ressources d'un débruiteur vocal.
#[derive(Debug, Clone, Serialize)]
pub struct VoiceEnhancementStatus {
    pub method: VoiceEnhancementMethod,
    /// `installed`, `missing` ou `damaged`.
    pub state: &'static str,
    /// Source des ressources : révision épinglée ou version de l'exécutable.
    pub source: String,
    /// Dossier des ressources, ou de l'exécutable trouvé.
    pub directory: PathBuf,
    pub detail: String,
}

/// `deep-filter` prêt après une installation.
#[derive(Debug, Clone, Serialize)]
pub struct DeepFilterReport {
    pub program: PathBuf,
    pub version: String,
    pub sha256: String,
    /// `downloaded` ou `already_installed`.
    pub status: &'static str,
}

/// Résultat d'une installation.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "method", rename_all = "snake_case")]
pub enum VoiceEnhancementInstallReport {
    Rnnoise(RnnoiseModelsReport),
    DeepFilter(DeepFilterReport),
}

/// État de chaque débruiteur vocal, en lecture seule.
pub fn voice_enhancement_status() -> Result<Vec<VoiceEnhancementStatus>, AppError> {
    let root = user_resources_root()?;
    Ok(VOICE_ENHANCEMENT_METHODS
        .into_iter()
        .map(|method| match method {
            VoiceEnhancementMethod::Rnnoise => {
                let directory = rnnoise_models_directory(&root);
                let source = format!("{RNNOISE_MODELS_REPOSITORY}@{RNNOISE_MODELS_REVISION}");
                let (state, detail) = if !rnnoise_models_present(&root) {
                    (
                        "missing",
                        format!(
                            "modèles RNNoise non installés (facultatif) ; `{RNNOISE_INSTALL_COMMAND}`"
                        ),
                    )
                } else {
                    match verify_rnnoise_models(&root) {
                        Ok(_) => ("installed", "six modèles RNNoise vérifiés".to_owned()),
                        Err(error) => ("damaged", error.to_string()),
                    }
                };
                VoiceEnhancementStatus { method, state, source, directory, detail }
            }
            VoiceEnhancementMethod::DeepFilter => {
                let managed = root.join(resource_key(ResourceId::DeepFilter).as_str());
                let pinned = deep_filter_pinned_source();
                match inspect_deep_filter(None, &root) {
                    Ok(DeepFilterState::Ready(program)) => VoiceEnhancementStatus {
                        method,
                        state: "installed",
                        source: program.version.clone(),
                        directory: program
                            .program
                            .parent()
                            .map_or_else(|| managed.clone(), PathBuf::from),
                        detail: format!(
                            "{} vérifié (sha256:{})",
                            program.program.display(),
                            program.sha256
                        ),
                    },
                    Ok(DeepFilterState::Missing) => VoiceEnhancementStatus {
                        method,
                        state: "missing",
                        source: pinned,
                        directory: managed,
                        detail: format!(
                            "deep-filter non installé (facultatif) ; `{DEEP_FILTER_INSTALL_COMMAND}`"
                        ),
                    },
                    Ok(DeepFilterState::Unusable(reason)) => VoiceEnhancementStatus {
                        method,
                        state: "damaged",
                        source: pinned,
                        directory: managed,
                        detail: format!("{reason} ; `{DEEP_FILTER_INSTALL_COMMAND}`"),
                    },
                    Err(error) => VoiceEnhancementStatus {
                        method,
                        state: "damaged",
                        source: pinned,
                        directory: managed,
                        detail: error.to_string(),
                    },
                }
            }
        })
        .collect())
}

/// Installe les ressources d'un débruiteur vocal (téléchargements épinglés et
/// vérifiés). Des ressources déjà installées et intègres sont seulement
/// revérifiées.
pub fn install_voice_enhancement(
    method: VoiceEnhancementMethod,
    progress: &mut ProgressCallback<'_>,
) -> Result<VoiceEnhancementInstallReport, AppError> {
    match method {
        VoiceEnhancementMethod::Rnnoise => {
            let root = user_resources_root()?;
            install_rnnoise_models(&root, progress)
                .map(VoiceEnhancementInstallReport::Rnnoise)
                .map_err(|error: CoreError| error.into())
        }
        VoiceEnhancementMethod::DeepFilter => {
            install_deep_filter(progress).map(VoiceEnhancementInstallReport::DeepFilter)
        }
    }
}

/// Version épinglée par le catalogue, pour l'affichage.
fn deep_filter_pinned_source() -> String {
    let minimum = nemo_deps::find(ResourceId::DeepFilter)
        .and_then(|spec| spec.minimum_version)
        .unwrap_or_default();
    format!("Rikorose/DeepFilterNet {minimum}")
}

fn install_deep_filter(progress: &mut ProgressCallback<'_>) -> Result<DeepFilterReport, AppError> {
    let root = user_resources_root()?;
    progress(ExecutionProgress::activity("Recherche de deep-filter"));
    if let DeepFilterState::Ready(program) = inspect_deep_filter(None, &root)? {
        return Ok(deep_filter_report(program, "already_installed"));
    }
    let context = ResourceContext::detect().map_err(deps_error)?;
    let inspector = context.inspector();
    let plan = nemo_deps::plan(
        &[Root { id: ResourceId::DeepFilter, importance: Importance::Required }],
        &inspector,
    )
    .map_err(deps_error)?;
    if let Some(Decision::Manual { guidance }) =
        plan.node(ResourceId::DeepFilter).map(|node| &node.decision)
    {
        return Err(CoreError::Conflict(format!(
            "aucune installation automatique de deep-filter sur cette plateforme : {guidance}"
        ))
        .into());
    }
    let http = HttpClient::new().map_err(deps_error)?;
    let installer = Installer::new(&inspector, context.store(), &http);
    let _activity = nemo_shutdown::activity("installation de deep-filter");
    let shutdown = nemo_shutdown::token();
    let cancel = || shutdown.is_requested();
    let mut observer = ProgressObserver { progress };
    let report = installer.execute(&plan, &mut observer, &cancel);
    if let Some(step) = report.failures().next() {
        let reason = match &step.outcome {
            StepOutcome::Failed { message, .. } => message.clone(),
            StepOutcome::Skipped { reason } => reason.clone(),
            other => format!("{other:?}"),
        };
        return Err(CoreError::Conflict(format!(
            "installation de deep-filter impossible : {reason}"
        ))
        .into());
    }
    match inspect_deep_filter(None, &root)? {
        DeepFilterState::Ready(program) => Ok(deep_filter_report(program, "downloaded")),
        DeepFilterState::Missing => Err(CoreError::Conflict(
            "deep-filter installé mais introuvable ; vérifie NEMO_DEEP_FILTER_BIN".to_owned(),
        )
        .into()),
        DeepFilterState::Unusable(reason) => {
            Err(CoreError::Conflict(format!("deep-filter installé mais inutilisable : {reason}"))
                .into())
        }
    }
}

fn deep_filter_report(program: DeepFilterProgram, status: &'static str) -> DeepFilterReport {
    DeepFilterReport {
        program: program.program,
        version: program.version,
        sha256: program.sha256,
        status,
    }
}

fn deps_error(error: DepsError) -> AppError {
    CoreError::External {
        component: "nemo-deps",
        operation: "deep_filter",
        message: error.to_string(),
    }
    .into()
}

/// Relaie les événements de l'installateur en progression d'exécution.
struct ProgressObserver<'a, 'b> {
    progress: &'a mut ProgressCallback<'b>,
}

impl InstallObserver for ProgressObserver<'_, '_> {
    fn on_event(&mut self, event: &InstallEvent) {
        let progress = match event {
            InstallEvent::Attempt { description, .. } => {
                ExecutionProgress::activity(format!("Installation de deep-filter : {description}"))
            }
            InstallEvent::Download { received, total: Some(total), .. } if *total > 0 => {
                let percent = received.saturating_mul(100) / total;
                ExecutionProgress::percentage(
                    u8::try_from(percent.min(100)).unwrap_or(100),
                    "Téléchargement de deep-filter",
                )
            }
            InstallEvent::Download { received, .. } => ExecutionProgress::activity(format!(
                "Téléchargement de deep-filter : {} Kio",
                received / 1024
            )),
            InstallEvent::Retrying { attempt, reason, .. } => ExecutionProgress::activity(format!(
                "Nouvel essai {attempt} après une erreur temporaire : {reason}"
            )),
            InstallEvent::AttemptFailed { message, .. } => {
                ExecutionProgress::activity(format!("Tentative échouée : {message}"))
            }
            InstallEvent::Command { .. } | InstallEvent::Finished { .. } => return,
        };
        (self.progress)(progress);
    }

    /// Un repli qui demanderait des droits administrateur est refusé : le
    /// catalogue ne prévoit que des téléchargements dans le magasin.
    fn confirm_fallback(&mut self, request: &FallbackRequest<'_>) -> bool {
        !request.new_privileges
    }
}
