//! Débruiteurs vocaux neuronaux : état et installation de leurs ressources.
//!
//! Ces opérations ne touchent aucun vault : les modèles et exécutables vivent
//! dans le magasin de ressources de l'utilisateur (`nemo deps voice-enhancement`).
//! Le débruitage lui-même passe par la normalisation audio : débruiteur choisi
//! pour la commande, sinon celui de `nemo config audio`.
//!
//! RNNoise ne demande que ses modèles, épinglés par `nemo-media`. DeepFilterNet3
//! demande l'exécutable `deep-filter`, ressource du catalogue `nemo-deps` : son
//! installation passe par l'installateur commun, limité à cette ressource.

use std::path::{Path, PathBuf};

use nemo_core::{CoreError, ExecutionProgress, ProgressCallback, VoiceEnhancementMethod};
use nemo_deps::install::{FallbackRequest, InstallEvent, InstallObserver, Installer, StepOutcome};
use nemo_deps::transfer::HttpClient;
use nemo_deps::{
    Decision, DepsError, Importance, Inspector, ManagedVerification, ResourceId, Root, resource_key,
};
use nemo_media::voice_enhancement::{
    DeepFilterProgram, DeepFilterState, VoiceEnhancementInspection, inspect_deep_filter,
    install_rnnoise_models, override_guidance, remove_rnnoise_models, rnnoise_models_present,
    user_resources_root, verify_rnnoise_models,
};
use nemo_media::{DeepFilterSmokeTest, FfmpegAudioEngine};
use serde::Serialize;

use crate::AppError;
use crate::external_resources::ResourceContext;

pub use nemo_media::voice_enhancement::{
    DeepFilterOrigin, RNNOISE_STORE_KEY, RnnoiseModelsReport, VoiceEnhancementResourceState,
};

/// Méthodes de débruitage vocal disponibles.
pub const VOICE_ENHANCEMENT_METHODS: [VoiceEnhancementMethod; 2] =
    [VoiceEnhancementMethod::Rnnoise, VoiceEnhancementMethod::DeepFilter];

/// Ressources du catalogue `nemo-deps` qui appartiennent aux débruiteurs
/// vocaux : elles s'installent par `nemo deps voice-enhancement`, pas avec les
/// outils.
pub const VOICE_ENHANCEMENT_RESOURCES: [ResourceId; 1] = [RESOURCE_METHODS[0].0];

/// Ressource du catalogue de chaque débruiteur qui en a une : la seule table,
/// dont dérivent la liste et la recherche inverse.
const RESOURCE_METHODS: [(ResourceId, VoiceEnhancementMethod); 1] =
    [(ResourceId::DeepFilter, VoiceEnhancementMethod::DeepFilter)];

/// Débruiteur dont `id` est la ressource du catalogue.
#[must_use]
pub fn voice_enhancement_of_resource(id: ResourceId) -> Option<VoiceEnhancementMethod> {
    RESOURCE_METHODS.iter().find(|(resource, _)| *resource == id).map(|(_, method)| *method)
}

/// Nom d'un débruiteur dans le contrat JSON : celui de la CLI et de
/// `nemo config audio` (`deep-filter`), pas le nom interne des options.
fn serialize_method<S: serde::Serializer>(
    method: &VoiceEnhancementMethod,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(nemo_core::voice_enhancement_name(Some(*method)))
}

/// Ressources d'un débruiteur retirées du magasin.
#[derive(Debug, Clone, Serialize)]
pub struct VoiceEnhancementRemoval {
    #[serde(serialize_with = "serialize_method")]
    pub method: VoiceEnhancementMethod,
    pub version: Option<String>,
    pub directory: PathBuf,
}

/// État des ressources d'un débruiteur vocal.
#[derive(Debug, Clone, Serialize)]
pub struct VoiceEnhancementStatus {
    #[serde(serialize_with = "serialize_method")]
    pub method: VoiceEnhancementMethod,
    /// `installed`, `missing`, `damaged` ou `unusable`.
    pub state: VoiceEnhancementResourceState,
    /// Source des ressources : révision épinglée ou version de l'exécutable.
    pub source: String,
    /// Dossier des ressources, ou de l'exécutable trouvé.
    pub directory: PathBuf,
    pub detail: String,
    /// Vrai quand la ressource est celle épinglée par Nemo et vérifiée contre
    /// son empreinte ; faux pour un exécutable fourni par l'utilisateur.
    pub pinned: bool,
}

/// `deep-filter` prêt après une installation.
#[derive(Debug, Clone, Serialize)]
pub struct DeepFilterReport {
    pub program: PathBuf,
    pub version: String,
    pub sha256: String,
    /// Origine de l'exécutable désormais utilisé.
    pub origin: DeepFilterOrigin,
    /// Vrai si l'exécutable utilisé est la copie épinglée vérifiée de Nemo.
    pub pinned: bool,
    /// `downloaded`, `already_installed` (copie de Nemo vérifiée), `repaired`
    /// (copie de Nemo altérée, remplacée) ou `system_provided` (un exécutable
    /// du système est utilisé et rien n'a été téléchargé).
    pub status: &'static str,
    /// Test de fonctionnement de la copie qui vient d'être publiée : `passed`
    /// (une seconde de silence a traversé `deep-filter`), `skipped` (FFmpeg
    /// inutilisable, voir `smoke_test_note`) ou `not_run` (rien n'a été publié :
    /// copie déjà installée ou exécutable du système).
    pub smoke_test: &'static str,
    /// Raison du test ignoré.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub smoke_test_note: Option<String>,
}

