//! Moteur d'exécution générique. Les stratégies métier ne définissent que la
//! sémantique ; budgets, segmentation, choix du mode, appels et checkpoints
//! restent de la responsabilité de cette crate.
use std::{
    collections::{BTreeSet, HashSet},
    sync::{Arc, Mutex},
    time::Instant,
};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use nemo_vault::Vault;

use crate::{
    AiCancellation, AiCapability, AiCheckpoint, AiCheckpointStore, AiEvent, AiEventKind,
    AiEventSink, AiOperationError, AiOperationIdentity, AiOperationState, AiOperationStore,
    AiResumePoint, AiStorageError, AiUsageEvent, AiUsageStore, BudgetEngine, LlmError, LlmProvider,
    LocalTokenizer, ManagedProvider, ProviderProfile, ProviderRuntimeManager, StructuredRequest,
    StructuredResponse, account_structured_request, fingerprint,
    runs::{AiRunIdentity, AiRunPolicy, AiRunState, AiRunStore},
};

mod planning;
pub use planning::{
    AiExecutionPlan, AiPlanDecision, AiPlannedMapUnit, AiPlannedReduce, AiPlannedRequest,
};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AiPromptTemplate {
    pub prompt_version: String,
    pub system_prompt: String,
    pub user_prompt: String,
    pub response_schema: Value,
    /// Sous-ensemble sémantique du contenu utilisateur utilisé uniquement pour
    /// prévoir la taille de sortie. Il n'est pas ajouté une seconde fois au prompt.
    /// À défaut, le moteur estime depuis `user_prompt` en entier.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_estimation_input: Option<String>,
    pub temperature: f32,
}

impl AiPromptTemplate {
    fn into_request(self, profile: &ProviderProfile, output_tokens: u32) -> StructuredRequest {
        StructuredRequest {
            model: profile.model.clone(),
            prompt_version: self.prompt_version,
            system_prompt: self.system_prompt,
            user_prompt: self.user_prompt,
            response_schema: self.response_schema,
            temperature: self.temperature,
            max_output_tokens: output_tokens,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AiWorkItem {
    /// Identifiant stable et unique dans l'ensemble des unités d'une opération.
    pub id: String,
    pub payload: Value,
    #[serde(default)]
    pub provenance: Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AiStageResult {
    pub id: String,
    pub value: Value,
}

/// Façon de consolider plusieurs résultats Map en un résultat unique.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AiReduction {
    /// Consolidation par le modèle, éventuellement sur plusieurs niveaux.
    #[default]
    Model,
    /// Consolidation locale déterministe par la stratégie, sans appel IA
    /// (concaténation de lots indépendants, déduplication par clé, etc.).
    Local,
}

/// Nature d'une étape d'exécution générique.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AiStageKind {
    OneShot,
    Map,
    Reduce,
}

impl AiStageKind {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::OneShot => "one_shot",
            Self::Map => "map",
            Self::Reduce => "reduce",
        }
    }
}

/// Entrées métier exactes qui ont produit un résultat d'étape.
#[derive(Debug, Clone, Copy)]
pub enum AiStageInput<'a> {
    OneShot(&'a Value),
    Map(&'a [AiWorkItem]),
    Reduce(&'a [AiStageResult]),
}

/// Contexte transmis à la stratégie pour accepter un résultat d'étape.
/// Il ne contient que des données métier : ni provider, ni budget, ni stockage.
#[derive(Debug, Clone, Copy)]
pub struct AiStageContext<'a> {
    /// Identifiant de l'unité produite (`result`, `map-…`, `reduce-…`).
    pub unit_id: &'a str,
    pub input: AiStageInput<'a>,
}

impl AiStageContext<'_> {
    #[must_use]
    pub const fn kind(&self) -> AiStageKind {
        match self.input {
            AiStageInput::OneShot(_) => AiStageKind::OneShot,
            AiStageInput::Map(_) => AiStageKind::Map,
            AiStageInput::Reduce(_) => AiStageKind::Reduce,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AiExecutionMode {
    OneShot,
    MapReduce,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AiExecutionReport {
    pub operation_id: String,
    pub mode: AiExecutionMode,
    pub map_units: u64,
    pub reduce_levels: u32,
    pub reused_checkpoints: u64,
    /// Profil principal demandé pour l'opération.
    pub provider_profile_id: String,
    /// Modèle du profil principal demandé.
    pub model: String,
    /// Profils qui ont réellement produit les résultats utilisés (fallback
    /// inclus), triés et sans doublon.
    #[serde(default)]
    pub served_profile_ids: Vec<String>,
    /// Durée de l'exécution qui a produit ce rapport.
    #[serde(default)]
    pub elapsed_ms: u64,
    /// Consommation cumulée de l'opération (toutes exécutions et reprises),
    /// lorsqu'un catalogue d'usage est configuré.
    #[serde(default)]
    pub usage: Option<crate::AiUsageSummary>,
    /// Vrai lorsque le résultat d'une opération déjà terminée est servi sans
    /// aucune nouvelle étape.
    #[serde(default)]
    pub reused_result: bool,
    /// Estimation de sortie calibrée sur l'usage observé, si elle a été appliquée.
    #[serde(default)]
    pub calibrated_output_percent: Option<u8>,
}

#[derive(Debug, thiserror::Error)]
pub enum AiError {
    #[error(transparent)]
    Storage(#[from] AiStorageError),
    #[error(transparent)]
    Provider(#[from] LlmError),
    #[error("configuration IA invalide : {0}")]
    Configuration(String),
    #[error("stratégie IA invalide : {0}")]
    Strategy(String),
    #[error("le traitement Map/Reduce ne peut pas réduire davantage : {0}")]
    CannotReduce(String),
    /// Le résultat du modèle viole une règle métier ; il n'est pas checkpointé.
    #[error("résultat IA refusé par la validation métier : {0}")]
    InvalidResult(String),
    /// Le modèle signale explicitement qu'il ne peut pas produire un résultat fiable.
    #[error("{0}")]
    ModelOutcome(crate::ModelOutcomeIssue),
    /// L'opération a été annulée par l'appelant ; elle reste reprenable.
    #[error("opération IA annulée")]
    Cancelled,
    /// Une autre exécution (processus ou thread) traite déjà cette opération.
    #[error("l'opération IA `{0}` est déjà en cours d'exécution")]
    OperationInProgress(String),
}

impl AiError {
    /// Code stable et sans contenu potentiellement sensible pour les événements.
    fn safe_failure_code(&self) -> &'static str {
        match self {
            Self::Storage(AiStorageError::NotFound { .. }) => "storage_not_found",
            Self::Storage(AiStorageError::Conflict(_)) => "storage_conflict",
            Self::Storage(AiStorageError::Persistence(_)) => "storage_failure",
            Self::Provider(error) => error.safe_failure_code(),
            Self::Configuration(_) => "invalid_configuration",
            Self::Strategy(_) => "invalid_strategy",
            Self::CannotReduce(_) => "cannot_reduce",
            Self::InvalidResult(_) => "invalid_result",
            Self::ModelOutcome(_) => "model_outcome_issue",
            Self::Cancelled => "cancelled",
            Self::OperationInProgress(_) => "operation_in_progress",
        }
    }
}

/// Contrat d'extension métier du moteur IA.
///
/// Les méthodes construisent les requêtes sémantiques et décrivent les entrées
/// atomiques. Elles ne choisissent pas les budgets, le nombre de lots, le mode
/// One-Shot/Map-Reduce, le provider, les retries ou la persistance. Les méthodes
/// de construction et `map_items` doivent être déterministes pour des entrées et
/// une `semantic_version` identiques : le moteur les consulte pendant la
/// planification puis pour exécuter et empreinter exactement les mêmes contenus.
/// Toute modification de leur sémantique exige une nouvelle `semantic_version`.
pub trait AiOperationStrategy: Send + Sync {
    fn operation_type(&self) -> &'static str;
    fn capability(&self) -> AiCapability;
    /// À incrémenter lorsqu'une règle sémantique change et rend les anciens
    /// résultats intermédiaires incompatibles.
    fn semantic_version(&self) -> &'static str;

    fn build_one_shot(&self, input: &Value) -> Result<AiPromptTemplate, AiError>;
    /// Décrit les unités métier. Si le domaine a besoin d'un contexte chevauchant,
    /// il l'intègre dans le payload/la provenance des unités ; le moteur ne duplique
    /// pas arbitrairement des tokens ou des unités sans en connaître la sémantique.
    fn map_items(&self, input: &Value) -> Result<Vec<AiWorkItem>, AiError>;

    /// Construit le prompt Map complet, contexte sémantique inclus. Le moteur mesure
    /// exactement ce prompt rendu avant de regrouper ou subdiviser les unités.
    fn build_map(&self, items: &[AiWorkItem]) -> Result<AiPromptTemplate, AiError>;
    fn build_reduce(&self, children: &[AiStageResult]) -> Result<AiPromptTemplate, AiError>;
    fn finalize(&self, root: AiStageResult) -> Result<Value, AiError>;

    /// Permet au métier de subdiviser sémantiquement une unité trop volumineuse.
    /// La stratégie ne reçoit aucun budget ni seuil technique ; le moteur mesure
    /// chaque subdivision et continue tant que le prompt dépasse ses limites.
    fn split_oversized_item(&self, _item: &AiWorkItem) -> Result<Option<Vec<AiWorkItem>>, AiError> {
        Ok(None)
    }

    /// Accepte (valide et éventuellement normalise) la réponse JSON d'une étape avant
    /// son checkpoint. Le contexte fournit les entrées exactes de l'unité, par exemple
    /// pour vérifier les preuves citées. La valeur renvoyée est celle qui est
    /// checkpointée puis transmise à Reduce/`finalize` ; un checkpoint réutilisé n'est
    /// pas réaccepté. Les refus métier utilisent [`AiError::InvalidResult`] ou
    /// [`AiError::ModelOutcome`].
    fn accept_stage_result(
        &self,
        _context: &AiStageContext<'_>,
        value: Value,
    ) -> Result<Value, AiError> {
        Ok(value)
    }

    /// Mode de consolidation des résultats Map. Par défaut, le modèle consolide.
    fn reduction(&self) -> AiReduction {
        AiReduction::Model
    }

    /// Consolidation locale utilisée lorsque [`Self::reduction`] vaut
    /// [`AiReduction::Local`]. Elle reçoit tous les résultats Map dans l'ordre des
    /// unités et ne déclenche aucun appel fournisseur.
    fn reduce_locally(&self, _children: Vec<AiStageResult>) -> Result<Value, AiError> {
        Err(AiError::Strategy(
            "reduce_locally doit être implémentée pour une réduction locale".to_owned(),
        ))
    }

    /// Lorsqu'un groupe Reduce ne contient qu'un seul résultat, le transmettre tel
    /// quel au niveau suivant au lieu de payer un appel. À activer uniquement si
    /// `build_reduce` accepte indifféremment des sorties Map et Reduce.
    fn passthrough_single_reduce_child(&self) -> bool {
        false
    }
}

/// Entrée complète d'une exécution IA après résolution du provider.
///
/// Regrouper les dépendances explicites dans une valeur nommée évite une API
/// positionnelle fragile et rend visible le contexte technique requis par le
/// moteur. Les références restent empruntées : le moteur ne prend pas
/// possession du Vault, du provider ni de la stratégie métier.
#[derive(Clone, Copy)]
pub struct AiExecutionRequest<'a> {
    pub vault: &'a Vault,
    pub operation_id: Option<&'a str>,
    pub profile: &'a ProviderProfile,
    pub provider: &'a dyn LlmProvider,
    pub strategy: &'a dyn AiOperationStrategy,
    pub input: &'a Value,
    pub events: &'a dyn AiEventSink,
    /// Jeton d'annulation coopérative ; `None` pour une exécution non annulable.
    pub cancellation: Option<&'a AiCancellation>,
    /// Retrouver, reprendre ou recalculer une opération existante.
    pub run: AiRunOptions<'a>,
}

/// Route empruntée par un consommateur qui exécute ses opérations : profil
/// effectif, fournisseur composé (fallbacks, retries, quotas) et moteur dont le
/// runtime et l'usage sont ceux de ce fournisseur.
#[derive(Clone, Copy)]
pub struct AiRoute<'a> {
    pub profile: &'a ProviderProfile,
    pub provider: &'a dyn LlmProvider,
    pub execution: &'a AiExecutionEngine,
}

/// Opération à exécuter sur une [`AiRoute`].
#[derive(Clone, Copy)]
pub struct AiRouteOperation<'a> {
    pub vault: &'a Vault,
    pub operation_id: Option<&'a str>,
    pub strategy: &'a dyn AiOperationStrategy,
    pub input: &'a Value,
    pub events: &'a dyn AiEventSink,
    pub cancellation: Option<&'a AiCancellation>,
    pub run: AiRunOptions<'a>,
}

impl AiRoute<'_> {
    /// Exécute une opération métier sur cette route.
    pub fn execute(
        &self,
        operation: AiRouteOperation<'_>,
    ) -> Result<(Value, AiExecutionReport), AiError> {
        let AiRouteOperation { vault, operation_id, strategy, input, events, cancellation, run } =
            operation;
        self.execution.execute(AiExecutionRequest {
            vault,
            operation_id,
            profile: self.profile,
            provider: self.provider,
            strategy,
            input,
            events,
            cancellation,
            run,
        })
    }
}

/// Options de réutilisation d'une opération complète.
#[derive(Debug, Clone, Copy, Default)]
pub struct AiRunOptions<'a> {
    /// Clé métier stable (ex. identifiant de révision d'une source). Avec une
    /// clé, une opération existante de même type est reprise même si les entrées
    /// ont changé : seules les unités modifiées sont recalculées.
    pub business_key: Option<&'a str>,
    pub policy: AiRunPolicy,
}

/// Contexte immuable d'une exécution en cours, partagé par toutes les étapes.
#[derive(Clone, Copy)]
struct Run<'a> {
    vault: &'a Vault,
    checkpoints: &'a AiCheckpointStore,
    operation_id: &'a str,
    profile: &'a ProviderProfile,
    provider: &'a dyn LlmProvider,
    strategy: &'a dyn AiOperationStrategy,
    events: &'a dyn AiEventSink,
    cancellation: Option<&'a AiCancellation>,
    /// Profils qui ont réellement produit les résultats (appels ou checkpoints).
    served: &'a Mutex<BTreeSet<String>>,
    /// Budgets de sortie appris au fil de l'opération, par classe d'étape.
    output_learning: &'a OutputLearning,
}

/// Apprentissage du budget de sortie au fil d'une opération.
///
/// Un modèle qui « réfléchit » (Gemini thinking, raisonnement OpenAI) consomme
/// son budget de sortie avec ses jetons de raisonnement : la réservation
/// initiale, estimée sur la seule réponse visible, est alors tronquée et doublée
/// à chaque unité. Dès qu'une unité d'une classe d'étape (`map`, `reduce`,
/// `one_shot`) a réussi, les suivantes démarrent avec ce qu'elle a réellement
/// consommé (réponse + raisonnement, marge de 25 %), sans dépasser le plafond
/// d'escalade. Le budget ne baisse jamais pendant l'opération.
#[derive(Default)]
struct OutputLearning {
    by_class: Mutex<std::collections::BTreeMap<&'static str, u32>>,
}

impl OutputLearning {
    fn class(stage: &str) -> &'static str {
        if stage.starts_with("reduce") {
            "reduce"
        } else if stage == "map" {
            "map"
        } else {
            "one_shot"
        }
    }

    /// Budget de départ : le plus grand entre la demande et l'appris, plafonné.
    fn starting_budget(&self, stage: &str, requested: u32, cap: u32) -> u32 {
        let learned = self
            .by_class
            .lock()
            .map(|map| map.get(Self::class(stage)).copied().unwrap_or(0))
            .unwrap_or(0);
        requested.max(learned.min(cap))
    }

    /// Reprise : repart de la consommation des unités déjà validées de la même
    /// version, pour ne pas retronquer la première unité rejouée.
    fn seed(&self, checkpoints: &[crate::checkpoints::AiCheckpoint], semantic_version: &str) {
        for checkpoint in checkpoints {
            if checkpoint.semantic_version == semantic_version {
                self.record(&checkpoint.stage, u32::MAX, checkpoint.usage.as_ref());
            }
        }
    }

    /// Enregistre la consommation d'une réponse complète obtenue avec `reservation`.
    fn record(&self, stage: &str, reservation: u32, usage: Option<&crate::TokenUsage>) {
        let Some(usage) = usage else { return };
        let Some(output) = usage.output_tokens else { return };
        let needed = output.saturating_add(usage.reasoning_tokens.unwrap_or(0));
        let with_margin = u32::try_from(needed.saturating_mul(125) / 100).unwrap_or(u32::MAX);
        let learned = with_margin.min(reservation.max(1));
        if let Ok(mut map) = self.by_class.lock() {
            let entry = map.entry(Self::class(stage)).or_insert(0);
            *entry = (*entry).max(learned);
        }
    }
}

impl Run<'_> {
    fn note_served(&self, profile_id: &str) {
        if let Ok(mut served) = self.served.lock() {
            served.insert(profile_id.to_owned());
        }
    }

    fn ensure_not_cancelled(&self) -> Result<(), AiError> {
        if self.cancellation.is_some_and(AiCancellation::is_cancelled) {
            return Err(AiError::Cancelled);
        }
        Ok(())
    }
}

/// Un appel fournisseur à exécuter puis checkpointer.
struct CallSpec<'a> {
    stage: &'a str,
    unit_id: &'a str,
    input_fingerprint: &'a str,
    request_fingerprint: &'a str,
    request: StructuredRequest,
    input: AiStageInput<'a>,
}

/// Mesure d'une tentative destinée au catalogue d'usage.
struct UsageSample<'a> {
    request: &'a StructuredRequest,
    response: Option<&'a StructuredResponse>,
    status: &'a str,
    estimated_input_tokens: u64,
    elapsed: std::time::Duration,
    retry_count: u64,
}

fn work_item_content_size(item: &AiWorkItem) -> Result<usize, AiError> {
    serde_json::to_vec(&(&item.payload, &item.provenance))
        .map(|serialized| serialized.len())
        .map_err(|error| {
            AiError::Strategy(format!(
                "impossible de mesurer le contenu de l'unité `{}` : {error}",
                item.id
            ))
        })
}

/// Tentatives récentes au plus utilisées pour calibrer l'estimation de sortie.
const OUTPUT_CALIBRATION_SAMPLES: u32 = 200;

/// Moteur d'exécution ; une copie partage le même runtime (quotas, cooldown)
/// et le même catalogue d'usage.
#[derive(Clone)]
pub struct AiExecutionEngine {
    runtime_manager: ProviderRuntimeManager,
    usage_store: Option<Arc<AiUsageStore>>,
    /// Tarifs des profils de routes fallback, indexés par identifiant de profil.
    pricing: std::collections::HashMap<String, crate::ProviderPricing>,
}

impl AiExecutionEngine {
    #[must_use]
    pub fn new(runtime_manager: ProviderRuntimeManager) -> Self {
        Self { runtime_manager, usage_store: None, pricing: std::collections::HashMap::new() }
    }

    /// Moteur aux compteurs de quotas propres à l'instance, gardés en mémoire
    /// (tests, exécutions éphémères) : aucun état runtime partagé ni persisté.
    #[must_use]
    pub fn in_memory() -> Self {
        Self::new(ProviderRuntimeManager::new())
    }

    /// Déclare les tarifs connus des profils, pour chiffrer aussi les réponses
    /// obtenues via une route fallback.
    #[must_use]
    pub fn with_pricing_catalog(
        mut self,
        pricing: impl IntoIterator<Item = (String, crate::ProviderPricing)>,
    ) -> Self {
        self.pricing = pricing.into_iter().collect();
        self
    }

    /// Active le catalogue persistant d'usage partagé entre les vaults.
    #[must_use]
    pub fn with_usage_store(mut self, usage_store: Arc<AiUsageStore>) -> Self {
        self.usage_store = Some(usage_store);
        self
    }

    pub fn execute(
        &self,
        request: AiExecutionRequest<'_>,
    ) -> Result<(Value, AiExecutionReport), AiError> {
        let AiExecutionRequest {
            vault,
            operation_id,
            profile,
            provider,
            strategy,
            input,
            events,
            cancellation,
            run: run_options,
        } = request;
        let started = Instant::now();
        profile.validate().map_err(|error| AiError::Configuration(error.to_string()))?;
        if !profile.supports(strategy.capability()) {
            return Err(AiError::Configuration(format!(
                "le profil `{}` ne supporte pas `{}`",
                profile.id,
                strategy.capability()
            )));
        }
        if !matches!(strategy.capability(), AiCapability::TextGeneration | AiCapability::Decision) {
            return Err(AiError::Configuration(format!(
                "la capacité `{}` n'utilise pas encore le contrat de génération JSON",
                strategy.capability()
            )));
        }
        let provider_capabilities = provider.capabilities();
        if !provider_capabilities.structured_json {
            return Err(LlmError::Unsupported(
                "le provider sélectionné ne supporte pas JSON structuré".to_owned(),
            )
            .into());
        }
        if provider.structured_output_mode().is_some_and(|provider_mode| {
            provider_mode != profile.effective_structured_output_mode()
        }) {
            return Err(LlmError::InvalidRequest(
                "le mode de sortie structurée du provider ne correspond pas au mode déclaré dans le profil".to_owned(),
            ).into());
        }
        if provider_capabilities.max_context_tokens.is_some_and(|provider_context| {
            profile
                .max_context_tokens
                .is_some_and(|profile_context| provider_context < profile_context)
        }) {
            return Err(LlmError::Unsupported(
                "la fenêtre de contexte du provider est inférieure à celle déclarée dans le profil"
                    .to_owned(),
            )
            .into());
        }
        if strategy.operation_type().trim().is_empty() {
            return Err(AiError::Strategy("operation_type ne peut pas être vide".to_owned()));
        }
        if strategy.semantic_version().trim().is_empty() {
            return Err(AiError::Strategy("semantic_version ne peut pas être vide".to_owned()));
        }
        let runs = AiRunStore::open(vault);
        let route = provider.routing_signature().unwrap_or_else(|| {
            format!("{}:{}:{}", profile.kind.as_str(), profile.id, profile.model)
        });
        let input_fingerprint =
            fingerprint(&(strategy.operation_type(), strategy.semantic_version(), input, route))?;
        let operation_id = match (operation_id, run_options.policy) {
            (Some(_), AiRunPolicy::Recompute) => {
                return Err(AiError::Configuration(
                    "un recalcul complet crée une nouvelle opération : aucun identifiant ne doit être fourni".to_owned(),
                ));
            }
            (Some(id), AiRunPolicy::ReuseOrResume) => id.to_owned(),
            (None, AiRunPolicy::Recompute) => Uuid::now_v7().to_string(),
            (None, AiRunPolicy::ReuseOrResume) => runs
                .find_latest(
                    strategy.operation_type(),
                    run_options.business_key,
                    &input_fingerprint,
                )?
                .map_or_else(|| Uuid::now_v7().to_string(), |record| record.operation_id),
        };
        Uuid::parse_str(&operation_id)
            .map_err(|_| AiError::Configuration("identifiant d'opération invalide".to_owned()))?;
        let Some(lock) = runs.try_lock(&operation_id)? else {
            return Err(AiError::OperationInProgress(operation_id));
        };
        let store = AiCheckpointStore::open(vault);
        let caller_events = events;

        // Opération déjà terminée aux mêmes entrées : son résultat est servi tel quel.
        if run_options.policy == AiRunPolicy::ReuseOrResume
            && let Some(existing) = runs.get(&operation_id)?
            && existing.state == AiRunState::Completed
            && existing.operation_type == strategy.operation_type()
            && existing.input_fingerprint == input_fingerprint
            && let Some(report) = existing.report
            && let Some(result) = runs.result(&operation_id)?
        {
            let events = crate::events::SequencedEventSink::new(
                caller_events,
                strategy.operation_type(),
                existing.executions,
            );
            events.emit(event(
                &operation_id,
                AiEventKind::OperationStarted,
                None,
                None,
                profile,
                None,
            ));
            events.emit(event(
                &operation_id,
                AiEventKind::OperationCompleted,
                None,
                None,
                profile,
                Some("result_reused"),
            ));
            return Ok((result, AiExecutionReport { reused_result: true, ..report }));
        }
        // Calibration figée à la création de l'opération ; une reprise garde
        // celle de l'opération existante.
        let calibrated_output_percent = match runs.get(&operation_id)? {
            Some(existing) => existing.calibrated_output_percent,
            None => self.calibrated_output_percent(profile, strategy)?,
        };
        let calibrated_profile = calibrated_output_percent.map(|percent| {
            let mut calibrated = profile.clone();
            let estimation = &mut calibrated.model_contract.output_estimation;
            estimation.expected_output_percent_of_input =
                estimation.expected_output_percent_of_input.max(percent);
            calibrated
        });
        let profile = calibrated_profile.as_ref().unwrap_or(profile);
        let record = runs.begin(
            &lock,
            &operation_id,
            AiRunIdentity {
                operation_type: strategy.operation_type(),
                semantic_version: strategy.semantic_version(),
                business_key: run_options.business_key,
                input_fingerprint: &input_fingerprint,
                calibrated_output_percent,
            },
        )?;
        let sequenced = crate::events::SequencedEventSink::new(
            caller_events,
            strategy.operation_type(),
            record.executions,
        );
        let events: &dyn AiEventSink = &sequenced;
        events.emit(event(&operation_id, AiEventKind::OperationStarted, None, None, profile, None));

        let served = Mutex::new(BTreeSet::new());
        let output_learning = OutputLearning::default();
        // Meilleur effort : un checkpoint illisible sera signalé par l'étape qui le relit.
        if let Ok(validated) = store.list(&operation_id) {
            output_learning.seed(&validated, strategy.semantic_version());
        }
        let run = Run {
            vault,
            checkpoints: &store,
            operation_id: &operation_id,
            profile,
            provider,
            strategy,
            events,
            cancellation,
            served: &served,
            output_learning: &output_learning,
        };
        let mut result = (|| {
            if provider.manages_retry_policy() {
                self.execute_inner(run, input)
            } else {
                let managed = ManagedProvider::new_with_token_budget_ratios(
                    provider,
                    profile.id.clone(),
                    profile.runtime.clone(),
                    profile.retry_policy,
                    profile.token_budget_ratios.clone(),
                    self.runtime_manager.clone(),
                )?;
                self.execute_inner(Run { provider: &managed, ..run }, input)
            }
        })();
        if let Ok((value, report)) = &mut result {
            report.elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
            report.calibrated_output_percent = calibrated_output_percent;
            if let Some(usage) = &self.usage_store {
                report.usage = Some(usage.summary(&crate::AiUsageQuery {
                    operation_id: Some(operation_id.clone()),
                    ..crate::AiUsageQuery::default()
                })?);
            }
            runs.complete(&lock, &operation_id, report, value)?;
        } else if let Err(error) = &result {
            let state = if matches!(error, AiError::Cancelled) {
                AiRunState::Interrupted
            } else {
                AiRunState::Failed
            };
            runs.finish_unsuccessfully(&lock, &operation_id, state, error.safe_failure_code())?;
        }
        if let Err(AiError::Cancelled) = &result {
            // Une annulation n'est pas un échec : l'état persistant reste reprenable.
            events.emit(event(
                &operation_id,
                AiEventKind::OperationInterrupted,
                None,
                None,
                profile,
                Some("cancelled"),
            ));
        } else if let Err(error) = &result {
            // Un seul événement terminal est émis ici, quelle que soit l'étape
            // qui échoue (préparation, Map, Reduce, validation ou finalisation).
            // Le code est volontairement stable et ne contient aucun détail secret.
            events.emit(event(
                &operation_id,
                AiEventKind::OperationFailed,
                None,
                None,
                profile,
                Some(error.safe_failure_code()),
            ));
        }
        result
    }

