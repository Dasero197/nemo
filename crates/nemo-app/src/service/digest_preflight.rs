//! Préflight de `digest run` : avant toute génération, Nemo calcule l'empreinte
//! métier des entrées (sans appel IA) et décide face aux runs existants de la
//! séance : reprise, réutilisation, recalcul ou refus explicite.

use super::digest_strategy::DIGEST_OPERATION_TYPE;
use super::*;
use nemo_ai::{AiRoute, AiRunPolicy, ProviderProfile};

/// Action retenue par le préflight.
#[derive(Debug, Clone, PartialEq, Eq)]
enum DigestRunDecision {
    /// Nouveau run métier ; les runs listés sont d'abord abandonnés.
    Generate { policy: AiRunPolicy, abandon: Vec<DigestExistingRun> },
    /// Reprise d'un run incomplet existant.
    Resume(String),
    /// Run terminé aux mêmes entrées, renvoyé tel quel.
    Reuse(DigestExistingRun),
}

/// Refus d'un run dont le verrou est tenu par une autre commande : il n'est ni à
/// reprendre ni à abandonner, il faut attendre sa fin.
fn busy_run_message(run: &DigestExistingRun) -> String {
    format!(
        "le run Digest {} (job {}) {}",
        run.run_reference,
        run.job_reference,
        DIGEST_RUN_BUSY_REASON.strip_prefix("ce run ").unwrap_or(DIGEST_RUN_BUSY_REASON)
    )
}

fn blocking_incomplete_message(run: &DigestExistingRun) -> String {
    if run.locked {
        return busy_run_message(run);
    }
    let scope = if run.same_inputs {
        "sur les mêmes entrées"
    } else {
        "sur d'autres entrées (sources, consigne, niveau, profil ou modèle)"
    };
    if !run.can_resume {
        let reason = run.unavailable_reason.as_deref().unwrap_or("état incompatible");
        if !run.abandonable {
            let next = if run.locked {
                "attends la fin de l'autre commande, puis consulte `nemo digest runs list`"
            } else {
                "annule son job avec `nemo jobs cancel <job>`, puis consulte \
                 `nemo digest runs list`"
            };
            return format!(
                "un run Digest incomplet ({}, profil {} / {}, job {}) existe pour cette séance \
                 {scope} et ne peut pas être repris ni abandonné maintenant : {reason} ; {next}",
                run.run_reference, run.provider_profile_id, run.model, run.job_reference
            );
        }
        return format!(
            "un run Digest incomplet ({}, profil {} / {}) existe pour cette séance {scope} et ne \
             peut pas être repris : {reason} ; utilise `--abandon` pour l'abandonner et générer \
             sur les entrées actuelles",
            run.run_reference, run.provider_profile_id, run.model
        );
    }
    format!(
        "un run Digest incomplet ({}, profil {} / {}) existe pour cette séance {scope} ; \
         choisis `--resume {}` pour le reprendre avec ses entrées d'origine, ou `--abandon` \
         pour l'abandonner et générer sur les entrées actuelles",
        run.run_reference, run.provider_profile_id, run.model, run.run_reference
    )
}

