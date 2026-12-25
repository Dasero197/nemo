//! Garde des traitements IA volumineux : avertit, demande l'accord de l'utilisateur
//! ou refuse sans terminal, avant tout appel fournisseur.

use super::*;
use crate::cli::handlers::{
    WorkloadNoticeContext, WorkloadOperation, workload_declined_message, workload_notice_model,
    workload_question, workload_refusal_message,
};
use nemo_app::{AiWorkload, WorkloadAssessment, WorkloadLevel, WorkloadRecord};

/// Ce que la garde décide d'un traitement, selon son niveau et la situation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum WorkloadGate {
    /// Charge normale : rien à dire.
    Proceed,
    /// Avertissement sur la sortie d'erreur, puis le traitement se lance.
    ProceedWithNotice,
    /// Question à l'utilisateur dans un terminal.
    Ask,
    /// Pas de terminal ni de `--yes` : le traitement ne se lance pas.
    RefuseNeedsYes,
}

/// Table de décision : seul le niveau « accord requis » peut bloquer.
pub(super) const fn workload_gate(
    level: WorkloadLevel,
    can_ask: bool,
    yes: bool,
    already_confirmed: bool,
) -> WorkloadGate {
    match level {
        WorkloadLevel::Ok => WorkloadGate::Proceed,
        WorkloadLevel::Warning => WorkloadGate::ProceedWithNotice,
        WorkloadLevel::ConfirmationRequired => {
            if yes || already_confirmed {
                WorkloadGate::ProceedWithNotice
            } else if can_ask {
                WorkloadGate::Ask
            } else {
                WorkloadGate::RefuseNeedsYes
            }
        }
    }
}

/// Issue de la garde : lancer avec la charge à consigner, ou rien faire.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum WorkloadOutcome {
    Go(Option<WorkloadRecord>),
    Cancelled,
}

/// Mesure à garder : charge entière du plan, charge restante à envoyer et verdict
/// sur celle-ci.
pub(super) struct WorkloadCheck<'a> {
    pub(super) full: &'a AiWorkload,
    pub(super) effective: &'a AiWorkload,
    pub(super) assessment: &'a WorkloadAssessment,
    /// L'accord est déjà consigné et le plan n'a pas grandi (reprise).
    pub(super) already_confirmed: bool,
    pub(super) context: &'a WorkloadNoticeContext<'a>,
}

/// Applique la garde : avis sur la sortie d'erreur, question ou refus. Un refus est
/// une erreur (code de sortie 2) ; un « non » dans un terminal annule sans erreur.
pub(super) fn guard_workload(
    cli: &DispatchOptions,
    check: &WorkloadCheck<'_>,
) -> Result<WorkloadOutcome> {
    let level = check.assessment.level;
    let gate = workload_gate(
        level,
        can_ask(cli.json, cli.no_interactive),
        cli.yes,
        check.already_confirmed,
    );
    let notice = || workload_notice_model(check.effective, check.assessment, check.context);
    let confirmed = match gate {
        WorkloadGate::Proceed => check.already_confirmed,
        WorkloadGate::ProceedWithNotice => {
            let class = match level {
                WorkloadLevel::ConfirmationRequired => {
                    super::output::PresentationEventClass::Warning
                }
                _ => super::output::PresentationEventClass::Notification,
            };
            if check.already_confirmed && !cli.yes {
                // Accord déjà donné : une seule ligne, sans redemander ni répéter l'avis.
                if let Some(resume) = check.context.resume {
                    super::output::emit_notice_to_stderr(
                        false,
                        super::output::PresentationEventClass::Notification,
                        &format!(
                            "{} {} ; il en reste environ {}.",
                            crate::cli::handlers::count_noun(
                                resume.validated_steps,
                                "étape déjà validée",
                                "étapes déjà validées"
                            ),
                            if resume.validated_steps <= 1 {
                                "n'est pas rejouée"
                            } else {
                                "ne sont pas rejouées"
                            },
                            crate::cli::handlers::count_noun(
                                resume.remaining_calls,
                                "appel",
                                "appels"
                            ),
                        ),
                        "Reprise",
                        nemo_core::BadgeTone::Info,
                    )?;
                }
            } else {
                super::output::emit_event_to_stderr(false, class, &notice())?;
            }
            level == WorkloadLevel::ConfirmationRequired
        }
        WorkloadGate::Ask => {
            super::output::emit_event_to_stderr(
                false,
                super::output::PresentationEventClass::Warning,
                &notice(),
            )?;
            let question = workload_question(
                check.effective,
                check.context.operation,
                check.context.resume.is_some(),
            );
            if !prompt_yes_no(&question)? {
                let (message, label) = workload_declined_message(check.context);
                super::output::emit_notice_to_stderr(
                    false,
                    super::output::PresentationEventClass::Notification,
                    &message,
                    &label,
                    nemo_core::BadgeTone::Info,
                )?;
                return Ok(WorkloadOutcome::Cancelled);
            }
            true
        }
        WorkloadGate::RefuseNeedsYes => {
            super::output::emit_event_to_stderr(
                false,
                super::output::PresentationEventClass::Error,
                &notice(),
            )?;
            bail!("{}", workload_refusal_message(check.effective, check.context));
        }
    };
    let confirmed = confirmed || check.already_confirmed;
    Ok(WorkloadOutcome::Go(match level {
        WorkloadLevel::Ok if !confirmed => None,
        _ => Some(check.full.record(check.assessment, confirmed)),
    }))
}