    /// Calibre l'estimation de sortie sur les dernières tentatives de ce type
    /// d'opération pour ce modèle : 95e centile du rapport sortie/entrée observé,
    /// majoré de la marge de regroupement Reduce si une consolidation a déjà été
    /// tronquée. Sans catalogue d'usage ou sans mesure, aucune calibration.
    fn calibrated_output_percent(
        &self,
        profile: &ProviderProfile,
        strategy: &dyn AiOperationStrategy,
    ) -> Result<Option<u8>, AiError> {
        let Some(store) = &self.usage_store else { return Ok(None) };
        let samples = store.list(
            &crate::AiUsageQuery {
                operation_type: Some(strategy.operation_type().to_owned()),
                provider_kind: Some(profile.kind.as_str().to_owned()),
                model: Some(profile.model.clone()),
                ..crate::AiUsageQuery::default()
            },
            OUTPUT_CALIBRATION_SAMPLES,
        )?;
        let ratios = samples
            .iter()
            .filter_map(|sample| {
                let input = sample.estimated_input_tokens;
                let output = sample.reported_output_tokens?;
                (input > 0).then(|| output.saturating_mul(100).saturating_add(input - 1) / input)
            })
            .collect::<Vec<_>>();
        let reduce_truncated = samples.iter().any(|sample| {
            sample.stage.as_deref().is_some_and(|stage| stage.starts_with("reduce"))
                && sample.finish_reason.as_deref().is_some_and(is_output_finish_reason)
        });
        Ok(crate::percentile_stats(&ratios).map(|stats| {
            let margin = if reduce_truncated {
                u64::from(profile.model_contract.output_estimation.reduce_group_shrink_percent)
            } else {
                0
            };
            u8::try_from(stats.p95.saturating_add(margin).min(100)).unwrap_or(100)
        }))
    }

    fn execute_inner(
        &self,
        run: Run<'_>,
        input: &Value,
    ) -> Result<(Value, AiExecutionReport), AiError> {
        let Run { checkpoints, operation_id, profile, provider, strategy, events, .. } = run;
        let one_shot_template = strategy.build_one_shot(input)?;
        let budgets =
            profile.token_budgets().map_err(|error| AiError::Configuration(error.to_string()))?;
        let one_shot_request =
            one_shot_template.clone().into_request(profile, budgets.single_shot_output_tokens);
        let mut one_shot_tokenizer = LocalTokenizer::new();
        let one_shot_estimation_input = output_estimation_input(&one_shot_template);
        let expected_one_shot_output = estimate_output_by_compression(
            profile,
            one_shot_estimation_input,
            &mut one_shot_tokenizer,
        )?;
        let one_shot_fits = safe_request_with_stage_budgets(
            profile,
            &one_shot_request,
            &mut one_shot_tokenizer,
            budgets.single_shot_input_tokens,
            expected_one_shot_output,
        )?;
        let started = Instant::now();
        let mut reused = 0_u64;
        let (mode, root, map_units, reduce_levels) = if one_shot_fits {
            events.emit(event(
                operation_id,
                AiEventKind::StageStarted,
                Some("one_shot"),
                None,
                profile,
                None,
            ));
            let input_fingerprint = fingerprint(&(strategy.semantic_version(), input))?;
            let request_fingerprint =
                request_fingerprint(&one_shot_request, profile, provider, strategy)?;
            if let Some(checkpoint) = checkpoints.load(
                operation_id,
                "one_shot",
                "result",
                &input_fingerprint,
                strategy.semantic_version(),
                &request_fingerprint,
            )? {
                reused = reused.saturating_add(1);
                run.note_served(&checkpoint.provider_profile_id);
                events.emit(event(
                    operation_id,
                    AiEventKind::CheckpointReused,
                    Some("one_shot"),
                    Some("result"),
                    profile,
                    None,
                ));
                (
                    AiExecutionMode::OneShot,
                    AiStageResult { id: "result".to_owned(), value: checkpoint.result },
                    0,
                    0,
                )
            } else {
                let output = self.call_and_checkpoint(
                    run,
                    CallSpec {
                        stage: "one_shot",
                        unit_id: "result",
                        input_fingerprint: &input_fingerprint,
                        request_fingerprint: &request_fingerprint,
                        request: one_shot_request,
                        input: AiStageInput::OneShot(input),
                    },
                )?;
                (
                    AiExecutionMode::OneShot,
                    AiStageResult { id: "result".to_owned(), value: output },
                    0,
                    0,
                )
            }
        } else {
            let items = strategy.map_items(input)?;
            if items.is_empty() {
                return Err(AiError::Strategy(
                    "map_items doit retourner au moins un élément lorsque le One-Shot ne tient pas"
                        .to_owned(),
                ));
            }
            let batches = self.pack_map_items(
                profile,
                strategy,
                &items,
                budgets.map_input_tokens,
                budgets.map_output_tokens,
            )?;
            // Le total d'unités est connu dès le début : l'interface peut afficher 0/N.
            events.emit(progress_event(
                operation_id,
                AiEventKind::StageStarted,
                "map",
                &0,
                &batches.len(),
                profile,
            ));
            let mut map_results = Vec::with_capacity(batches.len());
            for batch in &batches {
                let unit_id = content_unit_id("map", batch.iter().map(|item| item.id.as_str()))?;
                let template = strategy.build_map(batch)?;
                let request = template.into_request(profile, budgets.map_output_tokens);
                let input_fingerprint = fingerprint(&(strategy.semantic_version(), batch))?;
                let request_fp = request_fingerprint(&request, profile, provider, strategy)?;
                let output = if let Some(checkpoint) = checkpoints.load(
                    operation_id,
                    "map",
                    &unit_id,
                    &input_fingerprint,
                    strategy.semantic_version(),
                    &request_fp,
                )? {
                    reused = reused.saturating_add(1);
                    run.note_served(&checkpoint.provider_profile_id);
                    events.emit(event(
                        operation_id,
                        AiEventKind::CheckpointReused,
                        Some("map"),
                        Some(&unit_id),
                        profile,
                        None,
                    ));
                    checkpoint.result
                } else {
                    self.call_and_checkpoint(
                        run,
                        CallSpec {
                            stage: "map",
                            unit_id: &unit_id,
                            input_fingerprint: &input_fingerprint,
                            request_fingerprint: &request_fp,
                            request,
                            input: AiStageInput::Map(batch),
                        },
                    )?
                };
                map_results.push(AiStageResult { id: unit_id, value: output });
                events.emit(progress_event(
                    operation_id,
                    AiEventKind::Progress,
                    "map",
                    &map_results.len(),
                    &batches.len(),
                    profile,
                ));
            }
            let map_count = map_results.len() as u64;
            events.emit(event(
                operation_id,
                AiEventKind::StageCompleted,
                Some("map"),
                None,
                profile,
                None,
            ));
            let (root, levels) = if strategy.reduction() == AiReduction::Local {
                let value = strategy.reduce_locally(map_results)?;
                (AiStageResult { id: "local-reduce".to_owned(), value }, 0)
            } else {
                self.reduce_results(
                    run,
                    map_results,
                    budgets.reduce_input_tokens,
                    budgets.reduce_output_tokens,
                    &mut reused,
                )?
            };
            (AiExecutionMode::MapReduce, root, map_count, levels)
        };

        if mode == AiExecutionMode::OneShot {
            events.emit(event(
                operation_id,
                AiEventKind::StageCompleted,
                Some("one_shot"),
                None,
                profile,
                None,
            ));
        }
        let result = strategy.finalize(root)?;
        events.emit(event(
            operation_id,
            AiEventKind::OperationCompleted,
            None,
            None,
            profile,
            None,
        ));
        let report = AiExecutionReport {
            operation_id: operation_id.to_owned(),
            mode,
            map_units,
            reduce_levels,
            reused_checkpoints: reused,
            provider_profile_id: profile.id.clone(),
            model: profile.model.clone(),
            served_profile_ids: run
                .served
                .lock()
                .map(|served| served.iter().cloned().collect())
                .unwrap_or_default(),
            elapsed_ms: 0,
            usage: None,
            reused_result: false,
            calibrated_output_percent: None,
        };
        tracing::info!(
            operation_id,
            operation_type = strategy.operation_type(),
            elapsed_ms = started.elapsed().as_millis() as u64,
            "opération IA terminée"
        );
        Ok((result, report))
    }

    /// Enregistre un appel logique lorsque la couche runtime n'a rapporté aucune
    /// tentative HTTP (fournisseur personnalisé gérant lui-même ses retries).
    /// Sinon, chaque tentative a déjà été enregistrée par [`CallTelemetry`].
    fn record_usage(
        &self,
        run: Run<'_>,
        telemetry: &CallTelemetry<'_>,
        sample: UsageSample<'_>,
    ) -> Result<(), AiError> {
        if telemetry.observed_attempts() > 0 {
            return Ok(());
        }
        let Some(store) = &self.usage_store else {
            return Ok(());
        };
        let Run { operation_id, strategy, profile, provider, .. } = run;
        let UsageSample { request, response, status, estimated_input_tokens, elapsed, retry_count } =
            sample;
        let usage = response.and_then(|value| value.usage);
        let profile_id = response
            .and_then(|value| value.provider_profile_id.clone())
            .unwrap_or_else(|| profile.id.clone());
        let pricing = self.pricing_for(&profile_id, profile);
        let event = AiUsageEvent {
            occurred_at: chrono::Utc::now(),
            operation_id: Some(operation_id.to_owned()),
            operation_type: strategy.operation_type().to_owned(),
            capability: strategy.capability().as_str().to_owned(),
            provider_kind: response
                .map(|value| value.provider_id.clone())
                .unwrap_or_else(|| provider.id().to_owned()),
            model: response
                .map(|value| value.model.clone())
                .unwrap_or_else(|| request.model.clone()),
            status: status.to_owned(),
            estimated_input_tokens,
            reported_input_tokens: usage.and_then(|value| value.input_tokens),
            reported_output_tokens: usage.and_then(|value| value.output_tokens),
            reported_total_tokens: usage.and_then(|value| value.total_tokens),
            duration_ms: u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX),
            retry_count,
            record_kind: crate::AiUsageRecordKind::LogicalCall,
            stage: Some(telemetry.stage.to_owned()),
            unit_id: Some(telemetry.unit_id.to_owned()),
            attempt_number: None,
            failure_code: None,
            quota_wait_ms: 0,
            finish_reason: response.and_then(|value| value.finish_reason.clone()),
            cost: pricing.and_then(|pricing| pricing.cost(usage)),
            currency: pricing.map(|pricing| pricing.currency.clone()),
            pricing_version: pricing.map(|pricing| pricing.version.clone()),
            reserved_output_tokens: None,
            provider_profile_id: profile_id,
        };
        store.record(&event).map_err(AiError::Storage)?;
        Ok(())
    }

    /// Tarification du profil qui a répondu : profil primaire ou route fallback
    /// déclarée dans le catalogue fourni par [`AiEngine`](crate::AiEngine).
    fn pricing_for<'a>(
        &'a self,
        profile_id: &str,
        primary: &'a ProviderProfile,
    ) -> Option<&'a crate::ProviderPricing> {
        if profile_id == primary.id {
            return primary.pricing.as_ref();
        }
        self.pricing.get(profile_id)
    }

    fn pack_map_items(
        &self,
        profile: &ProviderProfile,
        strategy: &dyn AiOperationStrategy,
        source: &[AiWorkItem],
        input_budget: u32,
        output_budget: u32,
    ) -> Result<Vec<Vec<AiWorkItem>>, AiError> {
        let mut batches = Vec::new();
        let mut current: Vec<AiWorkItem> = Vec::new();
        let mut tokenizer = LocalTokenizer::new();
        let mut reserved_ids = HashSet::with_capacity(source.len());
        for item in source {
            if item.id.trim().is_empty() || !reserved_ids.insert(item.id.clone()) {
                return Err(AiError::Strategy(
                    "les unités Map doivent avoir des identifiants non vides et uniques".to_owned(),
                ));
            }
        }
        let mut pending: Vec<AiWorkItem> = source.to_vec();
        let mut cursor = 0;
        while cursor < pending.len() {
            let item = pending[cursor].clone();
            let mut candidate = current.clone();
            candidate.push(item.clone());
            let template = strategy.build_map(&candidate)?;
            let estimation_input = output_estimation_input(&template).to_owned();
            let unit_content = template.user_prompt.clone();
            let request = template.into_request(profile, output_budget);
            let expected_output =
                estimate_output_by_percent(profile, &estimation_input, &mut tokenizer)?;
            if planning::plan_content_stage_request(
                profile,
                &request,
                &mut tokenizer,
                &unit_content,
                input_budget,
                expected_output,
            )?
            .fits()
            {
                current = candidate;
                cursor += 1;
                continue;
            }
            if !current.is_empty() {
                batches.push(std::mem::take(&mut current));
                continue;
            }
            if let Some(mut split) = strategy.split_oversized_item(&item)? {
                let original_content_size = work_item_content_size(&item)?;
                reserved_ids.remove(&item.id);
                if split.len() < 2 {
                    return Err(AiError::Strategy(format!(
                        "le découpage métier de `{}` doit produire au moins deux éléments",
                        item.id
                    )));
                }
                for part in &split {
                    if part.id.trim().is_empty()
                        || part.id == item.id
                        || !reserved_ids.insert(part.id.clone())
                    {
                        return Err(AiError::Strategy(format!(
                            "le découpage métier de `{}` doit produire des identifiants non vides, uniques et nouveaux",
                            item.id
                        )));
                    }
                    let part_content_size = work_item_content_size(part)?;
                    if part_content_size >= original_content_size {
                        return Err(AiError::Strategy(format!(
                            "le découpage métier de `{}` ne réduit pas strictement la taille du contenu ; la subdivision doit progresser à chaque niveau",
                            item.id
                        )));
                    }
                }
                drop(pending.splice(cursor..=cursor, split.drain(..)));
                continue;
            }
            // Élément indivisible trop gros pour le budget nominal : il passe seul
            // dans une unité si la fenêtre sûre du modèle le contient (entrée,
            // et sortie jusqu'au plafond que l'escalade atteint de toute façon).
            if self.fits_alone_in_safe_window(
                profile,
                strategy,
                &item,
                input_budget,
                output_budget,
            )? {
                tracing::info!(
                    item = %item.id,
                    nominal_input_budget = input_budget,
                    "Map : élément indivisible hors budget nominal ; unité seule dans la fenêtre sûre du modèle"
                );
                batches.push(vec![item]);
                cursor += 1;
                continue;
            }
            return Err(AiError::CannotReduce(format!(
                "l'élément `{}` ne tient pas dans la fenêtre sûre du modèle et la stratégie métier ne sait pas le subdiviser",
                item.id
            )));
        }
        if !current.is_empty() {
            batches.push(current);
        }
        Ok(batches)
    }

    fn fits_alone_in_safe_window(
        &self,
        profile: &ProviderProfile,
        strategy: &dyn AiOperationStrategy,
        item: &AiWorkItem,
        input_budget: u32,
        output_budget: u32,
    ) -> Result<bool, AiError> {
        let usable =
            crate::adaptive::BudgetEngine::usable(profile).map_err(AiError::Configuration)?;
        let relaxed_input = usable.safe_input_tokens.max(input_budget);
        let relaxed_output = usable.safe_output_tokens.max(output_budget);
        let mut tokenizer = LocalTokenizer::new();
        let template = strategy.build_map(std::slice::from_ref(item))?;
        let estimation_input = output_estimation_input(&template).to_owned();
        let unit_content = template.user_prompt.clone();
        let request = template.into_request(profile, relaxed_output);
        let expected_output =
            estimate_output_by_percent(profile, &estimation_input, &mut tokenizer)?;
        Ok(planning::plan_content_stage_request(
            profile,
            &request,
            &mut tokenizer,
            &unit_content,
            relaxed_input,
            expected_output,
        )?
        .fits())
    }

    fn reduce_results(
        &self,
        run: Run<'_>,
        mut children: Vec<AiStageResult>,
        input_budget: u32,
        output_budget: u32,
        reused: &mut u64,
    ) -> Result<(AiStageResult, u32), AiError> {
        let Run { checkpoints, operation_id, profile, provider, strategy, events, .. } = run;
        let budgets =
            profile.token_budgets().map_err(|error| AiError::Configuration(error.to_string()))?;
        let mut max_children = usize::try_from(budgets.reduce_max_children).unwrap_or(usize::MAX);
        let shrink_percent = profile.model_contract.output_estimation.reduce_group_shrink_percent;
        let mut level = 0_u32;

        while children.len() > 1 {
            level = level.saturating_add(1);
            let stage = format!("reduce-{level:04}");
            events.emit(event(
                operation_id,
                AiEventKind::StageStarted,
                Some(&stage),
                None,
                profile,
                None,
            ));

            // Si une sortie Reduce reste tronquée après toutes les escalades de
            // tokens, on replanifie tout le niveau avec un fan-in plus faible.
            // Les checkpoints déjà réussis restent immuables et sont réutilisés
            // lorsque le nouveau regroupement conserve exactement leurs entrées.
            loop {
                let groups = self.pack_reduce_level(
                    profile,
                    strategy,
                    &children,
                    input_budget,
                    output_budget,
                    max_children,
                )?;
                events.emit(progress_event(
                    operation_id,
                    AiEventKind::Progress,
                    &stage,
                    &0,
                    &groups.len(),
                    profile,
                ));
                if groups.len() >= children.len() {
                    return Err(AiError::CannotReduce(format!(
                        "aucun regroupement ne réduit le nombre de résultats au niveau {level}"
                    )));
                }

                let mut next = Vec::with_capacity(groups.len());
                let mut replan_with = None;
                for group in &groups {
                    if group.len() == 1 && strategy.passthrough_single_reduce_child() {
                        next.push(group[0].clone());
                        events.emit(progress_event(
                            operation_id,
                            AiEventKind::Progress,
                            &stage,
                            &next.len(),
                            &groups.len(),
                            profile,
                        ));
                        continue;
                    }
                    let unit_id =
                        content_unit_id(&stage, group.iter().map(|child| child.id.as_str()))?;
                    let template = strategy.build_reduce(group)?;
                    let request = template.into_request(profile, output_budget);
                    let input_fingerprint = fingerprint(&(strategy.semantic_version(), group))?;
                    let request_fp = request_fingerprint(&request, profile, provider, strategy)?;
                    let output = if let Some(checkpoint) = checkpoints.load(
                        operation_id,
                        &stage,
                        &unit_id,
                        &input_fingerprint,
                        strategy.semantic_version(),
                        &request_fp,
                    )? {
                        *reused = reused.saturating_add(1);
                        run.note_served(&checkpoint.provider_profile_id);
                        events.emit(event(
                            operation_id,
                            AiEventKind::CheckpointReused,
                            Some(&stage),
                            Some(&unit_id),
                            profile,
                            None,
                        ));
                        checkpoint.result
                    } else {
                        match self.call_and_checkpoint(
                            run,
                            CallSpec {
                                stage: &stage,
                                unit_id: &unit_id,
                                input_fingerprint: &input_fingerprint,
                                request_fingerprint: &request_fp,
                                request,
                                input: AiStageInput::Reduce(group),
                            },
                        ) {
                            Ok(output) => output,
                            Err(AiError::Provider(error)) if is_output_truncation(&error) => {
                                if let Some(next_max_children) =
                                    shrink_reduce_fan_in(max_children, group.len(), shrink_percent)
                                {
                                    replan_with = Some(next_max_children);
                                    tracing::warn!(
                                        operation_id,
                                        stage,
                                        unit_id,
                                        failed_group_children = group.len(),
                                        previous_max_children = max_children,
                                        next_max_children,
                                        shrink_percent,
                                        "réponse Reduce toujours tronquée ; replanification avec des groupes plus petits"
                                    );
                                    let message = format!(
                                        "reduce_group_shrunk:max_children={next_max_children}"
                                    );
                                    events.emit(event(
                                        operation_id,
                                        AiEventKind::Progress,
                                        Some(&stage),
                                        Some(&unit_id),
                                        profile,
                                        Some(&message),
                                    ));
                                    break;
                                }
                                return Err(AiError::Provider(error));
                            }
                            Err(error) => return Err(error),
                        }
                    };
                    next.push(AiStageResult { id: unit_id, value: output });
                    events.emit(progress_event(
                        operation_id,
                        AiEventKind::Progress,
                        &stage,
                        &next.len(),
                        &groups.len(),
                        profile,
                    ));
                }

                if let Some(next_max_children) = replan_with {
                    max_children = next_max_children;
                    continue;
                }

                children = next;
                events.emit(event(
                    operation_id,
                    AiEventKind::StageCompleted,
                    Some(&stage),
                    None,
                    profile,
                    None,
                ));
                break;
            }
        }
        let root = children
            .into_iter()
            .next()
            .ok_or_else(|| AiError::CannotReduce("aucun résultat Map".to_owned()))?;
        Ok((root, level))
    }

    /// Regroupe un niveau Reduce au budget nominal. Si aucun regroupement ne
    /// réduit le nombre de résultats (sorties Reduce peu compressées, niveau de
    /// détail élevé), le niveau est replanifié dans la fenêtre d'entrée sûre du
    /// modèle, qui reste la vraie limite ; l'appelant échoue seulement si elle
    /// ne suffit pas non plus.
    fn pack_reduce_level(
        &self,
        profile: &ProviderProfile,
        strategy: &dyn AiOperationStrategy,
        children: &[AiStageResult],
        input_budget: u32,
        output_budget: u32,
        max_children: usize,
    ) -> Result<Vec<Vec<AiStageResult>>, AiError> {
        // Au budget nominal, un résultat trop gros pour tenir seul est une impasse
        // au même titre qu'un niveau qui ne regroupe rien : on retente dans la
        // fenêtre sûre du modèle avant d'abandonner.
        let strict = match self.pack_reduce_children(
            profile,
            strategy,
            children,
            input_budget,
            output_budget,
            max_children,
        ) {
            Ok(groups) if groups.len() < children.len() => return Ok(groups),
            Ok(groups) => Ok(groups),
            Err(AiError::CannotReduce(reason)) => Err(AiError::CannotReduce(reason)),
            Err(other) => return Err(other),
        };
        // Relâchement sur les deux axes : l'entrée jusqu'à la fenêtre sûre du
        // modèle, la sortie jusqu'au plafond que l'escalade atteint de toute façon
        // à l'exécution. Une Reduce détaillée rend presque autant qu'elle reçoit :
        // sans le second, la sortie attendue bloque même quand l'entrée tient.
        let usable =
            crate::adaptive::BudgetEngine::usable(profile).map_err(AiError::Configuration)?;
        let relaxed_input = usable.safe_input_tokens.max(input_budget);
        let relaxed_output = usable.safe_output_tokens.max(output_budget);
        if relaxed_input == input_budget && relaxed_output == output_budget {
            return strict;
        }
        tracing::info!(
            nominal_input_budget = input_budget,
            relaxed_input_budget = relaxed_input,
            nominal_output_budget = output_budget,
            relaxed_output_budget = relaxed_output,
            "Reduce : regroupement impossible au budget nominal ; fenêtre sûre du modèle utilisée"
        );
        self.pack_reduce_children(
            profile,
            strategy,
            children,
            relaxed_input,
            relaxed_output,
            max_children,
        )
    }

    fn pack_reduce_children(
        &self,
        profile: &ProviderProfile,
        strategy: &dyn AiOperationStrategy,
        source: &[AiStageResult],
        input_budget: u32,
        output_budget: u32,
        max_children: usize,
    ) -> Result<Vec<Vec<AiStageResult>>, AiError> {
        let mut groups = Vec::new();
        let mut current: Vec<AiStageResult> = Vec::new();
        let mut tokenizer = LocalTokenizer::new();
        for child in source {
            let mut candidate = current.clone();
            candidate.push(child.clone());
            let within_fan_in = candidate.len() <= max_children;
            let template = strategy.build_reduce(&candidate)?;
            let estimation_input = output_estimation_input(&template).to_owned();
            let unit_content = template.user_prompt.clone();
            let request = template.into_request(profile, output_budget);
            let expected_output =
                estimate_output_by_percent(profile, &estimation_input, &mut tokenizer)?;
            if within_fan_in
                && planning::plan_content_stage_request(
                    profile,
                    &request,
                    &mut tokenizer,
                    &unit_content,
                    input_budget,
                    expected_output,
                )?
                .fits()
            {
                current = candidate;
            } else if current.is_empty() {
                return Err(AiError::CannotReduce(format!(
                    "le résultat `{}` ne tient pas dans le budget Reduce",
                    child.id
                )));
            } else {
                groups.push(std::mem::take(&mut current));
                let single = vec![child.clone()];
                let template = strategy.build_reduce(&single)?;
                let estimation_input = output_estimation_input(&template).to_owned();
                let unit_content = template.user_prompt.clone();
                let request = template.into_request(profile, output_budget);
                let expected_output =
                    estimate_output_by_percent(profile, &estimation_input, &mut tokenizer)?;
                if !planning::plan_content_stage_request(
                    profile,
                    &request,
                    &mut tokenizer,
                    &unit_content,
                    input_budget,
                    expected_output,
                )?
                .fits()
                {
                    return Err(AiError::CannotReduce(format!(
                        "le résultat `{}` ne tient pas seul dans le budget Reduce",
                        child.id
                    )));
                }
                current = single;
            }
        }
        if !current.is_empty() {
            groups.push(current);
        }
        Ok(groups)
    }

    fn call_and_checkpoint(&self, run: Run<'_>, call: CallSpec<'_>) -> Result<Value, AiError> {
        let Run { vault, checkpoints, operation_id, profile, provider, strategy, events, .. } = run;
        let CallSpec {
            stage,
            unit_id,
            input_fingerprint,
            request_fingerprint: request_fp,
            mut request,
            input: stage_input,
        } = call;
        let stage_context = AiStageContext { unit_id, input: stage_input };
        request.validate()?;
        let budgets =
            profile.token_budgets().map_err(|error| AiError::Configuration(error.to_string()))?;
        let stage_output_retry_cap = match stage {
            "one_shot" => budgets.single_shot_output_retry_cap,
            "map" => budgets.map_output_retry_cap,
            value if value.starts_with("reduce-") => budgets.reduce_output_retry_cap,
            _ => {
                return Err(AiError::Configuration(format!(
                    "étape IA inconnue pour le budget de sortie : `{stage}`"
                )));
            }
        };
        let output_retry_cap =
            output_retry_cap_for_request(profile, &request, stage_output_retry_cap)?;
        let output_escalation_multiplier = budgets.output_escalation_multiplier;

        let mut operation_store = AiOperationStore::open(vault);
        let call_identity = AiOperationIdentity {
            run_id: operation_id.to_owned(),
            operation_type: strategy.operation_type().to_owned(),
            stage: stage.to_owned(),
            unit_id: unit_id.to_owned(),
            input_fingerprint: input_fingerprint.to_owned(),
            semantic_version: strategy.semantic_version().to_owned(),
            request_fingerprint: request_fp.to_owned(),
        };
        let call_record = operation_store.create_execution_call(
            call_identity,
            Some(profile.kind.as_str()),
            Some(&profile.model),
        )?;
        let call_id = call_record.operation_id;
        let prompt_version = request.prompt_version.clone();
        let response_schema_fingerprint = fingerprint(&request.response_schema)?;
        let checkpoint_context = CallCheckpointContext {
            checkpoints,
            operation_id,
            profile,
            strategy,
            stage,
            unit_id,
            input_fingerprint,
            request_fp,
            events,
            run,
            call_id: &call_id,
            prompt_version: &prompt_version,
            response_schema_fingerprint: &response_schema_fingerprint,
        };
        match call_record.state {
            AiOperationState::Created => {}
            AiOperationState::Failed | AiOperationState::ValidationFailed => {
                operation_store.mark_state(&call_id, AiOperationState::RetryPending)?;
            }
            _ => match operation_store.prepare_resume(&call_id)? {
                AiResumePoint::Validated(value) => {
                    tracing::info!(
                        operation_id,
                        call_id,
                        stage,
                        unit_id,
                        "résultat IA validé récupéré localement ; checkpoint reconstruit"
                    );
                    let record = operation_store.inspect(&call_id)?.record;
                    let route = ServedRoute {
                        profile_id: record.provider_profile_id.as_deref().unwrap_or(&profile.id),
                        model: record.model.as_deref().unwrap_or(&profile.model),
                        usage: None,
                    };
                    return checkpoint_context.save(value, true, &route);
                }
                AiResumePoint::RawResponse(raw) => {
                    match serde_json::from_value::<StructuredResponse>(raw) {
                        Ok(response)
                            if !response
                                .finish_reason
                                .as_deref()
                                .is_some_and(is_output_finish_reason) =>
                        {
                            tracing::info!(
                                operation_id,
                                call_id,
                                stage,
                                unit_id,
                                "réponse IA brute récupérée ; évaluation locale sans nouvel appel fournisseur"
                            );
                            if let Err(error) =
                                provider.validate_response(&response, &profile.model)
                            {
                                operation_store.record_error(
                                    &call_id,
                                    crate::AiOperationState::Failed,
                                    crate::AiOperationError {
                                        step: stage.to_owned(),
                                        kind: error.safe_failure_code().to_owned(),
                                        message: crate::security::redact_secrets(
                                            &error.to_string(),
                                        ),
                                        fields: vec![unit_id.to_owned()],
                                    },
                                )?;
                                return Err(error.into());
                            }
                            let value = persist_parsed_call_response(
                                &mut operation_store,
                                &call_id,
                                &response,
                                strategy,
                                &stage_context,
                            )?;
                            return checkpoint_context.save(
                                value,
                                true,
                                &ServedRoute::of(&response, profile),
                            );
                        }
                        Ok(_) => {
                            // Réponse tronquée déjà payée : rejouer avec un budget de sortie augmenté.
                            if let Some(next_budget) = escalate_output_budget(
                                request.max_output_tokens,
                                output_retry_cap,
                                output_escalation_multiplier,
                            ) {
                                request.max_output_tokens = next_budget;
                            }
                        }
                        Err(error) => {
                            tracing::warn!(operation_id, call_id, %error, "réponse IA brute historique illisible ; un nouvel appel fournisseur est nécessaire");
                        }
                    }
                }
                AiResumePoint::NoResponse => {
                    tracing::info!(
                        operation_id,
                        call_id,
                        stage,
                        unit_id,
                        "tentative IA interrompue sans réponse persistée ; nouvel appel fournisseur"
                    );
                }
            },
        }
        let learned_budget =
            run.output_learning.starting_budget(stage, request.max_output_tokens, output_retry_cap);
        if learned_budget > request.max_output_tokens {
            tracing::debug!(
                operation_id,
                stage,
                unit_id,
                requested_output_tokens = request.max_output_tokens,
                learned_output_tokens = learned_budget,
                "budget de sortie relevé d'après les unités précédentes"
            );
            request.max_output_tokens = learned_budget;
        }
        let started = Instant::now();
        let mut output_escalation_retries = 0_u64;

        loop {
            // L'annulation est vérifiée avant toute nouvelle dépense fournisseur ;
            // l'appel reste dans un état reprenable (`Created` ou `RetryPending`).
            run.ensure_not_cancelled()?;
            request.validate()?;
            operation_store.mark_state(&call_id, crate::AiOperationState::Preparing)?;
            operation_store.mark_state(&call_id, crate::AiOperationState::Generating)?;
            operation_store.start_attempt(&call_id, Some(provider.id()), Some(&profile.model))?;
            operation_store.persist_intermediate_json(&call_id, "request", &request)?;

            let event_message =
                (output_escalation_retries > 0).then_some("output_budget_escalated");
            events.emit(event(
                operation_id,
                AiEventKind::RequestStarted,
                Some(stage),
                Some(unit_id),
                profile,
                event_message,
            ));

            let estimated_input_tokens = account_structured_request(&request, profile)
                .map(|accounting| accounting.upper_bound_total_tokens)
                .unwrap_or(0);
            let retries_before = provider.retry_stats().retries;
            let attempt_started = Instant::now();
            let telemetry = CallTelemetry::new(self, run, stage, unit_id);
            let provider_result = provider.generate_structured_observed(&request, &telemetry);
            telemetry.take_storage_error()?;
            let response = match provider_result {
                Ok(response) => response,
                Err(LlmError::Cancelled) => {
                    // Aucune réponse n'a été reçue : l'appel reste reprenable.
                    operation_store.record_error(
                        &call_id,
                        crate::AiOperationState::Interrupted,
                        AiOperationError {
                            step: stage.to_owned(),
                            kind: "cancelled".to_owned(),
                            message: "appel annulé avant toute réponse fournisseur".to_owned(),
                            fields: vec![unit_id.to_owned()],
                        },
                    )?;
                    return Err(AiError::Cancelled);
                }
                Err(error) => {
                    operation_store.record_error(
                        &call_id,
                        crate::AiOperationState::Failed,
                        AiOperationError {
                            step: stage.to_owned(),
                            kind: error.safe_failure_code().to_owned(),
                            message: crate::security::redact_secrets(&error.to_string()),
                            fields: vec![unit_id.to_owned()],
                        },
                    )?;
                    self.record_usage(
                        run,
                        &telemetry,
                        UsageSample {
                            request: &request,
                            response: None,
                            status: "failed",
                            estimated_input_tokens,
                            elapsed: attempt_started.elapsed(),
                            retry_count: provider
                                .retry_stats()
                                .retries
                                .saturating_sub(retries_before)
                                .saturating_add(output_escalation_retries),
                        },
                    )?;

                    if is_output_truncation(&error)
                        && let Some(next_budget) = escalate_output_budget(
                            request.max_output_tokens,
                            output_retry_cap,
                            output_escalation_multiplier,
                        )
                    {
                        tracing::warn!(
                            operation_id,
                            call_id,
                            stage,
                            unit_id,
                            previous_output_tokens = request.max_output_tokens,
                            next_output_tokens = next_budget,
                            output_retry_cap,
                            "réponse IA tronquée ; nouvelle tentative avec un budget de sortie augmenté"
                        );
                        request.max_output_tokens = next_budget;
                        output_escalation_retries = output_escalation_retries.saturating_add(1);
                        operation_store
                            .mark_state(&call_id, crate::AiOperationState::RetryPending)?;
                        continue;
                    }

                    return Err(error.into());
                }
            };

            // Certains providers peuvent retourner une réponse structurée avec un
            // finish_reason de troncature au lieu de transformer ce signal en erreur.
            // Conserver la réponse brute avant de fermer cette tentative.
            if response.finish_reason.as_deref().is_some_and(is_output_finish_reason) {
                persist_raw_call_response(&mut operation_store, &call_id, &response)?;
                let reason = response.finish_reason.as_deref().unwrap_or("unknown");
                let error = LlmError::InvalidResponse(format!(
                    "réponse tronquée par le fournisseur (finish reason `{reason}` ; max_output_tokens demandé : {}). Augmenter max_output_tokens dans les limites du modèle ou réduire la taille des unités Map/Reduce",
                    request.max_output_tokens
                ));
                operation_store.record_error(
                    &call_id,
                    crate::AiOperationState::Failed,
                    AiOperationError {
                        step: stage.to_owned(),
                        kind: error.safe_failure_code().to_owned(),
                        message: crate::security::redact_secrets(&error.to_string()),
                        fields: vec![unit_id.to_owned()],
                    },
                )?;
                self.record_usage(
                    run,
                    &telemetry,
                    UsageSample {
                        request: &request,
                        response: Some(&response),
                        status: "failed",
                        estimated_input_tokens,
                        elapsed: attempt_started.elapsed(),
                        retry_count: provider
                            .retry_stats()
                            .retries
                            .saturating_sub(retries_before)
                            .saturating_add(output_escalation_retries),
                    },
                )?;

                if let Some(next_budget) = escalate_output_budget(
                    request.max_output_tokens,
                    output_retry_cap,
                    output_escalation_multiplier,
                ) {
                    tracing::warn!(
                        operation_id,
                        call_id,
                        stage,
                        unit_id,
                        previous_output_tokens = request.max_output_tokens,
                        next_output_tokens = next_budget,
                        output_retry_cap,
                        "réponse IA tronquée ; nouvelle tentative avec un budget de sortie augmenté"
                    );
                    request.max_output_tokens = next_budget;
                    output_escalation_retries = output_escalation_retries.saturating_add(1);
                    operation_store.mark_state(&call_id, crate::AiOperationState::RetryPending)?;
                    continue;
                }

                return Err(error.into());
            }

            run.output_learning.record(stage, request.max_output_tokens, response.usage.as_ref());
            // La réponse brute est rendue durable avant les opérations locales qui peuvent échouer.
            persist_raw_call_response(&mut operation_store, &call_id, &response)?;
            self.record_usage(
                run,
                &telemetry,
                UsageSample {
                    request: &request,
                    response: Some(&response),
                    status: "succeeded",
                    estimated_input_tokens,
                    elapsed: attempt_started.elapsed(),
                    retry_count: provider
                        .retry_stats()
                        .retries
                        .saturating_sub(retries_before)
                        .saturating_add(output_escalation_retries),
                },
            )?;
            if let Err(error) = provider.validate_response(&response, &profile.model) {
                operation_store.record_error(
                    &call_id,
                    crate::AiOperationState::Failed,
                    crate::AiOperationError {
                        step: stage.to_owned(),
                        kind: error.safe_failure_code().to_owned(),
                        message: crate::security::redact_secrets(&error.to_string()),
                        fields: vec![unit_id.to_owned()],
                    },
                )?;
                return Err(error.into());
            }
            let value = match persist_parsed_call_response(
                &mut operation_store,
                &call_id,
                &response,
                strategy,
                &stage_context,
            ) {
                Ok(value) => value,
                Err(error) => {
                    return Err(error);
                }
            };
            tracing::debug!(
                operation_id,
                call_id,
                stage,
                unit_id,
                elapsed_ms = started.elapsed().as_millis() as u64,
                output_escalation_retries,
                "étape IA checkpointée"
            );
            return checkpoint_context.save(value, false, &ServedRoute::of(&response, profile));
        }
    }
}