/// Résultat d'une installation.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "method")]
pub enum VoiceEnhancementInstallReport {
    #[serde(rename = "rnnoise")]
    Rnnoise(RnnoiseModelsReport),
    /// Étiqueté `deep-filter`, comme l'argument de la CLI.
    #[serde(rename = "deep-filter")]
    DeepFilter(DeepFilterReport),
}

/// État de chaque débruiteur vocal, en lecture seule. Interroge le FFmpeg que
/// les travaux utilisent : RNNoise n'est installé que si ce FFmpeg peut
/// l'exécuter.
pub fn voice_enhancement_status() -> Result<Vec<VoiceEnhancementStatus>, AppError> {
    voice_enhancement_status_with(&FfmpegAudioEngine::new())
}

fn voice_enhancement_status_with(
    engine: &FfmpegAudioEngine,
) -> Result<Vec<VoiceEnhancementStatus>, AppError> {
    VOICE_ENHANCEMENT_METHODS
        .into_iter()
        .map(|method| {
            let VoiceEnhancementInspection { state, source, directory, detail, pinned } =
                engine.inspect_voice_enhancement(method)?;
            Ok(VoiceEnhancementStatus { method, state, source, directory, detail, pinned })
        })
        .collect()
}

/// Intégrité hors ligne des ressources qu'un débruiteur vocal a dans le magasin.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct VoiceEnhancementCheck {
    #[serde(serialize_with = "serialize_method")]
    pub method: VoiceEnhancementMethod,
    /// Clé de la ressource dans le magasin (celle de son reçu, s'il existe).
    pub key: String,
    /// Version relevée dans le reçu, quand il y en a un.
    pub version: Option<String>,
    /// Anomalies relevées ; vide quand tout est intègre.
    pub problems: Vec<String>,
}

/// Contrôle, hors ligne et en lecture seule, ce que Nemo a installé pour les
/// débruiteurs vocaux : les modèles RNNoise contre les empreintes épinglées
/// dans Nemo, et la copie gérée de `deep-filter` contre son reçu et l'épingle
/// du catalogue. Un `deep-filter` du système (PATH, `NEMO_DEEP_FILTER_BIN`)
/// n'est pas installé par Nemo : il n'est pas contrôlé ici. Une ressource
/// absente n'a pas de ligne.
#[must_use]
pub fn check_installed_voice_enhancement(
    inspector: &Inspector<'_>,
    resources_root: &Path,
) -> Vec<VoiceEnhancementCheck> {
    check_with(resources_root, |id| inspector.verify_managed(id))
}

fn check_with(
    resources_root: &Path,
    verify_managed: impl Fn(ResourceId) -> ManagedVerification,
) -> Vec<VoiceEnhancementCheck> {
    let mut checks = Vec::new();
    if rnnoise_models_present(resources_root) {
        let problems = verify_rnnoise_models(resources_root)
            .err()
            .map(|error| vec![error.to_string()])
            .unwrap_or_default();
        checks.push(VoiceEnhancementCheck {
            method: VoiceEnhancementMethod::Rnnoise,
            key: RNNOISE_STORE_KEY.to_owned(),
            version: None,
            problems,
        });
    }
    let key = resource_key(ResourceId::DeepFilter);
    let deep_filter = |version: Option<String>, problems: Vec<String>| VoiceEnhancementCheck {
        method: VoiceEnhancementMethod::DeepFilter,
        key: key.as_str().to_owned(),
        version,
        problems,
    };
    match verify_managed(ResourceId::DeepFilter) {
        ManagedVerification::Verified { version, .. } => {
            checks.push(deep_filter(Some(version), Vec::new()));
        }
        ManagedVerification::Mismatch { reasons } => checks.push(deep_filter(None, reasons)),
        // Un dossier sans reçu est une installation de Nemo abîmée.
        ManagedVerification::NotManaged
            if nemo_deps::ResourceStore::new(resources_root).is_managed(&key) =>
        {
            checks.push(deep_filter(
                None,
                vec!["la copie installée par Nemo n'a plus de reçu d'installation".to_owned()],
            ));
        }
        ManagedVerification::NotManaged => {}
    }
    checks
}