/// Applique les règles de `digest run` au préflight. Fonction pure : aucune
/// écriture, aucun appel IA.
fn decide_digest_run(
    preflight: &DigestRunPreflight,
    mode: &DigestRunMode,
) -> Result<DigestRunDecision, AppError> {
    // Les runs de l'ancien pipeline ne sont ni reprenables ni bloquants.
    let mut blocking = preflight.incomplete.iter().filter(|run| !run.legacy_pipeline);
    match mode {
        DigestRunMode::Auto => {
            if let Some(run) = preflight.incomplete.iter().find(|run| run.same_inputs) {
                if run.can_resume {
                    return Ok(DigestRunDecision::Resume(run.run_reference.clone()));
                }
                if run.locked {
                    return Err(CoreError::Conflict(busy_run_message(run)).into());
                }
                return Err(CoreError::Conflict(format!(
                    "le run Digest incomplet {} porte sur les mêmes entrées mais ne peut pas être repris : {}",
                    run.run_reference,
                    run.unavailable_reason.as_deref().unwrap_or("état incompatible")
                ))
                .into());
            }
            if let Some(run) = blocking.next() {
                return Err(CoreError::Conflict(blocking_incomplete_message(run)).into());
            }
            Ok(preflight.completed.clone().map_or(
                DigestRunDecision::Generate {
                    policy: AiRunPolicy::ReuseOrResume,
                    abandon: Vec::new(),
                },
                DigestRunDecision::Reuse,
            ))
        }
        DigestRunMode::Reuse => {
            preflight.completed.clone().map(DigestRunDecision::Reuse).ok_or_else(|| {
                CoreError::Conflict(
                    "aucun run Digest terminé n'existe pour ces entrées ; rien à réutiliser"
                        .to_owned(),
                )
                .into()
            })
        }
        DigestRunMode::Recompute => match blocking.next() {
            Some(run) => Err(CoreError::Conflict(blocking_incomplete_message(run)).into()),
            None => Ok(DigestRunDecision::Generate {
                policy: AiRunPolicy::Recompute,
                abandon: Vec::new(),
            }),
        },
        DigestRunMode::Abandon => {
            if let Some(run) = blocking.find(|run| !run.abandonable) {
                if run.locked {
                    return Err(CoreError::Conflict(busy_run_message(run)).into());
                }
                return Err(CoreError::Conflict(format!(
                    "le run Digest {} ne peut pas être abandonné maintenant : {}",
                    run.run_reference,
                    run.unavailable_reason.as_deref().unwrap_or("état incompatible")
                ))
                .into());
            }
            Ok(DigestRunDecision::Generate {
                policy: AiRunPolicy::Recompute,
                abandon: preflight.incomplete.clone(),
            })
        }
        DigestRunMode::Resume { run_reference } => {
            Ok(DigestRunDecision::Resume(run_reference.trim().to_owned()))
        }
    }
}

fn manifest_string(manifest: &serde_json::Value, key: &str) -> Result<String, AppError> {
    manifest.get(key).and_then(serde_json::Value::as_str).map(str::to_owned).ok_or_else(|| {
        CoreError::Persistence(format!("manifeste de run digest sans champ `{key}`")).into()
    })
}

fn manifest_count(manifest: &serde_json::Value, key: &str) -> usize {
    manifest
        .get(key)
        .and_then(serde_json::Value::as_u64)
        .and_then(|value| usize::try_from(value).ok())
        .unwrap_or_default()
}

impl NemoApp {
    /// Cas d'usage typé du préflight de `digest run` : empreinte des entrées et
    /// runs existants de la séance, sans appel IA ni écriture.
    #[tracing::instrument(skip_all, fields(operation = "digest.preflight"))]
    pub fn preflight_digest_run_use_case(
        &self,
        input: &crate::RunDigestInput,
        profile: &ProviderProfile,
    ) -> Result<ApplicationResult<DigestRunPreflight>, AppError> {
        self.preflight_digest_run(input, profile).map(ApplicationResult::ok)
    }