/// Paramètres communs à la création du checkpoint d'un appel validé.
struct CallCheckpointContext<'a> {
    checkpoints: &'a AiCheckpointStore,
    operation_id: &'a str,
    profile: &'a ProviderProfile,
    strategy: &'a dyn AiOperationStrategy,
    stage: &'a str,
    unit_id: &'a str,
    input_fingerprint: &'a str,
    request_fp: &'a str,
    events: &'a dyn AiEventSink,
    run: Run<'a>,
    call_id: &'a str,
    prompt_version: &'a str,
    response_schema_fingerprint: &'a str,
}

/// Route qui a réellement produit un résultat (après un éventuel fallback).
struct ServedRoute<'a> {
    profile_id: &'a str,
    model: &'a str,
    usage: Option<crate::TokenUsage>,
}

impl<'a> ServedRoute<'a> {
    fn of(response: &'a StructuredResponse, profile: &'a ProviderProfile) -> Self {
        Self {
            profile_id: response.provider_profile_id.as_deref().unwrap_or(&profile.id),
            model: &response.model,
            usage: response.usage,
        }
    }
}

impl CallCheckpointContext<'_> {
    fn save(
        &self,
        value: Value,
        recovered_locally: bool,
        route: &ServedRoute<'_>,
    ) -> Result<Value, AiError> {
        let checkpoint = AiCheckpoint {
            schema_version: 1,
            operation_id: self.operation_id.to_owned(),
            stage: self.stage.to_owned(),
            checkpoint_key: self.unit_id.to_owned(),
            input_fingerprint: self.input_fingerprint.to_owned(),
            semantic_version: self.strategy.semantic_version().to_owned(),
            request_fingerprint: self.request_fp.to_owned(),
            provider_profile_id: route.profile_id.to_owned(),
            model: route.model.to_owned(),
            result: value.clone(),
            created_at: chrono::Utc::now(),
            call_id: Some(self.call_id.to_owned()),
            prompt_version: Some(self.prompt_version.to_owned()),
            response_schema_fingerprint: Some(self.response_schema_fingerprint.to_owned()),
            usage: route.usage,
        };
        self.checkpoints.save(&checkpoint)?;
        self.run.note_served(route.profile_id);
        self.events.emit(event(
            self.operation_id,
            AiEventKind::CheckpointSaved,
            Some(self.stage),
            Some(self.unit_id),
            self.profile,
            recovered_locally.then_some("local_recovery"),
        ));
        Ok(value)
    }
}

fn output_retry_cap_for_request(
    profile: &ProviderProfile,
    request: &StructuredRequest,
    stage_output_cap: u32,
) -> Result<u32, AiError> {
    let (safe, accounting, usable) =
        BudgetEngine::safe_structured_request(profile, request).map_err(AiError::Configuration)?;
    if !safe {
        return Err(AiError::Configuration(
            "la requête initiale dépasse les capacités sûres du profil IA".to_owned(),
        ));
    }

    let mut cap = stage_output_cap.min(usable.safe_output_tokens);
    if profile.model_contract.context_accounting == crate::ProviderContextAccounting::SharedWindow {
        let context = profile.max_context_tokens.ok_or_else(|| {
            AiError::Configuration("max_context_tokens requis pour un contexte partagé".to_owned())
        })?;
        let usable_context = (u64::from(context)
            .saturating_mul(u64::from(profile.model_contract.context_utilization_percent))
            / 100)
            .saturating_sub(u64::from(profile.model_contract.context_safety_reserve_tokens));
        let remaining_context = usable_context.saturating_sub(accounting.upper_bound_total_tokens);
        cap = cap.min(u32::try_from(remaining_context).unwrap_or(u32::MAX));
    }

    if cap < request.max_output_tokens {
        return Err(AiError::Configuration(
            "le plafond de retry calculé est inférieur au budget initial de sortie".to_owned(),
        ));
    }
    Ok(cap)
}

fn is_output_finish_reason(reason: &str) -> bool {
    matches!(
        reason.trim().to_ascii_lowercase().as_str(),
        "max_tokens" | "maxtokens" | "max_output_tokens" | "length"
    )
}

fn is_output_truncation(error: &LlmError) -> bool {
    let LlmError::InvalidResponse(message) = error else {
        return false;
    };
    let message = message.to_lowercase();
    if message.contains("réponse tronquée par le fournisseur") {
        return true;
    }
    let Some((_, reason_text)) = message.split_once("finish reason") else {
        return false;
    };
    let reason = reason_text
        .trim_start_matches(|character: char| {
            !character.is_ascii_alphanumeric() && character != '_'
        })
        .split(|character: char| !character.is_ascii_alphanumeric() && character != '_')
        .next()
        .unwrap_or_default();
    is_output_finish_reason(reason)
}

fn escalate_output_budget(current: u32, cap: u32, multiplier: u32) -> Option<u32> {
    if current >= cap || multiplier <= 1 {
        return None;
    }
    let next = current.saturating_mul(multiplier).min(cap);
    (next > current).then_some(next)
}

/// Calcule un fan-in strictement plus petit après une troncature Reduce.
/// Deux enfants constituent le minimum permettant de réduire l'arbre ; une
/// paire qui reste tronquée produit donc une erreur explicite plutôt qu'une
/// boucle de replanification sans progrès.
fn shrink_reduce_fan_in(
    current_max_children: usize,
    failed_group_size: usize,
    shrink_percent: u8,
) -> Option<usize> {
    if shrink_percent == 0 || failed_group_size <= 2 {
        return None;
    }
    let shrink_count =
        failed_group_size.saturating_mul(usize::from(shrink_percent)).div_ceil(100).max(1);
    let next_max_children = failed_group_size.saturating_sub(shrink_count).max(2);
    (next_max_children < failed_group_size && next_max_children < current_max_children)
        .then_some(next_max_children)
}

/// Observateur d'un appel logique : convertit la télémétrie de la pile fournisseur
/// en événements de progression et en lignes d'usage par tentative HTTP.
struct CallTelemetry<'a> {
    engine: &'a AiExecutionEngine,
    run: Run<'a>,
    stage: &'a str,
    unit_id: &'a str,
    attempts: std::sync::atomic::AtomicU32,
    storage_error: std::sync::Mutex<Option<AiStorageError>>,
}

impl<'a> CallTelemetry<'a> {
    fn new(engine: &'a AiExecutionEngine, run: Run<'a>, stage: &'a str, unit_id: &'a str) -> Self {
        Self {
            engine,
            run,
            stage,
            unit_id,
            attempts: std::sync::atomic::AtomicU32::new(0),
            storage_error: std::sync::Mutex::new(None),
        }
    }

    fn observed_attempts(&self) -> u32 {
        self.attempts.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Une ligne d'usage non persistée doit faire échouer l'appel, comme avant :
    /// l'observateur ne pouvant pas renvoyer d'erreur, elle est restituée ici.
    fn take_storage_error(&self) -> Result<(), AiError> {
        match self.storage_error.lock().map(|mut slot| slot.take()) {
            Ok(Some(error)) => Err(AiError::Storage(error)),
            Ok(None) => Ok(()),
            Err(_) => Err(AiError::Storage(AiStorageError::Persistence(
                "verrou de télémétrie IA indisponible".to_owned(),
            ))),
        }
    }

    fn base_event(&self, kind: AiEventKind) -> AiEvent {
        event(
            self.run.operation_id,
            kind,
            Some(self.stage),
            Some(self.unit_id),
            self.run.profile,
            None,
        )
    }
}

impl crate::AiCallObserver for CallTelemetry<'_> {
    fn is_cancelled(&self) -> bool {
        self.run.cancellation.is_some_and(AiCancellation::is_cancelled)
    }

    fn quota_wait(&self, notice: &crate::QuotaWaitNotice) {
        let mut event = self.base_event(AiEventKind::QuotaWait);
        event.provider_profile_id = Some(notice.profile_id.clone());
        event.quota = Some(notice.quota.as_str().to_owned());
        event.retry_after_ms =
            notice.wait.map(|wait| u64::try_from(wait.as_millis()).unwrap_or(u64::MAX));
        self.run.events.emit(event);
    }

    fn retry_scheduled(&self, notice: &crate::RetryNotice) {
        let mut event = self.base_event(AiEventKind::RetryScheduled);
        event.model = Some(notice.model.clone());
        event.retry_after_ms = Some(u64::try_from(notice.delay.as_millis()).unwrap_or(u64::MAX));
        event.message = Some(notice.failure_code.to_owned());
        self.run.events.emit(event);
    }

    fn fallback_switched(&self, notice: &crate::FallbackNotice) {
        let mut event = self.base_event(AiEventKind::FallbackSwitched);
        event.provider_profile_id = Some(notice.to_profile_id.clone());
        event.model = Some(notice.to_model.clone());
        event.message = Some(format!("{} ({})", notice.from_profile_id, notice.failure_code));
        event.retry_after_ms = notice.paused_for_ms;
        self.run.events.emit(event);
    }

    fn attempt_finished(&self, report: &crate::AttemptReport) {
        let attempt_number =
            self.attempts.fetch_add(1, std::sync::atomic::Ordering::SeqCst).saturating_add(1);
        let Some(store) = &self.engine.usage_store else { return };
        let pricing = self.engine.pricing_for(&report.profile_id, self.run.profile);
        let usage = report.usage;
        let event = AiUsageEvent {
            occurred_at: chrono::Utc::now(),
            operation_id: Some(self.run.operation_id.to_owned()),
            operation_type: self.run.strategy.operation_type().to_owned(),
            capability: self.run.strategy.capability().as_str().to_owned(),
            provider_profile_id: report.profile_id.clone(),
            provider_kind: report.provider_kind.to_owned(),
            model: report.model.clone(),
            status: if report.failure_code.is_none() { "succeeded" } else { "failed" }.to_owned(),
            estimated_input_tokens: report.estimated_input_tokens,
            reserved_output_tokens: Some(report.reserved_output_tokens),
            reported_input_tokens: usage.and_then(|value| value.input_tokens),
            reported_output_tokens: usage.and_then(|value| value.output_tokens),
            reported_total_tokens: usage.and_then(|value| value.total_tokens),
            duration_ms: u64::try_from(report.duration.as_millis()).unwrap_or(u64::MAX),
            retry_count: u64::from(attempt_number.saturating_sub(1)),
            record_kind: crate::AiUsageRecordKind::HttpAttempt,
            stage: Some(self.stage.to_owned()),
            unit_id: Some(self.unit_id.to_owned()),
            attempt_number: Some(attempt_number),
            failure_code: report.failure_code.map(str::to_owned),
            quota_wait_ms: u64::try_from(report.quota_wait.as_millis()).unwrap_or(u64::MAX),
            finish_reason: report.finish_reason.clone(),
            cost: pricing.and_then(|pricing| pricing.cost(usage)),
            currency: pricing.map(|pricing| pricing.currency.clone()),
            pricing_version: pricing.map(|pricing| pricing.version.clone()),
        };
        if let Err(error) = store.record(&event)
            && let Ok(mut slot) = self.storage_error.lock()
        {
            slot.get_or_insert(error);
        }
    }
}

/// Identifiant d'unité dérivé des identifiants de ses entrées : un lot inchangé
/// garde le même identifiant (et donc son checkpoint) même si des unités sont
/// insérées ou retirées ailleurs dans l'opération.
fn content_unit_id<'a>(
    prefix: &str,
    ids: impl Iterator<Item = &'a str>,
) -> Result<String, AiError> {
    let ids = ids.collect::<Vec<_>>();
    let digest = fingerprint(&ids)?;
    let short = digest.get(..16).unwrap_or(&digest);
    Ok(format!("{prefix}-{short}"))
}

fn persist_raw_call_response(
    store: &mut AiOperationStore,
    call_id: &str,
    response: &StructuredResponse,
) -> Result<(), AiError> {
    let raw = serde_json::to_vec_pretty(response).map_err(|error| {
        AiError::Strategy(format!("sérialisation de la réponse fournisseur : {error}"))
    })?;
    store.persist_served_response(
        call_id,
        &raw,
        Some(&response.provider_id),
        response.provider_profile_id.as_deref(),
        Some(&response.model),
    )?;
    Ok(())
}

fn persist_parsed_call_response(
    store: &mut AiOperationStore,
    call_id: &str,
    response: &StructuredResponse,
    strategy: &dyn AiOperationStrategy,
    context: &AiStageContext<'_>,
) -> Result<Value, AiError> {
    let unit_id = context.unit_id;
    store.mark_state(call_id, crate::AiOperationState::Parsing)?;
    let parsed: Value = match serde_json::from_str(&response.output_text) {
        Ok(value) => value,
        Err(error) => {
            let failure = AiError::Provider(LlmError::InvalidResponse(format!(
                "JSON de sortie invalide : {error}"
            )));
            store.record_error(
                call_id,
                crate::AiOperationState::ValidationFailed,
                crate::AiOperationError {
                    step: "json_parse".to_owned(),
                    kind: "invalid_json".to_owned(),
                    message: crate::security::redact_secrets(&failure.to_string()),
                    fields: vec![unit_id.to_owned()],
                },
            )?;
            return Err(failure);
        }
    };
    store.persist_parsed(call_id, &parsed)?;
    store.mark_state(call_id, crate::AiOperationState::Validating)?;
    let accepted = match strategy.accept_stage_result(context, parsed) {
        Ok(value) => value,
        Err(error) => {
            store.record_error(
                call_id,
                crate::AiOperationState::ValidationFailed,
                crate::AiOperationError {
                    step: context.kind().as_str().to_owned(),
                    kind: "semantic_validation".to_owned(),
                    message: crate::security::redact_secrets(&error.to_string()),
                    fields: vec![unit_id.to_owned()],
                },
            )?;
            return Err(error);
        }
    };
    store.persist_validated(call_id, &accepted)?;
    store.mark_state(call_id, crate::AiOperationState::Completed)?;
    Ok(accepted)
}

/// Applique le budget d'entrée propre à l'étape en plus des limites globales du modèle.
fn safe_request_with_stage_budgets(
    profile: &ProviderProfile,
    request: &StructuredRequest,
    tokenizer: &mut LocalTokenizer,
    input_budget: u32,
    expected_output_tokens: u64,
) -> Result<bool, AiError> {
    Ok(planning::plan_stage_request(
        profile,
        request,
        tokenizer,
        input_budget,
        expected_output_tokens,
    )?
    .fits())
}

/// Sélectionne le texte utilisé pour prévoir la taille de sortie. Une valeur
/// explicite vide n'est pas considérée comme une estimation valide : le moteur
/// retombe alors sur le prompt rendu afin de ne pas sous-estimer silencieusement.
fn output_estimation_input(template: &AiPromptTemplate) -> &str {
    template
        .output_estimation_input
        .as_deref()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or(&template.user_prompt)
}

/// Estime la sortie One-Shot à partir du contenu sémantique fourni par la
/// stratégie. Le tokenizer renvoie déjà une borne supérieure tenant compte de
/// l'incertitude de comptage ; le diviseur exprime le taux de compression attendu.
fn estimate_output_by_compression(
    profile: &ProviderProfile,
    estimation_input: &str,
    tokenizer: &mut LocalTokenizer,
) -> Result<u64, AiError> {
    let input_tokens = tokenizer
        .count_text(profile, estimation_input)
        .map_err(AiError::Configuration)?
        .upper_bound;
    let divisor = u64::from(profile.token_budget_ratios.single_shot_output_compression_divisor);
    if divisor == 0 {
        return Err(AiError::Configuration(
            "single_shot_output_compression_divisor doit être strictement positif".to_owned(),
        ));
    }
    let expected = div_ceil(input_tokens, divisor);
    let uncertainty_multiplier =
        100_u64.saturating_add(u64::from(profile.model_contract.max_estimation_error_percent));
    Ok(div_ceil(expected.saturating_mul(uncertainty_multiplier), 100))
}

/// Estime la sortie Map/Reduce selon le pourcentage de sortie du contrat modèle,
/// en ajoutant la marge d'erreur d'estimation configurée pour ce modèle.
fn estimate_output_by_percent(
    profile: &ProviderProfile,
    estimation_input: &str,
    tokenizer: &mut LocalTokenizer,
) -> Result<u64, AiError> {
    let input_tokens = tokenizer
        .count_text(profile, estimation_input)
        .map_err(AiError::Configuration)?
        .upper_bound;
    let estimation = &profile.model_contract.output_estimation;
    let expected = div_ceil(
        input_tokens.saturating_mul(u64::from(estimation.expected_output_percent_of_input)),
        100,
    );
    let uncertainty_multiplier =
        100_u64.saturating_add(u64::from(profile.model_contract.max_estimation_error_percent));
    Ok(div_ceil(expected.saturating_mul(uncertainty_multiplier), 100))
}

fn div_ceil(value: u64, divisor: u64) -> u64 {
    if divisor == 0 {
        return u64::MAX;
    }
    let quotient = value / divisor;
    if value % divisor == 0 { quotient } else { quotient.saturating_add(1) }
}

fn request_fingerprint(
    request: &StructuredRequest,
    profile: &ProviderProfile,
    provider: &dyn LlmProvider,
    strategy: &dyn AiOperationStrategy,
) -> Result<String, AiStorageError> {
    fingerprint(&(
        strategy.operation_type(),
        strategy.semantic_version(),
        strategy.capability(),
        request,
        profile.id.as_str(),
        profile.kind,
        profile.effective_base_url(),
        profile.effective_structured_output_mode(),
        provider.routing_signature(),
        provider.id(),
    ))
}

fn event(
    operation_id: &str,
    kind: AiEventKind,
    stage: Option<&str>,
    unit_id: Option<&str>,
    profile: &ProviderProfile,
    message: Option<&str>,
) -> AiEvent {
    let mut event = AiEvent::new(operation_id, kind);
    event.stage = stage.map(str::to_owned);
    event.unit_id = unit_id.map(str::to_owned);
    event.provider_profile_id = Some(profile.id.clone());
    event.model = Some(profile.model.clone());
    event.message = message.map(str::to_owned);
    event
}

fn progress_event(
    operation_id: &str,
    kind: AiEventKind,
    stage: &str,
    completed: &usize,
    total: &usize,
    profile: &ProviderProfile,
) -> AiEvent {
    let mut event = event(operation_id, kind, Some(stage), None, profile, None);
    event.completed_units = Some(*completed as u64);
    event.total_units = Some(*total as u64);
    event
}

#[cfg(test)]
mod stage_budget_tests {
    use super::*;