/// Installe les ressources d'un débruiteur vocal (téléchargements épinglés et
/// vérifiés). Des ressources déjà installées et intègres sont seulement
/// revérifiées. `managed` n'a de sens que pour deep-filter : il installe la
/// copie épinglée de Nemo même si un exécutable du système est déjà présent.
pub fn install_voice_enhancement(
    method: VoiceEnhancementMethod,
    managed: bool,
    progress: &mut ProgressCallback<'_>,
) -> Result<VoiceEnhancementInstallReport, AppError> {
    match method {
        VoiceEnhancementMethod::Rnnoise if managed => Err(CoreError::Conflict(
            "`--managed` ne concerne que deep-filter ; les modèles RNNoise sont toujours épinglés \
             et vérifiés"
                .to_owned(),
        )
        .into()),
        VoiceEnhancementMethod::Rnnoise => {
            let root = user_resources_root()?;
            install_rnnoise_models(&root, progress)
                .map(VoiceEnhancementInstallReport::Rnnoise)
                .map_err(|error: CoreError| error.into())
        }
        VoiceEnhancementMethod::DeepFilter => {
            install_deep_filter(managed, progress).map(VoiceEnhancementInstallReport::DeepFilter)
        }
    }
}

/// Vrai si Nemo a installé des ressources de ce débruiteur dans son magasin.
pub fn voice_enhancement_installed_by_nemo(
    method: VoiceEnhancementMethod,
) -> Result<bool, AppError> {
    let root = user_resources_root()?;
    Ok(match method {
        VoiceEnhancementMethod::Rnnoise => rnnoise_models_present(&root),
        VoiceEnhancementMethod::DeepFilter => {
            nemo_deps::ResourceStore::new(&root).is_managed(&resource_key(ResourceId::DeepFilter))
        }
    })
}

/// Retire du magasin les ressources installées par Nemo pour un débruiteur ;
/// `None` si elles n'y étaient pas. Un `deep-filter` du système (PATH,
/// `NEMO_DEEP_FILTER_BIN`) n'est jamais touché.
pub fn remove_voice_enhancement(
    method: VoiceEnhancementMethod,
) -> Result<Option<VoiceEnhancementRemoval>, AppError> {
    let root = user_resources_root()?;
    let removal = match method {
        VoiceEnhancementMethod::Rnnoise => remove_rnnoise_models(&root)?,
        VoiceEnhancementMethod::DeepFilter => nemo_deps::ResourceStore::new(&root)
            .remove(&resource_key(ResourceId::DeepFilter))
            .map_err(deps_error)?,
    };
    Ok(removal.map(|removal| VoiceEnhancementRemoval {
        method,
        version: removal.version,
        directory: removal.directory,
    }))
}

/// Ce que demande l'installation de `deep-filter` selon l'état trouvé.
#[derive(Debug, PartialEq, Eq)]
enum DeepFilterAction {
    /// Copie de Nemo, vérifiée : rien à faire.
    AlreadyInstalled,
    /// Exécutable du système utilisable et `--managed` absent : rien à télécharger.
    SystemProvided,
    /// Installer la copie épinglée, même par-dessus une autre copie.
    InstallPinned { repair: bool },
    /// Absent ou inutilisable : installation par le plan du catalogue.
    Plan,
    /// La variable d'override désigne un exécutable inutilisable : seul
    /// l'utilisateur peut la corriger, rien ne s'installe.
    FixOverride,
}

fn deep_filter_action(state: &DeepFilterState, managed: bool) -> DeepFilterAction {
    match state {
        DeepFilterState::Ready(program) if program.origin.is_pinned() => {
            DeepFilterAction::AlreadyInstalled
        }
        DeepFilterState::Ready(_) if managed => DeepFilterAction::InstallPinned { repair: false },
        DeepFilterState::Ready(_) => DeepFilterAction::SystemProvided,
        DeepFilterState::Damaged(_) => DeepFilterAction::InstallPinned { repair: true },
        DeepFilterState::Missing | DeepFilterState::Unusable(_) => DeepFilterAction::Plan,
        DeepFilterState::Overridden { .. } => DeepFilterAction::FixOverride,
    }
}

