//! Génération de brouillons de questions à partir d'un digest, via le moteur d'IA.

use super::assistance_runs::apply_engine_fields;
use super::question_drafts_strategy::{
    QUESTION_DRAFTS_OPERATION_TYPE, QUESTION_DRAFTS_SEMANTIC_VERSION, QuestionDraftsInput,
    QuestionDraftsStrategy, QuestionTopic,
};
use super::*;

/// Dossier des générations de questions dans le vault.
const QUESTION_DRAFT_RUNS_DIRECTORY: &str = ".nemo/assistance/question-drafts";

impl NemoApp {
    /// Cas d'usage typé de génération de brouillons avec fournisseur injecté.
    #[tracing::instrument(skip_all, fields(operation = "questions.generate", run_id = tracing::field::Empty, ai_operation_id = tracing::field::Empty))]
    pub fn generate_question_drafts_for_digest_use_case(
        &self,
        input: &crate::GenerateQuestionDraftsInput,
        route: nemo_ai::AiRoute<'_>,
        progress: &mut ProgressCallback<'_>,
    ) -> Result<ApplicationResult<QuestionDraftGenerationOutcome>, AppError> {
        progress(ExecutionProgress::activity(
            "Préparation des questions à partir du Digest approuvé",
        ));
        let outcome = self.generate_question_drafts_for_digest_with_progress(
            &input.run_reference,
            &input.topic_references,
            input.max_questions,
            input.recompute,
            route,
            progress,
        )?;
        progress(ExecutionProgress::activity(format!(
            "Questions candidates enregistrées : {}",
            outcome.generated_count,
        )));
        Ok(ApplicationResult::ok(outcome))
    }

    /// Génère une question au plus par concept approuvé, uniquement depuis les
    /// preuves du digest et les topics acceptés pour sa séance.
    pub fn generate_question_drafts_for_digest(
        &self,
        run_reference: &str,
        topic_references: &[String],
        max_questions: usize,
        route: nemo_ai::AiRoute<'_>,
    ) -> Result<QuestionDraftGenerationOutcome, AppError> {
        let mut no_progress = |_event: ExecutionProgress| {};
        self.generate_question_drafts_for_digest_with_progress(
            run_reference,
            topic_references,
            max_questions,
            false,
            route,
            &mut no_progress,
        )
    }