    #[test]
    fn stage_specific_input_budget_is_enforced() -> Result<(), Box<dyn std::error::Error>> {
        let mut profile = ProviderProfile::new(
            "test-profile".to_owned(),
            crate::ProviderKind::Ollama,
            "test-model".to_owned(),
        );
        profile.max_context_tokens = Some(8_192);
        profile.max_input_tokens = Some(8_192);
        profile.max_supported_output_tokens = Some(2_048);

        let request = StructuredRequest {
            model: "test-model".to_owned(),
            prompt_version: "test-v1".to_owned(),
            system_prompt: "You are a careful structured-output assistant.".to_owned(),
            user_prompt: "Analyse the supplied material. ".repeat(128),
            response_schema: serde_json::json!({"type": "object"}),
            temperature: 0.0,
            max_output_tokens: 128,
        };
        let (_, accounting, _) = BudgetEngine::safe_structured_request(&profile, &request)?;
        let required = u32::try_from(accounting.upper_bound_total_tokens)?;
        assert!(required > 1);

        let mut tokenizer = LocalTokenizer::new();
        assert!(!safe_request_with_stage_budgets(
            &profile,
            &request,
            &mut tokenizer,
            required - 1,
            0,
        )?);

        let mut tokenizer = LocalTokenizer::new();
        assert!(safe_request_with_stage_budgets(&profile, &request, &mut tokenizer, required, 0,)?);
        Ok(())
    }
}

#[cfg(test)]
#[derive(Default)]
struct CollectingEventSink(std::sync::Mutex<Vec<AiEvent>>);

#[cfg(test)]
impl AiEventSink for CollectingEventSink {
    fn emit(&self, event: AiEvent) {
        if let Ok(mut events) = self.0.lock() {
            events.push(event);
        }
    }
}

#[cfg(test)]
mod execution_planning_tests {
    use std::sync::Mutex;

    use super::*;
    use crate::ProviderCapabilities;

    #[derive(Default)]
    struct PlanningProvider {
        requests: Mutex<Vec<String>>,
        structured_json: bool,
        json_schema: bool,
        structured_output_mode: Option<crate::ProviderStructuredOutputMode>,
        max_context_tokens: Option<u32>,
    }

    impl LlmProvider for PlanningProvider {
        fn id(&self) -> &'static str {
            "planning-provider"
        }

        fn capabilities(&self) -> ProviderCapabilities {
            ProviderCapabilities {
                structured_json: self.structured_json,
                json_schema: self.json_schema,
                streaming: false,
                max_context_tokens: self.max_context_tokens,
            }
        }

        fn structured_output_mode(&self) -> Option<crate::ProviderStructuredOutputMode> {
            self.structured_output_mode
        }

        fn generate_structured(
            &self,
            request: &StructuredRequest,
        ) -> Result<StructuredResponse, LlmError> {
            self.requests
                .lock()
                .map_err(|_| LlmError::Provider("test mutex poisoned".to_owned()))?
                .push(request.prompt_version.clone());
            Ok(StructuredResponse {
                provider_id: self.id().to_owned(),
                provider_profile_id: Some("planning-profile".to_owned()),
                model: request.model.clone(),
                output_text: r#"{"ok":true}"#.to_owned(),
                raw_response: Some(r#"{"ok":true}"#.to_owned()),
                usage: None,
                finish_reason: Some("stop".to_owned()),
            })
        }

        fn manages_retry_policy(&self) -> bool {
            true
        }
    }

    struct ModeSelectionStrategy {
        one_shot_source: String,
    }

    impl AiOperationStrategy for ModeSelectionStrategy {
        fn operation_type(&self) -> &'static str {
            "mode_selection_test"
        }

        fn capability(&self) -> AiCapability {
            AiCapability::TextGeneration
        }

        fn semantic_version(&self) -> &'static str {
            "mode-selection-v1"
        }

        fn build_one_shot(&self, _input: &Value) -> Result<AiPromptTemplate, AiError> {
            Ok(AiPromptTemplate {
                prompt_version: "one-shot".to_owned(),
                system_prompt: "Return a JSON object.".to_owned(),
                user_prompt: format!("Analyse la source suivante : {}", self.one_shot_source),
                response_schema: serde_json::json!({"type": "object"}),
                output_estimation_input: Some(self.one_shot_source.clone()),
                temperature: 0.0,
            })
        }

        fn map_items(&self, _input: &Value) -> Result<Vec<AiWorkItem>, AiError> {
            Ok(vec![
                AiWorkItem {
                    id: "source-a".to_owned(),
                    payload: serde_json::json!({"content": "first small part"}),
                    provenance: Value::Null,
                },
                AiWorkItem {
                    id: "source-b".to_owned(),
                    payload: serde_json::json!({"content": "second small part"}),
                    provenance: Value::Null,
                },
            ])
        }

        fn build_map(&self, items: &[AiWorkItem]) -> Result<AiPromptTemplate, AiError> {
            Ok(AiPromptTemplate {
                prompt_version: "map".to_owned(),
                system_prompt: "Map the supplied items.".to_owned(),
                user_prompt: serde_json::to_string(items)
                    .map_err(|error| AiError::Strategy(error.to_string()))?,
                response_schema: serde_json::json!({"type": "object"}),
                output_estimation_input: None,
                temperature: 0.0,
            })
        }

        fn build_reduce(&self, children: &[AiStageResult]) -> Result<AiPromptTemplate, AiError> {
            Ok(AiPromptTemplate {
                prompt_version: "reduce".to_owned(),
                system_prompt: "Reduce the mapped results.".to_owned(),
                user_prompt: serde_json::to_string(children)
                    .map_err(|error| AiError::Strategy(error.to_string()))?,
                response_schema: serde_json::json!({"type": "object"}),
                output_estimation_input: None,
                temperature: 0.0,
            })
        }

        fn finalize(&self, root: AiStageResult) -> Result<Value, AiError> {
            Ok(root.value)
        }
    }

    fn profile() -> Result<ProviderProfile, AiError> {
        let mut profile = ProviderProfile::new(
            "planning-profile".to_owned(),
            crate::ProviderKind::Ollama,
            "test-model".to_owned(),
        );
        profile.max_context_tokens = Some(16_384);
        profile.max_input_tokens = Some(16_384);
        profile.max_supported_output_tokens = Some(4_096);
        profile.structured_output_mode = crate::ProviderStructuredOutputMode::JsonObject;
        profile.token_budget_ratios.single_shot_input_context_divisor = 1;
        profile.token_budget_ratios.single_shot_output_compression_divisor = 1;
        profile.model_contract.output_estimation.expected_output_percent_of_input = 0;
        profile.validate().map_err(|error| AiError::Configuration(error.to_string()))?;
        Ok(profile)
    }

    #[test]
    fn empty_output_estimation_input_falls_back_to_the_rendered_user_prompt() {
        let template = AiPromptTemplate {
            prompt_version: "test".to_owned(),
            system_prompt: String::new(),
            user_prompt: "rendered source".to_owned(),
            response_schema: serde_json::json!({"type": "object"}),
            output_estimation_input: Some("  ".to_owned()),
            temperature: 0.0,
        };

        assert_eq!(output_estimation_input(&template), "rendered source");
    }

    #[test]
    fn one_shot_decision_requires_both_input_and_expected_output_budgets()
    -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let vault = Vault::initialize(directory.path().join("vault"), "UTC")?;
        let profile = profile()?;
        let budgets = profile.token_budgets()?;
        let provider = PlanningProvider {
            requests: Mutex::new(Vec::new()),
            structured_json: true,
            json_schema: false,
            structured_output_mode: Some(crate::ProviderStructuredOutputMode::JsonObject),
            max_context_tokens: Some(16_384),
        };
        let engine = AiExecutionEngine::new(ProviderRuntimeManager::new());
        let input = serde_json::json!({"source": "planning"});

        for (source_size, expected_mode) in
            [(1_200_usize, AiExecutionMode::OneShot), (8_000_usize, AiExecutionMode::MapReduce)]
        {
            let strategy = ModeSelectionStrategy { one_shot_source: "x".repeat(source_size) };
            let operation_id = Uuid::now_v7().to_string();
            let events = CollectingEventSink::default();
            let (_, report) = engine.execute(AiExecutionRequest {
                vault: &vault,
                operation_id: Some(&operation_id),
                profile: &profile,
                provider: &provider,
                strategy: &strategy,
                input: &input,
                events: &events,
                cancellation: None,
                run: AiRunOptions::default(),
            })?;
            assert_eq!(report.mode, expected_mode);
            assert!(budgets.single_shot_input_tokens > 0);
            assert!(budgets.single_shot_output_tokens > 0);
            let mut requests = provider
                .requests
                .lock()
                .map_err(|_| std::io::Error::other("test mutex poisoned"))?;
            let observed_prompts = std::mem::take(&mut *requests);
            match expected_mode {
                AiExecutionMode::OneShot => {
                    assert_eq!(observed_prompts, vec!["one-shot"]);
                }
                AiExecutionMode::MapReduce => {
                    assert!(observed_prompts.iter().any(|prompt| prompt == "map"));
                    // Les deux petites unités métier tiennent dans un seul lot Map :
                    // le moteur n'a qu'un résultat Map et ne doit pas lancer un Reduce
                    // artificiel sur un enfant unique. Ce test porte sur le choix du
                    // chemin MapReduce lorsque le budget de sortie One-Shot est dépassé.
                    assert_eq!(report.map_units, 1);
                    assert_eq!(report.reduce_levels, 0);
                    assert!(!observed_prompts.iter().any(|prompt| prompt == "reduce"));
                    assert!(!observed_prompts.iter().any(|prompt| prompt == "one-shot"));
                }
            }
        }
        Ok(())
    }

    #[test]
    fn map_batching_accounts_for_strategy_supplied_overlap_and_expected_output()
    -> Result<(), AiError> {
        let engine = AiExecutionEngine::new(ProviderRuntimeManager::new());
        let mut profile = profile()?;
        profile.token_budget_ratios.map_input_context_divisor = 1;
        profile.token_budget_ratios.map_output_capacity_divisor = 4;
        profile.model_contract.output_estimation.expected_output_percent_of_input = 100;
        profile.validate().map_err(|error| AiError::Configuration(error.to_string()))?;
        let strategy = ModeSelectionStrategy { one_shot_source: String::new() };
        let items = ["first", "second"]
            .into_iter()
            .map(|id| AiWorkItem {
                id: id.to_owned(),
                payload: serde_json::json!({"content": "n".repeat(800)}),
                // L'overlap sémantique est produit par la stratégie ; il fait
                // partie de l'unité sérialisée et du prompt réellement mesuré.
                provenance: serde_json::json!({"overlap_context": "p".repeat(400)}),
            })
            .collect::<Vec<_>>();
        let budgets =
            profile.token_budgets().map_err(|error| AiError::Configuration(error.to_string()))?;
        let batches = engine.pack_map_items(
            &profile,
            &strategy,
            &items,
            budgets.map_input_tokens,
            budgets.map_output_tokens,
        )?;
        assert_eq!(batches.len(), 2);
        assert!(batches.iter().all(|batch| batch.len() == 1));
        Ok(())
    }

    #[test]
    fn reduce_grouping_accounts_for_expected_output_budget() -> Result<(), AiError> {
        let engine = AiExecutionEngine::new(ProviderRuntimeManager::new());
        let mut profile = profile()?;
        profile.token_budget_ratios.reduce_output_capacity_divisor = 3;
        profile.model_contract.output_estimation.expected_output_percent_of_input = 100;
        profile.validate().map_err(|error| AiError::Configuration(error.to_string()))?;
        let strategy = ModeSelectionStrategy { one_shot_source: String::new() };
        let children = (0..3)
            .map(|index| AiStageResult {
                id: format!("child-{index}"),
                value: serde_json::json!({"summary": "r".repeat(1_100)}),
            })
            .collect::<Vec<_>>();
        let budgets =
            profile.token_budgets().map_err(|error| AiError::Configuration(error.to_string()))?;
        let groups = engine.pack_reduce_children(
            &profile,
            &strategy,
            &children,
            budgets.reduce_input_tokens,
            budgets.reduce_output_tokens,
            8,
        )?;
        assert_eq!(groups.iter().map(Vec::len).collect::<Vec<_>>(), vec![2, 1]);
        Ok(())
    }

    #[test]
    fn reduce_level_falls_back_to_the_safe_model_window_when_no_pair_fits() -> Result<(), AiError> {
        let engine = AiExecutionEngine::new(ProviderRuntimeManager::new());
        let profile = profile()?;
        let strategy = ModeSelectionStrategy { one_shot_source: String::new() };
        let budgets =
            profile.token_budgets().map_err(|error| AiError::Configuration(error.to_string()))?;
        let safe_input = crate::adaptive::BudgetEngine::usable(&profile)
            .map_err(AiError::Configuration)?
            .safe_input_tokens;
        assert!(safe_input > budgets.reduce_input_tokens);
        // Cherche une taille où chaque résultat tient seul au budget nominal,
        // mais pas deux ensemble (la tokenisation exacte dépend du profil).
        let make = |chars: usize| {
            (0..3)
                .map(|index| AiStageResult {
                    id: format!("child-{index}"),
                    value: serde_json::json!({"summary": "r".repeat(chars)}),
                })
                .collect::<Vec<_>>()
        };
        let mut children = Vec::new();
        let mut chars = 256_usize;
        while chars < 4_000_000 {
            let candidate = make(chars);
            if let Ok(groups) = engine.pack_reduce_children(
                &profile,
                &strategy,
                &candidate,
                budgets.reduce_input_tokens,
                budgets.reduce_output_tokens,
                8,
            ) {
                if groups.len() == 3 {
                    children = candidate;
                    break;
                }
            } else {
                break;
            }
            chars = chars * 9 / 8;
        }
        assert_eq!(children.len(), 3, "taille de test introuvable");
        let relaxed = engine.pack_reduce_level(
            &profile,
            &strategy,
            &children,
            budgets.reduce_input_tokens,
            budgets.reduce_output_tokens,
            8,
        )?;
        assert!(
            relaxed.len() < children.len(),
            "{:?}",
            relaxed.iter().map(Vec::len).collect::<Vec<_>>()
        );
        Ok(())
    }

    #[test]
    fn reduce_level_survives_a_result_too_large_for_the_nominal_budget()
    -> Result<(), Box<dyn std::error::Error>> {
        let engine = AiExecutionEngine::new(ProviderRuntimeManager::new());
        let profile = profile()?;
        let strategy = ModeSelectionStrategy { one_shot_source: String::new() };
        let budgets =
            profile.token_budgets().map_err(|error| AiError::Configuration(error.to_string()))?;
        let make = |chars: usize| {
            (0..2)
                .map(|index| AiStageResult {
                    id: format!("reduce-0002-{index}"),
                    value: serde_json::json!({"summary": "r".repeat(chars)}),
                })
                .collect::<Vec<_>>()
        };
        // Plus petite taille où un résultat ne tient plus seul au budget nominal
        // (cas d'un digest détaillé et enrichi au niveau Reduce 3).
        let mut chars = 256_usize;
        let children = loop {
            let candidate = make(chars);
            let strict = engine.pack_reduce_children(
                &profile,
                &strategy,
                &candidate,
                budgets.reduce_input_tokens,
                budgets.reduce_output_tokens,
                8,
            );
            if matches!(strict, Err(AiError::CannotReduce(_))) {
                break candidate;
            }
            assert!(chars < 4_000_000, "taille de test introuvable");
            chars = chars * 9 / 8;
        };
        let groups = engine.pack_reduce_level(
            &profile,
            &strategy,
            &children,
            budgets.reduce_input_tokens,
            budgets.reduce_output_tokens,
            8,
        )?;
        assert_eq!(groups.iter().map(Vec::len).sum::<usize>(), 2);
        Ok(())
    }

    #[test]
    fn reduce_level_relaxes_the_output_budget_when_the_reduce_barely_compresses()
    -> Result<(), Box<dyn std::error::Error>> {
        let engine = AiExecutionEngine::new(ProviderRuntimeManager::new());
        let mut profile = profile()?;
        // Calibration observée sur un digest détaillé : la Reduce rend ~90 % de
        // ce qu'elle reçoit, la sortie attendue devient la contrainte qui bloque.
        profile.model_contract.output_estimation.expected_output_percent_of_input = 90;
        let strategy = ModeSelectionStrategy { one_shot_source: String::new() };
        let budgets =
            profile.token_budgets().map_err(|error| AiError::Configuration(error.to_string()))?;
        let make = |chars: usize| {
            (0..2)
                .map(|index| AiStageResult {
                    id: format!("reduce-0002-{index}"),
                    value: serde_json::json!({"summary": "r".repeat(chars)}),
                })
                .collect::<Vec<_>>()
        };
        let mut chars = 64_usize;
        let children = loop {
            let candidate = make(chars);
            let merged = engine
                .pack_reduce_children(
                    &profile,
                    &strategy,
                    &candidate,
                    budgets.reduce_input_tokens,
                    budgets.reduce_output_tokens,
                    8,
                )
                .is_ok_and(|groups| groups.len() == 1);
            if !merged {
                break candidate;
            }
            assert!(chars < 4_000_000, "taille de test introuvable");
            chars = chars * 9 / 8;
        };
        let groups = engine.pack_reduce_level(
            &profile,
            &strategy,
            &children,
            budgets.reduce_input_tokens,
            budgets.reduce_output_tokens,
            8,
        )?;
        assert_eq!(groups.len(), 1, "{:?}", groups.iter().map(Vec::len).collect::<Vec<_>>());
        Ok(())
    }

    #[test]
    fn output_learning_starts_later_units_at_the_observed_need() {
        let learning = OutputLearning::default();
        assert_eq!(learning.starting_budget("map", 3_419, 27_352), 3_419);
        let usage = crate::TokenUsage {
            input_tokens: Some(6_000),
            output_tokens: Some(4_895),
            total_tokens: None,
            reasoning_tokens: Some(3_838),
        };
        learning.record("map", 13_676, Some(&usage));
        // (4 895 + 3 838) × 1,25 = 10 916, sous la réservation qui a suffi.
        assert_eq!(learning.starting_budget("map", 3_419, 27_352), 10_916);
        assert_eq!(learning.starting_budget("map", 3_419, 8_000), 8_000, "plafond respecté");
        assert_eq!(learning.starting_budget("map", 12_000, 27_352), 12_000, "jamais en dessous");
        assert_eq!(learning.starting_budget("reduce-0002", 5_000, 27_352), 5_000);
        learning.record("map", 6_838, None);
        assert_eq!(
            learning.starting_budget("map", 3_419, 27_352),
            10_916,
            "sans usage, rien n'est appris"
        );
    }

    #[test]
    fn output_learning_resumes_from_validated_checkpoints() {
        let checkpoint =
            |stage: &str, version: &str, output: u64| crate::checkpoints::AiCheckpoint {
                schema_version: 1,
                operation_id: "operation".to_owned(),
                stage: stage.to_owned(),
                checkpoint_key: "unit-0001".to_owned(),
                input_fingerprint: "input".to_owned(),
                semantic_version: version.to_owned(),
                request_fingerprint: "request".to_owned(),
                provider_profile_id: "profile".to_owned(),
                model: "model".to_owned(),
                result: serde_json::json!({}),
                created_at: chrono::Utc::now(),
                call_id: None,
                prompt_version: None,
                response_schema_fingerprint: None,
                usage: Some(crate::TokenUsage {
                    input_tokens: Some(6_000),
                    output_tokens: Some(output),
                    total_tokens: None,
                    reasoning_tokens: None,
                }),
            };
        let learning = OutputLearning::default();
        learning.seed(&[checkpoint("map", "v2", 8_000), checkpoint("map", "v1", 20_000)], "v2");
        assert_eq!(learning.starting_budget("map", 3_419, 27_352), 10_000);
        assert_eq!(learning.starting_budget("reduce-0001", 3_419, 27_352), 3_419);
    }

    #[test]
    fn execution_rejects_missing_structured_json_or_incompatible_declared_mode_before_network_access()
    -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let vault = Vault::initialize(directory.path().join("vault"), "UTC")?;
        let profile = profile()?;
        let provider = PlanningProvider {
            requests: Mutex::new(Vec::new()),
            structured_json: false,
            json_schema: false,
            structured_output_mode: None,
            max_context_tokens: Some(16_384),
        };
        let strategy = ModeSelectionStrategy { one_shot_source: "short source".to_owned() };
        let operation_id = Uuid::now_v7().to_string();
        let events = CollectingEventSink::default();
        let result =
            AiExecutionEngine::new(ProviderRuntimeManager::new()).execute(AiExecutionRequest {
                vault: &vault,
                operation_id: Some(&operation_id),
                profile: &profile,
                provider: &provider,
                strategy: &strategy,
                input: &serde_json::json!({}),
                events: &events,
                cancellation: None,
                run: AiRunOptions::default(),
            });
        assert!(matches!(result, Err(AiError::Provider(LlmError::Unsupported(_)))));
        let requests =
            provider.requests.lock().map_err(|_| std::io::Error::other("test mutex poisoned"))?;
        assert!(requests.is_empty());
        drop(requests);

        let schema_provider = PlanningProvider {
            requests: Mutex::new(Vec::new()),
            structured_json: true,
            json_schema: true,
            structured_output_mode: Some(crate::ProviderStructuredOutputMode::JsonSchema),
            max_context_tokens: Some(16_384),
        };
        let schema_result =
            AiExecutionEngine::new(ProviderRuntimeManager::new()).execute(AiExecutionRequest {
                vault: &vault,
                operation_id: Some(&operation_id),
                profile: &profile,
                provider: &schema_provider,
                strategy: &strategy,
                input: &serde_json::json!({}),
                events: &events,
                cancellation: None,
                run: AiRunOptions::default(),
            });
        assert!(matches!(schema_result, Err(AiError::Provider(LlmError::InvalidRequest(_)))));
        assert!(
            schema_provider
                .requests
                .lock()
                .map_err(|_| std::io::Error::other("test mutex poisoned"))?
                .is_empty()
        );

        let limited_context_provider = PlanningProvider {
            requests: Mutex::new(Vec::new()),
            structured_json: true,
            json_schema: false,
            structured_output_mode: Some(crate::ProviderStructuredOutputMode::JsonObject),
            max_context_tokens: Some(4_096),
        };
        let context_result =
            AiExecutionEngine::new(ProviderRuntimeManager::new()).execute(AiExecutionRequest {
                vault: &vault,
                operation_id: Some(&operation_id),
                profile: &profile,
                provider: &limited_context_provider,
                strategy: &strategy,
                input: &serde_json::json!({}),
                events: &events,
                cancellation: None,
                run: AiRunOptions::default(),
            });
        assert!(matches!(context_result, Err(AiError::Provider(LlmError::Unsupported(_)))));
        assert!(
            limited_context_provider
                .requests
                .lock()
                .map_err(|_| std::io::Error::other("test mutex poisoned"))?
                .is_empty()
        );
        Ok(())
    }
}

#[cfg(test)]
mod output_escalation_tests {
    use std::sync::Mutex;

    use super::*;
    use crate::ProviderCapabilities;

    struct TruncatesOnceProvider {
        requested_output_tokens: Mutex<Vec<u32>>,
    }

    impl LlmProvider for TruncatesOnceProvider {
        fn id(&self) -> &'static str {
            "test-provider"
        }

        fn capabilities(&self) -> ProviderCapabilities {
            ProviderCapabilities {
                structured_json: true,
                json_schema: false,
                streaming: false,
                max_context_tokens: Some(16_384),
            }
        }

        fn generate_structured(
            &self,
            request: &StructuredRequest,
        ) -> Result<StructuredResponse, LlmError> {
            let attempt = {
                let mut requested = self
                    .requested_output_tokens
                    .lock()
                    .map_err(|_| LlmError::Provider("test mutex poisoned".to_owned()))?;
                requested.push(request.max_output_tokens);
                requested.len()
            };
            if attempt == 1 {
                return Err(LlmError::InvalidResponse(
                    "réponse tronquée par le fournisseur (finish reason `MAX_TOKENS`)".to_owned(),
                ));
            }

            Ok(StructuredResponse {
                provider_id: self.id().to_owned(),
                provider_profile_id: Some("test-profile".to_owned()),
                model: request.model.clone(),
                output_text: r#"{"ok":true}"#.to_owned(),
                raw_response: Some(r#"{"result":"ok"}"#.to_owned()),
                usage: None,
                finish_reason: Some("stop".to_owned()),
            })
        }

        fn manages_retry_policy(&self) -> bool {
            true
        }
    }

    struct StructuredFinishReasonTruncatesOnceProvider {
        requested_output_tokens: Mutex<Vec<u32>>,
    }

    impl LlmProvider for StructuredFinishReasonTruncatesOnceProvider {
        fn id(&self) -> &'static str {
            "test-provider"
        }

        fn capabilities(&self) -> ProviderCapabilities {
            ProviderCapabilities {
                structured_json: true,
                json_schema: false,
                streaming: false,
                max_context_tokens: Some(16_384),
            }
        }

        fn generate_structured(
            &self,
            request: &StructuredRequest,
        ) -> Result<StructuredResponse, LlmError> {
            let attempt = {
                let mut requested = self
                    .requested_output_tokens
                    .lock()
                    .map_err(|_| LlmError::Provider("test mutex poisoned".to_owned()))?;
                requested.push(request.max_output_tokens);
                requested.len()
            };
            if attempt == 1 {
                return Ok(StructuredResponse {
                    provider_id: self.id().to_owned(),
                    provider_profile_id: Some("test-profile".to_owned()),
                    model: request.model.clone(),
                    output_text: r#"{"partial":"#.to_owned(),
                    raw_response: Some(r#"{"candidate":"truncated"}"#.to_owned()),
                    usage: Some(crate::TokenUsage {
                        input_tokens: Some(11),
                        output_tokens: Some(128),
                        total_tokens: Some(139),
                        reasoning_tokens: None,
                    }),
                    finish_reason: Some("length".to_owned()),
                });
            }

            Ok(StructuredResponse {
                provider_id: self.id().to_owned(),
                provider_profile_id: Some("test-profile".to_owned()),
                model: request.model.clone(),
                output_text: r#"{"ok":true}"#.to_owned(),
                raw_response: Some(r#"{"candidate":"complete"}"#.to_owned()),
                usage: Some(crate::TokenUsage {
                    input_tokens: Some(13),
                    output_tokens: Some(17),
                    total_tokens: Some(30),
                    reasoning_tokens: None,
                }),
                finish_reason: Some("stop".to_owned()),
            })
        }

        fn manages_retry_policy(&self) -> bool {
            true
        }
    }

    struct EscalationTestStrategy {
        capability: AiCapability,
    }

    impl AiOperationStrategy for EscalationTestStrategy {
        fn operation_type(&self) -> &'static str {
            "output_escalation_test"
        }

        fn capability(&self) -> AiCapability {
            self.capability
        }

        fn semantic_version(&self) -> &'static str {
            "test-v1"
        }

        fn build_one_shot(&self, _input: &Value) -> Result<AiPromptTemplate, AiError> {
            Ok(AiPromptTemplate {
                prompt_version: "test-v1".to_owned(),
                system_prompt: "Return a small JSON object.".to_owned(),
                user_prompt: "Return {ok:true}.".to_owned(),
                response_schema: serde_json::json!({"type": "object"}),
                output_estimation_input: None,
                temperature: 0.0,
            })
        }

        fn map_items(&self, _input: &Value) -> Result<Vec<AiWorkItem>, AiError> {
            Ok(vec![AiWorkItem {
                id: "test-item".to_owned(),
                payload: serde_json::json!({"value": 1}),
                provenance: Value::Null,
            }])
        }

        fn build_map(&self, _items: &[AiWorkItem]) -> Result<AiPromptTemplate, AiError> {
            self.build_one_shot(&Value::Null)
        }

        fn build_reduce(&self, _children: &[AiStageResult]) -> Result<AiPromptTemplate, AiError> {
            self.build_one_shot(&Value::Null)
        }