fn install_deep_filter(
    managed: bool,
    progress: &mut ProgressCallback<'_>,
) -> Result<DeepFilterReport, AppError> {
    let root = user_resources_root()?;
    progress(ExecutionProgress::activity("Recherche de deep-filter"));
    let state = inspect_deep_filter(None, &root)?;
    let smoke = SmokeTestCheck::new(FfmpegAudioEngine::new().with_resources_root(root.clone()));
    let repaired = match deep_filter_action(&state, managed) {
        DeepFilterAction::AlreadyInstalled | DeepFilterAction::SystemProvided => {
            let DeepFilterState::Ready(program) = state else {
                return Err(CoreError::Conflict(
                    "l'état de deep-filter est incohérent ; relance `nemo doctor` puis `nemo deps` pour le réinstaller"
                        .to_owned(),
                ).into());
            };
            let status =
                if program.origin.is_pinned() { "already_installed" } else { "system_provided" };
            return Ok(deep_filter_report(program, status, &SmokeTestCheck::not_run()));
        }
        DeepFilterAction::InstallPinned { repair } => {
            let context = ResourceContext::detect().map_err(deps_error)?;
            let inspector = context.inspector();
            let http = HttpClient::new().map_err(deps_error)?;
            let check = |id: ResourceId, program: &Path| smoke.check(id, program);
            let installer = deep_filter_installer(&inspector, context.store(), &http, &check);
            let _activity = nemo_shutdown::activity("installation de deep-filter");
            let shutdown = nemo_shutdown::token();
            let cancel = || shutdown.is_requested();
            let mut observer = ProgressObserver { progress };
            let step = installer.install_pinned(ResourceId::DeepFilter, &mut observer, &cancel);
            if let Some(reason) = failure_reason(&step.outcome) {
                return Err(install_failed(&reason));
            }
            repair
        }
        DeepFilterAction::Plan => {
            install_with_plan(&smoke, progress)?;
            false
        }
        DeepFilterAction::FixOverride => {
            let DeepFilterState::Overridden { variable, reason } = state else {
                return Err(CoreError::Conflict(
                    "l'état de deep-filter est incohérent ; relance `nemo doctor` puis `nemo deps` pour le réinstaller"
                        .to_owned(),
                ).into());
            };
            return Err(CoreError::Conflict(override_guidance(&variable, &reason)).into());
        }
    };
    match inspect_deep_filter(None, &root)? {
        DeepFilterState::Ready(program) => Ok(deep_filter_report(
            program,
            if repaired { "repaired" } else { "downloaded" },
            &smoke,
        )),
        DeepFilterState::Missing => Err(CoreError::Conflict(
            "deep-filter installé mais introuvable ; vérifie NEMO_DEEP_FILTER_BIN".to_owned(),
        )
        .into()),
        DeepFilterState::Unusable(reason)
        | DeepFilterState::Damaged(reason)
        | DeepFilterState::Overridden { reason, .. } => {
            Err(CoreError::Conflict(format!("deep-filter installé mais inutilisable : {reason}"))
                .into())
        }
    }
}

/// Installateur de `deep-filter` : toute publication passe par le test
/// fonctionnel, qui annule l'installation et rend la version précédente si le
/// programme ne tourne pas.
fn deep_filter_installer<'a>(
    inspector: &'a nemo_deps::Inspector<'a>,
    store: &'a nemo_deps::ResourceStore,
    http: &'a HttpClient,
    check: nemo_deps::install::PublicationCheck<'a>,
) -> Installer<'a> {
    Installer::new(inspector, store, http).with_publication_check(check)
}

/// Installation d'un `deep-filter` absent ou inutilisable par le plan du
/// catalogue, qui garde le repli sur la procédure manuelle.
fn install_with_plan(
    smoke: &SmokeTestCheck,
    progress: &mut ProgressCallback<'_>,
) -> Result<(), AppError> {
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
    let check = |id: ResourceId, program: &Path| smoke.check(id, program);
    let installer = deep_filter_installer(&inspector, context.store(), &http, &check);
    let _activity = nemo_shutdown::activity("installation de deep-filter");
    let shutdown = nemo_shutdown::token();
    let cancel = || shutdown.is_requested();
    let mut observer = ProgressObserver { progress };
    let report = installer.execute(&plan, &mut observer, &cancel);
    match report.failures().next().and_then(|step| failure_reason(&step.outcome)) {
        Some(reason) => Err(install_failed(&reason)),
        None => Ok(()),
    }
}

/// Raison d'un échec ou d'un abandon d'étape ; `None` si l'étape a réussi.
fn failure_reason(outcome: &StepOutcome) -> Option<String> {
    match outcome {
        StepOutcome::Failed { message, .. } => Some(message.clone()),
        StepOutcome::Skipped { reason } => Some(reason.clone()),
        _ => None,
    }
}

fn install_failed(reason: &str) -> AppError {
    CoreError::Conflict(format!("installation de deep-filter impossible : {reason}")).into()
}

fn deep_filter_report(
    program: DeepFilterProgram,
    status: &'static str,
    smoke: &SmokeTestCheck,
) -> DeepFilterReport {
    let (smoke_test, smoke_test_note) = smoke.summary();
    DeepFilterReport {
        pinned: program.origin.is_pinned(),
        origin: program.origin,
        program: program.program,
        version: program.version,
        sha256: program.sha256,
        status,
        smoke_test,
        smoke_test_note,
    }
}

/// Test de fonctionnement de `deep-filter`, branché sur la publication : il
/// s'exécute avant que la version précédente soit retirée, et son échec annule
/// l'installation.
struct SmokeTestCheck {
    engine: Option<FfmpegAudioEngine>,
    outcome: std::cell::RefCell<Option<DeepFilterSmokeTest>>,
}

impl SmokeTestCheck {
    fn new(engine: FfmpegAudioEngine) -> Self {
        Self { engine: Some(engine), outcome: std::cell::RefCell::new(None) }
    }

    /// Aucun test : rien n'a été publié.
    fn not_run() -> Self {
        Self { engine: None, outcome: std::cell::RefCell::new(None) }
    }