    /// Sans `recompute`, des entrées identiques (éléments approuvés, topics,
    /// plafond, profil et modèle) renvoient la génération précédente sans appel
    /// ni écriture. Avec `recompute`, une nouvelle opération est calculée ; les
    /// énoncés déjà présents dans la banque ne sont pas recréés.
    fn generate_question_drafts_for_digest_with_progress(
        &self,
        run_reference: &str,
        topic_references: &[String],
        max_questions: usize,
        recompute: bool,
        route: nemo_ai::AiRoute<'_>,
        progress: &mut ProgressCallback<'_>,
    ) -> Result<QuestionDraftGenerationOutcome, AppError> {
        progress(ExecutionProgress::activity("Validation du Digest et des topics approuvés"));
        let (provider_profile, provider) = (route.profile, route.provider);
        provider_profile
            .validate()
            .map_err(|error| nemo_ai::LlmError::InvalidRequest(error.to_string()))?;
        // Valide le plafond demandé avant tout appel.
        question_draft_generation_schema(max_questions)?;
        if provider.id() != provider_profile.kind.as_str() {
            return Err(nemo_ai::LlmError::InvalidRequest(
                "l'adaptateur ne correspond pas au type du profil fournisseur".to_owned(),
            )
            .into());
        }
        if !provider.capabilities().structured_json {
            return Err(nemo_ai::LlmError::Unsupported(
                "le fournisseur ne prend pas en charge les sorties JSON structurées".to_owned(),
            )
            .into());
        }
        ensure_nemo_ai_route(provider)?;

        let QuestionDraftContext { location, input, input_value, mut existing_prompt_keys } =
            self.prepare_question_draft_input(run_reference, topic_references, max_questions)?;

        let generation_id = Uuid::now_v7().to_string();
        let run_directory = PathBuf::from(QUESTION_DRAFT_RUNS_DIRECTORY).join(&generation_id);
        let input_relative = run_directory.join("input.json");
        let output_relative = run_directory.join("drafts.json");
        let manifest_relative = run_directory.join("manifest.json");
        let relative_path = |path: &Path| path.to_string_lossy().replace('\\', "/");
        let input_path = relative_path(&input_relative);
        let output_path = relative_path(&output_relative);
        let manifest_path = relative_path(&manifest_relative);
        let created_at = Utc::now().to_rfc3339();

        let write_json = |path: &Path, value: &serde_json::Value| -> Result<(), AppError> {
            let bytes = serde_json::to_vec_pretty(value).map_err(|error| {
                CoreError::Persistence(format!("sérialisation d'un artefact questions : {error}"))
            })?;
            self.write_new_digest_artifact(path, &bytes)
        };
        // Le dossier n'est créé qu'une fois le moteur revenu : un résultat
        // réutilisé ne laisse aucune trace.
        let create_run_directory = || -> Result<(), AppError> {
            self.vault.ensure_directory(&run_directory)?;
            write_json(
                &input_relative,
                &serde_json::json!({
                    "schema_version": 2,
                    "artifact_kind": "question_draft_generation_input",
                    "generation_id": generation_id,
                    "digest_run_reference": location.run_id.short_ref(),
                    "input": input_value,
                }),
            )
        };
        let manifest_base = |status: &str| {
            serde_json::json!({
                "schema_version": 2,
                "artifact_kind": "question_draft_generation",
                "generation_id": generation_id,
                "ai_operation_type": QUESTION_DRAFTS_OPERATION_TYPE,
                "digest_run_reference": location.run_id.short_ref(),
                "session_id": location.session_id,
                "course_id": location.course.id.to_string(),
                "provider_profile_id": route.profile.id,
                "provider_kind": route.profile.kind.as_str(),
                "model": route.profile.model,
                "prompt_version": QUESTION_DRAFT_GENERATION_PROMPT_VERSION,
                "semantic_version": QUESTION_DRAFTS_SEMANTIC_VERSION,
                "max_questions": max_questions,
                "status": status,
                "created_at": created_at,
            })
        };

        let strategy = QuestionDraftsStrategy::new(input, route.profile.temperature);
        let interrupted = std::cell::Cell::new(false);
        let cancellation_text = AppError::from(nemo_ai::AiError::Cancelled).to_string();
        let (outcome, observed_operation_id) =
            super::ai_engine_call::execute_on_engine_noting_cancellation(
                super::ai_engine_call::EngineCall {
                    vault: &self.vault,
                    route,
                    strategy: &strategy,
                    input: &input_value,
                    operation_id: None,
                    policy: if recompute {
                        nemo_ai::AiRunPolicy::Recompute
                    } else {
                        nemo_ai::AiRunPolicy::ReuseOrResume
                    },
                    label: "Génération IA des questions candidates",
                },
                &generation_id,
                progress,
                |cancelled_operation_id| {
                    // Le manifeste est écrit tant que l'activité d'arrêt est déclarée :
                    // après, un arrêt confirmé quitte le processus. Une génération de
                    // questions peut se reprendre : la relance réutilise les lots Map validés.
                    interrupted.set(true);
                    if create_run_directory().is_ok() {
                        let mut manifest = manifest_base("interrupted");
                        manifest["ai_operation_id"] = serde_json::json!(cancelled_operation_id);
                        manifest["failure"] = serde_json::json!(cancellation_text);
                        manifest["files"] = serde_json::json!({"input": input_path});
                        let _ = write_json(&manifest_relative, &manifest);
                    }
                },
            );
        let (value, report) = match outcome {
            Ok(result) => result,
            Err(error) if interrupted.get() => return Err(error.into()),
            Err(error) => {
                create_run_directory()?;
                let mut manifest = manifest_base("failed");
                manifest["ai_operation_id"] = serde_json::json!(observed_operation_id);
                manifest["failure"] = serde_json::json!(truncate_failure_message(
                    &nemo_core::redact_secrets(&error.to_string())
                ));
                manifest["files"] = serde_json::json!({"input": input_path});
                write_json(&manifest_relative, &manifest)?;
                return Err(error.into());
            }
        };
        if report.reused_result
            && let Some((previous_manifest_path, previous)) = self.find_assistance_manifest(
                QUESTION_DRAFT_RUNS_DIRECTORY,
                &report.operation_id,
                "valid",
            )?
        {
            progress(ExecutionProgress::informational(
                "Entrées identiques : génération précédente renvoyée sans appel IA (`--recompute` pour recalculer)",
            ));
            let questions = serde_json::from_value::<Vec<GeneratedQuestionDraftSummary>>(
                previous["questions"].clone(),
            )
            .map_err(|error| {
                CoreError::Persistence(format!("manifeste de questions illisible : {error}"))
            })?;
            let count = |key: &str| {
                previous[key].as_u64().and_then(|value| usize::try_from(value).ok()).unwrap_or(0)
            };
            return Ok(QuestionDraftGenerationOutcome {
                generation_id: previous["generation_id"].as_str().unwrap_or_default().to_owned(),
                digest_run_reference: location.run_id.short_ref(),
                session_id: location.session_id,
                session_title: location.session.title,
                course_reference: location.course.id.short_ref(),
                provider_profile_id: route.profile.id.clone(),
                provider_kind: route.profile.kind.as_str().to_owned(),
                model: route.profile.model.clone(),
                max_questions,
                generated_count: count("generated_count"),
                duplicate_count: count("duplicate_count"),
                dropped_reasons: serde_json::from_value(previous["dropped_questions"].clone())
                    .unwrap_or_default(),
                questions,
                manifest_path: previous_manifest_path,
                reused_existing: true,
            });
        }
        create_run_directory()?;
        let batch = super::question_drafts_strategy::stage_batch(&value)?;
        let dropped_reasons = batch.dropped.clone();
        let parsed_batch = serde_json::to_value(&batch).map_err(|error| {
            CoreError::Persistence(format!("sérialisation des questions parsées : {error}"))
        })?;
        write_json(&output_relative, &parsed_batch)?;
        let engine_fields =
            |manifest: &mut serde_json::Value| apply_engine_fields(manifest, &report);

        let (payloads, duplicate_count) =
            build_question_payloads(batch, &mut existing_prompt_keys)?;
        let mut summaries = Vec::with_capacity(payloads.len());
        for payload in payloads {
            let (question, version) = match self
                .repository
                .create_question_draft(location.course.id, &payload)
            {
                Ok(created) => created,
                Err(error) => {
                    let mut manifest = manifest_base("partial_failure");
                    engine_fields(&mut manifest);
                    manifest["persisted_count"] = serde_json::json!(summaries.len());
                    manifest["failure"] = serde_json::json!(truncate_failure_message(
                        &nemo_core::redact_secrets(&error.to_string())
                    ));
                    manifest["files"] =
                        serde_json::json!({"input": input_path, "drafts": output_path});
                    write_json(&manifest_relative, &manifest)?;
                    return Err(CoreError::Persistence(format!(
                        "échec de persistance après la création de {} question(s) brouillon : {error}",
                        summaries.len()
                    ))
                    .into());
                }
            };
            summaries.push(GeneratedQuestionDraftSummary {
                question_reference: question.id.short_ref(),
                version_reference: version.id.short_ref(),
                question_type: question.question_type.to_string(),
                prompt: payload.prompt,
            });
        }

        let mut manifest = manifest_base("valid");
        engine_fields(&mut manifest);
        manifest["schema_version_response"] =
            serde_json::json!(QUESTION_DRAFT_GENERATION_SCHEMA_VERSION);
        manifest["generated_count"] = serde_json::json!(summaries.len());
        manifest["duplicate_count"] = serde_json::json!(duplicate_count);
        manifest["dropped_questions"] = serde_json::json!(dropped_reasons);
        manifest["questions"] = serde_json::json!(summaries);
        manifest["files"] = serde_json::json!({"input": input_path, "drafts": output_path});
        write_json(&manifest_relative, &manifest)?;
        progress(ExecutionProgress::activity(format!(
            "Questions candidates validées : {}",
            summaries.len(),
        )));

        Ok(QuestionDraftGenerationOutcome {
            generation_id,
            digest_run_reference: location.run_id.short_ref(),
            session_id: location.session_id,
            session_title: location.session.title,
            course_reference: location.course.id.short_ref(),
            provider_profile_id: route.profile.id.clone(),
            provider_kind: route.profile.kind.as_str().to_owned(),
            model: route.profile.model.clone(),
            max_questions,
            generated_count: summaries.len(),
            duplicate_count,
            dropped_reasons,
            questions: summaries,
            manifest_path,
            reused_existing: false,
        })
    }
}