    /// Calcule l'empreinte métier des entrées et classe les runs Digest de la
    /// séance : runs non aboutis et dernier run terminé aux mêmes entrées.
    pub fn preflight_digest_run(
        &self,
        input: &crate::RunDigestInput,
        profile: &ProviderProfile,
    ) -> Result<DigestRunPreflight, AppError> {
        let mut no_progress = |_event: ExecutionProgress| {};
        let prepared = self.prepare_digest_input(
            &input.session_reference,
            input.packet_reference.as_deref(),
            super::digest_input::DigestInputSpec {
                detail_level: input.detail_level,
                user_instructions: input.user_instructions.as_deref(),
                enrich: input.enrich,
            },
            None,
            &mut no_progress,
        )?;
        let session_id = prepared.session.id.to_string();
        let fingerprint = prepared.input_fingerprint;
        let same_inputs = |run_fingerprint: Option<&str>, profile_id: &str, model: &str| {
            run_fingerprint == Some(fingerprint.as_str())
                && profile_id == profile.id
                && model == profile.model
        };
        let incomplete = self
            .scan_unfinished_digest_runs(Some(&session_id))?
            .into_iter()
            .map(|summary| DigestExistingRun {
                same_inputs: !summary.legacy_pipeline
                    && same_inputs(
                        summary.digest_input_fingerprint.as_deref(),
                        &summary.provider_profile_id,
                        &summary.model,
                    ),
                session_id: summary.session_id,
                job_reference: summary.job_reference,
                run_id: summary.run_id,
                run_reference: summary.run_reference,
                provider_profile_id: summary.provider_profile_id,
                model: summary.model,
                packet_id: summary.packet_id,
                legacy_pipeline: summary.legacy_pipeline,
                validated_steps: summary.validated_steps,
                can_resume: summary.can_resume,
                abandonable: summary.abandonable,
                locked: summary.locked,
                unavailable_reason: summary.unavailable_reason,
            })
            .collect();

        let mut completed: Option<DigestExistingRun> = None;
        for job in self.digest_jobs_of_session(&session_id)? {
            if job.job_type != ProcessingJobType::Digest
                || job.state != JobState::Succeeded
                || job.target.target_id() != session_id
            {
                continue;
            }
            let details = self.show_processing_job(&job.id.to_string())?;
            let Some(run) = details.runs.last() else {
                continue;
            };
            let run_id = run.id.to_string();
            if run.state != ProcessingRunState::Succeeded
                || run.options.get("ai_operation_type").and_then(serde_json::Value::as_str)
                    != Some(DIGEST_OPERATION_TYPE)
                || !same_inputs(
                    run.options.get("digest_input_fingerprint").and_then(serde_json::Value::as_str),
                    &json_string_option(&run.options, "provider_profile_id"),
                    &json_string_option(&run.options, "model"),
                )
                || completed.as_ref().is_some_and(|latest| latest.run_id >= run_id)
            {
                continue;
            }
            // Un run sans manifeste lisible n'est pas réutilisable.
            if self.read_completed_digest_manifest(&session_id, &run_id).is_err() {
                continue;
            }
            completed = Some(DigestExistingRun {
                session_id: session_id.clone(),
                job_reference: details.job.id.short_ref(),
                run_reference: run.id.short_ref(),
                run_id,
                provider_profile_id: json_string_option(&run.options, "provider_profile_id"),
                model: json_string_option(&run.options, "model"),
                packet_id: json_string_option(&run.options, "packet_id"),
                same_inputs: true,
                legacy_pipeline: false,
                validated_steps: 0,
                can_resume: false,
                abandonable: false,
                locked: false,
                unavailable_reason: None,
            });
        }
        Ok(DigestRunPreflight {
            session_id,
            digest_input_fingerprint: fingerprint,
            completed,
            incomplete,
        })
    }

    /// Cas d'usage `digest run` : préflight puis génération, reprise ou
    /// réutilisation selon `input.mode` (voir [`DigestRunMode`]).
    #[tracing::instrument(skip_all, fields(operation = "digest.run", run_id = tracing::field::Empty, ai_operation_id = tracing::field::Empty))]
    pub fn run_digest_use_case(
        &self,
        input: &crate::RunDigestInput,
        route: AiRoute<'_>,
        progress: &mut ProgressCallback<'_>,
    ) -> Result<ApplicationResult<DigestRunOutcome>, AppError> {
        let decision = match &input.mode {
            // Une reprise explicite porte sur les entrées d'origine du run :
            // les entrées actuelles n'ont pas à être valides.
            DigestRunMode::Resume { run_reference } => {
                DigestRunDecision::Resume(run_reference.trim().to_owned())
            }
            mode => {
                progress(ExecutionProgress::activity("Recherche des runs Digest existants"));
                let preflight = self.preflight_digest_run(input, route.profile)?;
                decide_digest_run(&preflight, mode)?
            }
        };
        let outcome = match decision {
            DigestRunDecision::Reuse(existing) => {
                progress(ExecutionProgress::activity(format!(
                    "Entrées inchangées : run {} réutilisé sans appel fournisseur",
                    existing.run_reference
                )));
                self.existing_digest_run_outcome(&existing)?
            }
            DigestRunDecision::Resume(run_reference) => {
                progress(ExecutionProgress::activity(format!(
                    "Reprise du run incomplet {run_reference} : seules les étapes non validées sont rejouées"
                )));
                self.resume_digest_run_recorded(
                    &run_reference,
                    route,
                    input.detail_level,
                    input.workload.clone(),
                    progress,
                )?
            }
            DigestRunDecision::Generate { policy, abandon } => {
                let mut abandoned = Vec::with_capacity(abandon.len());
                for run in &abandon {
                    progress(ExecutionProgress::activity(format!(
                        "Abandon du run incomplet {}",
                        run.run_reference
                    )));
                    self.cancel_processing_job(&run.job_reference)?;
                    abandoned.push(run.run_reference.clone());
                }
                let mut outcome = self.generate_digest(input, route, policy, progress)?;
                outcome.abandoned_run_references = abandoned;
                outcome
            }
        };
        Ok(ApplicationResult::ok(outcome))
    }

