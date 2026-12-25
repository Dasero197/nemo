//! Charge d'une opération IA multi-appels : combien d'appels fournisseur et de
//! jetons envoyés le plan annonce, rapportés à la taille des sources.
//!
//! Le calcul est pur : il lit les plans du moteur `nemo-ai` (aucun appel
//! fournisseur) et les compare à des seuils réglables. Les décisions
//! d'interaction (avertir, demander un accord, refuser) appartiennent à la CLI.

use nemo_ai::AiExecutionPlan;
use serde::{Deserialize, Serialize};

/// Nombre minimal d'appels pour que le rapport aux sources compte : un plan de
/// trois appels n'est pas « gros », même s'il relit trois fois une petite source.
pub const MIN_CALLS_FOR_AMPLIFICATION: u64 = 8;

/// Seuils par défaut, identiques aux valeurs livrées dans `config/defaults.json`
/// (un test de la CLI vérifie qu'ils ne divergent pas).
pub const DEFAULT_WARN_CALLS: u64 = 40;
pub const DEFAULT_CONFIRM_CALLS: u64 = 500;
pub const DEFAULT_WARN_AMPLIFICATION: u64 = 8;
pub const DEFAULT_CONFIRM_AMPLIFICATION: u64 = 20;

/// Charge planifiée d'une opération : appels et jetons annoncés par les plans.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AiWorkload {
    /// Appels des unités Map (un seul appel en One-Shot).
    pub map_calls: u64,
    /// Appels Reduce minimaux d'une consolidation par le modèle.
    pub reduce_calls: u64,
    /// Appels de l'extraction des questions des sources, jouée à chaque digest.
    pub source_questions_calls: u64,
    pub total_calls: u64,
    /// Jetons d'entrée envoyés, bornes hautes de tous les appels planifiés.
    pub planned_input_tokens: u64,
    /// Taille des sources en jetons, au moins 1.
    pub source_tokens: u64,
    /// Jetons envoyés rapportés aux sources, en dixièmes (`172` = 17,2 ×).
    pub amplification_tenths: u64,
    /// Jetons de sources que chaque appel Map peut porter.
    pub content_tokens_per_call: u32,
    /// Faux si le plan des questions des sources n'a pas pu être calculé.
    pub source_questions_planned: bool,
    /// L'enrichissement a lieu après le digest : ses appels ne sont pas comptés.
    pub enrichment_not_counted: bool,
    /// Part des consignes fixes dans la plus grande requête Map, en pourcents.
    pub fixed_instruction_percent: Option<u8>,
}

/// Seuils de la charge ; `0` désactive un seuil.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkloadThresholds {
    pub warn_calls: u64,
    pub confirm_calls: u64,
    pub warn_amplification: u64,
    pub confirm_amplification: u64,
}

impl Default for WorkloadThresholds {
    fn default() -> Self {
        Self {
            warn_calls: DEFAULT_WARN_CALLS,
            confirm_calls: DEFAULT_CONFIRM_CALLS,
            warn_amplification: DEFAULT_WARN_AMPLIFICATION,
            confirm_amplification: DEFAULT_CONFIRM_AMPLIFICATION,
        }
    }
}

/// Niveau d'une charge face aux seuils.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkloadLevel {
    Ok,
    Warning,
    ConfirmationRequired,
}

impl WorkloadLevel {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Warning => "warning",
            Self::ConfirmationRequired => "confirmation_required",
        }
    }
}

/// Dimension qui a déclenché le niveau.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkloadReason {
    Calls,
    Amplification,
}

/// Verdict de la charge face aux seuils.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkloadAssessment {
    pub level: WorkloadLevel,
    pub reasons: Vec<WorkloadReason>,
    pub thresholds: WorkloadThresholds,
}

/// Charge acceptée, consignée dans les options du run : une reprise ne
/// redemande rien tant que le plan ne grandit pas.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkloadRecord {
    pub total_calls: u64,
    pub amplification_tenths: u64,
    /// L'utilisateur a accepté cette charge (question ou `--yes`).
    pub confirmed: bool,
    pub level: WorkloadLevel,
}