fn build_question_payloads(
    batch: QuestionDraftBatch,
    existing_prompt_keys: &mut HashSet<String>,
) -> Result<(Vec<QuestionPayload>, usize), AppError> {
    let mut payloads = Vec::new();
    let mut duplicate_count = 0_usize;
    for proposal in batch.questions {
        let normalized_prompt = normalize_question_prompt(&proposal.prompt);
        if !existing_prompt_keys.insert(normalized_prompt) {
            duplicate_count = duplicate_count.saturating_add(1);
            continue;
        }
        let question_type = QuestionType::from_str(&proposal.question_type)?;
        let options = proposal
            .options
            .into_iter()
            .map(|option| QuestionOption::new(option.key, option.text, option.is_correct))
            .collect::<Result<Vec<_>, _>>()?;
        let topic_ids = proposal
            .topic_ids
            .iter()
            .map(|topic_id| topic_id.parse())
            .collect::<Result<Vec<nemo_domain::TopicId>, _>>()?;
        let evidence = proposal
            .evidence
            .into_iter()
            .map(|proof| {
                QuestionEvidence::new(
                    proof.resource_id.parse::<MaterialId>()?,
                    proof.page_number,
                    proof.start_ms,
                    proof.end_ms,
                    proof.quote_or_excerpt,
                )
            })
            .collect::<Result<Vec<_>, _>>()?;
        payloads.push(
            QuestionPayload::new(
                question_type,
                proposal.prompt,
                options,
                proposal.explanation,
                topic_ids,
                evidence,
            )?
            .with_origin(QuestionOrigin::GeneratedFromDigest)?,
        );
    }
    Ok((payloads, duplicate_count))
}