    /// Cas d'usage typé d'inspection du plan Digest sans appel fournisseur.
    #[tracing::instrument(skip_all, fields(operation = "digest.plan.inspect"))]
    pub fn inspect_digest_plan_use_case(
        &self,
        input: &crate::InspectDigestPlanInput,
        route: AiRoute<'_>,
    ) -> Result<ApplicationResult<DigestPlanningReport>, AppError> {
        self.inspect_digest_plan(input, route).map(ApplicationResult::ok)
    }

    /// Plan à blanc du moteur pour les entrées qu'utiliserait `digest run` :
    /// même stratégie, même calibration, mêmes unités Map.
    pub fn inspect_digest_plan(
        &self,
        input: &crate::InspectDigestPlanInput,
        route: AiRoute<'_>,
    ) -> Result<DigestPlanningReport, AppError> {
        let mut no_progress = |_event: ExecutionProgress| {};
        let prepared = self.prepare_digest_input(
            &input.session_reference,
            input.packet_reference.as_deref(),
            super::digest_input::DigestInputSpec {
                detail_level: input.detail_level,
                user_instructions: input.user_instructions.as_deref(),
                enrich: input.enrich,
            },
            None,
            &mut no_progress,
        )?;
        let session_id = prepared.session.id.to_string();
        let packet_id = prepared.packet.packet_id.clone();
        let packet_sha256 = prepared.packet_sha256.clone();
        let digest_input_fingerprint = prepared.input_fingerprint.clone();
        let (plan, source_questions_plan, workload) =
            self.plan_digest_workload(prepared, route, input.enrich)?;
        let assessment = workload.assess(&input.thresholds);
        Ok(DigestPlanningReport {
            session_id,
            packet_id,
            packet_sha256,
            detail_level: input.detail_level.as_str().to_owned(),
            digest_input_fingerprint,
            plan,
            source_questions_plan,
            workload,
            assessment,
        })
    }

    /// Plans du digest et de l'extraction des questions des sources, jouée à chaque
    /// `digest run`, avec la charge qu'ils annoncent. Un échec du second plan ne
    /// doit pas empêcher le diagnostic : la charge le signale.
    pub(super) fn plan_digest_workload(
        &self,
        prepared: super::digest_input::PreparedDigestInput,
        route: AiRoute<'_>,
        enrich: bool,
    ) -> Result<
        (nemo_ai::AiExecutionPlan, Option<nemo_ai::AiExecutionPlan>, crate::AiWorkload),
        AppError,
    > {
        let strategy = super::digest_strategy::DigestStrategy::new(
            prepared.operation_input,
            route.profile.temperature,
        )?;
        let plan = route.plan(&strategy, &prepared.input_value)?;
        let source_questions_plan = self
            .source_questions_strategy(&prepared.packet, route.profile.temperature)
            .and_then(|(strategy, input_value)| {
                route.plan(&strategy, &input_value).map_err(AppError::from)
            })
            .ok();
        let workload =
            crate::AiWorkload::from_digest_plans(&plan, source_questions_plan.as_ref(), enrich);
        Ok((plan, source_questions_plan, workload))
    }