    /// Contrôle de publication. Le programme est lancé directement, sans le bail
    /// de `deep-filter` : l'installation tient déjà le verrou exclusif de la
    /// ressource, un bail partagé s'y heurterait et ferait échouer l'installation.
    fn check(&self, id: ResourceId, program: &Path) -> Result<(), String> {
        let Some(engine) = self.engine.as_ref().filter(|_| id == ResourceId::DeepFilter) else {
            return Ok(());
        };
        match engine.smoke_test_deep_filter(program) {
            Ok(outcome) => {
                *self.outcome.borrow_mut() = Some(outcome);
                Ok(())
            }
            Err(error) if nemo_shutdown::token().is_requested() => Err(format!(
                "{error} ; installation annulée ; la version précédente, s'il y en avait une, \
                 reste en place"
            )),
            Err(error) => Err(format!(
                "le test de fonctionnement de deep-filter a échoué : {error} ; l'installation a \
                 été annulée ; la version précédente, s'il y en avait une, reste en place. Vérifie le processeur \
                 (AVX ou NEON) ou indique un autre exécutable avec NEMO_DEEP_FILTER_BIN"
            )),
        }
    }

    fn summary(&self) -> (&'static str, Option<String>) {
        match &*self.outcome.borrow() {
            Some(DeepFilterSmokeTest::Passed) => ("passed", None),
            Some(DeepFilterSmokeTest::Skipped(reason)) => ("skipped", Some(reason.clone())),
            None => ("not_run", None),
        }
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

#[cfg(all(test, unix))]
mod tests {
    #[test]
    fn json_method_uses_the_cli_spelling() -> Result<(), serde_json::Error> {
        let check = VoiceEnhancementCheck {
            method: VoiceEnhancementMethod::DeepFilter,
            key: "deep_filter".to_owned(),
            version: None,
            problems: Vec::new(),
        };
        assert_eq!(serde_json::to_value(&check)?["method"], "deep-filter");
        Ok(())
    }

    use std::os::unix::fs::PermissionsExt;
    use std::time::Duration;

    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn the_deep_filter_installer_always_carries_the_publication_check() -> TestResult {
        let dir = tempfile::tempdir()?;
        let environment = nemo_deps::Environment::detect().map_err(|error| error.to_string())?;
        let runner = nemo_deps::SystemRunner::default();
        let store = nemo_deps::ResourceStore::new(dir.path());
        let inspector = Inspector::new(&environment, &runner, Some(&store));
        let http = HttpClient::new().map_err(|error| error.to_string())?;
        let check = |_: ResourceId, _: &Path| Ok(());
        assert!(deep_filter_installer(&inspector, &store, &http, &check).has_publication_check());
        assert!(!Installer::new(&inspector, &store, &http).has_publication_check());
        Ok(())
    }

    fn publish_deep_filter(root: &Path, bytes: &[u8], version: &str) -> TestResult {
        let store = nemo_deps::ResourceStore::new(root);
        let lock = store.lock(&resource_key(ResourceId::DeepFilter))?;
        let staging = store.staging(&lock)?;
        std::fs::create_dir(staging.path().join("bin"))?;
        std::fs::write(staging.path().join("bin/deep-filter"), bytes)?;
        let source = nemo_deps::store::ReceiptSource {
            kind: "download".to_owned(),
            location: "test".to_owned(),
            digest: None,
        };
        store.publish(&lock, staging, version, "linux", source, Some("bin/deep-filter"))?;
        Ok(())
    }

    fn check_in(root: &Path) -> Result<Vec<VoiceEnhancementCheck>, Box<dyn std::error::Error>> {
        let environment = nemo_deps::Environment::detect().map_err(|error| error.to_string())?;
        let runner = nemo_deps::SystemRunner::default();
        let store = nemo_deps::ResourceStore::new(root);
        let inspector = Inspector::new(&environment, &runner, Some(&store));
        Ok(check_installed_voice_enhancement(&inspector, root))
    }

    fn script(path: &Path, body: &str) -> TestResult {
        std::fs::write(path, body)?;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))?;
        Ok(())
    }

    const SMOKE_PROBE: &str = r#"{"streams":[{"index":0,"codec_name":"pcm_s16le","sample_rate":"48000","channels":1,"channel_layout":"mono","sample_fmt":"s16"}],"format":{"format_name":"wav","duration":"1.0"}}"#;

    /// Un FFmpeg et un FFprobe factices, et un `deep-filter` qui répond à
    /// `--version` mais échoue (`exit_code` non nul) ou réussit sur un vrai audio.
    fn smoke_fixture(
        root: &Path,
        exit_code: u8,
    ) -> Result<(SmokeTestCheck, PathBuf), Box<dyn std::error::Error>> {
        let ffmpeg = root.join("ffmpeg");
        let ffprobe = root.join("ffprobe");
        let deep_filter = root.join("deep-filter");
        script(&ffmpeg, "#!/bin/sh\nfor last do :; done\nprintf 'RIFF0000WAVE' > \"$last\"\n")?;
        script(&ffprobe, &format!("#!/bin/sh\ncat <<'JSON'\n{SMOKE_PROBE}\nJSON\n"))?;
        script(
            &deep_filter,
            &format!(
                "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then echo 'deep_filter 0.5.6'; exit 0; fi\n\
                 if [ {exit_code} -ne 0 ]; then echo 'illegal instruction' >&2; exit {exit_code}; fi\n\
                 out=''; previous=''\nfor argument do\n\
                 if [ \"$previous\" = '-o' ]; then out=\"$argument\"; fi\n\
                 previous=\"$argument\"; last=\"$argument\"\ndone\n\
                 cp \"$last\" \"$out/$(basename \"$last\")\"\n"
            ),
        )?;
        let engine = FfmpegAudioEngine::with_programs(
            ffmpeg.into_os_string(),
            ffprobe.into_os_string(),
            Duration::from_secs(5),
            Duration::from_secs(5),
        )
        .with_resources_root(root.join("resources"));
        Ok((SmokeTestCheck::new(engine), deep_filter))
    }

