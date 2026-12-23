//! Moteur d'exécution générique. Les stratégies métier ne définissent que la
//! sémantique ; budgets, segmentation, choix du mode, appels et checkpoints
//! restent de la responsabilité de cette crate.
use std::{
    collections::{BTreeSet, HashMap},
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

mod call;
mod error;
mod estimation;
mod output_budget;
mod packing;
mod planning;
mod reduce;
mod strategy;
mod telemetry;

pub use error::{AiError, failure_code_label};
pub use planning::{
    AiExecutionPlan, AiPlanDecision, AiPlannedMapUnit, AiPlannedReduce, AiPlannedRequest,
};
pub use strategy::{
    AiOperationStrategy, AiPromptTemplate, AiReduction, AiStageContext, AiStageInput, AiStageKind,
    AiStageResult, AiWorkItem,
};

use call::{CallSpec, request_fingerprint};
use estimation::{estimate_one_shot_output, estimate_output_by_percent, output_estimation_input};
use output_budget::{
    OutputLearning, escalate_output_budget, is_output_finish_reason, is_output_truncation,
    output_retry_cap_for_request,
};
use packing::{content_unit_id, shrink_reduce_fan_in};
use telemetry::{event, progress_event};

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

/// Empreinte des entrées d'une opération sur une route : type, version
/// sémantique, entrées et signature de la route.
fn input_fingerprint(
    profile: &ProviderProfile,
    provider: &dyn LlmProvider,
    strategy: &dyn AiOperationStrategy,
    input: &Value,
) -> Result<String, AiError> {
    let route = provider
        .routing_signature()
        .unwrap_or_else(|| format!("{}:{}:{}", profile.kind.as_str(), profile.id, profile.model));
    Ok(fingerprint(&(strategy.operation_type(), strategy.semantic_version(), input, route))?)
}

impl AiRoute<'_> {
    /// Vrai si une opération déjà terminée aux mêmes entrées serait servie telle
    /// quelle par `execute` avec la politique de réutilisation : aucun appel
    /// fournisseur ne serait fait.
    pub fn has_completed_result(
        &self,
        vault: &Vault,
        strategy: &dyn AiOperationStrategy,
        input: &Value,
    ) -> Result<bool, AiError> {
        let fingerprint = input_fingerprint(self.profile, self.provider, strategy, input)?;
        let runs = AiRunStore::open(vault);
        Ok(runs.find_latest(strategy.operation_type(), None, &fingerprint)?.is_some_and(|record| {
            record.state == AiRunState::Completed
                && record.report.is_some()
                && runs.result(&record.operation_id).ok().flatten().is_some()
        }))
    }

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

    /// Runtime partagé (quotas, concurrence, cooldowns) de ce moteur.
    pub(crate) const fn runtime_manager(&self) -> &ProviderRuntimeManager {
        &self.runtime_manager
    }

    /// Catalogue d'usage configuré, s'il existe.
    pub(crate) fn usage_store(&self) -> Option<&AiUsageStore> {
        self.usage_store.as_deref()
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
        validate_request(profile, provider, strategy)?;
        let runs = AiRunStore::open(vault);
        let input_fingerprint = input_fingerprint(profile, provider, strategy, input)?;
        // Réservation de l'identité avant de choisir l'identifiant : un second
        // lancement simultané des mêmes entrées attend son tour au lieu de payer
        // une seconde opération.
        let identity = fingerprint(&(
            strategy.operation_type(),
            run_options.business_key.unwrap_or(input_fingerprint.as_str()),
        ))?;
        // Un identifiant fourni par l'appelant est déjà exclusif par son verrou.
        let claim =
            if operation_id.is_none() { runs.try_claim(&identity)?.map(Some) } else { Some(None) };
        let Some(_claim) = claim else {
            return Err(AiError::OperationInProgress(strategy.operation_type().to_owned()));
        };
        let operation_id = match (operation_id, run_options.policy) {
            (Some(_), AiRunPolicy::Recompute | AiRunPolicy::RecomputeOrResume) => {
                return Err(AiError::Configuration(
                    "un recalcul complet crée une nouvelle opération : aucun identifiant ne doit être fourni".to_owned(),
                ));
            }
            (Some(id), AiRunPolicy::ReuseOrResume) => id.to_owned(),
            (None, AiRunPolicy::Recompute) => Uuid::now_v7().to_string(),
            (None, AiRunPolicy::RecomputeOrResume) => runs
                .find_latest(
                    strategy.operation_type(),
                    run_options.business_key,
                    &input_fingerprint,
                )?
                .filter(|record| record.state != AiRunState::Completed)
                .map_or_else(|| Uuid::now_v7().to_string(), |record| record.operation_id),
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
            // L'erreur d'origine prime sur un échec d'écriture du registre.
            if let Err(storage) =
                runs.finish_unsuccessfully(&lock, &operation_id, state, error.safe_failure_code())
            {
                tracing::warn!(error = %storage, "état final de l'opération IA non enregistré");
            }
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
        let expected_one_shot_output = estimate_one_shot_output(
            profile,
            strategy,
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

/// Vérifie la cohérence du profil, du fournisseur et de la stratégie avant tout accès disque ou réseau.
fn validate_request(
    profile: &ProviderProfile,
    provider: &dyn LlmProvider,
    strategy: &dyn AiOperationStrategy,
) -> Result<(), AiError> {
    profile.validate().map_err(|error| AiError::Configuration(error.to_string()))?;
    if !profile.supports(strategy.capability()) {
        return Err(AiError::Configuration(format!(
            "le profil `{}` ne supporte pas `{}`",
            profile.id,
            strategy.capability()
        )));
    }
    if !strategy.capability().uses_generation_budgets() {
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
    if provider
        .structured_output_mode()
        .is_some_and(|provider_mode| provider_mode != profile.effective_structured_output_mode())
    {
        return Err(LlmError::InvalidRequest(
            "le mode de sortie structurée du provider ne correspond pas au mode déclaré dans le profil".to_owned(),
        ).into());
    }
    if provider_capabilities.max_context_tokens.is_some_and(|provider_context| {
        profile.max_context_tokens.is_some_and(|profile_context| provider_context < profile_context)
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
    Ok(())
}

#[cfg(test)]
mod tests;