        fn finalize(&self, root: AiStageResult) -> Result<Value, AiError> {
            Ok(root.value)
        }
    }

    #[test]
    fn request_fingerprint_tracks_endpoint_and_effective_structured_output_mode()
    -> Result<(), AiStorageError> {
        let profile = ProviderProfile::new(
            "test-profile".to_owned(),
            crate::ProviderKind::OpenAi,
            "test-model".to_owned(),
        );
        let request = StructuredRequest {
            model: "test-model".to_owned(),
            prompt_version: "test-v1".to_owned(),
            system_prompt: "Return JSON.".to_owned(),
            user_prompt: "Return a small object.".to_owned(),
            response_schema: serde_json::json!({"type": "object"}),
            temperature: 0.0,
            max_output_tokens: 128,
        };
        let provider = TruncatesOnceProvider { requested_output_tokens: Mutex::new(Vec::new()) };
        let strategy = EscalationTestStrategy { capability: AiCapability::TextGeneration };

        let default_fingerprint = request_fingerprint(&request, &profile, &provider, &strategy)?;

        let mut explicit_schema = profile.clone();
        explicit_schema.structured_output_mode = crate::ProviderStructuredOutputMode::JsonSchema;
        assert_eq!(
            default_fingerprint,
            request_fingerprint(&request, &explicit_schema, &provider, &strategy)?,
            "protocol_default and its effective mode must remain backward compatible",
        );

        let mut json_object = profile.clone();
        json_object.structured_output_mode = crate::ProviderStructuredOutputMode::JsonObject;
        assert_ne!(
            default_fingerprint,
            request_fingerprint(&request, &json_object, &provider, &strategy)?,
            "changing the structured output contract must invalidate the request checkpoint",
        );

        let mut changed_endpoint = profile.clone();
        changed_endpoint.base_url = Some("http://127.0.0.1:9999/v1".to_owned());
        assert_ne!(
            default_fingerprint,
            request_fingerprint(&request, &changed_endpoint, &provider, &strategy)?,
            "changing the effective endpoint must invalidate the request checkpoint",
        );

        let decision_strategy = EscalationTestStrategy { capability: AiCapability::Decision };
        assert_ne!(
            default_fingerprint,
            request_fingerprint(&request, &profile, &provider, &decision_strategy)?,
            "changing the requested business capability must invalidate the request checkpoint",
        );

        let mut operational_limits = profile.clone();
        operational_limits.runtime.max_requests_per_minute = Some(12);
        operational_limits.runtime.max_tokens_per_minute = Some(20_000);
        operational_limits.retry_policy.max_attempts = 7;
        assert_eq!(
            default_fingerprint,
            request_fingerprint(&request, &operational_limits, &provider, &strategy)?,
            "changing quotas and retry policy must not invalidate a valid result",
        );
        Ok(())
    }

    #[test]
    fn detects_provider_output_truncation_errors_only() {
        assert!(is_output_truncation(&LlmError::InvalidResponse(
            "réponse tronquée par le fournisseur (finish reason `MAX_TOKENS`)".to_owned()
        )));
        assert!(is_output_truncation(&LlmError::InvalidResponse(
            "provider returned finish reason length".to_owned()
        )));
        assert!(!is_output_truncation(&LlmError::InvalidResponse(
            "JSON de sortie invalide".to_owned()
        )));
        assert!(!is_output_truncation(&LlmError::InvalidResponse(
            "finish reason normal with output length mismatch".to_owned()
        )));
        assert!(!is_output_truncation(&LlmError::Transport("connection reset".to_owned())));
    }

    #[test]
    fn recognizes_only_documented_output_limit_finish_reasons() {
        for reason in ["max_tokens", "MAX_TOKENS", "maxtokens", "max_output_tokens", "length"] {
            assert!(is_output_finish_reason(reason));
        }
        for reason in ["stop", "end_turn", "content_filter", "tool_calls", "unknown"] {
            assert!(!is_output_finish_reason(reason));
        }
    }

    #[test]
    fn reduce_fan_in_shrinks_monotonically_and_stops_at_two_children() {
        assert_eq!(shrink_reduce_fan_in(8, 6, 25), Some(4));
        assert_eq!(shrink_reduce_fan_in(4, 4, 25), Some(3));
        assert_eq!(shrink_reduce_fan_in(3, 3, 25), Some(2));
        assert_eq!(shrink_reduce_fan_in(2, 2, 25), None);
        assert_eq!(shrink_reduce_fan_in(8, 6, 0), None);
        assert_eq!(shrink_reduce_fan_in(2, 6, 25), None);
    }

    #[test]
    fn escalates_output_budget_monotonically_and_respects_cap() {
        assert_eq!(escalate_output_budget(128, 1_024, 2), Some(256));
        assert_eq!(escalate_output_budget(768, 1_024, 2), Some(1_024));
        assert_eq!(escalate_output_budget(1_024, 1_024, 2), None);
        assert_eq!(escalate_output_budget(1_100, 1_024, 2), None);
        assert_eq!(escalate_output_budget(128, 1_024, 1), None);
        assert_eq!(escalate_output_budget(u32::MAX - 10, u32::MAX, 4), Some(u32::MAX));
    }

    #[test]
    fn output_retry_cap_never_exceeds_remaining_shared_context()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut profile = ProviderProfile::new(
            "test-profile".to_owned(),
            crate::ProviderKind::Ollama,
            "test-model".to_owned(),
        );
        profile.max_context_tokens = Some(8_192);
        profile.max_input_tokens = Some(8_192);
        profile.max_supported_output_tokens = Some(2_048);

        let request = StructuredRequest {
            model: "test-model".to_owned(),
            prompt_version: "test-v1".to_owned(),
            system_prompt: "Be precise.".to_owned(),
            user_prompt: "Analyse this material.".repeat(80),
            response_schema: serde_json::json!({"type": "object"}),
            temperature: 0.0,
            max_output_tokens: 128,
        };
        let (_, accounting, _) = BudgetEngine::safe_structured_request(&profile, &request)?;
        let stage_output_cap = profile.token_budgets()?.single_shot_output_retry_cap;
        assert!(stage_output_cap > request.max_output_tokens);
        let cap = output_retry_cap_for_request(&profile, &request, stage_output_cap)?;
        let safe_context = (u64::from(profile.max_context_tokens.ok_or("context")?)
            * u64::from(profile.model_contract.context_utilization_percent)
            / 100)
            .saturating_sub(u64::from(profile.model_contract.context_safety_reserve_tokens));
        let remaining =
            u32::try_from(safe_context.saturating_sub(accounting.upper_bound_total_tokens))
                .unwrap_or(u32::MAX);

        assert!(cap >= request.max_output_tokens);
        assert!(cap <= remaining);
        assert!(cap <= profile.max_supported_output_tokens.ok_or("output capacity")?);
        Ok(())
    }

    #[test]
    fn output_truncation_creates_a_new_persisted_attempt_and_reuses_the_operation()
    -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let vault = Vault::initialize(directory.path().join("vault"), "UTC")?;
        let mut profile = ProviderProfile::new(
            "test-profile".to_owned(),
            crate::ProviderKind::Ollama,
            "test-model".to_owned(),
        );
        profile.max_context_tokens = Some(16_384);
        profile.max_input_tokens = Some(16_384);
        profile.max_supported_output_tokens = Some(4_096);
        profile.structured_output_mode = crate::ProviderStructuredOutputMode::JsonObject;
        profile.model_contract.output_estimation.single_shot_output_percent = 10;
        profile.model_contract.output_estimation.output_escalation_multiplier = 2;
        profile.validate()?;
        let budgets = profile.token_budgets()?;
        let initial_budget = budgets.single_shot_output_tokens;
        assert!(budgets.single_shot_output_retry_cap > initial_budget);

        let provider = TruncatesOnceProvider { requested_output_tokens: Mutex::new(Vec::new()) };
        let strategy = EscalationTestStrategy { capability: AiCapability::TextGeneration };
        let input = serde_json::json!({"source": "test"});
        let operation_id = Uuid::now_v7().to_string();
        let engine = AiExecutionEngine::new(ProviderRuntimeManager::new());
        let (result, report) = engine.execute(AiExecutionRequest {
            vault: &vault,
            operation_id: Some(&operation_id),
            profile: &profile,
            provider: &provider,
            strategy: &strategy,
            input: &input,
            events: &crate::NoopAiEventSink,
            cancellation: None,
            run: AiRunOptions::default(),
        })?;

        assert_eq!(result["ok"].as_bool(), Some(true));
        assert_eq!(report.mode, AiExecutionMode::OneShot);
        let requested = provider
            .requested_output_tokens
            .lock()
            .map_err(|_| std::io::Error::other("test mutex poisoned"))?
            .clone();
        assert_eq!(requested.len(), 2);
        assert_eq!(requested[0], initial_budget);
        assert!(requested[1] > requested[0]);

        let store = AiOperationStore::open(&vault);
        let records = store.list()?;
        assert_eq!(records.len(), 1);
        let record = records
            .first()
            .ok_or_else(|| std::io::Error::other("opération d'exécution absente"))?;
        assert_eq!(record.state, crate::AiOperationState::Completed);
        assert_eq!(record.attempts.len(), 2);
        assert!(record.attempts[0].error.is_some());
        assert!(record.attempts[1].error.is_none());

        let inspection = store.inspect(&record.operation_id)?;
        assert_eq!(inspection.intermediate_results.len(), 2);
        let mut persisted_budgets = Vec::new();
        for artifact in &inspection.intermediate_results {
            let value = artifact.value["max_output_tokens"]
                .as_u64()
                .ok_or_else(|| std::io::Error::other("max_output_tokens absent de request.json"))?;
            persisted_budgets.push(u32::try_from(value)?);
        }
        persisted_budgets.sort_unstable();
        assert_eq!(persisted_budgets, requested);
        Ok(())
    }

    #[test]
    fn structured_truncation_persists_the_raw_response_and_reported_usage_before_retry()
    -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let vault = Vault::initialize(directory.path().join("vault"), "UTC")?;
        let mut profile = ProviderProfile::new(
            "test-profile".to_owned(),
            crate::ProviderKind::Ollama,
            "test-model".to_owned(),
        );
        profile.max_context_tokens = Some(16_384);
        profile.max_input_tokens = Some(16_384);
        profile.max_supported_output_tokens = Some(4_096);
        profile.structured_output_mode = crate::ProviderStructuredOutputMode::JsonObject;
        profile.model_contract.output_estimation.single_shot_output_percent = 10;
        profile.model_contract.output_estimation.output_escalation_multiplier = 2;
        profile.validate()?;

        let usage_store = Arc::new(AiUsageStore::open(directory.path().join("usage.sqlite"))?);
        let provider = StructuredFinishReasonTruncatesOnceProvider {
            requested_output_tokens: Mutex::new(Vec::new()),
        };
        let strategy = EscalationTestStrategy { capability: AiCapability::TextGeneration };
        let input = serde_json::json!({"source": "test"});
        let operation_id = Uuid::now_v7().to_string();
        let engine = AiExecutionEngine::new(ProviderRuntimeManager::new())
            .with_usage_store(Arc::clone(&usage_store));
        let (result, report) = engine.execute(AiExecutionRequest {
            vault: &vault,
            operation_id: Some(&operation_id),
            profile: &profile,
            provider: &provider,
            strategy: &strategy,
            input: &input,
            events: &crate::NoopAiEventSink,
            cancellation: None,
            run: AiRunOptions::default(),
        })?;

        assert_eq!(result["ok"].as_bool(), Some(true));
        assert_eq!(report.mode, AiExecutionMode::OneShot);
        let records = AiOperationStore::open(&vault).list()?;
        assert_eq!(records.len(), 1);
        let record = records
            .into_iter()
            .find(|record| record.run_id.as_deref() == Some(operation_id.as_str()))
            .ok_or_else(|| std::io::Error::other("appel IA absent pour le run demandé"))?;
        assert_eq!(record.operation_type, "output_escalation_test:one_shot");
        assert_eq!(record.attempts.len(), 2);
        let truncated_attempt = record
            .attempts
            .first()
            .ok_or_else(|| std::io::Error::other("première tentative absente"))?;
        assert!(truncated_attempt.error.is_some());
        let raw_path = truncated_attempt.raw_response_path.as_deref().ok_or_else(|| {
            std::io::Error::other("la réponse tronquée brute n'a pas été indexée")
        })?;
        let raw_path = vault.root().join(raw_path);
        let persisted: StructuredResponse = serde_json::from_slice(&std::fs::read(raw_path)?)?;
        assert_eq!(persisted.finish_reason.as_deref(), Some("length"));
        assert_eq!(persisted.output_text, r#"{"partial":"#);
        assert_eq!(persisted.raw_response.as_deref(), Some(r#"{"candidate":"truncated"}"#));
        let usage = persisted
            .usage
            .ok_or_else(|| std::io::Error::other("usage de réponse tronquée absent"))?;
        assert_eq!(usage.input_tokens, Some(11));
        assert_eq!(usage.output_tokens, Some(128));
        assert_eq!(usage.total_tokens, Some(139));

        let summary = usage_store.summary_since(
            chrono::Utc::now() - chrono::Duration::minutes(1),
            Some("test-profile"),
            Some("text_generation"),
        )?;
        assert_eq!(summary.request_count, 2);
        assert_eq!(summary.failed_count, 1);
        assert_eq!(summary.succeeded_count, 1);
        assert_eq!(summary.reported_input_tokens, 24);
        assert_eq!(summary.reported_output_tokens, 145);
        assert_eq!(summary.reported_total_tokens, 169);
        Ok(())
    }

    struct AdaptiveReduceProvider {
        observed_reduce_group_sizes: Mutex<Vec<usize>>,
    }

    impl LlmProvider for AdaptiveReduceProvider {
        fn id(&self) -> &'static str {
            "adaptive-test-provider"
        }

        fn capabilities(&self) -> ProviderCapabilities {
            ProviderCapabilities {
                structured_json: true,
                json_schema: false,
                streaming: false,
                max_context_tokens: Some(400_000),
            }
        }

        fn generate_structured(
            &self,
            request: &StructuredRequest,
        ) -> Result<StructuredResponse, LlmError> {
            let output_text = match request.prompt_version.as_str() {
                "map-v1" => r#"{"mapped":true}"#.to_owned(),
                "reduce-v1" => {
                    let payload: Value = serde_json::from_str(&request.user_prompt)
                        .map_err(|error| LlmError::InvalidRequest(error.to_string()))?;
                    let children = payload["children"].as_array().map_or(0, Vec::len);
                    self.observed_reduce_group_sizes
                        .lock()
                        .map_err(|_| LlmError::Provider("test mutex poisoned".to_owned()))?
                        .push(children);
                    if children > 4 {
                        return Err(LlmError::InvalidResponse(
                            "réponse tronquée par le fournisseur (finish reason `MAX_TOKENS`)"
                                .to_owned(),
                        ));
                    }
                    format!(r#"{{"reduced":true,"children":{children}}}"#)
                }
                other => {
                    return Err(LlmError::InvalidRequest(format!(
                        "prompt de test inattendu : {other}"
                    )));
                }
            };
            Ok(StructuredResponse {
                provider_id: self.id().to_owned(),
                provider_profile_id: Some("adaptive-reduce-profile".to_owned()),
                model: request.model.clone(),
                output_text,
                raw_response: Some(r#"{"result":"ok"}"#.to_owned()),
                usage: None,
                finish_reason: Some("stop".to_owned()),
            })
        }

        fn manages_retry_policy(&self) -> bool {
            true
        }
    }

    struct AdaptiveReduceStrategy;

    impl AiOperationStrategy for AdaptiveReduceStrategy {
        fn operation_type(&self) -> &'static str {
            "adaptive_reduce_test"
        }

        fn capability(&self) -> AiCapability {
            AiCapability::TextGeneration
        }

        fn semantic_version(&self) -> &'static str {
            "adaptive-reduce-v1"
        }

        fn build_one_shot(&self, _input: &Value) -> Result<AiPromptTemplate, AiError> {
            Ok(AiPromptTemplate {
                prompt_version: "one-shot-v1".to_owned(),
                system_prompt: "Return a concise JSON result.".to_owned(),
                user_prompt: "source ".repeat(100_000),
                response_schema: serde_json::json!({"type": "object"}),
                output_estimation_input: None,
                temperature: 0.0,
            })
        }

        fn map_items(&self, _input: &Value) -> Result<Vec<AiWorkItem>, AiError> {
            Ok((0..6)
                .map(|index| AiWorkItem {
                    id: format!("item-{index:02}"),
                    payload: serde_json::json!({"content": "x".repeat(20_000)}),
                    provenance: Value::Null,
                })
                .collect())
        }

        fn build_map(&self, items: &[AiWorkItem]) -> Result<AiPromptTemplate, AiError> {
            Ok(AiPromptTemplate {
                prompt_version: "map-v1".to_owned(),
                system_prompt: "Map the supplied items.".to_owned(),
                user_prompt: serde_json::to_string(items)
                    .map_err(|error| AiError::Strategy(error.to_string()))?,
                response_schema: serde_json::json!({"type": "object"}),
                output_estimation_input: None,
                temperature: 0.0,
            })
        }

        fn build_reduce(&self, children: &[AiStageResult]) -> Result<AiPromptTemplate, AiError> {
            Ok(AiPromptTemplate {
                prompt_version: "reduce-v1".to_owned(),
                system_prompt: "Reduce the supplied children.".to_owned(),
                user_prompt: serde_json::json!({"children": children}).to_string(),
                response_schema: serde_json::json!({"type": "object"}),
                output_estimation_input: None,
                temperature: 0.0,
            })
        }

        fn finalize(&self, root: AiStageResult) -> Result<Value, AiError> {
            Ok(root.value)
        }
    }

    #[test]
    fn reduce_replans_groups_after_output_escalation_is_exhausted()
    -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let vault = Vault::initialize(directory.path().join("vault"), "UTC")?;
        let mut profile = ProviderProfile::new(
            "adaptive-reduce-profile".to_owned(),
            crate::ProviderKind::Ollama,
            "test-model".to_owned(),
        );
        profile.max_context_tokens = Some(400_000);
        profile.max_input_tokens = Some(400_000);
        profile.max_supported_output_tokens = Some(65_536);
        profile.structured_output_mode = crate::ProviderStructuredOutputMode::JsonObject;
        profile.model_contract.output_estimation.expected_output_percent_of_input = 5;
        profile.model_contract.output_estimation.output_escalation_multiplier = 2;
        profile.model_contract.output_estimation.reduce_group_shrink_percent = 25;
        profile.validate()?;
        let budgets = profile.token_budgets()?;
        assert!(budgets.reduce_max_children >= 6);

        let provider =
            AdaptiveReduceProvider { observed_reduce_group_sizes: Mutex::new(Vec::new()) };
        let strategy = AdaptiveReduceStrategy;
        let input = serde_json::json!({"source": "large"});
        let operation_id = Uuid::now_v7().to_string();
        let engine = AiExecutionEngine::new(ProviderRuntimeManager::new());
        // Le plan à blanc annonce les mêmes décisions que l'exécution, sans appel.
        let plan = engine.plan(&profile, &strategy, &input)?;
        assert_eq!(plan.mode, AiExecutionMode::MapReduce);
        assert_eq!(plan.map_units.len(), 6);
        assert!(plan.map_units.iter().all(|unit| unit.request.fits()));
        assert!(!plan.one_shot.fits());
        let planned_reduce = plan.reduce.ok_or("plan Reduce attendu")?;
        assert_eq!(planned_reduce.minimum_levels, 1);
        assert!(
            provider
                .observed_reduce_group_sizes
                .lock()
                .map_err(|_| std::io::Error::other("test mutex poisoned"))?
                .is_empty()
        );
        let events = CollectingEventSink::default();
        let (result, report) = engine.execute(AiExecutionRequest {
            vault: &vault,
            operation_id: Some(&operation_id),
            profile: &profile,
            provider: &provider,
            strategy: &strategy,
            input: &input,
            events: &events,
            cancellation: None,
            run: AiRunOptions::default(),
        })?;

        assert_eq!(report.mode, AiExecutionMode::MapReduce);
        assert_eq!(report.map_units, 6);
        let executed_units = AiCheckpointStore::open(&vault)
            .list(&operation_id)?
            .into_iter()
            .filter(|checkpoint| checkpoint.stage == "map")
            .map(|checkpoint| checkpoint.checkpoint_key)
            .collect::<std::collections::BTreeSet<_>>();
        let planned_units = plan
            .map_units
            .iter()
            .map(|unit| unit.unit_id.clone())
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(executed_units, planned_units, "le plan doit annoncer les unités exécutées");
        assert_eq!(result["reduced"].as_bool(), Some(true));
        assert_eq!(result["children"].as_u64(), Some(2));

        let observed = provider
            .observed_reduce_group_sizes
            .lock()
            .map_err(|_| std::io::Error::other("test mutex poisoned"))?
            .clone();
        assert!(observed.contains(&6));
        assert!(observed.contains(&4));
        assert!(observed.contains(&2));
        assert!(observed.iter().all(|size| *size <= 6));

        let emitted =
            events.0.lock().map_err(|_| std::io::Error::other("test event mutex poisoned"))?;
        assert!(emitted.iter().any(|event| {
            event.kind == AiEventKind::Progress
                && event
                    .message
                    .as_deref()
                    .is_some_and(|message| message.starts_with("reduce_group_shrunk:"))
        }));
        assert!(emitted.iter().any(|event| event.kind == AiEventKind::OperationCompleted));
        assert!(!emitted.iter().any(|event| event.kind == AiEventKind::OperationFailed));
        Ok(())
    }

    struct MapFailsOnceProvider {
        map_calls: Mutex<u32>,
        reduce_calls: Mutex<u32>,
        failure_used: Mutex<bool>,
    }

    impl LlmProvider for MapFailsOnceProvider {
        fn id(&self) -> &'static str {
            "map-resume-test-provider"
        }

        fn capabilities(&self) -> ProviderCapabilities {
            ProviderCapabilities {
                structured_json: true,
                json_schema: false,
                streaming: false,
                max_context_tokens: Some(16_384),
            }
        }

        fn generate_structured(
            &self,
            request: &StructuredRequest,
        ) -> Result<StructuredResponse, LlmError> {
            let output_text = match request.prompt_version.as_str() {
                "map-v1" => {
                    *self
                        .map_calls
                        .lock()
                        .map_err(|_| LlmError::Provider("test mutex poisoned".to_owned()))? += 1;
                    let should_fail =
                        {
                            let map_calls = *self.map_calls.lock().map_err(|_| {
                                LlmError::Provider("test mutex poisoned".to_owned())
                            })?;
                            let mut failure_used = self.failure_used.lock().map_err(|_| {
                                LlmError::Provider("test mutex poisoned".to_owned())
                            })?;
                            if map_calls == 2 && !*failure_used {
                                *failure_used = true;
                                true
                            } else {
                                false
                            }
                        };
                    if should_fail {
                        return Err(LlmError::Transport("simulated map interruption".to_owned()));
                    }
                    r#"{"mapped":true}"#.to_owned()
                }
                "reduce-v1" => {
                    *self
                        .reduce_calls
                        .lock()
                        .map_err(|_| LlmError::Provider("test mutex poisoned".to_owned()))? += 1;
                    r#"{"reduced":true}"#.to_owned()
                }
                other => {
                    return Err(LlmError::InvalidRequest(format!("prompt inattendu : {other}")));
                }
            };
            Ok(StructuredResponse {
                provider_id: self.id().to_owned(),
                provider_profile_id: Some("map-resume-profile".to_owned()),
                model: request.model.clone(),
                output_text,
                raw_response: Some(r#"{"result":"ok"}"#.to_owned()),
                usage: None,
                finish_reason: Some("stop".to_owned()),
            })
        }

        fn manages_retry_policy(&self) -> bool {
            true
        }
    }

    struct MapResumeStrategy;

    impl AiOperationStrategy for MapResumeStrategy {
        fn operation_type(&self) -> &'static str {
            "map_resume_failure_test"
        }
        fn capability(&self) -> AiCapability {
            AiCapability::TextGeneration
        }
        fn semantic_version(&self) -> &'static str {
            "map-resume-v1"
        }

        fn build_one_shot(&self, _input: &Value) -> Result<AiPromptTemplate, AiError> {
            Ok(AiPromptTemplate {
                prompt_version: "one-shot-v1".to_owned(),
                system_prompt: "Return a concise JSON result.".to_owned(),
                user_prompt: "source ".repeat(20_000),
                response_schema: serde_json::json!({"type": "object"}),
                output_estimation_input: None,
                temperature: 0.0,
            })
        }

        fn map_items(&self, _input: &Value) -> Result<Vec<AiWorkItem>, AiError> {
            Ok((0..3)
                .map(|index| AiWorkItem {
                    id: format!("source-{index:02}"),
                    payload: serde_json::json!({"content": "x".repeat(7_000)}),
                    provenance: Value::Null,
                })
                .collect())
        }

        fn build_map(&self, items: &[AiWorkItem]) -> Result<AiPromptTemplate, AiError> {
            Ok(AiPromptTemplate {
                prompt_version: "map-v1".to_owned(),
                system_prompt: "Map these source items.".to_owned(),
                user_prompt: serde_json::to_string(items)
                    .map_err(|error| AiError::Strategy(error.to_string()))?,
                response_schema: serde_json::json!({"type": "object"}),
                output_estimation_input: None,
                temperature: 0.0,
            })
        }

        fn build_reduce(&self, children: &[AiStageResult]) -> Result<AiPromptTemplate, AiError> {
            Ok(AiPromptTemplate {
                prompt_version: "reduce-v1".to_owned(),
                system_prompt: "Reduce these mapped results.".to_owned(),
                user_prompt: serde_json::to_string(children)
                    .map_err(|error| AiError::Strategy(error.to_string()))?,
                response_schema: serde_json::json!({"type": "object"}),
                output_estimation_input: None,
                temperature: 0.0,
            })
        }

        fn finalize(&self, root: AiStageResult) -> Result<Value, AiError> {
            Ok(root.value)
        }
    }

    #[test]
    fn resume_reuses_successful_map_checkpoints_after_a_later_map_failure()
    -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let vault = Vault::initialize(directory.path().join("vault"), "UTC")?;
        let mut profile = ProviderProfile::new(
            "map-resume-profile".to_owned(),
            crate::ProviderKind::Ollama,
            "test-model".to_owned(),
        );
        profile.max_context_tokens = Some(16_384);
        profile.max_input_tokens = Some(4_096);
        profile.max_supported_output_tokens = Some(4_096);
        profile.structured_output_mode = crate::ProviderStructuredOutputMode::JsonObject;
        profile.token_budget_ratios.map_input_context_divisor = 1;
        profile.token_budget_ratios.map_output_capacity_divisor = 4;
        profile.model_contract.output_estimation.expected_output_percent_of_input = 15;
        profile.validate()?;
        let strategy = MapResumeStrategy;
        let input = serde_json::json!({"source": "large"});
        let engine = AiExecutionEngine::new(ProviderRuntimeManager::new());
        let batches = engine.pack_map_items(
            &profile,
            &strategy,
            &strategy.map_items(&input)?,
            profile.token_budgets()?.map_input_tokens,
            profile.token_budgets()?.map_output_tokens,
        )?;
        assert_eq!(batches.len(), 3, "chaque lot doit être une unité Map indépendante");

        let provider = MapFailsOnceProvider {
            map_calls: Mutex::new(0),
            reduce_calls: Mutex::new(0),
            failure_used: Mutex::new(false),
        };
        let operation_id = Uuid::now_v7().to_string();
        let first_events = CollectingEventSink::default();
        let first = engine.execute(AiExecutionRequest {
            vault: &vault,
            operation_id: Some(&operation_id),
            profile: &profile,
            provider: &provider,
            strategy: &strategy,
            input: &input,
            events: &first_events,
            cancellation: None,
            run: AiRunOptions::default(),
        });
        assert!(matches!(first, Err(AiError::Provider(LlmError::Transport(_)))));
        assert_eq!(
            *provider.map_calls.lock().map_err(|_| std::io::Error::other("test mutex poisoned"))?,
            2
        );
        {
            let emitted = first_events
                .0
                .lock()
                .map_err(|_| std::io::Error::other("test event mutex poisoned"))?;
            assert_eq!(
                emitted.iter().filter(|event| event.kind == AiEventKind::OperationFailed).count(),
                1
            );
            assert!(!emitted.iter().any(|event| event.kind == AiEventKind::OperationCompleted));
        }

        let retry_events = CollectingEventSink::default();
        let (result, report) = engine.execute(AiExecutionRequest {
            vault: &vault,
            operation_id: Some(&operation_id),
            profile: &profile,
            provider: &provider,
            strategy: &strategy,
            input: &input,
            events: &retry_events,
            cancellation: None,
            run: AiRunOptions::default(),
        })?;
        assert_eq!(report.mode, AiExecutionMode::MapReduce);
        assert_eq!(report.map_units, 3);
        assert_eq!(report.reused_checkpoints, 1);
        assert_eq!(result["reduced"].as_bool(), Some(true));
        assert_eq!(
            *provider.map_calls.lock().map_err(|_| std::io::Error::other("test mutex poisoned"))?,
            4
        );
        assert!(
            *provider
                .reduce_calls
                .lock()
                .map_err(|_| std::io::Error::other("test mutex poisoned"))?
                >= 1
        );
        {
            let emitted = retry_events
                .0
                .lock()
                .map_err(|_| std::io::Error::other("test event mutex poisoned"))?;
            assert!(emitted.iter().any(|event| event.kind == AiEventKind::CheckpointReused));
            assert!(emitted.iter().any(|event| event.kind == AiEventKind::OperationCompleted));
            assert!(!emitted.iter().any(|event| event.kind == AiEventKind::OperationFailed));
        }
        Ok(())
    }

    struct CountingSuccessProvider(Mutex<u32>);

    impl LlmProvider for CountingSuccessProvider {
        fn id(&self) -> &'static str {
            "finalize-retry-provider"
        }
        fn capabilities(&self) -> ProviderCapabilities {
            ProviderCapabilities {
                structured_json: true,
                json_schema: false,
                streaming: false,
                max_context_tokens: Some(16_384),
            }
        }
        fn generate_structured(
            &self,
            request: &StructuredRequest,
        ) -> Result<StructuredResponse, LlmError> {
            *self.0.lock().map_err(|_| LlmError::Provider("test mutex poisoned".to_owned()))? += 1;
            Ok(StructuredResponse {
                provider_id: self.id().to_owned(),
                provider_profile_id: Some("finalize-retry-profile".to_owned()),
                model: request.model.clone(),
                output_text: r#"{"final":true}"#.to_owned(),
                raw_response: Some(r#"{"result":"ok"}"#.to_owned()),
                usage: None,
                finish_reason: Some("stop".to_owned()),
            })
        }
        fn manages_retry_policy(&self) -> bool {
            true
        }
    }

    struct FinalizeFailsOnceStrategy(Mutex<bool>);

    impl AiOperationStrategy for FinalizeFailsOnceStrategy {
        fn operation_type(&self) -> &'static str {
            "finalize_retry_test"
        }
        fn capability(&self) -> AiCapability {
            AiCapability::TextGeneration
        }
        fn semantic_version(&self) -> &'static str {
            "finalize-retry-v1"
        }
        fn build_one_shot(&self, _input: &Value) -> Result<AiPromptTemplate, AiError> {
            Ok(AiPromptTemplate {
                prompt_version: "finalize-retry-v1".to_owned(),
                system_prompt: "Return a JSON object.".to_owned(),
                user_prompt: "Return final true.".to_owned(),
                response_schema: serde_json::json!({"type": "object"}),
                output_estimation_input: None,
                temperature: 0.0,
            })
        }
        fn map_items(&self, _input: &Value) -> Result<Vec<AiWorkItem>, AiError> {
            Ok(Vec::new())
        }
        fn build_map(&self, _items: &[AiWorkItem]) -> Result<AiPromptTemplate, AiError> {
            self.build_one_shot(&Value::Null)
        }
        fn build_reduce(&self, _children: &[AiStageResult]) -> Result<AiPromptTemplate, AiError> {
            self.build_one_shot(&Value::Null)
        }
        fn finalize(&self, root: AiStageResult) -> Result<Value, AiError> {
            let mut failed =
                self.0.lock().map_err(|_| AiError::Strategy("test mutex poisoned".to_owned()))?;
            if !*failed {
                *failed = true;
                return Err(AiError::Strategy("synthetic finalization failure".to_owned()));
            }
            Ok(root.value)
        }
    }

    #[test]
    fn finalization_failure_emits_one_terminal_event_and_retry_reuses_the_provider_checkpoint()
    -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let vault = Vault::initialize(directory.path().join("vault"), "UTC")?;
        let mut profile = ProviderProfile::new(
            "finalize-retry-profile".to_owned(),
            crate::ProviderKind::Ollama,
            "test-model".to_owned(),
        );
        profile.max_context_tokens = Some(16_384);
        profile.max_input_tokens = Some(16_384);
        profile.max_supported_output_tokens = Some(4_096);
        profile.structured_output_mode = crate::ProviderStructuredOutputMode::JsonObject;
        profile.validate()?;
        let provider = CountingSuccessProvider(Mutex::new(0));
        let strategy = FinalizeFailsOnceStrategy(Mutex::new(false));
        let input = serde_json::json!({"source": "small"});
        let operation_id = Uuid::now_v7().to_string();
        let engine = AiExecutionEngine::new(ProviderRuntimeManager::new());
        let first_events = CollectingEventSink::default();
        let first = engine.execute(AiExecutionRequest {
            vault: &vault,
            operation_id: Some(&operation_id),
            profile: &profile,
            provider: &provider,
            strategy: &strategy,
            input: &input,
            events: &first_events,
            cancellation: None,
            run: AiRunOptions::default(),
        });
        assert!(matches!(first, Err(AiError::Strategy(_))));
        assert_eq!(
            *provider.0.lock().map_err(|_| std::io::Error::other("test mutex poisoned"))?,
            1
        );
        {
            let emitted = first_events
                .0
                .lock()
                .map_err(|_| std::io::Error::other("test event mutex poisoned"))?;
            assert_eq!(
                emitted.iter().filter(|event| event.kind == AiEventKind::OperationFailed).count(),
                1
            );
        }

        let retry_events = CollectingEventSink::default();
        let (result, report) = engine.execute(AiExecutionRequest {
            vault: &vault,
            operation_id: Some(&operation_id),
            profile: &profile,
            provider: &provider,
            strategy: &strategy,
            input: &input,
            events: &retry_events,
            cancellation: None,
            run: AiRunOptions::default(),
        })?;
        assert_eq!(result["final"].as_bool(), Some(true));
        assert_eq!(report.mode, AiExecutionMode::OneShot);
        assert_eq!(report.reused_checkpoints, 1);
        assert_eq!(
            *provider.0.lock().map_err(|_| std::io::Error::other("test mutex poisoned"))?,
            1
        );
        {
            let emitted = retry_events
                .0
                .lock()
                .map_err(|_| std::io::Error::other("test event mutex poisoned"))?;
            assert!(emitted.iter().any(|event| event.kind == AiEventKind::CheckpointReused));
            assert!(emitted.iter().any(|event| event.kind == AiEventKind::OperationCompleted));
            assert!(!emitted.iter().any(|event| event.kind == AiEventKind::OperationFailed));
        }
        Ok(())
    }

    /// Simule l'arrêt du processus à différents points d'un appel One-Shot,
    /// puis vérifie que la reprise n'appelle le fournisseur que si aucune réponse
    /// n'a été persistée.
    #[derive(Clone, Copy, Debug)]
    enum SimulatedCrash {
        /// Résultat validé et opération terminée, checkpoint non écrit.
        AfterCompletionBeforeCheckpoint,
        /// Réponse brute indexée, aucune évaluation locale commencée.
        AfterRawResponse,
        /// Réponse brute écrite sur disque, manifeste non mis à jour.
        AfterRawFileBeforeManifest,
        /// Évaluation locale interrompue pendant la validation.
        DuringValidation,
        /// Appel fournisseur en cours, aucune réponse persistée.
        DuringProviderCall,
    }

    /// Réécrit le manifeste d'un appel enfant comme si le processus s'était
    /// arrêté au point simulé (le checkpoint de l'unité doit déjà être effacé).
    fn simulate_crash_in_call(
        call_dir: &std::path::Path,
        crash: SimulatedCrash,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let manifest_path = call_dir.join("operation.json");
        let mut manifest: Value = serde_json::from_slice(&std::fs::read(&manifest_path)?)?;
        let reset_evaluations = |manifest: &mut Value| -> Result<(), std::io::Error> {
            manifest["evaluations"] = serde_json::json!([]);
            manifest["parsed_result_path"] = Value::Null;
            manifest["validated_result_path"] = Value::Null;
            std::fs::remove_dir_all(call_dir.join("evaluations"))
        };
        let unindex_raw = |manifest: &mut Value| {
            manifest["raw_response_path"] = Value::Null;
            if let Some(attempt) = manifest["attempts"].as_array_mut().and_then(|a| a.last_mut()) {
                attempt["raw_response_path"] = Value::Null;
                attempt["completed_at"] = Value::Null;
            }
        };
        match crash {
            SimulatedCrash::AfterCompletionBeforeCheckpoint => {}
            SimulatedCrash::AfterRawResponse => {
                reset_evaluations(&mut manifest)?;
                manifest["state"] = serde_json::json!("generated");
            }
            SimulatedCrash::AfterRawFileBeforeManifest => {
                reset_evaluations(&mut manifest)?;
                unindex_raw(&mut manifest);
                manifest["state"] = serde_json::json!("generating");
            }
            SimulatedCrash::DuringValidation => {
                manifest["validated_result_path"] = Value::Null;
                if let Some(evaluation) =
                    manifest["evaluations"].as_array_mut().and_then(|e| e.last_mut())
                {
                    evaluation["validated_result_path"] = Value::Null;
                    evaluation["completed_at"] = Value::Null;
                }
                manifest["state"] = serde_json::json!("validating");
            }
            SimulatedCrash::DuringProviderCall => {
                reset_evaluations(&mut manifest)?;
                unindex_raw(&mut manifest);
                std::fs::remove_file(call_dir.join("attempt-1").join("raw-response.json"))?;
                manifest["state"] = serde_json::json!("generating");
            }
        }
        std::fs::write(&manifest_path, serde_json::to_vec_pretty(&manifest)?)?;
        Ok(())
    }

    /// Un crash survient pendant l'exécution : le manifeste d'opération reste
    /// « en cours » et aucun résultat final n'a été écrit.
    fn simulate_interrupted_run(
        vault: &Vault,
        operation_id: &str,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let run_dir = vault.root().join("ai").join("runs").join(operation_id);
        let run_path = run_dir.join("run.json");
        let mut run: Value = serde_json::from_slice(&std::fs::read(&run_path)?)?;
        run["state"] = serde_json::json!("running");
        run["report"] = Value::Null;
        std::fs::write(&run_path, serde_json::to_vec_pretty(&run)?)?;
        std::fs::remove_file(run_dir.join("result.json"))?;
        Ok(())
    }

    fn run_crash_resume_scenario(crash: SimulatedCrash) -> Result<u32, Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let vault = Vault::initialize(directory.path().join("vault"), "UTC")?;
        let mut profile = ProviderProfile::new(
            "finalize-retry-profile".to_owned(),
            crate::ProviderKind::Ollama,
            "test-model".to_owned(),
        );
        profile.max_context_tokens = Some(16_384);
        profile.max_input_tokens = Some(16_384);
        profile.max_supported_output_tokens = Some(4_096);
        profile.structured_output_mode = crate::ProviderStructuredOutputMode::JsonObject;
        profile.validate()?;
        let provider = CountingSuccessProvider(Mutex::new(0));
        let strategy = FinalizeFailsOnceStrategy(Mutex::new(true));
        let input = serde_json::json!({"source": "small"});
        let operation_id = Uuid::now_v7().to_string();
        let engine = AiExecutionEngine::new(ProviderRuntimeManager::new());
        engine.execute(AiExecutionRequest {
            vault: &vault,
            operation_id: Some(&operation_id),
            profile: &profile,
            provider: &provider,
            strategy: &strategy,
            input: &input,
            events: &crate::NoopAiEventSink,
            cancellation: None,
            run: AiRunOptions::default(),
        })?;

        // Effacer le checkpoint puis réécrire le manifeste comme si le processus
        // s'était arrêté au point simulé.
        std::fs::remove_dir_all(vault.root().join("ai").join("checkpoints").join(&operation_id))?;
        let store = AiOperationStore::open(&vault);
        let call = store
            .list()?
            .into_iter()
            .find(|record| record.run_id.as_deref() == Some(operation_id.as_str()))
            .ok_or("appel enfant introuvable")?;
        let call_dir = vault.root().join("operations").join(&call.operation_id);
        simulate_crash_in_call(&call_dir, crash)?;
        simulate_interrupted_run(&vault, &operation_id)?;

        let events = CollectingEventSink::default();
        let (result, _) = engine.execute(AiExecutionRequest {
            vault: &vault,
            operation_id: Some(&operation_id),
            profile: &profile,
            provider: &provider,
            strategy: &strategy,
            input: &input,
            events: &events,
            cancellation: None,
            run: AiRunOptions::default(),
        })?;
        assert_eq!(result["final"].as_bool(), Some(true), "{crash:?}");
        let reopened = AiOperationStore::open(&vault).inspect(&call.operation_id)?;
        assert_eq!(reopened.record.state, AiOperationState::Completed, "{crash:?}");
        assert!(
            vault.root().join("ai").join("checkpoints").join(&operation_id).is_dir(),
            "{crash:?} : le checkpoint doit être reconstruit"
        );
        // Une troisième exécution sert le résultat de l'opération terminée.
        let calls_after_resume = *provider.0.lock().map_err(|_| std::io::Error::other("mutex"))?;
        let (_, report) = engine.execute(AiExecutionRequest {
            vault: &vault,
            operation_id: Some(&operation_id),
            profile: &profile,
            provider: &provider,
            strategy: &strategy,
            input: &input,
            events: &crate::NoopAiEventSink,
            cancellation: None,
            run: AiRunOptions::default(),
        })?;
        assert!(report.reused_result, "{crash:?}");
        assert_eq!(
            *provider.0.lock().map_err(|_| std::io::Error::other("mutex"))?,
            calls_after_resume
        );
        Ok(calls_after_resume)
    }

    #[test]
    fn resume_after_crash_reuses_persisted_work_without_calling_the_provider()
    -> Result<(), Box<dyn std::error::Error>> {
        for crash in [
            SimulatedCrash::AfterCompletionBeforeCheckpoint,
            SimulatedCrash::AfterRawResponse,
            SimulatedCrash::AfterRawFileBeforeManifest,
            SimulatedCrash::DuringValidation,
        ] {
            assert_eq!(
                run_crash_resume_scenario(crash)?,
                1,
                "{crash:?} : aucun nouvel appel fournisseur attendu"
            );
        }
        Ok(())
    }

    #[test]
    fn resume_after_crash_without_persisted_response_calls_the_provider_once_more()
    -> Result<(), Box<dyn std::error::Error>> {
        assert_eq!(run_crash_resume_scenario(SimulatedCrash::DuringProviderCall)?, 2);
        Ok(())
    }

    struct FixedOutputProvider {
        output_text: String,
        calls: Mutex<u32>,
    }

    impl LlmProvider for FixedOutputProvider {
        fn id(&self) -> &'static str {
            "execution-failure-test-provider"
        }

        fn capabilities(&self) -> ProviderCapabilities {
            ProviderCapabilities {
                structured_json: true,
                json_schema: false,
                streaming: false,
                max_context_tokens: Some(16_384),
            }
        }

        fn generate_structured(
            &self,
            request: &StructuredRequest,
        ) -> Result<StructuredResponse, LlmError> {
            let mut calls = self
                .calls
                .lock()
                .map_err(|_| LlmError::Provider("test mutex poisoned".to_owned()))?;
            *calls = (*calls).saturating_add(1);
            Ok(StructuredResponse {
                provider_id: self.id().to_owned(),
                provider_profile_id: Some("execution-failure-profile".to_owned()),
                model: request.model.clone(),
                output_text: self.output_text.clone(),
                raw_response: Some(r#"{"transport":"preserved"}"#.to_owned()),
                usage: Some(crate::TokenUsage {
                    input_tokens: Some(9),
                    output_tokens: Some(7),
                    total_tokens: Some(16),
                    reasoning_tokens: None,
                }),
                finish_reason: Some("stop".to_owned()),
            })
        }

        fn manages_retry_policy(&self) -> bool {
            true
        }
    }

    fn failure_test_profile() -> Result<ProviderProfile, crate::ProviderConfigError> {
        let mut profile = ProviderProfile::new(
            "execution-failure-profile".to_owned(),
            crate::ProviderKind::Ollama,
            "test-model".to_owned(),
        );
        profile.max_context_tokens = Some(16_384);
        profile.max_input_tokens = Some(16_384);
        profile.max_supported_output_tokens = Some(4_096);
        profile.structured_output_mode = crate::ProviderStructuredOutputMode::JsonObject;
        profile.validate()?;
        Ok(profile)
    }

    fn operation_for_run(
        vault: &Vault,
        operation_id: &str,
    ) -> Result<crate::AiOperationRecord, crate::AiStorageError> {
        AiOperationStore::open(vault)
            .list()?
            .into_iter()
            .find(|record| record.run_id.as_deref() == Some(operation_id))
            .ok_or_else(|| crate::AiStorageError::NotFound {
                entity: "opération IA de test",
                reference: operation_id.to_owned(),
            })
    }

    #[test]
    fn invalid_json_is_persisted_as_a_validation_failure_without_a_checkpoint()
    -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let vault = Vault::initialize(directory.path().join("vault"), "UTC")?;
        let profile = failure_test_profile()?;
        let provider = FixedOutputProvider {
            output_text: r#"{"unfinished":"#.to_owned(),
            calls: Mutex::new(0),
        };
        let strategy = EscalationTestStrategy { capability: AiCapability::TextGeneration };
        let input = serde_json::json!({"source": "invalid-json"});
        let operation_id = Uuid::now_v7().to_string();
        let engine = AiExecutionEngine::new(ProviderRuntimeManager::new());
        let events = CollectingEventSink::default();

        let result = engine.execute(AiExecutionRequest {
            vault: &vault,
            operation_id: Some(&operation_id),
            profile: &profile,
            provider: &provider,
            strategy: &strategy,
            input: &input,
            events: &events,
            cancellation: None,
            run: AiRunOptions::default(),
        });

        assert!(matches!(
            result,
            Err(AiError::Provider(LlmError::InvalidResponse(message)))
                if message.starts_with("JSON de sortie invalide :")
        ));
        assert_eq!(
            *provider.calls.lock().map_err(|_| std::io::Error::other("test mutex poisoned"))?,
            1
        );

        let record = operation_for_run(&vault, &operation_id)?;
        assert_eq!(record.state, crate::AiOperationState::ValidationFailed);
        assert_eq!(record.attempts.len(), 1);
        assert_eq!(record.evaluations.len(), 1);
        let evaluation = record
            .evaluations
            .first()
            .ok_or_else(|| std::io::Error::other("évaluation JSON invalide absente"))?;
        assert_eq!(
            evaluation.error.as_ref().map(|error| error.kind.as_str()),
            Some("invalid_json")
        );
        assert!(evaluation.parsed_result_path.is_none());
        assert!(evaluation.validated_result_path.is_none());

        let inspection = AiOperationStore::open(&vault).inspect(&record.operation_id)?;
        assert!(inspection.raw_response.is_some());
        let evaluation_inspection = inspection.evaluation_results.first().ok_or_else(|| {
            std::io::Error::other("inspection de l'évaluation JSON invalide absente")
        })?;
        assert!(evaluation_inspection.parsed_result.is_none());
        assert!(evaluation_inspection.validated_result.is_none());

        let emitted =
            events.0.lock().map_err(|_| std::io::Error::other("test event mutex poisoned"))?;
        assert_eq!(
            emitted.iter().filter(|event| event.kind == AiEventKind::OperationFailed).count(),
            1
        );
        assert!(!emitted.iter().any(|event| event.kind == AiEventKind::OperationCompleted));
        Ok(())
    }

    struct SemanticValidationFailsOnceStrategy(Mutex<bool>);

    impl AiOperationStrategy for SemanticValidationFailsOnceStrategy {
        fn operation_type(&self) -> &'static str {
            "semantic_validation_retry_test"
        }

        fn capability(&self) -> AiCapability {
            AiCapability::TextGeneration
        }

        fn semantic_version(&self) -> &'static str {
            "semantic-validation-retry-v1"
        }

        fn build_one_shot(&self, _input: &Value) -> Result<AiPromptTemplate, AiError> {
            Ok(AiPromptTemplate {
                prompt_version: "semantic-validation-retry-v1".to_owned(),
                system_prompt: "Return a JSON object.".to_owned(),
                user_prompt: "Return an object with ok=true.".to_owned(),
                response_schema: serde_json::json!({"type": "object"}),
                output_estimation_input: None,
                temperature: 0.0,
            })
        }

        fn map_items(&self, _input: &Value) -> Result<Vec<AiWorkItem>, AiError> {
            Ok(Vec::new())
        }

        fn build_map(&self, _items: &[AiWorkItem]) -> Result<AiPromptTemplate, AiError> {
            self.build_one_shot(&Value::Null)
        }

        fn build_reduce(&self, _children: &[AiStageResult]) -> Result<AiPromptTemplate, AiError> {
            self.build_one_shot(&Value::Null)
        }

        fn accept_stage_result(
            &self,
            context: &AiStageContext<'_>,
            value: Value,
        ) -> Result<Value, AiError> {
            if context.kind() != AiStageKind::OneShot
                || value.get("ok").and_then(Value::as_bool) != Some(true)
            {
                return Err(AiError::Strategy("résultat inattendu".to_owned()));
            }
            let mut failed =
                self.0.lock().map_err(|_| AiError::Strategy("test mutex poisoned".to_owned()))?;
            if !*failed {
                *failed = true;
                return Err(AiError::Strategy(
                    "validation sémantique refusée api_key=semantic-test-secret".to_owned(),
                ));
            }
            Ok(value)
        }

        fn finalize(&self, root: AiStageResult) -> Result<Value, AiError> {
            Ok(root.value)
        }
    }

    #[test]
    fn semantic_validation_failure_is_preserved_and_retry_regenerates_without_reusing_invalid_result()
    -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let vault = Vault::initialize(directory.path().join("vault"), "UTC")?;
        let profile = failure_test_profile()?;
        let provider =
            FixedOutputProvider { output_text: r#"{"ok":true}"#.to_owned(), calls: Mutex::new(0) };
        let strategy = SemanticValidationFailsOnceStrategy(Mutex::new(false));
        let input = serde_json::json!({"source": "semantic-validation"});
        let operation_id = Uuid::now_v7().to_string();
        let engine = AiExecutionEngine::new(ProviderRuntimeManager::new());
        let first_events = CollectingEventSink::default();

        let first = engine.execute(AiExecutionRequest {
            vault: &vault,
            operation_id: Some(&operation_id),
            profile: &profile,
            provider: &provider,
            strategy: &strategy,
            input: &input,
            events: &first_events,
            cancellation: None,
            run: AiRunOptions::default(),
        });
        assert!(matches!(first, Err(AiError::Strategy(_))));
        assert_eq!(
            *provider.calls.lock().map_err(|_| std::io::Error::other("test mutex poisoned"))?,
            1
        );

        let failed_record = operation_for_run(&vault, &operation_id)?;
        assert_eq!(failed_record.state, crate::AiOperationState::ValidationFailed);
        let failed_inspection =
            AiOperationStore::open(&vault).inspect(&failed_record.operation_id)?;
        let failed_evaluation = failed_inspection
            .evaluation_results
            .first()
            .ok_or_else(|| std::io::Error::other("évaluation sémantique absente"))?;
        assert_eq!(
            failed_evaluation.evaluation.error.as_ref().map(|error| error.kind.as_str()),
            Some("semantic_validation")
        );
        assert_eq!(
            failed_evaluation
                .parsed_result
                .as_ref()
                .and_then(|value| value.get("ok"))
                .and_then(Value::as_bool),
            Some(true)
        );
        assert!(failed_evaluation.validated_result.is_none());
        let stored_error = failed_evaluation
            .evaluation
            .error
            .as_ref()
            .ok_or_else(|| std::io::Error::other("erreur sémantique absente"))?;
        assert!(!stored_error.message.contains("semantic-test-secret"));

        let retry_events = CollectingEventSink::default();
        let (result, report) = engine.execute(AiExecutionRequest {
            vault: &vault,
            operation_id: Some(&operation_id),
            profile: &profile,
            provider: &provider,
            strategy: &strategy,
            input: &input,
            events: &retry_events,
            cancellation: None,
            run: AiRunOptions::default(),
        })?;
        assert_eq!(result, serde_json::json!({"ok": true}));
        assert_eq!(report.mode, AiExecutionMode::OneShot);
        assert_eq!(report.reused_checkpoints, 0);
        assert_eq!(
            *provider.calls.lock().map_err(|_| std::io::Error::other("test mutex poisoned"))?,
            2,
            "un résultat rejeté sémantiquement ne doit jamais devenir un checkpoint réutilisable",
        );
        let records = AiOperationStore::open(&vault).list()?;
        let run_records: Vec<_> = records
            .into_iter()
            .filter(|record| record.run_id.as_deref() == Some(operation_id.as_str()))
            .collect();
        assert_eq!(run_records.len(), 1, "un même appel logique conserve un seul manifeste stable");
        let retried_record = run_records
            .first()
            .ok_or_else(|| std::io::Error::other("manifeste stable de l'appel IA absent"))?;
        assert_eq!(retried_record.state, crate::AiOperationState::Completed);
        assert_eq!(retried_record.attempts.len(), 2);
        assert_eq!(retried_record.evaluations.len(), 2);
        assert_eq!(
            retried_record
                .evaluations
                .first()
                .and_then(|evaluation| evaluation.error.as_ref())
                .map(|error| error.kind.as_str()),
            Some("semantic_validation"),
        );
        assert!(retried_record.evaluations.last().is_some_and(|evaluation| {
            evaluation.error.is_none() && evaluation.validated_result_path.is_some()
        }));
        assert!(retried_record.execution_identity.is_some());
        {
            let emitted = first_events
                .0
                .lock()
                .map_err(|_| std::io::Error::other("test event mutex poisoned"))?;
            assert_eq!(
                emitted.iter().filter(|event| event.kind == AiEventKind::OperationFailed).count(),
                1
            );
        }
        {
            let emitted = retry_events
                .0
                .lock()
                .map_err(|_| std::io::Error::other("test event mutex poisoned"))?;
            assert!(emitted.iter().any(|event| event.kind == AiEventKind::OperationCompleted));
            assert!(!emitted.iter().any(|event| event.kind == AiEventKind::OperationFailed));
        }
        Ok(())
    }

    struct ReduceFailsOnceAfterCheckpointProvider {
        map_calls: Mutex<u32>,
        reduce_calls: Mutex<u32>,
        failed_once: Mutex<bool>,
        reduce_group_sizes: Mutex<Vec<usize>>,
    }

    impl LlmProvider for ReduceFailsOnceAfterCheckpointProvider {
        fn id(&self) -> &'static str {
            "reduce-resume-test-provider"
        }

        fn capabilities(&self) -> ProviderCapabilities {
            ProviderCapabilities {
                structured_json: true,
                json_schema: false,
                streaming: false,
                max_context_tokens: Some(16_384),
            }
        }

        fn generate_structured(
            &self,
            request: &StructuredRequest,
        ) -> Result<StructuredResponse, LlmError> {
            let output_text =
                match request.prompt_version.as_str() {
                    "reduce-resume-map-v1" => {
                        let mut calls = self
                            .map_calls
                            .lock()
                            .map_err(|_| LlmError::Provider("test mutex poisoned".to_owned()))?;
                        *calls = (*calls).saturating_add(1);
                        r#"{"mapped":true}"#.to_owned()
                    }
                    "reduce-resume-reduce-v1" => {
                        let payload: Value = serde_json::from_str(&request.user_prompt)
                            .map_err(|error| LlmError::InvalidRequest(error.to_string()))?;
                        let group_size = payload["children"].as_array().map_or(0, Vec::len);
                        self.reduce_group_sizes
                            .lock()
                            .map_err(|_| LlmError::Provider("test mutex poisoned".to_owned()))?
                            .push(group_size);
                        let reduce_call = {
                            let mut calls = self.reduce_calls.lock().map_err(|_| {
                                LlmError::Provider("test mutex poisoned".to_owned())
                            })?;
                            *calls = (*calls).saturating_add(1);
                            *calls
                        };
                        if reduce_call == 2 {
                            let mut failed = self.failed_once.lock().map_err(|_| {
                                LlmError::Provider("test mutex poisoned".to_owned())
                            })?;
                            if !*failed {
                                *failed = true;
                                return Err(LlmError::Transport(
                                    "synthetic reduce interruption after first group".to_owned(),
                                ));
                            }
                        }
                        serde_json::json!({
                            "reduced": true,
                            "children": group_size,
                        })
                        .to_string()
                    }
                    other => {
                        return Err(LlmError::InvalidRequest(format!(
                            "prompt de test inattendu : {other}"
                        )));
                    }
                };

            Ok(StructuredResponse {
                provider_id: self.id().to_owned(),
                provider_profile_id: Some("reduce-resume-profile".to_owned()),
                model: request.model.clone(),
                output_text,
                raw_response: Some(r#"{"transport":"ok"}"#.to_owned()),
                usage: None,
                finish_reason: Some("stop".to_owned()),
            })
        }

        fn manages_retry_policy(&self) -> bool {
            true
        }
    }

    struct ReduceResumeStrategy;

    impl AiOperationStrategy for ReduceResumeStrategy {
        fn operation_type(&self) -> &'static str {
            "reduce_resume_failure_test"
        }

        fn capability(&self) -> AiCapability {
            AiCapability::TextGeneration
        }

        fn semantic_version(&self) -> &'static str {
            "reduce-resume-v1"
        }

        fn build_one_shot(&self, _input: &Value) -> Result<AiPromptTemplate, AiError> {
            Ok(AiPromptTemplate {
                prompt_version: "reduce-resume-one-shot-v1".to_owned(),
                system_prompt: "Return a concise JSON result.".to_owned(),
                user_prompt: "source ".repeat(20_000),
                response_schema: serde_json::json!({"type": "object"}),
                output_estimation_input: None,
                temperature: 0.0,
            })
        }

        fn map_items(&self, _input: &Value) -> Result<Vec<AiWorkItem>, AiError> {
            Ok((0..12)
                .map(|index| AiWorkItem {
                    id: format!("reduce-source-{index:02}"),
                    payload: serde_json::json!({"content": "x".repeat(7_000)}),
                    provenance: Value::Null,
                })
                .collect())
        }

        fn build_map(&self, items: &[AiWorkItem]) -> Result<AiPromptTemplate, AiError> {
            Ok(AiPromptTemplate {
                prompt_version: "reduce-resume-map-v1".to_owned(),
                system_prompt: "Map the supplied source items.".to_owned(),
                user_prompt: serde_json::to_string(items)
                    .map_err(|error| AiError::Strategy(error.to_string()))?,
                response_schema: serde_json::json!({"type": "object"}),
                output_estimation_input: None,
                temperature: 0.0,
            })
        }

        fn build_reduce(&self, children: &[AiStageResult]) -> Result<AiPromptTemplate, AiError> {
            Ok(AiPromptTemplate {
                prompt_version: "reduce-resume-reduce-v1".to_owned(),
                system_prompt: "Reduce the supplied mapped children.".to_owned(),
                user_prompt: serde_json::json!({"children": children}).to_string(),
                response_schema: serde_json::json!({"type": "object"}),
                output_estimation_input: None,
                temperature: 0.0,
            })
        }

        fn finalize(&self, root: AiStageResult) -> Result<Value, AiError> {
            Ok(root.value)
        }
    }

    fn reduce_resume_profile() -> Result<ProviderProfile, Box<dyn std::error::Error>> {
        let mut profile = ProviderProfile::new(
            "reduce-resume-profile".to_owned(),
            crate::ProviderKind::Ollama,
            "test-model".to_owned(),
        );
        profile.max_context_tokens = Some(16_384);
        profile.max_input_tokens = Some(4_096);
        profile.max_supported_output_tokens = Some(4_096);
        profile.structured_output_mode = crate::ProviderStructuredOutputMode::JsonObject;
        profile.token_budget_ratios.map_input_context_divisor = 1;
        profile.token_budget_ratios.map_output_capacity_divisor = 4;
        profile.token_budget_ratios.reduce_input_context_divisor = 4;
        profile.token_budget_ratios.reduce_fan_in_multiplier = 32;
        profile.token_budget_ratios.reduce_fan_in_divisor = 1;
        profile.model_contract.output_estimation.expected_output_percent_of_input = 15;
        profile.validate()?;
        Ok(profile)
    }

    fn stage_calls(
        provider: &ReduceFailsOnceAfterCheckpointProvider,
    ) -> Result<(u32, u32), std::io::Error> {
        let poisoned = |_| std::io::Error::other("test mutex poisoned");
        Ok((
            *provider.map_calls.lock().map_err(poisoned)?,
            *provider.reduce_calls.lock().map_err(poisoned)?,
        ))
    }

    /// Simule un crash sur un appel précis d'une opération Map-Reduce déjà
    /// exécutée (12 Map, Reduce [8, 4] puis racine [2]) et retourne le nombre
    /// d'appels fournisseur (Map, Reduce) supplémentaires lors de la reprise.
    fn run_map_reduce_crash_scenario(
        crash: SimulatedCrash,
        target_stage: &str,
    ) -> Result<(u32, u32), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let vault = Vault::initialize(directory.path().join("vault"), "UTC")?;
        let profile = reduce_resume_profile()?;
        let strategy = ReduceResumeStrategy;
        let input = serde_json::json!({"source": "large"});
        let engine = AiExecutionEngine::new(ProviderRuntimeManager::new());
        // `failed_once = true` : ce fournisseur ne simule ici aucune panne réseau.
        let provider = ReduceFailsOnceAfterCheckpointProvider {
            map_calls: Mutex::new(0),
            reduce_calls: Mutex::new(0),
            failed_once: Mutex::new(true),
            reduce_group_sizes: Mutex::new(Vec::new()),
        };
        let operation_id = Uuid::now_v7().to_string();
        let request = || AiExecutionRequest {
            vault: &vault,
            operation_id: Some(&operation_id),
            profile: &profile,
            provider: &provider,
            strategy: &strategy,
            input: &input,
            events: &crate::NoopAiEventSink,
            cancellation: None,
            run: AiRunOptions::default(),
        };
        let (expected, _) = engine.execute(request())?;
        assert_eq!(stage_calls(&provider)?, (12, 3));

        // Appel ciblé : premier appel (ordre stable des unit_id) de l'étape visée.
        let store = AiOperationStore::open(&vault);
        let mut calls: Vec<_> = store
            .list()?
            .into_iter()
            .filter_map(|record| {
                let identity = record.execution_identity.clone()?;
                (identity.run_id == operation_id && identity.stage == target_stage)
                    .then_some((identity.unit_id, record.operation_id))
            })
            .collect();
        calls.sort();
        let (unit_id, call_id) = calls.into_iter().next().ok_or("appel ciblé introuvable")?;

        // Effacer uniquement le checkpoint de cette unité.
        let stage_dir =
            vault.root().join("ai").join("checkpoints").join(&operation_id).join(target_stage);
        let mut removed = 0;
        for entry in std::fs::read_dir(&stage_dir)? {
            let path = entry?.path();
            let checkpoint: Value = serde_json::from_slice(&std::fs::read(&path)?)?;
            if checkpoint["checkpoint_key"].as_str() == Some(unit_id.as_str()) {
                std::fs::remove_file(&path)?;
                removed += 1;
            }
        }
        assert_eq!(removed, 1, "{target_stage}/{crash:?} : checkpoint de l'unité introuvable");
        simulate_crash_in_call(&vault.root().join("operations").join(&call_id), crash)?;
        simulate_interrupted_run(&vault, &operation_id)?;

        let before = stage_calls(&provider)?;
        let (result, report) = engine.execute(request())?;
        let after = stage_calls(&provider)?;
        assert_eq!(result, expected, "{target_stage}/{crash:?} : résultat différent après reprise");
        assert_eq!(report.reused_checkpoints, 14, "{target_stage}/{crash:?}");
        let reopened = AiOperationStore::open(&vault).inspect(&call_id)?;
        assert_eq!(reopened.record.state, AiOperationState::Completed, "{target_stage}/{crash:?}");

        // Troisième exécution : le résultat final est servi, aucun appel.
        let (_, report) = engine.execute(request())?;
        assert!(report.reused_result, "{target_stage}/{crash:?}");
        assert_eq!(stage_calls(&provider)?, after);
        Ok((after.0 - before.0, after.1 - before.1))
    }

    #[test]
    fn map_and_reduce_resume_after_crash_without_redundant_provider_calls()
    -> Result<(), Box<dyn std::error::Error>> {
        for target_stage in ["map", "reduce-0001", "reduce-0002"] {
            for crash in [
                SimulatedCrash::AfterCompletionBeforeCheckpoint,
                SimulatedCrash::AfterRawResponse,
                SimulatedCrash::AfterRawFileBeforeManifest,
                SimulatedCrash::DuringValidation,
            ] {
                assert_eq!(
                    run_map_reduce_crash_scenario(crash, target_stage)?,
                    (0, 0),
                    "{target_stage}/{crash:?} : aucun nouvel appel fournisseur attendu"
                );
            }
            let expected = if target_stage == "map" { (1, 0) } else { (0, 1) };
            assert_eq!(
                run_map_reduce_crash_scenario(SimulatedCrash::DuringProviderCall, target_stage)?,
                expected,
                "{target_stage} : seule l'unité interrompue doit être rappelée"
            );
        }
        Ok(())
    }

    #[test]
    fn reduce_failure_after_a_checkpoint_reuses_the_successful_group_on_resume()
    -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let vault = Vault::initialize(directory.path().join("vault"), "UTC")?;
        let mut profile = ProviderProfile::new(
            "reduce-resume-profile".to_owned(),
            crate::ProviderKind::Ollama,
            "test-model".to_owned(),
        );
        profile.max_context_tokens = Some(16_384);
        profile.max_input_tokens = Some(4_096);
        profile.max_supported_output_tokens = Some(4_096);
        profile.structured_output_mode = crate::ProviderStructuredOutputMode::JsonObject;
        profile.token_budget_ratios.map_input_context_divisor = 1;
        profile.token_budget_ratios.map_output_capacity_divisor = 4;
        profile.token_budget_ratios.reduce_input_context_divisor = 4;
        profile.token_budget_ratios.reduce_fan_in_multiplier = 32;
        profile.token_budget_ratios.reduce_fan_in_divisor = 1;
        profile.model_contract.output_estimation.expected_output_percent_of_input = 15;
        profile.validate()?;
        let strategy = ReduceResumeStrategy;
        let input = serde_json::json!({"source": "large"});
        let engine = AiExecutionEngine::new(ProviderRuntimeManager::new());
        let map_batches = engine.pack_map_items(
            &profile,
            &strategy,
            &strategy.map_items(&input)?,
            profile.token_budgets()?.map_input_tokens,
            profile.token_budgets()?.map_output_tokens,
        )?;
        assert_eq!(map_batches.len(), 12, "chaque source doit devenir une unité Map indépendante");
        assert_eq!(profile.token_budgets()?.reduce_max_children, 8);

        let provider = ReduceFailsOnceAfterCheckpointProvider {
            map_calls: Mutex::new(0),
            reduce_calls: Mutex::new(0),
            failed_once: Mutex::new(false),
            reduce_group_sizes: Mutex::new(Vec::new()),
        };
        let operation_id = Uuid::now_v7().to_string();
        let first_events = CollectingEventSink::default();
        let first = engine.execute(AiExecutionRequest {
            vault: &vault,
            operation_id: Some(&operation_id),
            profile: &profile,
            provider: &provider,
            strategy: &strategy,
            input: &input,
            events: &first_events,
            cancellation: None,
            run: AiRunOptions::default(),
        });
        assert!(matches!(first, Err(AiError::Provider(LlmError::Transport(_)))));
        assert_eq!(
            *provider.map_calls.lock().map_err(|_| std::io::Error::other("test mutex poisoned"))?,
            12
        );
        assert_eq!(
            *provider
                .reduce_calls
                .lock()
                .map_err(|_| std::io::Error::other("test mutex poisoned"))?,
            2
        );
        let first_record = operation_for_run(&vault, &operation_id)?;
        assert_eq!(first_record.state, crate::AiOperationState::Failed);
        {
            let emitted = first_events
                .0
                .lock()
                .map_err(|_| std::io::Error::other("test event mutex poisoned"))?;
            assert_eq!(
                emitted.iter().filter(|event| event.kind == AiEventKind::OperationFailed).count(),
                1
            );
            assert!(!emitted.iter().any(|event| event.kind == AiEventKind::OperationCompleted));
        }

        let retry_events = CollectingEventSink::default();
        let (result, report) = engine.execute(AiExecutionRequest {
            vault: &vault,
            operation_id: Some(&operation_id),
            profile: &profile,
            provider: &provider,
            strategy: &strategy,
            input: &input,
            events: &retry_events,
            cancellation: None,
            run: AiRunOptions::default(),
        })?;
        assert_eq!(result["reduced"].as_bool(), Some(true));
        assert_eq!(report.mode, AiExecutionMode::MapReduce);
        assert_eq!(report.map_units, 12);
        assert_eq!(report.reduce_levels, 2);
        assert_eq!(report.reused_checkpoints, 13);
        assert_eq!(
            *provider.map_calls.lock().map_err(|_| std::io::Error::other("test mutex poisoned"))?,
            12,
            "les checkpoints Map doivent tous être réutilisés après l'échec Reduce",
        );
        assert_eq!(
            *provider
                .reduce_calls
                .lock()
                .map_err(|_| std::io::Error::other("test mutex poisoned"))?,
            4,
            "le premier groupe Reduce checkpointé ne doit pas être recalculé",
        );
        assert_eq!(
            *provider
                .reduce_group_sizes
                .lock()
                .map_err(|_| std::io::Error::other("test mutex poisoned"))?,
            vec![8, 4, 4, 2]
        );
        {
            let emitted = retry_events
                .0
                .lock()
                .map_err(|_| std::io::Error::other("test event mutex poisoned"))?;
            assert!(emitted.iter().any(|event| {
                event.kind == AiEventKind::CheckpointReused
                    && event.stage.as_deref() == Some("reduce-0001")
                    && event.unit_id.as_deref().is_some_and(|unit| unit.starts_with("reduce-0001-"))
            }));
            assert!(emitted.iter().any(|event| event.kind == AiEventKind::OperationCompleted));
            assert!(!emitted.iter().any(|event| event.kind == AiEventKind::OperationFailed));
        }
        Ok(())
    }
}