    #[test]
    fn the_smoke_check_passes_a_working_deep_filter_and_reports_it() -> TestResult {
        let root = tempfile::tempdir()?;
        let (smoke, deep_filter) = smoke_fixture(root.path(), 0)?;
        smoke.check(ResourceId::DeepFilter, &deep_filter)?;
        assert_eq!(smoke.summary(), ("passed", None));
        Ok(())
    }

    #[test]
    fn the_smoke_check_refuses_a_deep_filter_that_fails_on_real_input() -> TestResult {
        let root = tempfile::tempdir()?;
        let (smoke, deep_filter) = smoke_fixture(root.path(), 4)?;
        let reason = smoke
            .check(ResourceId::DeepFilter, &deep_filter)
            .err()
            .ok_or("le test devait refuser deep-filter")?;
        assert!(reason.contains("illegal instruction"), "{reason}");
        assert!(reason.contains("annulée"), "{reason}");
        // Sans version précédente (première installation), rien ne « reste en place ».
        assert!(reason.contains("s'il y en avait une"), "{reason}");
        assert!(reason.contains("NEMO_DEEP_FILTER_BIN"), "{reason}");
        assert_eq!(smoke.summary().0, "not_run");
        Ok(())
    }

    #[test]
    fn the_smoke_check_ignores_other_resources_and_runs_nothing_when_disabled() -> TestResult {
        let root = tempfile::tempdir()?;
        let (smoke, deep_filter) = smoke_fixture(root.path(), 4)?;
        smoke.check(ResourceId::Ffmpeg, &deep_filter)?;
        SmokeTestCheck::not_run().check(ResourceId::DeepFilter, &deep_filter)?;
        assert_eq!(smoke.summary().0, "not_run");
        Ok(())
    }

    #[test]
    fn the_smoke_check_is_skipped_without_ffmpeg() -> TestResult {
        let root = tempfile::tempdir()?;
        let (_, deep_filter) = smoke_fixture(root.path(), 0)?;
        let engine = FfmpegAudioEngine::with_programs(
            root.path().join("absent").into_os_string(),
            root.path().join("absent").into_os_string(),
            Duration::from_secs(5),
            Duration::from_secs(5),
        )
        .with_resources_root(root.path().join("resources"));
        let smoke = SmokeTestCheck::new(engine);
        smoke.check(ResourceId::DeepFilter, &deep_filter)?;
        let (state, note) = smoke.summary();
        assert_eq!(state, "skipped");
        assert!(note.is_some_and(|note| note.contains("ffmpeg")));
        Ok(())
    }

    fn report_for(smoke: &SmokeTestCheck) -> DeepFilterReport {
        let program = DeepFilterProgram {
            program: PathBuf::from("deep-filter"),
            version: "deep_filter 0.5.6".to_owned(),
            sha256: "0".repeat(64),
            origin: DeepFilterOrigin::Managed,
        };
        deep_filter_report(program, "downloaded", smoke)
    }

    #[test]
    fn the_install_report_carries_the_smoke_test_outcome() -> TestResult {
        let root = tempfile::tempdir()?;
        let (passed, deep_filter) = smoke_fixture(root.path(), 0)?;
        passed.check(ResourceId::DeepFilter, &deep_filter)?;
        let report = report_for(&passed);
        assert_eq!((report.smoke_test, report.smoke_test_note), ("passed", None));

        let engine = FfmpegAudioEngine::with_programs(
            root.path().join("absent").into_os_string(),
            root.path().join("absent").into_os_string(),
            Duration::from_secs(5),
            Duration::from_secs(5),
        )
        .with_resources_root(root.path().join("resources"));
        let skipped = SmokeTestCheck::new(engine);
        skipped.check(ResourceId::DeepFilter, &deep_filter)?;
        let report = report_for(&skipped);
        assert_eq!(report.smoke_test, "skipped");
        assert!(report.smoke_test_note.is_some());

        assert_eq!(report_for(&SmokeTestCheck::not_run()).smoke_test, "not_run");
        Ok(())
    }

    /// L'installation tient le verrou exclusif de la ressource : le test ne doit
    /// pas prendre le bail de `deep-filter`, sinon l'installation échouerait seule.
    #[test]
    fn the_smoke_check_runs_while_the_install_holds_the_exclusive_lock() -> TestResult {
        let root = tempfile::tempdir()?;
        let (smoke, deep_filter) = smoke_fixture(root.path(), 0)?;
        let store = nemo_deps::ResourceStore::new(root.path().join("resources"));
        let _exclusive = store.lock(&resource_key(ResourceId::DeepFilter))?;
        smoke.check(ResourceId::DeepFilter, &deep_filter)?;
        assert_eq!(smoke.summary().0, "passed");
        Ok(())
    }