/// Entrées déterministes d'une génération de questions, communes au run et à la
/// mesure de sa charge.
struct QuestionDraftContext {
    location: DigestRunLocation,
    input: QuestionDraftsInput,
    input_value: serde_json::Value,
    existing_prompt_keys: HashSet<String>,
}

impl NemoApp {
    fn prepare_question_draft_input(
        &self,
        run_reference: &str,
        topic_references: &[String],
        max_questions: usize,
    ) -> Result<QuestionDraftContext, AppError> {
        let location = self.resolve_digest_run_location(run_reference)?;
        if location.course.status == CourseStatus::Archived {
            return Err(super::resource_helpers::archived_course_refusal(
                &location.course,
                "impossible d'y générer des questions",
            ));
        }
        if location.session.status == SessionStatus::Archived {
            return Err(super::resource_helpers::archived_session_refusal(
                &location.session,
                "impossible d'y générer des questions",
            ));
        }

        let review = self.load_digest_review(run_reference)?;
        if review.approved_count == 0 {
            return Err(CoreError::Conflict(
                "aucun élément approuvé dans ce digest ; termine d'abord sa revue avec `nemo iter start digest --run <run-ref>`"
                    .to_owned(),
            )
            .into());
        }
        let approved_items = review
            .items
            .iter()
            .filter(|item| {
                item.review_state == "approved"
                    && item.item.evidence.iter().any(|evidence| {
                        evidence.page_number.is_some()
                            || (evidence.start_ms.is_some() && evidence.end_ms.is_some())
                    })
            })
            .map(|item| item.item.clone())
            .collect::<Vec<_>>();
        if approved_items.is_empty() {
            return Err(CoreError::Conflict(
                "les éléments approuvés ne possèdent pas de preuve paginée ou horodatée ; les questions de quiz exigent une référence de page ou de temps"
                    .to_owned(),
            )
            .into());
        }

        let accepted_topics = self
            .repository
            .list_topic_suggestions(Some(location.course.id), Some(TopicSuggestionState::Accepted))?
            .into_iter()
            .filter(|suggestion| suggestion.target_session_id == location.session.id)
            .filter_map(|suggestion| suggestion.suggested_topic_id)
            .map(|topic_id| {
                self.repository.get_topic(topic_id)?.ok_or_else(|| {
                    CoreError::NotFound {
                        entity: "topic accepté", reference: topic_id.to_string()
                    }
                    .into()
                })
            })
            .collect::<Result<Vec<_>, AppError>>()?
            .into_iter()
            .map(|topic| (topic.id.to_string(), topic))
            .collect::<BTreeMap<_, _>>();
        let topics_by_id = if topic_references.is_empty() {
            accepted_topics
        } else {
            let mut selected_topics = BTreeMap::new();
            for reference in topic_references {
                let topic = self.resolve_topic_for_course(location.course.id, reference)?;
                let topic_id = topic.id.to_string();
                if !accepted_topics.contains_key(&topic_id) {
                    return Err(CoreError::Conflict(format!(
                        "le topic `{reference}` n'est pas accepté pour cette séance ; accepte d'abord sa suggestion avec `nemo topics accept <suggestion-ref>`"
                    ))
                    .into());
                }
                selected_topics.insert(topic_id, topic);
            }
            selected_topics
        };
        if topics_by_id.is_empty() {
            return Err(CoreError::Conflict(
                "aucune notion acceptée pour cette séance ; lance `nemo topics suggest <session-ref>`, accepte les propositions, puis réessaie"
                    .to_owned(),
            )
            .into());
        }

        let (existing_prompt_keys, existing_prompts) =
            self.load_question_prompt_history(location.course.id)?;

        let input = QuestionDraftsInput {
            digest_run_reference: location.run_id.short_ref(),
            session_id: location.session_id.clone(),
            session_title: location.session.title.clone(),
            course_id: location.course.id.to_string(),
            topics: topics_by_id
                .values()
                .map(|topic| QuestionTopic {
                    id: topic.id.to_string(),
                    name: topic.name.clone(),
                    description: topic.description.clone(),
                    aliases: topic.aliases.clone(),
                })
                .collect(),
            approved_digest_items: approved_items,
            existing_questions: existing_prompts,
            max_questions,
        };
        let input_value = input.to_value()?;
        Ok(QuestionDraftContext { location, input, input_value, existing_prompt_keys })
    }