#[cfg(test)]
mod map_packing_tests {
    use super::*;

    #[derive(Clone, Copy)]
    enum SplitBehavior {
        NoProgress,
        Progress,
    }

    struct PackingStrategy {
        split_behavior: Option<SplitBehavior>,
        /// Taille (en caractères) d'instructions système fixes ajoutées à chaque unité.
        fixed_instructions: usize,
    }

    impl AiOperationStrategy for PackingStrategy {
        fn operation_type(&self) -> &'static str {
            "map_packing_test"
        }
        fn capability(&self) -> AiCapability {
            AiCapability::TextGeneration
        }
        fn semantic_version(&self) -> &'static str {
            "map-packing-v1"
        }

        fn build_one_shot(&self, _input: &Value) -> Result<AiPromptTemplate, AiError> {
            Ok(template("one-shot", "small input"))
        }

        fn map_items(&self, _input: &Value) -> Result<Vec<AiWorkItem>, AiError> {
            Ok(Vec::new())
        }

        fn build_map(&self, items: &[AiWorkItem]) -> Result<AiPromptTemplate, AiError> {
            let user_prompt = serde_json::to_string(items)
                .map_err(|error| AiError::Strategy(error.to_string()))?;
            let mut map_template = template("map", &user_prompt);
            if self.fixed_instructions > 0 {
                map_template.system_prompt = "consigne ".repeat(self.fixed_instructions / 9);
            }
            Ok(map_template)
        }

        fn build_reduce(&self, children: &[AiStageResult]) -> Result<AiPromptTemplate, AiError> {
            let user_prompt = serde_json::to_string(children)
                .map_err(|error| AiError::Strategy(error.to_string()))?;
            Ok(template("reduce", &user_prompt))
        }

        fn finalize(&self, root: AiStageResult) -> Result<Value, AiError> {
            Ok(root.value)
        }

        fn split_oversized_item(
            &self,
            item: &AiWorkItem,
        ) -> Result<Option<Vec<AiWorkItem>>, AiError> {
            match self.split_behavior {
                None => Ok(None),
                Some(SplitBehavior::NoProgress) => Ok(Some(vec![
                    AiWorkItem {
                        id: "child-a".to_owned(),
                        payload: item.payload.clone(),
                        provenance: item.provenance.clone(),
                    },
                    AiWorkItem {
                        id: "child-b".to_owned(),
                        payload: item.payload.clone(),
                        provenance: item.provenance.clone(),
                    },
                ])),
                Some(SplitBehavior::Progress) => Ok(Some(vec![
                    AiWorkItem {
                        id: "child-a".to_owned(),
                        payload: serde_json::json!({"content": "x".repeat(1_000)}),
                        provenance: Value::Null,
                    },
                    AiWorkItem {
                        id: "child-b".to_owned(),
                        payload: serde_json::json!({"content": "y".repeat(1_000)}),
                        provenance: Value::Null,
                    },
                ])),
            }
        }
    }

    fn template(version: &str, prompt: &str) -> AiPromptTemplate {
        AiPromptTemplate {
            prompt_version: version.to_owned(),
            system_prompt: "Return a JSON object.".to_owned(),
            user_prompt: prompt.to_owned(),
            response_schema: serde_json::json!({"type": "object"}),
            output_estimation_input: None,
            temperature: 0.0,
        }
    }

    fn profile() -> ProviderProfile {
        let mut profile = ProviderProfile::new(
            "map-packing-profile".to_owned(),
            crate::ProviderKind::Ollama,
            "test-model".to_owned(),
        );
        profile.max_context_tokens = Some(16_384);
        profile.max_input_tokens = Some(16_384);
        profile.max_supported_output_tokens = Some(4_096);
        profile
    }

    fn oversized_item(id: &str) -> AiWorkItem {
        AiWorkItem {
            id: id.to_owned(),
            payload: serde_json::json!({"content": "x".repeat(40_000)}),
            provenance: Value::Null,
        }
    }

    #[test]
    fn map_batches_reject_empty_or_duplicate_work_item_ids() -> Result<(), AiError> {
        let engine = AiExecutionEngine::new(ProviderRuntimeManager::new());
        let profile = profile();
        let strategy = PackingStrategy { split_behavior: None, fixed_instructions: 0 };
        let duplicate_items = vec![
            AiWorkItem { id: "same".to_owned(), payload: Value::Null, provenance: Value::Null },
            AiWorkItem { id: "same".to_owned(), payload: Value::Null, provenance: Value::Null },
        ];
        let duplicate_result =
            engine.pack_map_items(&profile, &strategy, &duplicate_items, 1_024, 256);
        assert!(matches!(duplicate_result, Err(AiError::Strategy(_))));

        let empty_id_items =
            vec![AiWorkItem { id: "  ".to_owned(), payload: Value::Null, provenance: Value::Null }];
        let empty_id_result =
            engine.pack_map_items(&profile, &strategy, &empty_id_items, 1_024, 256);
        assert!(matches!(empty_id_result, Err(AiError::Strategy(_))));
        Ok(())
    }

    /// Régression : des instructions fixes plus grandes que le budget Map ne
    /// doivent pas rendre toute unité impossible (le ratio dimensionne le contenu).
    #[test]
    fn fixed_instructions_larger_than_the_map_budget_still_pack() -> Result<(), AiError> {
        let engine = AiExecutionEngine::new(ProviderRuntimeManager::new());
        let profile = profile();
        let strategy = PackingStrategy { split_behavior: None, fixed_instructions: 3_000 };
        let items = (0..3)
            .map(|index| AiWorkItem {
                id: format!("item-{index}"),
                payload: serde_json::json!({"content": "court"}),
                provenance: Value::Null,
            })
            .collect::<Vec<_>>();
        // ~1 000 jetons d'instructions fixes pour un budget de contenu de 256.
        let batches = engine.pack_map_items(&profile, &strategy, &items, 256, 256)?;
        assert_eq!(batches.iter().map(Vec::len).sum::<usize>(), 3);
        Ok(())
    }

    #[test]
    fn indivisible_item_runs_alone_in_the_safe_window() -> Result<(), AiError> {
        let engine = AiExecutionEngine::new(ProviderRuntimeManager::new());
        let profile = profile();
        let strategy = PackingStrategy { split_behavior: None, fixed_instructions: 0 };
        // Trop gros pour le budget Map nominal (256), indivisible, mais contenu
        // par la fenêtre sûre du modèle : une unité à lui seul, pas d'échec.
        let medium = AiWorkItem {
            id: "digest-item-000001".to_owned(),
            payload: serde_json::json!({"content": "x".repeat(6_000)}),
            provenance: Value::Null,
        };
        let small = AiWorkItem {
            id: "digest-item-000002".to_owned(),
            payload: serde_json::json!({"content": "court"}),
            provenance: Value::Null,
        };
        let batches = engine.pack_map_items(&profile, &strategy, &[medium, small], 256, 256)?;
        assert_eq!(batches.iter().map(Vec::len).collect::<Vec<_>>(), vec![1, 1]);
        // Au-delà de la fenêtre sûre, l'échec reste explicite.
        let result =
            engine.pack_map_items(&profile, &strategy, &[oversized_item("huge")], 256, 256);
        assert!(matches!(result, Err(AiError::CannotReduce(_))));
        Ok(())
    }

    #[test]
    fn oversized_split_must_make_strict_content_progress() -> Result<(), AiError> {
        let engine = AiExecutionEngine::new(ProviderRuntimeManager::new());
        let profile = profile();
        let strategy = PackingStrategy {
            split_behavior: Some(SplitBehavior::NoProgress),
            fixed_instructions: 0,
        };
        let result =
            engine.pack_map_items(&profile, &strategy, &[oversized_item("large")], 1_024, 256);
        assert!(
            matches!(result, Err(AiError::Strategy(message)) if message.contains("ne réduit pas strictement"))
        );
        Ok(())
    }

    #[test]
    fn oversized_split_accepts_smaller_parts_and_packs_them() -> Result<(), AiError> {
        let engine = AiExecutionEngine::new(ProviderRuntimeManager::new());
        let profile = profile();
        let strategy = PackingStrategy {
            split_behavior: Some(SplitBehavior::Progress),
            fixed_instructions: 0,
        };
        let batches =
            engine.pack_map_items(&profile, &strategy, &[oversized_item("large")], 1_024, 256)?;
        assert_eq!(batches.len(), 1);
        let batch = batches.first().ok_or_else(|| AiError::Strategy("batch absent".to_owned()))?;
        assert_eq!(batch.len(), 2);
        assert_eq!(batch[0].id, "child-a");
        assert_eq!(batch[1].id, "child-b");
        Ok(())
    }

    #[test]
    fn oversized_split_cannot_reuse_another_source_item_id() -> Result<(), AiError> {
        let engine = AiExecutionEngine::new(ProviderRuntimeManager::new());
        let profile = profile();
        let strategy = PackingStrategy {
            split_behavior: Some(SplitBehavior::Progress),
            fixed_instructions: 0,
        };
        let items = vec![
            oversized_item("large"),
            AiWorkItem {
                id: "child-a".to_owned(),
                payload: serde_json::json!({"content": "small"}),
                provenance: Value::Null,
            },
        ];
        let result = engine.pack_map_items(&profile, &strategy, &items, 1_024, 256);
        assert!(
            matches!(result, Err(AiError::Strategy(message)) if message.contains("identifiants"))
        );
        Ok(())
    }
}