    #[test]
    fn nothing_installed_means_nothing_to_check() -> TestResult {
        let root = tempfile::tempdir()?;
        assert!(check_in(root.path())?.is_empty());
        Ok(())
    }

    #[test]
    fn a_rnnoise_directory_without_receipt_is_not_checked_as_installed() -> TestResult {
        let root = tempfile::tempdir()?;
        let directory = nemo_media::voice_enhancement::rnnoise_models_directory(root.path());
        std::fs::create_dir_all(&directory)?;
        std::fs::write(directory.join("bd.rnnn"), b"pas le bon modele")?;
        assert!(check_in(root.path())?.is_empty());
        Ok(())
    }

    const PINNED_ASSET: &[u8] = b"asset epingle";

    fn raw_pin(
        version: &'static str,
    ) -> Result<nemo_deps::PinnedDownload, Box<dyn std::error::Error>> {
        use sha2::{Digest, Sha256};
        let sha256 = Sha256::digest(PINNED_ASSET)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        Ok(nemo_deps::PinnedDownload {
            version,
            sha256: Box::leak(sha256.into_boxed_str()),
            format: nemo_deps::model::ArchiveFormat::Raw,
            layout: nemo_deps::model::Layout::Executable { path: "", file_name: "deep-filter" },
        })
    }

    fn check_against(
        root: &Path,
        pin: nemo_deps::PinnedDownload,
    ) -> Result<Vec<VoiceEnhancementCheck>, Box<dyn std::error::Error>> {
        let environment = nemo_deps::Environment::detect().map_err(|error| error.to_string())?;
        let runner = nemo_deps::SystemRunner::default();
        let store = nemo_deps::ResourceStore::new(root);
        let inspector = Inspector::new(&environment, &runner, Some(&store));
        Ok(check_with(root, |id| inspector.verify_managed_against(id, Some(pin))))
    }

    #[test]
    fn an_intact_managed_deep_filter_at_the_pinned_version_has_no_problem() -> TestResult {
        let root = tempfile::tempdir()?;
        publish_deep_filter(root.path(), PINNED_ASSET, "0.5.6")?;
        let checks = check_against(root.path(), raw_pin("0.5.6")?)?;
        assert_eq!(checks.len(), 1);
        assert_eq!(checks[0].method, VoiceEnhancementMethod::DeepFilter);
        assert!(checks[0].problems.is_empty(), "{checks:?}");
        assert_eq!(checks[0].version.as_deref(), Some("0.5.6"));
        Ok(())
    }

    #[test]
    fn an_unmodified_managed_deep_filter_at_the_wrong_version_reports_the_version() -> TestResult {
        let root = tempfile::tempdir()?;
        publish_deep_filter(root.path(), PINNED_ASSET, "0.0.0")?;
        let checks = check_against(root.path(), raw_pin("0.5.6")?)?;
        assert_eq!(checks.len(), 1);
        assert!(checks[0].problems.iter().any(|problem| problem.contains("version")), "{checks:?}");
        Ok(())
    }

    #[test]
    fn a_tampered_managed_deep_filter_is_reported() -> TestResult {
        let root = tempfile::tempdir()?;
        publish_deep_filter(root.path(), PINNED_ASSET, "0.5.6")?;
        let store = nemo_deps::ResourceStore::new(root.path());
        let entry = store
            .current(&resource_key(ResourceId::DeepFilter))?
            .and_then(|installed| installed.entry_point)
            .ok_or("point d'entrée absent")?;
        // Même taille, autres octets : seul le recalcul de l'empreinte le voit.
        std::fs::write(entry, b"asset trompeur")?;
        let checks = check_against(root.path(), raw_pin("0.5.6")?)?;
        assert_eq!(checks.len(), 1);
        assert!(!checks[0].problems.is_empty(), "{checks:?}");
        Ok(())
    }