    /// Mesure la charge de `digest run` pour la décision qu'il prendrait, sans appel
    /// fournisseur ni écriture : un nouveau run, une reprise, ou une réutilisation
    /// qui n'envoie rien. Une erreur de plan donne une charge absente : le vrai run
    /// rapportera cette erreur lui-même.
    #[tracing::instrument(skip_all, fields(operation = "digest.run.assess"))]
    pub fn assess_digest_run_use_case(
        &self,
        input: &crate::RunDigestInput,
        route: AiRoute<'_>,
        thresholds: &crate::WorkloadThresholds,
    ) -> Result<ApplicationResult<crate::DigestRunAssessment>, AppError> {
        let decision = match &input.mode {
            DigestRunMode::Resume { run_reference } => {
                DigestRunDecision::Resume(run_reference.trim().to_owned())
            }
            mode => {
                let preflight = self.preflight_digest_run(input, route.profile)?;
                decide_digest_run(&preflight, mode)?
            }
        };
        let unmeasured =
            |decision| crate::DigestRunAssessment { decision, workload: None, assessment: None };
        let assessed = match decision {
            DigestRunDecision::Reuse(_) => unmeasured(crate::DigestRunPlanDecision::Reuse),
            DigestRunDecision::Resume(run_reference) => self
                .inspect_digest_resume_workload(
                    &run_reference,
                    route,
                    input.detail_level,
                    thresholds,
                )
                .unwrap_or_else(|_| {
                    unmeasured(crate::DigestRunPlanDecision::Resume {
                        run_reference,
                        validated_steps: 0,
                        stored: None,
                    })
                }),
            DigestRunDecision::Generate { .. } => {
                let planned = self.inspect_digest_plan(
                    &crate::InspectDigestPlanInput {
                        session_reference: input.session_reference.clone(),
                        packet_reference: input.packet_reference.clone(),
                        detail_level: input.detail_level,
                        user_instructions: input.user_instructions.clone(),
                        enrich: input.enrich,
                        thresholds: *thresholds,
                    },
                    route,
                );
                match planned {
                    Ok(report) => crate::DigestRunAssessment {
                        decision: crate::DigestRunPlanDecision::Generate,
                        workload: Some(report.workload),
                        assessment: Some(report.assessment),
                    },
                    Err(_) => unmeasured(crate::DigestRunPlanDecision::Generate),
                }
            }
        };
        Ok(ApplicationResult::ok(assessed))
    }

    fn read_completed_digest_manifest(
        &self,
        session_id: &str,
        run_id: &str,
    ) -> Result<(serde_json::Value, PathBuf), AppError> {
        let manifest_relative = PathBuf::from(".nemo/digests/runs")
            .join(session_id)
            .join(format!("run-{run_id}"))
            .join("manifest.json");
        let bytes = read_regular_file_limited(
            &self.vault.resolve_relative(&manifest_relative)?,
            MAX_DIGEST_REVIEW_ARTIFACT_BYTES,
        )?;
        let manifest: serde_json::Value = serde_json::from_slice(&bytes).map_err(|error| {
            CoreError::Persistence(format!("manifeste de run digest invalide : {error}"))
        })?;
        if manifest.get("status").and_then(serde_json::Value::as_str) != Some("needs_review")
            || manifest.get("ai_operation_type").and_then(serde_json::Value::as_str)
                != Some(DIGEST_OPERATION_TYPE)
        {
            return Err(CoreError::Conflict(
                "le manifeste du run digest ne décrit pas un résultat terminé".to_owned(),
            )
            .into());
        }
        Ok((manifest, manifest_relative))
    }