#[cfg(test)]
mod engine_extension_tests {
    use std::sync::Mutex;

    use super::*;
    use crate::ProviderCapabilities;

    /// Fournisseur qui renvoie les identifiants des unités présentes dans le prompt Map.
    #[derive(Default)]
    struct EchoIdsProvider {
        prompts: Mutex<Vec<String>>,
    }

    impl EchoIdsProvider {
        fn calls(&self) -> Result<Vec<String>, std::io::Error> {
            self.prompts
                .lock()
                .map(|prompts| prompts.clone())
                .map_err(|_| std::io::Error::other("mutex"))
        }
    }

    impl LlmProvider for EchoIdsProvider {
        fn id(&self) -> &'static str {
            "echo-ids"
        }
        fn capabilities(&self) -> ProviderCapabilities {
            ProviderCapabilities {
                structured_json: true,
                json_schema: false,
                streaming: false,
                max_context_tokens: Some(16_384),
            }
        }
        fn generate_structured(
            &self,
            request: &StructuredRequest,
        ) -> Result<StructuredResponse, LlmError> {
            self.prompts
                .lock()
                .map_err(|_| LlmError::Provider("mutex".to_owned()))?
                .push(request.user_prompt.clone());
            let items: Vec<AiWorkItem> = serde_json::from_str(&request.user_prompt)
                .map_err(|error| LlmError::InvalidResponse(error.to_string()))?;
            let ids = items.iter().map(|item| item.id.clone()).collect::<Vec<_>>();
            Ok(StructuredResponse {
                provider_id: self.id().to_owned(),
                provider_profile_id: Some("extension-profile".to_owned()),
                model: request.model.clone(),
                output_text: serde_json::json!({"outcome": {"ids": ids}}).to_string(),
                raw_response: None,
                usage: None,
                finish_reason: Some("stop".to_owned()),
            })
        }
        fn manages_retry_policy(&self) -> bool {
            true
        }
    }

    /// Stratégie de type « collecte » : lots indépendants consolidés localement.
    struct CollectStrategy {
        item_chars: usize,
    }

    impl AiOperationStrategy for CollectStrategy {
        fn operation_type(&self) -> &'static str {
            "collect_test"
        }
        fn capability(&self) -> AiCapability {
            AiCapability::TextGeneration
        }
        fn semantic_version(&self) -> &'static str {
            "collect-v1"
        }
        fn build_one_shot(&self, _input: &Value) -> Result<AiPromptTemplate, AiError> {
            // Volontairement hors budget : force le passage par Map.
            Ok(template("x ".repeat(200_000)))
        }
        fn map_items(&self, input: &Value) -> Result<Vec<AiWorkItem>, AiError> {
            let ids = input["ids"].as_array().cloned().unwrap_or_default();
            Ok(ids
                .iter()
                .filter_map(Value::as_str)
                .map(|id| AiWorkItem {
                    id: id.to_owned(),
                    payload: serde_json::json!({"text": "mot ".repeat(self.item_chars / 4)}),
                    provenance: Value::Null,
                })
                .collect())
        }
        fn build_map(&self, items: &[AiWorkItem]) -> Result<AiPromptTemplate, AiError> {
            serde_json::to_string(items)
                .map(template)
                .map_err(|error| AiError::Strategy(error.to_string()))
        }
        fn build_reduce(&self, _children: &[AiStageResult]) -> Result<AiPromptTemplate, AiError> {
            Err(AiError::Strategy("aucune réduction par le modèle attendue".to_owned()))
        }
        fn finalize(&self, root: AiStageResult) -> Result<Value, AiError> {
            Ok(root.value)
        }
        fn accept_stage_result(
            &self,
            context: &AiStageContext<'_>,
            value: Value,
        ) -> Result<Value, AiError> {
            let AiStageInput::Map(batch) = context.input else {
                return Err(AiError::InvalidResult("étape inattendue".to_owned()));
            };
            let expected = batch.iter().map(|item| item.id.as_str()).collect::<Vec<_>>();
            let returned = value["outcome"]["ids"]
                .as_array()
                .map(|ids| ids.iter().filter_map(Value::as_str).collect::<Vec<_>>())
                .unwrap_or_default();
            if returned != expected {
                return Err(AiError::InvalidResult("preuves hors du lot".to_owned()));
            }
            // Normalisation : on checkpoint la charge utile, pas l'enveloppe.
            Ok(value["outcome"].clone())
        }
        fn reduction(&self) -> AiReduction {
            AiReduction::Local
        }
        fn reduce_locally(&self, children: Vec<AiStageResult>) -> Result<Value, AiError> {
            let ids = children
                .iter()
                .flat_map(|child| child.value["ids"].as_array().cloned().unwrap_or_default())
                .collect::<Vec<_>>();
            Ok(serde_json::json!({"ids": ids}))
        }
    }

    fn template(user_prompt: String) -> AiPromptTemplate {
        AiPromptTemplate {
            prompt_version: "collect-v1".to_owned(),
            system_prompt: "Return a JSON object.".to_owned(),
            user_prompt,
            response_schema: serde_json::json!({"type": "object"}),
            output_estimation_input: None,
            temperature: 0.0,
        }
    }

    fn profile() -> Result<ProviderProfile, Box<dyn std::error::Error>> {
        let mut profile = ProviderProfile::new(
            "extension-profile".to_owned(),
            crate::ProviderKind::Ollama,
            "test-model".to_owned(),
        );
        profile.max_context_tokens = Some(16_384);
        profile.max_input_tokens = Some(16_384);
        profile.max_supported_output_tokens = Some(4_096);
        profile.structured_output_mode = crate::ProviderStructuredOutputMode::JsonObject;
        profile.validate()?;
        Ok(profile)
    }

    /// Taille d'unité qui tient seule dans un lot Map mais pas à deux, mesurée
    /// avec le moteur lui-même plutôt que devinée.
    fn item_chars(profile: &ProviderProfile) -> Result<usize, Box<dyn std::error::Error>> {
        let engine = AiExecutionEngine::new(ProviderRuntimeManager::new());
        let budgets = profile.token_budgets()?;
        let batches_for = |chars: usize, ids: &[&str]| -> Result<Option<usize>, AiError> {
            let strategy = CollectStrategy { item_chars: chars };
            let items = strategy.map_items(&serde_json::json!({"ids": ids}))?;
            match engine.pack_map_items(
                profile,
                &strategy,
                &items,
                budgets.map_input_tokens,
                budgets.map_output_tokens,
            ) {
                Ok(batches) => Ok(Some(batches.len())),
                Err(AiError::CannotReduce(_)) => Ok(None),
                Err(error) => Err(error),
            }
        };
        let mut chars = 64;
        while chars < 1_000_000 {
            if batches_for(chars, &["a"])? == Some(1) && batches_for(chars, &["a", "b"])? == Some(2)
            {
                return Ok(chars);
            }
            chars = chars * 5 / 4;
        }
        Err("aucune taille d'unité ne sépare les lots".into())
    }

    struct Harness {
        _directory: tempfile::TempDir,
        vault: Vault,
        profile: ProviderProfile,
        engine: AiExecutionEngine,
        provider: EchoIdsProvider,
        strategy: CollectStrategy,
    }

    impl Harness {
        fn new() -> Result<Self, Box<dyn std::error::Error>> {
            let directory = tempfile::tempdir()?;
            let vault = Vault::initialize(directory.path().join("vault"), "UTC")?;
            let profile = profile()?;
            let strategy = CollectStrategy { item_chars: item_chars(&profile)? };
            Ok(Self {
                _directory: directory,
                vault,
                profile,
                engine: AiExecutionEngine::new(ProviderRuntimeManager::new()),
                provider: EchoIdsProvider::default(),
                strategy,
            })
        }

        fn run(
            &self,
            operation_id: &str,
            ids: &[&str],
            events: &dyn AiEventSink,
            cancellation: Option<&AiCancellation>,
        ) -> Result<(Value, AiExecutionReport), AiError> {
            let input = serde_json::json!({"ids": ids});
            self.engine.execute(AiExecutionRequest {
                vault: &self.vault,
                operation_id: Some(operation_id),
                profile: &self.profile,
                provider: &self.provider,
                strategy: &self.strategy,
                input: &input,
                events,
                cancellation,
                run: AiRunOptions::default(),
            })
        }
    }

    #[test]
    fn local_reduction_collects_independent_batches_without_model_reduce()
    -> Result<(), Box<dyn std::error::Error>> {
        let harness = Harness::new()?;
        let operation_id = Uuid::now_v7().to_string();
        let (result, report) =
            harness.run(&operation_id, &["a", "b", "c"], &crate::NoopAiEventSink, None)?;
        assert_eq!(report.mode, AiExecutionMode::MapReduce);
        assert_eq!(report.map_units, 3, "une unité par lot attendue");
        assert_eq!(report.reduce_levels, 0);
        assert_eq!(result, serde_json::json!({"ids": ["a", "b", "c"]}));
        assert_eq!(harness.provider.calls()?.len(), 3, "aucun appel Reduce");
        Ok(())
    }

    #[test]
    fn inserting_a_unit_keeps_checkpoints_of_unchanged_batches()
    -> Result<(), Box<dyn std::error::Error>> {
        let harness = Harness::new()?;
        let operation_id = Uuid::now_v7().to_string();
        harness.run(&operation_id, &["a", "b", "c"], &crate::NoopAiEventSink, None)?;
        let (result, report) =
            harness.run(&operation_id, &["new", "a", "b", "c"], &crate::NoopAiEventSink, None)?;
        assert_eq!(result, serde_json::json!({"ids": ["new", "a", "b", "c"]}));
        assert_eq!(report.reused_checkpoints, 3);
        assert_eq!(harness.provider.calls()?.len(), 4, "seule la nouvelle unité est générée");
        Ok(())
    }

    #[test]
    fn cancellation_interrupts_before_spending_and_the_operation_stays_resumable()
    -> Result<(), Box<dyn std::error::Error>> {
        let harness = Harness::new()?;
        let operation_id = Uuid::now_v7().to_string();
        let cancellation = AiCancellation::new();
        cancellation.cancel();
        let events = CollectingEventSink::default();
        let cancelled = harness.run(&operation_id, &["a", "b"], &events, Some(&cancellation));
        assert!(matches!(cancelled, Err(AiError::Cancelled)));
        assert!(harness.provider.calls()?.is_empty());
        {
            let emitted = events.0.lock().map_err(|_| std::io::Error::other("mutex"))?;
            assert!(emitted.iter().any(|event| event.kind == AiEventKind::OperationInterrupted));
            assert!(!emitted.iter().any(|event| event.kind == AiEventKind::OperationFailed));
        }
        let (result, _) = harness.run(&operation_id, &["a", "b"], &crate::NoopAiEventSink, None)?;
        assert_eq!(result, serde_json::json!({"ids": ["a", "b"]}));
        assert_eq!(harness.provider.calls()?.len(), 2);
        Ok(())
    }

    /// Fournisseur sans politique de retry propre : le moteur l'enveloppe donc
    /// dans la couche runtime (quotas, retry, télémétrie par tentative).
    struct FlakyThenOkProvider(Mutex<u32>);

    impl LlmProvider for FlakyThenOkProvider {
        fn id(&self) -> &'static str {
            "flaky"
        }
        fn capabilities(&self) -> ProviderCapabilities {
            ProviderCapabilities {
                structured_json: true,
                json_schema: false,
                streaming: false,
                max_context_tokens: Some(16_384),
            }
        }
        fn generate_structured(
            &self,
            request: &StructuredRequest,
        ) -> Result<StructuredResponse, LlmError> {
            let mut calls = self.0.lock().map_err(|_| LlmError::Provider("mutex".to_owned()))?;
            *calls += 1;
            if *calls == 1 {
                return Err(LlmError::ProviderHttpStatus {
                    status: 503,
                    retry_after: None,
                    message: "busy".to_owned(),
                });
            }
            Ok(StructuredResponse {
                provider_id: self.id().to_owned(),
                provider_profile_id: None,
                model: request.model.clone(),
                output_text: r#"{"final":true}"#.to_owned(),
                raw_response: None,
                usage: Some(crate::TokenUsage {
                    input_tokens: Some(1_000),
                    output_tokens: Some(500),
                    total_tokens: Some(1_500),
                    reasoning_tokens: None,
                }),
                finish_reason: Some("stop".to_owned()),
            })
        }
    }

    struct SmallOneShot;

    impl AiOperationStrategy for SmallOneShot {
        fn operation_type(&self) -> &'static str {
            "telemetry_test"
        }
        fn capability(&self) -> AiCapability {
            AiCapability::TextGeneration
        }
        fn semantic_version(&self) -> &'static str {
            "telemetry-v1"
        }
        fn build_one_shot(&self, _input: &Value) -> Result<AiPromptTemplate, AiError> {
            Ok(template("Return final true.".to_owned()))
        }
        fn map_items(&self, _input: &Value) -> Result<Vec<AiWorkItem>, AiError> {
            Ok(Vec::new())
        }
        fn build_map(&self, _items: &[AiWorkItem]) -> Result<AiPromptTemplate, AiError> {
            self.build_one_shot(&Value::Null)
        }
        fn build_reduce(&self, _children: &[AiStageResult]) -> Result<AiPromptTemplate, AiError> {
            self.build_one_shot(&Value::Null)
        }
        fn finalize(&self, root: AiStageResult) -> Result<Value, AiError> {
            Ok(root.value)
        }
    }

    /// Fournisseur Ollama scripté : échoue toujours (503) ou répond toujours.
    struct RouteProvider {
        fails: bool,
    }

    impl LlmProvider for RouteProvider {
        fn id(&self) -> &'static str {
            "ollama"
        }
        fn capabilities(&self) -> ProviderCapabilities {
            ProviderCapabilities {
                structured_json: true,
                json_schema: false,
                streaming: false,
                max_context_tokens: Some(16_384),
            }
        }
        fn generate_structured(
            &self,
            request: &StructuredRequest,
        ) -> Result<StructuredResponse, LlmError> {
            if self.fails {
                return Err(LlmError::ProviderHttpStatus {
                    status: 503,
                    retry_after: None,
                    message: "down".to_owned(),
                });
            }
            Ok(StructuredResponse {
                provider_id: self.id().to_owned(),
                provider_profile_id: None,
                model: request.model.clone(),
                output_text: r#"{"final":true}"#.to_owned(),
                raw_response: None,
                usage: None,
                finish_reason: Some("stop".to_owned()),
            })
        }
    }

    /// Après un fallback, la provenance enregistrée (checkpoint, manifeste,
    /// rapport, événements) est celle de la route qui a réellement répondu.
    #[test]
    fn provenance_records_the_route_that_actually_answered_after_fallback()
    -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let vault = Vault::initialize(directory.path().join("vault"), "UTC")?;
        let mut primary = profile()?;
        primary.id = "primary".to_owned();
        primary.retry_policy.max_attempts = 1;
        let mut secondary = profile()?;
        secondary.id = "secondary".to_owned();
        secondary.model = "secondary-model".to_owned();
        let chain = crate::FallbackProvider::new(vec![
            crate::ProviderRoute::available(
                primary.clone(),
                Box::new(RouteProvider { fails: true }),
            )?,
            crate::ProviderRoute::available(secondary, Box::new(RouteProvider { fails: false }))?,
        ])?;
        let engine = AiExecutionEngine::new(ProviderRuntimeManager::new());
        let operation_id = Uuid::now_v7().to_string();
        let events = CollectingEventSink::default();
        let input = serde_json::json!({});
        let request = |events| AiExecutionRequest {
            vault: &vault,
            operation_id: Some(&operation_id),
            profile: &primary,
            provider: &chain,
            strategy: &SmallOneShot,
            input: &input,
            events,
            cancellation: None,
            run: AiRunOptions::default(),
        };
        let (_, report) = engine.execute(request(&events))?;
        assert_eq!(report.provider_profile_id, "primary", "profil demandé");
        assert_eq!(report.served_profile_ids, ["secondary"]);

        let checkpoint_dir =
            vault.root().join("ai").join("checkpoints").join(&operation_id).join("one_shot");
        let checkpoint_path =
            std::fs::read_dir(&checkpoint_dir)?.next().ok_or("checkpoint absent")??.path();
        let checkpoint: Value = serde_json::from_slice(&std::fs::read(checkpoint_path)?)?;
        assert_eq!(checkpoint["provider_profile_id"], "secondary");
        assert_eq!(checkpoint["model"], "secondary-model");
        assert_eq!(checkpoint["prompt_version"], "collect-v1");
        assert!(
            checkpoint["response_schema_fingerprint"].as_str().is_some_and(|fp| fp.len() == 64)
        );

        let record = AiOperationStore::open(&vault)
            .list()?
            .into_iter()
            .find(|record| record.run_id.as_deref() == Some(operation_id.as_str()))
            .ok_or("appel absent")?;
        assert_eq!(record.provider.as_deref(), Some("ollama"), "type de fournisseur");
        assert_eq!(record.provider_profile_id.as_deref(), Some("secondary"));
        assert_eq!(record.model.as_deref(), Some("secondary-model"));
        let attempt = record.attempts.last().ok_or("tentative absente")?;
        assert_eq!(attempt.provider_profile_id.as_deref(), Some("secondary"));
        assert_eq!(checkpoint["call_id"].as_str(), Some(record.operation_id.as_str()));

        {
            let emitted = events.0.lock().map_err(|_| std::io::Error::other("mutex"))?;
            let switched = emitted
                .iter()
                .find(|event| event.kind == AiEventKind::FallbackSwitched)
                .ok_or("fallback_switched absent")?;
            assert_eq!(switched.provider_profile_id.as_deref(), Some("secondary"));
            assert_eq!(switched.model.as_deref(), Some("secondary-model"));
        }

        // Résultat réutilisé : la provenance réelle est conservée.
        let (_, report) = engine.execute(request(&events))?;
        assert!(report.reused_result);
        assert_eq!(report.served_profile_ids, ["secondary"]);
        Ok(())
    }

    /// Fournisseur compté, éventuellement lent, qui répond `{"final": <input>}`.
    struct CountingProvider {
        calls: Mutex<u32>,
        delay: std::time::Duration,
        fail_first: bool,
    }

    impl CountingProvider {
        fn new(delay_ms: u64, fail_first: bool) -> Self {
            Self {
                calls: Mutex::new(0),
                delay: std::time::Duration::from_millis(delay_ms),
                fail_first,
            }
        }
        fn calls(&self) -> Result<u32, std::io::Error> {
            self.calls.lock().map(|calls| *calls).map_err(|_| std::io::Error::other("mutex"))
        }
    }

    impl LlmProvider for CountingProvider {
        fn id(&self) -> &'static str {
            "counting"
        }
        fn capabilities(&self) -> ProviderCapabilities {
            ProviderCapabilities {
                structured_json: true,
                json_schema: false,
                streaming: false,
                max_context_tokens: Some(16_384),
            }
        }
        fn generate_structured(
            &self,
            request: &StructuredRequest,
        ) -> Result<StructuredResponse, LlmError> {
            let call = {
                let mut calls =
                    self.calls.lock().map_err(|_| LlmError::Provider("mutex".to_owned()))?;
                *calls += 1;
                *calls
            };
            std::thread::sleep(self.delay);
            if self.fail_first && call == 1 {
                return Err(LlmError::InvalidResponse("réponse tronquée".to_owned()));
            }
            Ok(StructuredResponse {
                provider_id: self.id().to_owned(),
                provider_profile_id: None,
                model: request.model.clone(),
                output_text: r#"{"final":true}"#.to_owned(),
                raw_response: None,
                usage: Some(crate::TokenUsage {
                    input_tokens: Some(10),
                    output_tokens: Some(5),
                    total_tokens: Some(15),
                    reasoning_tokens: None,
                }),
                finish_reason: Some("stop".to_owned()),
            })
        }
        fn manages_retry_policy(&self) -> bool {
            true
        }
    }

    struct RunHarness {
        _directory: tempfile::TempDir,
        vault: Vault,
        profile: ProviderProfile,
        engine: AiExecutionEngine,
        usage: Arc<crate::AiUsageStore>,
    }

    impl RunHarness {
        fn new() -> Result<Self, Box<dyn std::error::Error>> {
            let directory = tempfile::tempdir()?;
            let vault = Vault::initialize(directory.path().join("vault"), "UTC")?;
            let usage = Arc::new(crate::AiUsageStore::open_in_memory()?);
            let engine = AiExecutionEngine::new(ProviderRuntimeManager::new())
                .with_usage_store(Arc::clone(&usage));
            Ok(Self { _directory: directory, vault, profile: profile()?, engine, usage })
        }

        fn execute(
            &self,
            provider: &dyn LlmProvider,
            input: &Value,
            operation_id: Option<&str>,
            run: AiRunOptions<'_>,
        ) -> Result<(Value, AiExecutionReport), AiError> {
            self.engine.execute(AiExecutionRequest {
                vault: &self.vault,
                operation_id,
                profile: &self.profile,
                provider,
                strategy: &SmallOneShot,
                input,
                events: &crate::NoopAiEventSink,
                cancellation: None,
                run,
            })
        }
    }

    #[test]
    fn completed_operation_is_found_and_reused_without_any_provider_call()
    -> Result<(), Box<dyn std::error::Error>> {
        let harness = RunHarness::new()?;
        let provider = CountingProvider::new(0, false);
        let input = serde_json::json!({"source": "a"});
        let (first, report) = harness.execute(&provider, &input, None, AiRunOptions::default())?;
        assert!(!report.reused_result);
        let usage = report.usage.clone().ok_or("usage absent du rapport")?;
        assert_eq!(usage.request_count, 1);
        assert_eq!(usage.reported_total_tokens, 15);

        // Même entrées, sans identifiant : l'opération terminée est retrouvée.
        let (again, reused) = harness.execute(&provider, &input, None, AiRunOptions::default())?;
        assert_eq!(again, first);
        assert!(reused.reused_result);
        assert_eq!(reused.operation_id, report.operation_id);
        assert_eq!(provider.calls()?, 1, "aucun recalcul silencieux");

        let record = crate::AiRunStore::open(&harness.vault)
            .get(&report.operation_id)?
            .ok_or("manifeste d'opération absent")?;
        assert_eq!(record.state, crate::AiRunState::Completed);
        assert_eq!(record.operation_type, "telemetry_test");
        assert_eq!(record.executions, 1);
        Ok(())
    }

    #[test]
    fn changed_inputs_create_a_new_operation_unless_a_business_key_ties_them()
    -> Result<(), Box<dyn std::error::Error>> {
        let harness = RunHarness::new()?;
        let provider = CountingProvider::new(0, false);
        let (_, first) = harness.execute(
            &provider,
            &serde_json::json!({"v": 1}),
            None,
            AiRunOptions::default(),
        )?;
        let (_, changed) = harness.execute(
            &provider,
            &serde_json::json!({"v": 2}),
            None,
            AiRunOptions::default(),
        )?;
        assert_ne!(changed.operation_id, first.operation_id);
        assert!(!changed.reused_result);

        let keyed = AiRunOptions { business_key: Some("source-42"), ..AiRunOptions::default() };
        let (_, a) = harness.execute(&provider, &serde_json::json!({"v": 3}), None, keyed)?;
        let (_, b) = harness.execute(&provider, &serde_json::json!({"v": 4}), None, keyed)?;
        assert_eq!(b.operation_id, a.operation_id, "la clé métier relie les révisions");
        assert!(!b.reused_result, "entrées modifiées : le résultat précédent n'est pas servi");
        let record = crate::AiRunStore::open(&harness.vault)
            .get(&b.operation_id)?
            .ok_or("manifeste absent")?;
        assert_eq!(record.executions, 2);
        assert_eq!(record.business_key.as_deref(), Some("source-42"));
        Ok(())
    }

    #[test]
    fn explicit_recompute_creates_a_fresh_operation() -> Result<(), Box<dyn std::error::Error>> {
        let harness = RunHarness::new()?;
        let provider = CountingProvider::new(0, false);
        let input = serde_json::json!({"source": "a"});
        let (_, first) = harness.execute(&provider, &input, None, AiRunOptions::default())?;
        let recompute =
            AiRunOptions { policy: crate::AiRunPolicy::Recompute, ..AiRunOptions::default() };
        let (_, fresh) = harness.execute(&provider, &input, None, recompute)?;
        assert_ne!(fresh.operation_id, first.operation_id);
        assert_eq!(fresh.reused_checkpoints, 0);
        assert_eq!(provider.calls()?, 2);
        let refused = harness.execute(&provider, &input, Some(&first.operation_id), recompute);
        assert!(matches!(refused, Err(AiError::Configuration(_))));
        Ok(())
    }

    #[test]
    fn concurrent_executions_of_one_operation_never_call_the_provider_twice()
    -> Result<(), Box<dyn std::error::Error>> {
        let harness = RunHarness::new()?;
        let provider = CountingProvider::new(300, false);
        let input = serde_json::json!({"source": "a"});
        let operation_id = Uuid::now_v7().to_string();
        let (first, second) = std::thread::scope(|scope| {
            let first = scope.spawn(|| {
                harness.execute(&provider, &input, Some(&operation_id), AiRunOptions::default())
            });
            std::thread::sleep(std::time::Duration::from_millis(100));
            let second =
                harness.execute(&provider, &input, Some(&operation_id), AiRunOptions::default());
            (first.join(), second)
        });
        let first = first.map_err(|_| "thread paniqué")?;
        assert!(first.is_ok());
        assert!(matches!(second, Err(AiError::OperationInProgress(ref id)) if *id == operation_id));
        assert_eq!(provider.calls()?, 1);
        Ok(())
    }

    fn usage_sample(
        harness: &RunHarness,
        stage: &str,
        output_tokens: u64,
        finish_reason: &str,
    ) -> crate::AiUsageEvent {
        crate::AiUsageEvent {
            occurred_at: chrono::Utc::now(),
            operation_id: None,
            operation_type: SmallOneShot.operation_type().to_owned(),
            capability: "text_generation".to_owned(),
            provider_profile_id: harness.profile.id.clone(),
            provider_kind: harness.profile.kind.as_str().to_owned(),
            model: harness.profile.model.clone(),
            status: "succeeded".to_owned(),
            estimated_input_tokens: 100,
            reported_input_tokens: Some(100),
            reported_output_tokens: Some(output_tokens),
            reported_total_tokens: None,
            duration_ms: 1,
            retry_count: 0,
            record_kind: crate::AiUsageRecordKind::HttpAttempt,
            stage: Some(stage.to_owned()),
            unit_id: None,
            attempt_number: Some(1),
            failure_code: None,
            quota_wait_ms: 0,
            finish_reason: Some(finish_reason.to_owned()),
            cost: None,
            currency: None,
            pricing_version: None,
            reserved_output_tokens: None,
        }
    }

    #[test]
    fn output_estimation_is_calibrated_on_observed_usage_and_frozen_for_resumes()
    -> Result<(), Box<dyn std::error::Error>> {
        let harness = RunHarness::new()?;
        for _ in 0..4 {
            harness.usage.record(&usage_sample(&harness, "map", 40, "stop"))?;
        }
        // Une consolidation tronquée ajoute la marge de regroupement Reduce.
        harness.usage.record(&usage_sample(&harness, "reduce-0001", 40, "length"))?;
        let margin = harness.profile.model_contract.output_estimation.reduce_group_shrink_percent;
        let expected = u8::try_from((40 + u64::from(margin)).min(100))?;

        let provider = CountingProvider::new(0, true);
        let input = serde_json::json!({"source": "calibration"});
        assert!(harness.execute(&provider, &input, None, AiRunOptions::default()).is_err());
        let runs = crate::AiRunStore::open(&harness.vault);
        let record = runs.list()?.pop().ok_or("opération absente")?;
        assert_eq!(record.calibrated_output_percent, Some(expected));

        // De nouvelles mesures ne modifient pas les budgets d'une reprise.
        for _ in 0..20 {
            harness.usage.record(&usage_sample(&harness, "map", 95, "stop"))?;
        }
        let (_, report) = harness.execute(&provider, &input, None, AiRunOptions::default())?;
        assert_eq!(report.operation_id, record.operation_id);
        assert_eq!(report.calibrated_output_percent, Some(expected));
        let record = runs.get(&record.operation_id)?.ok_or("manifeste absent")?;
        assert_eq!(record.calibrated_output_percent, Some(expected));

        // Une nouvelle opération recalibre sur l'usage observé.
        let (_, fresh) = harness.execute(
            &provider,
            &serde_json::json!({"source": "autre"}),
            None,
            AiRunOptions::default(),
        )?;
        assert!(fresh.calibrated_output_percent.is_some_and(|percent| percent > expected));
        Ok(())
    }

    #[test]
    fn failed_operation_is_recorded_then_resumed_with_cumulative_usage()
    -> Result<(), Box<dyn std::error::Error>> {
        let harness = RunHarness::new()?;
        let provider = CountingProvider::new(0, true);
        let input = serde_json::json!({"source": "a"});
        let failed = harness.execute(&provider, &input, None, AiRunOptions::default());
        assert!(failed.is_err());
        let runs = crate::AiRunStore::open(&harness.vault);
        let record = runs.list()?.pop().ok_or("opération absente")?;
        assert_eq!(record.state, crate::AiRunState::Failed);
        assert!(record.failure_code.is_some());
        assert_eq!(runs.result(&record.operation_id)?, None);

        // Sans identifiant, l'opération incomplète aux mêmes entrées est reprise.
        let (_, report) = harness.execute(&provider, &input, None, AiRunOptions::default())?;
        assert_eq!(report.operation_id, record.operation_id);
        let record = runs.get(&record.operation_id)?.ok_or("manifeste absent")?;
        assert_eq!(record.state, crate::AiRunState::Completed);
        assert_eq!(record.executions, 2);
        let usage = report.usage.ok_or("usage absent")?;
        assert_eq!(usage.request_count, 2, "usage cumulé de toutes les exécutions");

        let by_operation = harness.usage.summary(&crate::AiUsageQuery {
            operation_id: Some(record.operation_id.clone()),
            provider_kind: Some("counting".to_owned()),
            ..crate::AiUsageQuery::default()
        })?;
        assert_eq!(by_operation.request_count, 2);
        let other = harness.usage.summary(&crate::AiUsageQuery {
            provider_kind: Some("gemini".to_owned()),
            ..crate::AiUsageQuery::default()
        })?;
        assert_eq!(other.request_count, 0);
        Ok(())
    }

    #[test]
    fn every_http_attempt_is_metered_priced_and_announced() -> Result<(), Box<dyn std::error::Error>>
    {
        let directory = tempfile::tempdir()?;
        let vault = Vault::initialize(directory.path().join("vault"), "UTC")?;
        let mut profile = profile()?;
        profile.retry_policy = crate::RetryPolicy {
            max_attempts: 2,
            base_delay_ms: 1,
            max_delay_ms: 1,
            jitter_percent: 0,
            ..crate::RetryPolicy::default()
        };
        profile.pricing = Some(crate::ProviderPricing {
            version: "2026-12".to_owned(),
            currency: "EUR".to_owned(),
            input_per_million: 1.0,
            output_per_million: 4.0,
        });
        let usage = Arc::new(crate::AiUsageStore::open_in_memory()?);
        let engine = AiExecutionEngine::new(ProviderRuntimeManager::new())
            .with_usage_store(Arc::clone(&usage));
        let provider = FlakyThenOkProvider(Mutex::new(0));
        let events = CollectingEventSink::default();
        let operation_id = Uuid::now_v7().to_string();
        engine.execute(AiExecutionRequest {
            vault: &vault,
            operation_id: Some(&operation_id),
            profile: &profile,
            provider: &provider,
            strategy: &SmallOneShot,
            input: &serde_json::json!({}),
            events: &events,
            cancellation: None,
            run: AiRunOptions::default(),
        })?;

        let attempts = usage.list(&crate::AiUsageQuery::default(), 10)?;
        assert_eq!(
            attempts.len(),
            2,
            "une ligne par tentative HTTP, aucune ligne logique en double"
        );
        let failed = attempts
            .iter()
            .find(|row| row.status == "failed")
            .ok_or("tentative échouée absente")?;
        assert_eq!(failed.failure_code.as_deref(), Some("HTTP 503"));
        assert_eq!(failed.attempt_number, Some(1));
        assert_eq!(failed.cost, None, "sans usage communiqué, aucun coût n'est inventé");
        let succeeded =
            attempts.iter().find(|row| row.status == "succeeded").ok_or("succès absent")?;
        assert_eq!(succeeded.attempt_number, Some(2));
        assert_eq!(succeeded.stage.as_deref(), Some("one_shot"));
        assert_eq!(succeeded.record_kind, crate::AiUsageRecordKind::HttpAttempt);
        let cost = succeeded.cost.ok_or("coût absent")?;
        assert!((cost - 0.003).abs() < 1e-12);
        assert_eq!(succeeded.pricing_version.as_deref(), Some("2026-12"));

        let emitted = events.0.lock().map_err(|_| std::io::Error::other("mutex"))?;
        let retry = emitted
            .iter()
            .find(|event| event.kind == AiEventKind::RetryScheduled)
            .ok_or("retry_scheduled absent")?;
        assert_eq!(retry.message.as_deref(), Some("HTTP 503"));
        let sequences = emitted.iter().map(|event| event.sequence).collect::<Vec<_>>();
        assert!(
            sequences.windows(2).all(|pair| pair[1] == pair[0] + 1),
            "séquence continue : {sequences:?}"
        );
        assert_eq!(sequences.first(), Some(&1));
        Ok(())
    }
}