impl WorkloadRecord {
    /// Vrai si `workload` dépasse la charge enregistrée : plus d'appels, ou un
    /// plus grand rapport aux sources.
    #[must_use]
    pub fn is_exceeded_by(&self, workload: &AiWorkload) -> bool {
        workload.total_calls > self.total_calls
            || workload.amplification_tenths > self.amplification_tenths
    }
}

fn tenths_of(planned_input_tokens: u64, source_tokens: u64) -> u64 {
    let tenths = u128::from(planned_input_tokens) * 10 / u128::from(source_tokens.max(1));
    u64::try_from(tenths).unwrap_or(u64::MAX)
}

impl AiWorkload {
    /// Charge d'un digest : son plan, plus celui des questions des sources qui
    /// s'exécute à chaque run. `source_questions` est absent si ce plan a échoué.
    #[must_use]
    pub fn from_digest_plans(
        digest: &AiExecutionPlan,
        source_questions: Option<&AiExecutionPlan>,
        enrichment_not_counted: bool,
    ) -> Self {
        let (map_calls, reduce_calls) = digest.map_and_reduce_calls();
        let source_questions_calls = source_questions.map_or(0, AiExecutionPlan::planned_calls);
        let planned_input_tokens = digest
            .planned_input_tokens()
            .saturating_add(source_questions.map_or(0, AiExecutionPlan::planned_input_tokens));
        // La borne haute de la requête One-Shot surestime légèrement les sources :
        // le rapport est conservateur.
        let source_tokens = digest.one_shot.input_tokens_upper_bound.max(1);
        Self {
            map_calls,
            reduce_calls,
            source_questions_calls,
            total_calls: map_calls
                .saturating_add(reduce_calls)
                .saturating_add(source_questions_calls),
            planned_input_tokens,
            source_tokens,
            amplification_tenths: tenths_of(planned_input_tokens, source_tokens),
            content_tokens_per_call: digest.budgets.map_input_tokens,
            source_questions_planned: source_questions.is_some(),
            enrichment_not_counted,
            fixed_instruction_percent: digest.fixed_instruction_percent(),
        }
    }

    /// Charge d'une opération à un seul plan (suggestion de sujets, génération
    /// de questions) : ni questions des sources, ni enrichissement.
    #[must_use]
    pub fn from_plan(plan: &AiExecutionPlan) -> Self {
        let mut workload = Self::from_digest_plans(plan, None, false);
        workload.source_questions_planned = false;
        workload
    }

    /// Verdict face aux seuils. Un appel unique n'est jamais « gros » ; le rapport
    /// aux sources ne compte qu'à partir de [`MIN_CALLS_FOR_AMPLIFICATION`] appels.
    #[must_use]
    pub fn assess(&self, thresholds: &WorkloadThresholds) -> WorkloadAssessment {
        let by_calls = level_at(self.total_calls, thresholds.warn_calls, thresholds.confirm_calls);
        let by_amplification = if self.total_calls >= MIN_CALLS_FOR_AMPLIFICATION {
            level_at(
                self.amplification_tenths,
                thresholds.warn_amplification.saturating_mul(10),
                thresholds.confirm_amplification.saturating_mul(10),
            )
        } else {
            WorkloadLevel::Ok
        };
        let level =
            if self.total_calls <= 1 { WorkloadLevel::Ok } else { by_calls.max(by_amplification) };
        let mut reasons = Vec::new();
        if level != WorkloadLevel::Ok {
            if by_calls == level {
                reasons.push(WorkloadReason::Calls);
            }
            if by_amplification == level {
                reasons.push(WorkloadReason::Amplification);
            }
        }
        WorkloadAssessment { level, reasons, thresholds: *thresholds }
    }

    /// Charge restante d'une reprise : appels et jetons mis à l'échelle de la part
    /// des étapes qui ne sont pas encore validées.
    #[must_use]
    pub fn remaining(&self, validated_steps: u64) -> Self {
        let total_steps = self.map_calls.saturating_add(self.reduce_calls);
        let remaining_steps = total_steps.saturating_sub(validated_steps);
        let scale = |value: u64| -> u64 {
            if total_steps == 0 {
                return value;
            }
            let scaled = u128::from(value) * u128::from(remaining_steps) / u128::from(total_steps);
            u64::try_from(scaled).unwrap_or(u64::MAX)
        };
        let map_calls = scale(self.map_calls);
        let reduce_calls = scale(self.reduce_calls);
        let source_questions_calls = scale(self.source_questions_calls);
        let planned_input_tokens = scale(self.planned_input_tokens);
        Self {
            map_calls,
            reduce_calls,
            source_questions_calls,
            total_calls: map_calls
                .saturating_add(reduce_calls)
                .saturating_add(source_questions_calls),
            planned_input_tokens,
            amplification_tenths: tenths_of(planned_input_tokens, self.source_tokens),
            ..self.clone()
        }
    }