    /// Charge d'une génération de questions, mesurée sans appel ni écriture. `None`
    /// quand des entrées identiques seraient servies par un résultat déjà calculé.
    pub fn inspect_question_drafts_workload(
        &self,
        run_reference: &str,
        topic_references: &[String],
        max_questions: usize,
        recompute: bool,
        route: nemo_ai::AiRoute<'_>,
    ) -> Result<Option<crate::AiWorkload>, AppError> {
        question_draft_generation_schema(max_questions)?;
        let context =
            self.prepare_question_draft_input(run_reference, topic_references, max_questions)?;
        let strategy = QuestionDraftsStrategy::new(context.input, route.profile.temperature);
        if !recompute && route.has_completed_result(&self.vault, &strategy, &context.input_value)? {
            return Ok(None);
        }
        let plan = route.plan(&strategy, &context.input_value)?;
        Ok(Some(crate::AiWorkload::from_plan(&plan)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn question_batches_from_multiple_runs_deduplicate_exact_prompts_but_keep_distinct_formulations()
    -> Result<(), Box<dyn std::error::Error>> {
        let topic_id = Uuid::now_v7().to_string();
        let material_id = Uuid::now_v7().to_string();
        let make_batch = |prompt: &str, quote: &str| {
            serde_json::from_value::<QuestionDraftBatch>(json!({
                "schema_version": 1,
                "questions": [{
                    "source_item_ids": ["item-1"],
                    "question_type": "single_choice",
                    "prompt": prompt,
                    "options": [
                        {"key": "a", "text": "La réponse exacte", "is_correct": true},
                        {"key": "b", "text": "Une réponse incorrecte", "is_correct": false}
                    ],
                    "explanation": "La source justifie cette réponse.",
                    "topic_ids": [topic_id],
                    "evidence": [{
                        "resource_id": material_id,
                        "page_number": 3,
                        "quote_or_excerpt": quote
                    }]
                }]
            }))
        };
        let mut prompt_history = HashSet::new();
        let (first_run, first_duplicates) = build_question_payloads(
            make_batch("Quel est l'effet de la régularisation L2 ?", "preuve du premier run")?,
            &mut prompt_history,
        )?;
        assert_eq!(first_run.len(), 1);
        assert_eq!(first_duplicates, 0);

        let (second_run, second_duplicates) = build_question_payloads(
            make_batch(
                " QUEL est l'effet de la régularisation L2 ? ",
                "preuve d'un doublon du second run",
            )?,
            &mut prompt_history,
        )?;
        assert!(second_run.is_empty());
        assert_eq!(second_duplicates, 1);

        let (third_run, third_duplicates) = build_question_payloads(
            make_batch(
                "Pourquoi la pénalisation L2 limite-t-elle l'amplitude des coefficients ?",
                "preuve d'une autre formulation",
            )?,
            &mut prompt_history,
        )?;
        assert_eq!(third_run.len(), 1);
        assert_eq!(third_duplicates, 0);
        assert_ne!(first_run[0].prompt, third_run[0].prompt);
        assert_eq!(first_run[0].evidence[0].page_number, Some(3));
        assert_eq!(third_run[0].evidence[0].page_number, Some(3));
        assert_eq!(
            first_run[0].evidence[0].quote_or_excerpt.as_deref(),
            Some("preuve du premier run")
        );
        assert_eq!(
            third_run[0].evidence[0].quote_or_excerpt.as_deref(),
            Some("preuve d'une autre formulation")
        );

        Ok(())
    }
}