/// Garde d'une opération à un seul plan (suggestion de topics, génération de
/// questions). `Ok(false)` : l'utilisateur a refusé dans un terminal.
pub(super) fn guard_single_plan(
    cli: &DispatchOptions,
    workload: &AiWorkload,
    thresholds: &nemo_app::WorkloadThresholds,
    context: &WorkloadNoticeContext<'_>,
) -> Result<bool> {
    let assessment = workload.assess(thresholds);
    let outcome = guard_workload(
        cli,
        &WorkloadCheck {
            full: workload,
            effective: workload,
            assessment: &assessment,
            already_confirmed: false,
            context,
        },
    )?;
    Ok(matches!(outcome, WorkloadOutcome::Go(_)))
}

/// Le profil est-il un serveur Ollama, dont la fenêtre se règle par `set-context-limit` ?
pub(super) fn is_ollama(profile: &nemo_ai::ProviderProfile) -> bool {
    profile.kind == nemo_ai::ProviderKind::Ollama
}

/// Opération IA et commandes d'une garde, pour les trois traitements.
pub(super) fn notice_context<'a>(
    operation: WorkloadOperation,
    target: &'a str,
    accept_command: String,
    profile: &'a nemo_ai::ProviderProfile,
    enrichment: bool,
    resume: Option<crate::cli::handlers::WorkloadResume>,
) -> WorkloadNoticeContext<'a> {
    WorkloadNoticeContext {
        operation,
        target,
        accept_command,
        profile_id: &profile.id,
        ollama: is_ollama(profile),
        enrichment,
        resume,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_gate_follows_the_truth_table() {
        for level in
            [WorkloadLevel::Ok, WorkloadLevel::Warning, WorkloadLevel::ConfirmationRequired]
        {
            for can_ask in [false, true] {
                for yes in [false, true] {
                    for confirmed in [false, true] {
                        let gate = workload_gate(level, can_ask, yes, confirmed);
                        let expected = match level {
                            WorkloadLevel::Ok => WorkloadGate::Proceed,
                            WorkloadLevel::Warning => WorkloadGate::ProceedWithNotice,
                            WorkloadLevel::ConfirmationRequired if yes || confirmed => {
                                WorkloadGate::ProceedWithNotice
                            }
                            WorkloadLevel::ConfirmationRequired if can_ask => WorkloadGate::Ask,
                            WorkloadLevel::ConfirmationRequired => WorkloadGate::RefuseNeedsYes,
                        };
                        assert_eq!(
                            gate, expected,
                            "{level:?} ask={can_ask} yes={yes} ok={confirmed}"
                        );
                    }
                }
            }
        }
    }
}