    #[test]
    fn a_deep_filter_directory_without_receipt_is_reported() -> TestResult {
        let root = tempfile::tempdir()?;
        std::fs::create_dir_all(root.path().join("deep_filter/0.0.0"))?;
        std::fs::write(root.path().join("deep_filter/current.json"), br#"{"version":"0.0.0"}"#)?;
        let checks = check_in(root.path())?;
        assert_eq!(checks.len(), 1);
        assert!(checks[0].problems.iter().any(|problem| problem.contains("reçu")), "{checks:?}");
        Ok(())
    }

    #[test]
    fn a_removed_deep_filter_is_neither_damaged_nor_installed() -> TestResult {
        let root = tempfile::tempdir()?;
        publish_deep_filter(root.path(), PINNED_ASSET, "0.5.6")?;
        let store = nemo_deps::ResourceStore::new(root.path());
        let key = resource_key(ResourceId::DeepFilter);
        assert!(store.is_managed(&key));
        assert!(store.remove(&key)?.is_some());
        // Le dossier et son verrou restent, mais plus rien n'est installé.
        assert!(root.path().join("deep_filter").exists());
        assert!(check_in(root.path())?.is_empty());
        assert!(!store.is_managed(&key));
        Ok(())
    }

    #[test]
    fn resources_and_their_reverse_lookup_agree() {
        for id in VOICE_ENHANCEMENT_RESOURCES {
            assert!(voice_enhancement_of_resource(id).is_some(), "{id:?}");
        }
        for (id, method) in RESOURCE_METHODS {
            assert!(VOICE_ENHANCEMENT_RESOURCES.contains(&id));
            assert_eq!(voice_enhancement_of_resource(id), Some(method));
            assert!(VOICE_ENHANCEMENT_METHODS.contains(&method));
        }
        let covered = nemo_deps::RESOURCE_CATALOG
            .iter()
            .filter(|spec| voice_enhancement_of_resource(spec.id).is_some())
            .count();
        assert_eq!(covered, VOICE_ENHANCEMENT_RESOURCES.len());
    }

    #[test]
    fn status_says_unusable_when_ffmpeg_lacks_arnndn() -> TestResult {
        let dir = tempfile::tempdir()?;
        let ffmpeg = dir.path().join("ffmpeg");
        std::fs::write(&ffmpeg, "#!/bin/sh\necho ' TS afftdn A->A Denoise.'\n")?;
        std::fs::set_permissions(&ffmpeg, std::fs::Permissions::from_mode(0o755))?;
        let missing_df = dir.path().join("absent").join("deep-filter");
        let engine = FfmpegAudioEngine::with_programs(
            ffmpeg.as_os_str(),
            ffmpeg.as_os_str(),
            Duration::from_secs(2),
            Duration::from_secs(2),
        )
        .with_resources_root(dir.path().join("resources"))
        .with_deep_filter_program(missing_df);
        let statuses = voice_enhancement_status_with(&engine)?;
        let state = |method| statuses.iter().find(|status| status.method == method);
        let rnnoise = state(VoiceEnhancementMethod::Rnnoise).ok_or("RNNoise absent")?;
        assert_eq!(rnnoise.state, VoiceEnhancementResourceState::Unusable);
        assert!(rnnoise.detail.contains("arnndn"), "{}", rnnoise.detail);
        let deep_filter = state(VoiceEnhancementMethod::DeepFilter).ok_or("DeepFilter absent")?;
        assert_eq!(deep_filter.state, VoiceEnhancementResourceState::Unusable);
        assert!(deep_filter.pinned);
        assert!(
            deep_filter.source.contains("DeepFilterNet 0.5.6"),
            "la source doit nommer la version épinglée : {}",
            deep_filter.source
        );
        Ok(())
    }

    fn program(origin: DeepFilterOrigin) -> DeepFilterProgram {
        DeepFilterProgram {
            program: PathBuf::from("deep-filter"),
            version: "deep_filter 0.5.6".to_owned(),
            sha256: "ab".repeat(32),
            origin,
        }
    }

    #[test]
    fn only_a_verified_managed_copy_is_already_installed() {
        use DeepFilterAction::{AlreadyInstalled, InstallPinned, Plan, SystemProvided};
        let ready = |origin| DeepFilterState::Ready(program(origin));
        for managed in [false, true] {
            assert_eq!(
                deep_filter_action(&ready(DeepFilterOrigin::Managed), managed),
                AlreadyInstalled
            );
            assert_eq!(
                deep_filter_action(&DeepFilterState::Damaged("x".to_owned()), managed),
                InstallPinned { repair: true }
            );
            assert_eq!(deep_filter_action(&DeepFilterState::Missing, managed), Plan);
            assert_eq!(
                deep_filter_action(
                    &DeepFilterState::Overridden {
                        variable: "NEMO_DEEP_FILTER_BIN".to_owned(),
                        reason: "x".to_owned()
                    },
                    managed
                ),
                DeepFilterAction::FixOverride
            );
        }
        for origin in
            [DeepFilterOrigin::System, DeepFilterOrigin::Override, DeepFilterOrigin::Explicit]
        {
            // Sans `--managed`, un exécutable du système n'est ni téléchargé ni déclaré installé.
            assert_eq!(deep_filter_action(&ready(origin), false), SystemProvided);
            assert_eq!(deep_filter_action(&ready(origin), true), InstallPinned { repair: false });
        }
    }

    #[test]
    fn the_report_names_the_origin_and_whether_it_is_pinned() {
        let report = deep_filter_report(
            program(DeepFilterOrigin::System),
            "system_provided",
            &SmokeTestCheck::not_run(),
        );
        assert_eq!(report.origin, DeepFilterOrigin::System);
        assert!(!report.pinned);
        assert!(
            deep_filter_report(
                program(DeepFilterOrigin::Managed),
                "downloaded",
                &SmokeTestCheck::not_run(),
            )
            .pinned
        );
    }

    #[test]
    fn managed_is_refused_for_rnnoise_before_touching_anything() {
        let error = install_voice_enhancement(VoiceEnhancementMethod::Rnnoise, true, &mut |_| {})
            .err()
            .map(|error| error.to_string())
            .unwrap_or_default();
        assert!(error.contains("--managed") && error.contains("deep-filter"), "{error}");
    }
}