    /// Enregistrement de cette charge pour les options d'un run.
    #[must_use]
    pub fn record(&self, assessment: &WorkloadAssessment, confirmed: bool) -> WorkloadRecord {
        WorkloadRecord {
            total_calls: self.total_calls,
            amplification_tenths: self.amplification_tenths,
            confirmed,
            level: assessment.level,
        }
    }
}

/// Niveau d'une mesure face à un seuil d'avertissement et un seuil d'accord ;
/// `0` désactive le seuil.
fn level_at(value: u64, warn: u64, confirm: u64) -> WorkloadLevel {
    if confirm > 0 && value >= confirm {
        WorkloadLevel::ConfirmationRequired
    } else if warn > 0 && value >= warn {
        WorkloadLevel::Warning
    } else {
        WorkloadLevel::Ok
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn workload(calls: u64, input: u64, source: u64) -> AiWorkload {
        AiWorkload {
            map_calls: calls,
            reduce_calls: 0,
            source_questions_calls: 0,
            total_calls: calls,
            planned_input_tokens: input,
            source_tokens: source,
            amplification_tenths: tenths_of(input, source),
            content_tokens_per_call: 1_000,
            source_questions_planned: true,
            enrichment_not_counted: false,
            fixed_instruction_percent: None,
        }
    }

    /// Seuils fixés pour ces tests de bornes, indépendants des valeurs livrées.
    fn thresholds() -> WorkloadThresholds {
        WorkloadThresholds {
            warn_calls: 40,
            confirm_calls: 200,
            warn_amplification: 6,
            confirm_amplification: 15,
        }
    }

    fn level(workload: &AiWorkload) -> WorkloadLevel {
        workload.assess(&thresholds()).level
    }

    #[test]
    fn calls_are_compared_at_the_warning_and_confirmation_boundaries() {
        // Rapport aux sources de 1 : seuls les appels comptent.
        assert_eq!(level(&workload(39, 1_000, 1_000)), WorkloadLevel::Ok);
        assert_eq!(level(&workload(40, 1_000, 1_000)), WorkloadLevel::Warning);
        assert_eq!(level(&workload(199, 1_000, 1_000)), WorkloadLevel::Warning);
        assert_eq!(level(&workload(200, 1_000, 1_000)), WorkloadLevel::ConfirmationRequired);
    }

    #[test]
    fn amplification_is_compared_on_tenths_and_needs_enough_calls() {
        // 8 appels : 5,9 × ne dit rien, 6,0 × avertit, 14,9 × avertit, 15,0 × demande.
        assert_eq!(level(&workload(8, 5_900, 1_000)), WorkloadLevel::Ok);
        assert_eq!(level(&workload(8, 6_000, 1_000)), WorkloadLevel::Warning);
        assert_eq!(level(&workload(8, 14_900, 1_000)), WorkloadLevel::Warning);
        assert_eq!(level(&workload(8, 15_000, 1_000)), WorkloadLevel::ConfirmationRequired);
        // Sept appels relisant dix fois la source ne sont pas un gros traitement.
        assert_eq!(level(&workload(7, 20_000, 1_000)), WorkloadLevel::Ok);
    }

    #[test]
    fn either_dimension_alone_is_enough_and_the_reasons_name_it() {
        let by_calls = workload(250, 1_000, 1_000).assess(&thresholds());
        assert_eq!(by_calls.reasons, vec![WorkloadReason::Calls]);
        let by_amplification = workload(10, 20_000, 1_000).assess(&thresholds());
        assert_eq!(by_amplification.level, WorkloadLevel::ConfirmationRequired);
        assert_eq!(by_amplification.reasons, vec![WorkloadReason::Amplification]);
        let both = workload(250, 300_000, 1_000).assess(&thresholds());
        assert_eq!(both.reasons, vec![WorkloadReason::Calls, WorkloadReason::Amplification]);
    }

    #[test]
    fn zero_disables_a_threshold() {
        let off = WorkloadThresholds {
            warn_calls: 0,
            confirm_calls: 0,
            warn_amplification: 0,
            confirm_amplification: 0,
        };
        assert_eq!(workload(5_000, 9_000_000, 1_000).assess(&off).level, WorkloadLevel::Ok);
        let confirm_off = WorkloadThresholds { confirm_calls: 0, ..thresholds() };
        assert_eq!(
            workload(5_000, 1_000, 1_000).assess(&confirm_off).level,
            WorkloadLevel::Warning
        );
    }

    #[test]
    fn a_single_call_is_never_large_and_an_empty_source_does_not_panic() {
        let strict = WorkloadThresholds {
            warn_calls: 1,
            confirm_calls: 1,
            warn_amplification: 1,
            confirm_amplification: 1,
        };
        assert_eq!(workload(1, 1_000, 1_000).assess(&strict).level, WorkloadLevel::Ok);
        let empty = workload(10, 5_000, 0);
        assert_eq!(empty.amplification_tenths, 50_000);
        assert_eq!(level(&empty), WorkloadLevel::ConfirmationRequired);
    }

    #[test]
    fn the_remaining_workload_scales_with_the_unvalidated_steps() {
        let mut full = workload(100, 100_000, 10_000);
        full.reduce_calls = 20;
        full.source_questions_calls = 10;
        full.total_calls = 130;
        // 120 étapes Map et Reduce, 90 validées : il en reste le quart.
        let rest = full.remaining(90);
        assert_eq!(rest.map_calls, 25);
        assert_eq!(rest.reduce_calls, 5);
        assert_eq!(rest.total_calls, 25 + 5 + 2);
        assert_eq!(rest.planned_input_tokens, 25_000);
        assert_eq!(rest.source_tokens, 10_000);
        assert_eq!(full.remaining(120).total_calls, 0);
        assert_eq!(full.remaining(0), full);
    }

    #[test]
    fn the_default_thresholds_follow_the_measured_plans() {
        // Appels et rapport (en dixièmes) mesurés par `digest_workload_calibration`
        // avec les budgets par défaut ; voir docs/digest-adaptive-budget.md.
        let measured = [
            // (appels, rapport, niveau attendu) : cours de 33k, 95k et 276k jetons.
            (463, 517, WorkloadLevel::ConfirmationRequired), // 24k, 33k
            (254, 295, WorkloadLevel::ConfirmationRequired), // 32k, 33k
            (79, 109, WorkloadLevel::Warning),               // 64k, 33k
            (37, 65, WorkloadLevel::Ok),                     // 128k, 33k
            (823, 328, WorkloadLevel::ConfirmationRequired), // 32k, 95k
            (240, 120, WorkloadLevel::Warning),              // 64k, 95k
            (109, 69, WorkloadLevel::Warning),               // 128k, 95k
            (2569, 355, WorkloadLevel::ConfirmationRequired), // 32k, 276k
            (883, 146, WorkloadLevel::ConfirmationRequired), // 64k, 276k
            (399, 85, WorkloadLevel::Warning),               // 128k, 276k
        ];
        for (calls, tenths, expected) in measured {
            let workload = workload(calls, tenths * 100, 1_000);
            assert_eq!(
                workload.assess(&WorkloadThresholds::default()).level,
                expected,
                "{calls} appels, {tenths} dixièmes"
            );
        }
    }

    #[test]
    fn a_record_is_exceeded_by_a_larger_plan_only() {
        let base = workload(250, 250_000, 1_000);
        let assessment = base.assess(&thresholds());
        let record = base.record(&assessment, true);
        assert!(!record.is_exceeded_by(&base));
        assert!(record.is_exceeded_by(&workload(251, 250_000, 1_000)));
        assert!(record.is_exceeded_by(&workload(250, 260_000, 1_000)));
        assert!(!record.is_exceeded_by(&workload(10, 1_000, 1_000)));
    }
}