    /// Résultat d'un run terminé, renvoyé sans nouveau run ni appel IA. Rien
    /// n'est créé : les compteurs de questions sources créées restent à zéro.
    fn existing_digest_run_outcome(
        &self,
        existing: &DigestExistingRun,
    ) -> Result<DigestRunOutcome, AppError> {
        let session_id = existing.session_id.clone();
        let (manifest, manifest_relative) =
            self.read_completed_digest_manifest(&session_id, &existing.run_id)?;
        let files = manifest.get("files").cloned().unwrap_or_default();
        Ok(DigestRunOutcome {
            job_id: manifest_string(&manifest, "job_id")?,
            job_reference: existing.job_reference.clone(),
            run_id: existing.run_id.clone(),
            run_reference: existing.run_reference.clone(),
            session_id,
            session_title: manifest_string(&manifest, "session_title")?,
            packet_id: manifest_string(&manifest, "packet_id")?,
            provider_profile_id: manifest_string(&manifest, "provider_profile_id")?,
            provider_kind: manifest_string(&manifest, "provider_kind")?,
            model: manifest_string(&manifest, "model")?,
            provider_profiles_used: manifest
                .get("provider_profiles_used")
                .and_then(serde_json::Value::as_array)
                .map(|profiles| {
                    profiles
                        .iter()
                        .filter_map(serde_json::Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default(),
            item_count: manifest_count(&manifest, "item_count"),
            source_questions_created_count: 0,
            source_questions_revised_count: 0,
            source_questions_dropped: manifest
                .get("source_questions_dropped")
                .and_then(serde_json::Value::as_array)
                .map(|causes| {
                    causes.iter().filter_map(serde_json::Value::as_str).map(str::to_owned).collect()
                })
                .unwrap_or_default(),
            digest_items_dropped: manifest
                .get("digest_items_dropped")
                .and_then(serde_json::Value::as_array)
                .map(|causes| {
                    causes.iter().filter_map(serde_json::Value::as_str).map(str::to_owned).collect()
                })
                .unwrap_or_default(),
            enriched_item_count: manifest_count(&manifest, "enriched_item_count"),
            review_state: "needs_review".to_owned(),
            digest_path: manifest_string(&files, "digest")?,
            raw_response_path: manifest_string(&files, "raw_response")?,
            request_path: manifest_string(&files, "request")?,
            manifest_path: manifest_relative.to_string_lossy().into_owned(),
            disposition: DigestRunDisposition::ReusedExisting,
            abandoned_run_references: Vec::new(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn existing(
        reference: &str,
        same_inputs: bool,
        legacy: bool,
        can_resume: bool,
    ) -> DigestExistingRun {
        DigestExistingRun {
            session_id: "session".to_owned(),
            job_reference: format!("job-{reference}"),
            run_id: reference.to_owned(),
            run_reference: reference.to_owned(),
            provider_profile_id: "gemini".to_owned(),
            model: "model".to_owned(),
            packet_id: "packet".to_owned(),
            same_inputs,
            legacy_pipeline: legacy,
            validated_steps: 0,
            can_resume,
            abandonable: can_resume,
            locked: !can_resume,
            unavailable_reason: (!can_resume).then(|| "verrou tenu".to_owned()),
        }
    }

    /// Run vide : non reprenable mais abandonnable.
    fn empty_run(reference: &str) -> DigestExistingRun {
        DigestExistingRun {
            abandonable: true,
            locked: false,
            unavailable_reason: Some("le résultat était vide".to_owned()),
            ..existing(reference, false, false, false)
        }
    }

    fn preflight(
        completed: Option<DigestExistingRun>,
        incomplete: Vec<DigestExistingRun>,
    ) -> DigestRunPreflight {
        DigestRunPreflight {
            session_id: "session".to_owned(),
            digest_input_fingerprint: "fingerprint".to_owned(),
            completed,
            incomplete,
        }
    }

    fn conflict_message(result: Result<DigestRunDecision, AppError>) -> String {
        match result {
            Err(AppError::Core(CoreError::Conflict(message))) => message,
            other => format!("décision inattendue : {other:?}"),
        }
    }

    #[test]
    fn auto_generates_when_the_session_has_no_run() {
        assert_eq!(
            decide_digest_run(&preflight(None, Vec::new()), &DigestRunMode::Auto).ok(),
            Some(DigestRunDecision::Generate {
                policy: AiRunPolicy::ReuseOrResume,
                abandon: Vec::new()
            })
        );
    }

    #[test]
    fn auto_reuses_a_completed_run_with_the_same_inputs() {
        let completed = existing("done", true, false, false);
        assert_eq!(
            decide_digest_run(
                &preflight(Some(completed.clone()), Vec::new()),
                &DigestRunMode::Auto
            )
            .ok(),
            Some(DigestRunDecision::Reuse(completed))
        );
    }

    #[test]
    fn auto_resumes_an_incomplete_run_with_the_same_inputs_before_reusing() {
        let state = preflight(
            Some(existing("done", true, false, false)),
            vec![existing("other", false, true, false), existing("partial", true, false, true)],
        );
        assert_eq!(
            decide_digest_run(&state, &DigestRunMode::Auto).ok(),
            Some(DigestRunDecision::Resume("partial".to_owned()))
        );
    }

    #[test]
    fn auto_refuses_an_incomplete_run_on_changed_inputs() {
        let state = preflight(None, vec![existing("stale", false, false, true)]);
        let message = conflict_message(decide_digest_run(&state, &DigestRunMode::Auto));
        assert!(message.contains("--resume stale"), "{message}");
        assert!(message.contains("--abandon"), "{message}");
    }

    #[test]
    fn an_empty_blocking_run_advertises_abandon_but_not_resume() {
        let state = preflight(None, vec![empty_run("vide")]);
        for mode in [DigestRunMode::Recompute, DigestRunMode::Auto] {
            let message = conflict_message(decide_digest_run(&state, &mode));
            assert!(!message.contains("--resume"), "{message}");
            assert!(message.contains("le résultat était vide"), "{message}");
            assert!(message.contains("--abandon"), "{message}");
        }
    }

    #[test]
    fn a_blocking_run_in_an_incompatible_state_points_to_jobs_cancel() {
        let state = preflight(
            None,
            vec![DigestExistingRun {
                locked: false,
                unavailable_reason: Some("état incompatible".to_owned()),
                ..existing("fige", false, false, false)
            }],
        );
        let message = conflict_message(decide_digest_run(&state, &DigestRunMode::Auto));
        assert!(!message.contains("attends"), "{message}");
        assert!(!message.contains("--abandon"), "{message}");
        assert!(message.contains("nemo jobs cancel"), "{message}");
        assert!(message.contains("et ne peut pas"), "{message}");
    }

    #[test]
    fn a_locked_blocking_run_does_not_advertise_abandon() {
        let state = preflight(None, vec![existing("occupe", false, false, false)]);
        for mode in [DigestRunMode::Recompute, DigestRunMode::Auto] {
            let message = conflict_message(decide_digest_run(&state, &mode));
            assert!(!message.contains("--resume"), "{message}");
            assert!(!message.contains("--abandon"), "{message}");
            assert!(message.contains("est en cours dans une autre commande"), "{message}");
            assert!(message.contains("nemo jobs list"), "{message}");
            assert!(!message.contains("conflit : conflit"), "{message}");
        }
    }

    #[test]
    fn auto_refuses_a_locked_incomplete_run_with_the_same_inputs() {
        let state = preflight(None, vec![existing("busy", true, false, false)]);
        let message = conflict_message(decide_digest_run(&state, &DigestRunMode::Auto));
        assert!(message.contains("est en cours dans une autre commande"), "{message}");
    }

    #[test]
    fn an_abandon_refused_for_a_busy_run_says_to_wait() {
        let state = preflight(None, vec![existing("busy", false, false, false)]);
        let message = conflict_message(decide_digest_run(&state, &DigestRunMode::Abandon));
        assert!(message.contains("attends sa fin"), "{message}");
        assert!(message.contains("nemo jobs list"), "{message}");
        assert!(!message.contains("conflit : conflit"), "{message}");
        assert!(!message.contains("ne peut pas être abandonné"), "{message}");
    }

    #[test]
    fn legacy_runs_never_block_a_generation() {
        let state = preflight(None, vec![existing("legacy", false, true, false)]);
        assert_eq!(
            decide_digest_run(&state, &DigestRunMode::Auto).ok(),
            Some(DigestRunDecision::Generate {
                policy: AiRunPolicy::ReuseOrResume,
                abandon: Vec::new()
            })
        );
        assert_eq!(
            decide_digest_run(&state, &DigestRunMode::Recompute).ok(),
            Some(DigestRunDecision::Generate {
                policy: AiRunPolicy::Recompute,
                abandon: Vec::new()
            })
        );
    }

    #[test]
    fn recompute_ignores_a_completed_run_but_not_an_incomplete_one() {
        let completed = Some(existing("done", true, false, false));
        assert_eq!(
            decide_digest_run(&preflight(completed.clone(), Vec::new()), &DigestRunMode::Recompute)
                .ok(),
            Some(DigestRunDecision::Generate {
                policy: AiRunPolicy::Recompute,
                abandon: Vec::new()
            })
        );
        let state = preflight(completed, vec![existing("partial", true, false, true)]);
        let message = conflict_message(decide_digest_run(&state, &DigestRunMode::Recompute));
        assert!(message.contains("--abandon"), "{message}");
    }

    #[test]
    fn abandon_lists_every_incomplete_run_and_recomputes() {
        let incomplete =
            vec![existing("stale", false, false, true), existing("legacy", false, true, false)];
        assert_eq!(
            decide_digest_run(&preflight(None, incomplete.clone()), &DigestRunMode::Abandon).ok(),
            Some(DigestRunDecision::Generate {
                policy: AiRunPolicy::Recompute,
                abandon: incomplete
            })
        );
    }

    #[test]
    fn abandon_refuses_a_run_held_by_another_process() {
        let state = preflight(None, vec![existing("busy", false, false, false)]);
        let message = conflict_message(decide_digest_run(&state, &DigestRunMode::Abandon));
        assert!(message.contains("busy"), "{message}");
    }

    #[test]
    fn reuse_requires_a_completed_run() {
        let message = conflict_message(decide_digest_run(
            &preflight(None, Vec::new()),
            &DigestRunMode::Reuse,
        ));
        assert!(message.contains("rien à réutiliser"), "{message}");
    }
}
