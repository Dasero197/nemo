//! Gestion des topics, suggestions et cycles de revue.

use super::topic_suggestions_strategy::{
    TOPIC_SUGGESTIONS_OPERATION_TYPE, TOPIC_SUGGESTIONS_SEMANTIC_VERSION, TopicContext,
    TopicSuggestionsInput, TopicSuggestionsStrategy,
};
use super::*;
use nemo_core::TopicRepository;

/// Dossier des runs de suggestions de topics dans le vault.
const TOPIC_SUGGESTION_RUNS_DIRECTORY: &str = ".nemo/assistance/topic-suggestions";

impl NemoApp {
    /// Liste les topics du cours explicitement donné ou déterminé depuis le contexte courant.
    /// Cette lecture ne modifie jamais le contexte de navigation.
    pub fn list_topics(&self, course_reference: Option<&str>) -> Result<Vec<Topic>, AppError> {
        let course = self.resolve_course_for_context(course_reference)?;
        Ok(self.repository.list_topics(course.id)?)
    }

    /// Cas d'usage typé de consultation des notions canoniques.
    #[tracing::instrument(skip_all, fields(operation = "topics.list_topics"))]
    pub fn list_topics_use_case(
        &self,
        input: &crate::ListTopicsInput,
    ) -> Result<ApplicationResult<Vec<Topic>>, AppError> {
        self.list_topics(input.course_reference.as_deref()).map(ApplicationResult::ok)
    }

    /// Compare les formulations de topics sans modifier la taxonomie.
    /// Cas d'usage typé de comparaison non destructive des formulations de topics.
    #[tracing::instrument(skip_all, fields(operation = "topics.compare_topic_formulations"))]
    pub fn compare_topic_formulations_use_case(
        &self,
        input: &crate::CompareTopicFormulationsInput,
    ) -> Result<ApplicationResult<Vec<ResourceSimilarity>>, AppError> {
        self.compare_topic_formulations(input.course_reference.as_deref())
            .map(ApplicationResult::ok)
    }

    pub fn compare_topic_formulations(
        &self,
        course_reference: Option<&str>,
    ) -> Result<Vec<ResourceSimilarity>, AppError> {
        let topics = self.list_topics(course_reference)?;
        let mut comparisons = Vec::new();
        for left_index in 0..topics.len() {
            let left = &topics[left_index];
            for right in topics.iter().skip(left_index + 1) {
                let result = crate::compare_resource_text(
                    &left.id.to_string(),
                    &left.name,
                    &right.id.to_string(),
                    &right.name,
                );
                if result.exact_duplicate || result.similarity_percent >= 60 {
                    comparisons.push(result);
                }
            }
        }
        Ok(comparisons)
    }

    /// Accumule les topics validés issus de plusieurs runs d'une même séance en préservant la provenance.
    #[tracing::instrument(skip_all, fields(operation = "topics.accumulate"))]
    pub fn accumulate_topics_from_runs_use_case(
        &self,
        input: &crate::AccumulateTopicsInput,
    ) -> Result<ApplicationResult<AccumulatedTopicsOutcome>, AppError> {
        let session = self.resolve_session(&input.session_reference)?;
        let suggestions = self.store.list_topic_suggestions(
            Some(session.course_id),
            Some(TopicSuggestionState::Accepted),
        )?;
        let course_topics = self.store.list_topics(session.course_id)?;
        let mut seen_fingerprints = HashSet::new();
        let mut runs_used = Vec::new();
        let mut topics = Vec::new();
        let mut deduplicated_count = 0_usize;

        for suggestion in suggestions {
            if suggestion.target_session_id != session.id {
                continue;
            }
            if !input.run_references.is_empty()
                && !input.run_references.iter().any(|reference| {
                    let needle = reference.trim().to_ascii_lowercase();
                    !needle.is_empty()
                        && suggestion.model_run_id.to_ascii_lowercase().starts_with(&needle)
                })
            {
                continue;
            }
            let (topic_id, topic_name) = if let Some(tid) = suggestion.suggested_topic_id {
                let name = course_topics
                    .iter()
                    .find(|t| t.id == tid)
                    .map(|t| t.name.clone())
                    .or_else(|| suggestion.suggested_label.clone())
                    .unwrap_or_else(|| tid.short_ref());
                (tid.to_string(), name)
            } else {
                let name =
                    suggestion.suggested_label.clone().unwrap_or_else(|| suggestion.id.short_ref());
                let matched_id = course_topics
                    .iter()
                    .find(|t| t.name.eq_ignore_ascii_case(name.trim()))
                    .map(|t| t.id.to_string())
                    .unwrap_or_else(|| suggestion.id.to_string());
                (matched_id, name)
            };
            let fingerprint = normalize_question_prompt(&topic_name);
            let is_duplicate = !seen_fingerprints.insert(fingerprint);
            if is_duplicate {
                deduplicated_count = deduplicated_count.saturating_add(1);
            }
            if !runs_used.contains(&suggestion.model_run_id) {
                runs_used.push(suggestion.model_run_id.clone());
            }
            topics.push(AccumulatedTopicEntry {
                topic_id,
                topic_name,
                source_run_id: suggestion.model_run_id,
                is_duplicate,
            });
        }

        Ok(ApplicationResult::ok(AccumulatedTopicsOutcome {
            session_id: session.id.to_string(),
            total_accumulated: topics.len(),
            deduplicated_count,
            runs_used,
            topics,
        }))
    }

    /// Cas d'usage typé de génération de suggestions de topics avec fournisseur injecté.
    #[tracing::instrument(skip_all, fields(operation = "topics.suggest", run_id = tracing::field::Empty, ai_operation_id = tracing::field::Empty))]
    pub fn suggest_topics_for_session_use_case(
        &self,
        input: &crate::SuggestTopicsForSessionInput,
        route: nemo_ai::AiRoute<'_>,
        progress: &mut ProgressCallback<'_>,
    ) -> Result<ApplicationResult<TopicSuggestionRunOutcome>, AppError> {
        progress(ExecutionProgress::activity("Préparation du contexte et des topics existants"));
        let outcome = self.suggest_topics_for_session_with_progress(
            &input.session_reference,
            input.recompute,
            route,
            progress,
        )?;
        progress(ExecutionProgress::activity(format!(
            "Suggestions analysées : {} proposition(s)",
            outcome.suggestion_count,
        )));
        Ok(ApplicationResult::ok(outcome))
    }

    /// Génère des suggestions de rattachement depuis les sources d'une séance.
    /// La taxonomie n'est jamais modifiée : chaque proposition reste pending jusqu'à revue.
    /// Sur des entrées identiques, le résultat précédent est renvoyé tel quel.
    pub fn suggest_topics_for_session(
        &self,
        session_reference: &str,
        route: nemo_ai::AiRoute<'_>,
    ) -> Result<TopicSuggestionRunOutcome, AppError> {
        let mut no_progress = |_event: ExecutionProgress| {};
        self.suggest_topics_for_session_with_progress(
            session_reference,
            false,
            route,
            &mut no_progress,
        )
    }

    /// Sans `recompute`, des entrées identiques (sources, topics du cours,
    /// profil et modèle) renvoient le run précédent sans appel ni écriture.
    /// Avec `recompute`, une nouvelle opération est calculée puis fusionnée :
    /// une proposition de même cible remplace la suggestion encore en attente.
    fn suggest_topics_for_session_with_progress(
        &self,
        session_reference: &str,
        recompute: bool,
        route: nemo_ai::AiRoute<'_>,
        progress: &mut ProgressCallback<'_>,
    ) -> Result<TopicSuggestionRunOutcome, AppError> {
        progress(ExecutionProgress::activity("Validation du fournisseur et du contexte topics"));
        let (provider_profile, provider) = (route.profile, route.provider);
        provider_profile
            .validate()
            .map_err(|error| nemo_ai::LlmError::InvalidRequest(error.to_string()))?;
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
        let session = self.resolve_session(session_reference)?;
        if session.status == SessionStatus::Archived {
            return Err(CoreError::Conflict(
                "impossible de suggérer des topics pour une séance archivée".to_owned(),
            )
            .into());
        }
        let course = self.repository.get_course(session.course_id)?.ok_or_else(|| {
            CoreError::NotFound { entity: "cours", reference: session.course_id.to_string() }
        })?;
        if course.status == CourseStatus::Archived {
            return Err(CoreError::Conflict(
                "impossible de suggérer des topics dans un cours archivé".to_owned(),
            )
            .into());
        }

        // Réutilise exactement le paquet déterministe du digest : sources et bornes identiques.
        let packet = self.prepare_digest_context(
            &session.id.to_string(),
            nemo_config::defaults().document_extraction.ocr,
            &nemo_config::defaults().document_extraction.ocr_languages,
            &[],
        )?;
        progress(ExecutionProgress::activity(format!(
            "Contexte topics prêt : {} extrait(s)",
            packet.chunks.len(),
        )));
        if packet.chunks.is_empty() {
            return Err(CoreError::Conflict("aucun extrait exploitable pour proposer des topics ; aucun appel IA n'a été effectué".to_owned()).into());
        }
        let existing_topics = self.repository.list_topics(course.id)?;
        let input = TopicSuggestionsInput {
            session_id: packet.session_id.clone(),
            session_title: packet.session_title.clone(),
            authorized_topics: existing_topics
                .iter()
                .map(|topic| TopicContext {
                    id: topic.id.to_string(),
                    name: topic.name.clone(),
                    slug: topic.slug.clone(),
                    aliases: topic.aliases.clone(),
                    description: topic.description.clone(),
                })
                .collect(),
            chunks: packet.chunks.clone(),
        };
        let input_value = input.to_value()?;

        let run_id = Uuid::now_v7().to_string();
        let run_directory = PathBuf::from(TOPIC_SUGGESTION_RUNS_DIRECTORY).join(&run_id);
        let input_relative = run_directory.join("input.json");
        let output_relative = run_directory.join("suggestions.json");
        let manifest_relative = run_directory.join("manifest.json");
        let input_manifest_path = input_relative.to_string_lossy().replace('\\', "/");
        let output_path = output_relative.to_string_lossy().replace('\\', "/");
        let manifest_path = manifest_relative.to_string_lossy().replace('\\', "/");
        let created_at = Utc::now().to_rfc3339();
        let input_manifest = serde_json::json!({
            "schema_version": 2,
            "artifact_kind": "topic_suggestion_input",
            "run_id": &run_id,
            "session_id": session.id.to_string(),
            "course_id": course.id.to_string(),
            "packet_id": &packet.packet_id,
            "input": &input_value,
            "created_at": &created_at,
        });
        // Le dossier du run n'est créé qu'une fois le moteur revenu : un résultat
        // réutilisé ne laisse aucune trace.
        let create_run_directory = || -> Result<(), AppError> {
            self.vault.ensure_directory(&run_directory)?;
            self.write_new_digest_artifact(
                &input_relative,
                &serde_json::to_vec_pretty(&input_manifest).map_err(|error| {
                    CoreError::Persistence(format!(
                        "sérialisation du manifeste d'entrée topics : {error}"
                    ))
                })?,
            )
        };
        let manifest_base = |status: &str| {
            serde_json::json!({
                "schema_version": 2,
                "artifact_kind": "topic_suggestion_run",
                "run_id": &run_id,
                "ai_operation_type": TOPIC_SUGGESTIONS_OPERATION_TYPE,
                "session_id": session.id.to_string(),
                "session_title": &session.title,
                "course_id": course.id.to_string(),
                "packet_id": &packet.packet_id,
                "provider_profile_id": &provider_profile.id,
                "provider_kind": provider_profile.kind.as_str(),
                "provider_protocol": provider_profile.kind.protocol(),
                "model": &provider_profile.model,
                "prompt_version": TOPIC_SUGGESTION_PROMPT_VERSION,
                "semantic_version": TOPIC_SUGGESTIONS_SEMANTIC_VERSION,
                "status": status,
                "created_at": &created_at,
            })
        };
        let write_manifest = |manifest: &serde_json::Value| -> Result<(), AppError> {
            self.write_new_digest_artifact(
                &manifest_relative,
                &serde_json::to_vec_pretty(manifest).map_err(|error| {
                    CoreError::Persistence(format!("sérialisation du manifeste topics : {error}"))
                })?,
            )
        };
        let record_failed_run = |output: Option<&str>, status: &str| -> Result<(), AppError> {
            self.repository.create_topic_suggestion_run(
                &run_id,
                provider_profile.kind.as_str(),
                &provider_profile.model,
                &input_manifest_path,
                output,
                status,
                &created_at,
                &[],
            )?;
            Ok(())
        };

        let strategy = TopicSuggestionsStrategy::new(input, provider_profile.temperature);
        let (outcome, observed_operation_id) = super::digest_run::execute_on_engine(
            super::digest_run::EngineCall {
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
                label: "Suggestions IA de topics",
            },
            &run_id,
            progress,
        );
        let (value, report) = match outcome {
            Ok(result) => result,
            Err(error) => {
                create_run_directory()?;
                let mut failure = manifest_base("failed");
                failure["ai_operation_id"] = serde_json::json!(observed_operation_id);
                failure["failure"] = serde_json::json!(truncate_failure_message(
                    &nemo_core::redact_secrets(&error.to_string())
                ));
                write_manifest(&failure)?;
                record_failed_run(None, "failed")?;
                return Err(error.into());
            }
        };
        if report.reused_result
            && let Some(previous) =
                self.previous_topic_suggestion_run(&report.operation_id, course.id)?
        {
            progress(ExecutionProgress::informational(
                "Entrées identiques : suggestions précédentes renvoyées sans appel IA (`--recompute` pour recalculer)",
            ));
            return Ok(previous);
        }
        create_run_directory()?;
        let draft = super::topic_suggestions_strategy::stage_draft(&value)?;
        self.write_new_digest_artifact(
            &output_relative,
            &serde_json::to_vec_pretty(&draft).map_err(|error| {
                CoreError::Persistence(format!("sérialisation des suggestions topics : {error}"))
            })?,
        )?;
        let engine_fields = |manifest: &mut serde_json::Value| {
            manifest["ai_operation_id"] = serde_json::json!(report.operation_id);
            manifest["generation_mode"] = serde_json::json!(match report.mode {
                nemo_ai::AiExecutionMode::OneShot => "single_shot",
                nemo_ai::AiExecutionMode::MapReduce => "map_reduce",
            });
            manifest["map_unit_count"] = serde_json::json!(report.map_units);
            manifest["reused_checkpoints"] = serde_json::json!(report.reused_checkpoints);
            manifest["reused_result"] = serde_json::json!(report.reused_result);
            manifest["token_usage"] = serde_json::json!(report.usage);
        };
        let suggestions_result = (|| -> Result<Vec<TopicSuggestion>, AppError> {
            let mut suggestions = Vec::with_capacity(draft.suggestions.len());
            for proposal in draft.suggestions {
                let topic_id = proposal
                    .topic_id
                    .map(|value| value.parse::<nemo_domain::TopicId>())
                    .transpose()?;
                let suggested_label = proposal.new_topic_label;
                if let Some(label) = suggested_label.as_deref() {
                    let candidate =
                        Topic::new(course.id, label, slugify(label), None, Vec::new(), None)?;
                    self.ensure_topic_terms_unique(&candidate, &[])?;
                }
                let evidence = proposal
                    .evidence
                    .into_iter()
                    .map(|proof| TopicSuggestionEvidence {
                        resource_id: proof.resource_id,
                        session_id: proof.session_id,
                        page_number: proof.page_number,
                        start_ms: proof.start_ms,
                        end_ms: proof.end_ms,
                        quote_or_excerpt: proof.quote_or_excerpt,
                    })
                    .collect();
                suggestions.push(TopicSuggestion::new(
                    session.id,
                    topic_id,
                    suggested_label,
                    proposal.confidence,
                    evidence,
                    proposal.reason,
                    run_id.clone(),
                )?);
            }
            Ok(suggestions)
        })();
        let suggestions = match suggestions_result {
            Ok(suggestions) => suggestions,
            Err(error) => {
                let mut failure = manifest_base("invalid");
                engine_fields(&mut failure);
                failure["failure"] = serde_json::json!(truncate_failure_message(
                    &nemo_core::redact_secrets(&error.to_string())
                ));
                failure["output_path"] = serde_json::json!(output_path);
                write_manifest(&failure)?;
                record_failed_run(Some(&output_path), "invalid")?;
                return Err(error);
            }
        };
        let mut manifest = manifest_base("pending_review");
        engine_fields(&mut manifest);
        manifest["schema_version_response"] = serde_json::json!(TOPIC_SUGGESTION_SCHEMA_VERSION);
        manifest["validation_state"] = serde_json::json!("valid");
        manifest["suggestion_count"] = serde_json::json!(suggestions.len());
        manifest["files"] =
            serde_json::json!({"input": input_manifest_path, "suggestions": output_path});
        write_manifest(&manifest)?;
        let suggestions = self.repository.create_topic_suggestion_run(
            &run_id,
            provider_profile.kind.as_str(),
            &provider_profile.model,
            &input_manifest_path,
            Some(&output_path),
            "valid",
            &created_at,
            &suggestions,
        )?;
        progress(ExecutionProgress::activity(format!(
            "Suggestions topics validées : {} proposition(s)",
            suggestions.len(),
        )));
        Ok(TopicSuggestionRunOutcome {
            run_id,
            session_id: session.id.to_string(),
            session_title: session.title,
            provider_profile_id: provider_profile.id.clone(),
            provider_kind: provider_profile.kind.as_str().to_owned(),
            model: provider_profile.model.clone(),
            suggestion_count: suggestions.len(),
            validation_state: "valid".to_owned(),
            suggestions,
            input_manifest_path,
            output_path,
            ai_operation_id: report.operation_id.clone(),
            manifest_path,
            reused_existing: false,
        })
    }

    /// Run de suggestions déjà persisté pour cette opération du moteur, avec
    /// les suggestions qu'il porte encore.
    fn previous_topic_suggestion_run(
        &self,
        operation_id: &str,
        course_id: CourseId,
    ) -> Result<Option<TopicSuggestionRunOutcome>, AppError> {
        let Some((manifest_path, manifest)) = self.find_assistance_manifest(
            TOPIC_SUGGESTION_RUNS_DIRECTORY,
            operation_id,
            "pending_review",
        )?
        else {
            return Ok(None);
        };
        let text = |key: &str| manifest[key].as_str().unwrap_or_default().to_owned();
        let run_id = text("run_id");
        let suggestions = self
            .repository
            .list_topic_suggestions(Some(course_id), None)?
            .into_iter()
            .filter(|suggestion| suggestion.model_run_id == run_id)
            .collect::<Vec<_>>();
        Ok(Some(TopicSuggestionRunOutcome {
            session_id: text("session_id"),
            session_title: text("session_title"),
            provider_profile_id: text("provider_profile_id"),
            provider_kind: text("provider_kind"),
            model: text("model"),
            suggestion_count: suggestions.len(),
            validation_state: "valid".to_owned(),
            suggestions,
            input_manifest_path: manifest["files"]["input"].as_str().unwrap_or_default().to_owned(),
            output_path: manifest["files"]["suggestions"].as_str().unwrap_or_default().to_owned(),
            ai_operation_id: operation_id.to_owned(),
            manifest_path,
            reused_existing: true,
            run_id,
        }))
    }

    /// Liste les suggestions de topic d'un cours ou du contexte courant.
    pub fn list_topic_suggestions(
        &self,
        course_reference: Option<&str>,
        state: Option<TopicSuggestionState>,
    ) -> Result<Vec<TopicSuggestion>, AppError> {
        let course = self.resolve_course_for_context(course_reference)?;
        Ok(self.repository.list_topic_suggestions(Some(course.id), state)?)
    }

    /// Cas d'usage typé de consultation des suggestions de rattachement.
    #[tracing::instrument(skip_all, fields(operation = "topics.list_topic_suggestions"))]
    pub fn list_topic_suggestions_use_case(
        &self,
        input: &crate::ListTopicSuggestionsInput,
    ) -> Result<ApplicationResult<Vec<TopicSuggestion>>, AppError> {
        self.list_topic_suggestions(input.course_reference.as_deref(), input.state)
            .map(ApplicationResult::ok)
    }

    /// Cas d'usage typé de décision sur une suggestion de topic.
    #[tracing::instrument(skip_all, fields(operation = "topics.decide_topic_suggestion"))]
    pub fn decide_topic_suggestion_use_case(
        &self,
        input: &crate::DecideTopicSuggestionInput,
    ) -> Result<ApplicationResult<TopicSuggestion>, AppError> {
        let suggestion = match input.decision {
            crate::TopicSuggestionDecision::Accept => {
                self.accept_topic_suggestion(&input.suggestion_reference)?
            }
            crate::TopicSuggestionDecision::Reject => {
                self.reject_topic_suggestion(&input.suggestion_reference)?
            }
        };
        Ok(ApplicationResult::ok(suggestion))
    }

    /// Cas d'usage typé de démarrage d'une itération de revue pour les suggestions de topics.
    #[tracing::instrument(skip_all, fields(operation = "topics.start_topic_suggestion_review"))]
    pub fn start_topic_suggestion_review_use_case(
        &self,
        input: &crate::StartTopicSuggestionReviewInput,
    ) -> Result<ApplicationResult<ReviewIteration>, AppError> {
        self.start_topic_suggestion_review_iteration(
            input.session_reference.as_deref(),
            input.course_reference.as_deref(),
        )
        .map(ApplicationResult::ok)
    }

    /// Cas d'usage typé de démarrage d'une itération de revue pour les éléments d'un Digest.
    #[tracing::instrument(skip_all, fields(operation = "topics.start_digest_review_iteration"))]
    pub fn start_digest_review_iteration_use_case(
        &self,
        input: &crate::StartDigestReviewIterationInput,
    ) -> Result<ApplicationResult<ReviewIteration>, AppError> {
        self.start_digest_review_iteration(&input.run_reference).map(ApplicationResult::ok)
    }

    /// Cas d'usage typé de choix provisoire sur un élément d'une itération de revue.
    #[tracing::instrument(skip_all, fields(operation = "topics.choose_review_item"))]
    pub fn choose_review_item_use_case(
        &self,
        input: &crate::ChooseReviewItemInput,
    ) -> Result<ApplicationResult<ReviewIteration>, AppError> {
        self.choose_review_iteration_item(
            &input.item_reference,
            &input.option_key,
            input.payload.clone(),
        )
        .map(ApplicationResult::ok)
    }

    /// Cas d'usage typé de réponse libre sur un élément d'une itération de revue.
    #[tracing::instrument(skip_all, fields(operation = "topics.respond_review_item"))]
    pub fn respond_review_item_use_case(
        &self,
        input: &crate::RespondReviewItemInput,
    ) -> Result<ApplicationResult<ReviewIteration>, AppError> {
        self.respond_review_iteration_item(&input.item_reference, &input.response)
            .map(ApplicationResult::ok)
    }

    /// Cas d'usage typé de correction structurée d'un élément de revue.
    #[tracing::instrument(skip_all, fields(operation = "topics.correct_review_item"))]
    pub fn correct_review_item_use_case(
        &self,
        input: &crate::CorrectReviewItemInput,
    ) -> Result<ApplicationResult<ReviewIteration>, AppError> {
        self.correct_review_iteration_item(
            &input.item_reference,
            input.content.as_deref(),
            input.latex.as_deref(),
            input.explanation.as_deref(),
        )
        .map(ApplicationResult::ok)
    }

    /// Cas d'usage typé d'application du même choix à tous les éléments.
    #[tracing::instrument(skip_all, fields(operation = "topics.choose_all_review_items"))]
    pub fn choose_all_review_items_use_case(
        &self,
        input: &crate::ChooseAllReviewItemsInput,
    ) -> Result<ApplicationResult<ReviewIteration>, AppError> {
        self.choose_all_review_iteration_items(&input.option_key).map(ApplicationResult::ok)
    }

    /// Cas d'usage typé de réouverture d'une itération en récapitulatif.
    #[tracing::instrument(skip_all, fields(operation = "topics.reopen_review_iteration"))]
    pub fn reopen_review_iteration_use_case(
        &self,
        input: &crate::ReopenReviewIterationInput,
    ) -> Result<ApplicationResult<ReviewIteration>, AppError> {
        self.reopen_review_iteration(input.item_reference.as_deref()).map(ApplicationResult::ok)
    }

    /// Cas d'usage typé de suspension de l'itération courante.
    #[tracing::instrument(skip_all, fields(operation = "topics.suspend_review_iteration"))]
    pub fn suspend_review_iteration_use_case(
        &self,
    ) -> Result<ApplicationResult<ReviewIteration>, AppError> {
        self.suspend_review_iteration().map(ApplicationResult::ok)
    }

    /// Cas d'usage typé de reprise de l'itération suspendue.
    #[tracing::instrument(skip_all, fields(operation = "topics.resume_review_iteration"))]
    pub fn resume_review_iteration_use_case(
        &self,
    ) -> Result<ApplicationResult<ReviewIteration>, AppError> {
        self.resume_review_iteration().map(ApplicationResult::ok)
    }

    /// Cas d'usage typé d'annulation de l'itération ouverte.
    #[tracing::instrument(skip_all, fields(operation = "topics.cancel_review_iteration"))]
    pub fn cancel_review_iteration_use_case(
        &self,
    ) -> Result<ApplicationResult<ReviewIteration>, AppError> {
        self.cancel_review_iteration().map(ApplicationResult::ok)
    }

    /// Cas d'usage typé de confirmation du récapitulatif et délégation des actions métier.
    #[tracing::instrument(skip_all, fields(operation = "topics.confirm_review_iteration"))]
    pub fn confirm_review_iteration_use_case(
        &self,
    ) -> Result<ApplicationResult<ReviewIteration>, AppError> {
        self.confirm_review_iteration().map(ApplicationResult::ok)
    }

    /// Confirme une itération uniquement après une réponse typée de l'interface hôte.
    /// Une annulation ou une absence de réponse laisse le récapitulatif en attente sans appliquer
    /// les décisions métier.
    #[tracing::instrument(skip_all, fields(operation = "review.confirm_interactive"))]
    pub fn confirm_review_iteration_with_interaction_use_case(
        &self,
        context: &mut crate::OperationContext<'_>,
    ) -> Result<ApplicationResult<Option<ReviewIteration>>, AppError> {
        let request = nemo_core::InteractionRequest {
            id: format!("review-confirm:{}", Uuid::now_v7()),
            kind: nemo_core::InteractionKind::Confirmation,
            prompt: "Appliquer définitivement toutes les décisions de ce récapitulatif ?"
                .to_owned(),
            options: vec!["Confirmer".to_owned(), "Annuler".to_owned()],
        };

        let confirmed = matches!(
            context.request_interaction(request),
            Some(nemo_core::OperationAction::Confirm { accepted: true, .. })
        );
        if confirmed {
            self.confirm_review_iteration().map(Some).map(ApplicationResult::ok)
        } else {
            Ok(ApplicationResult::ok(None))
        }
    }

    /// Accepte une suggestion et matérialise son rattachement dans une transaction SQLite.
    pub fn accept_topic_suggestion(&self, reference: &str) -> Result<TopicSuggestion, AppError> {
        let suggestion = self.resolve_topic_suggestion(reference)?;
        let proposed_topic = if let Some(label) = suggestion.suggested_label.as_deref() {
            let session = self.resolve_session(&suggestion.target_session_id.to_string())?;
            let topic =
                Topic::new(session.course_id, label, slugify(label), None, Vec::new(), None)?;
            self.ensure_topic_terms_unique(&topic, &[])?;
            Some(topic)
        } else {
            None
        };
        Ok(self.repository.accept_topic_suggestion(suggestion.id, proposed_topic.as_ref())?)
    }

    /// Rejette une suggestion sans modifier le topic ni les associations existantes.
    pub fn reject_topic_suggestion(&self, reference: &str) -> Result<TopicSuggestion, AppError> {
        let suggestion = self.resolve_topic_suggestion(reference)?;
        Ok(self.repository.reject_topic_suggestion(suggestion.id)?)
    }

    /// Démarre la revue itérative générique pour les suggestions d'une séance ou d'un cours.
    /// Une seule itération ouverte est permise dans le vault ; les choix restent provisoires.
    pub fn start_topic_suggestion_review_iteration(
        &self,
        session_reference: Option<&str>,
        course_reference: Option<&str>,
    ) -> Result<ReviewIteration, AppError> {
        if let Some(current) = self.repository.current_review_iteration()? {
            return Err(CoreError::Conflict(format!(
                "une itération {} est déjà {} ; reprenez-la, terminez-la ou annulez-la avant d'en démarrer une autre",
                current.id.short_ref(), current.state
            )).into());
        }
        let session =
            session_reference.map(|reference| self.resolve_session(reference)).transpose()?;
        if session.is_some() && course_reference.is_some() {
            let explicit_course = self.resolve_course(course_reference.unwrap_or_default())?;
            if Some(explicit_course.id) != session.as_ref().map(|value| value.course_id) {
                return Err(CoreError::Conflict(
                    "la séance et le cours fournis ne correspondent pas".to_owned(),
                )
                .into());
            }
        }
        let course = match session.as_ref() {
            Some(session) => self.repository.get_course(session.course_id)?.ok_or_else(|| {
                CoreError::NotFound {
                    entity: "cours de la séance",
                    reference: session.course_id.to_string(),
                }
            })?,
            None => self.resolve_course_for_context(course_reference)?,
        };
        let mut suggestions = self
            .repository
            .list_topic_suggestions(Some(course.id), Some(TopicSuggestionState::Pending))?;
        if let Some(session) = session.as_ref() {
            suggestions.retain(|suggestion| suggestion.target_session_id == session.id);
        }
        if suggestions.is_empty() {
            return Err(CoreError::NotFound {
                entity: "suggestion topic en attente",
                reference: session
                    .as_ref()
                    .map_or_else(|| course.name.clone(), |value| value.title.clone()),
            }
            .into());
        }
        let options = vec![
            ReviewOption::new(
                "accept",
                "Accepter",
                Some("Appliquer la proposition à la taxonomie du cours".to_owned()),
                true,
            )?,
            ReviewOption::new(
                "reject",
                "Rejeter",
                Some("Conserver la décision de rejet dans l'historique".to_owned()),
                false,
            )?,
            ReviewOption::new(
                "defer",
                "Reporter",
                Some("Ne rien appliquer ; la suggestion restera en attente".to_owned()),
                false,
            )?,
            ReviewOption::new(
                "respond",
                "Donner un avis",
                Some(
                    "Conserver un commentaire humain dans l'historique de cette itération"
                        .to_owned(),
                ),
                false,
            )?,
        ];
        let mut items = Vec::with_capacity(suggestions.len());
        for suggestion in suggestions {
            let title = suggestion.suggested_label.clone().unwrap_or_else(|| {
                format!(
                    "Associer à la notion {}",
                    suggestion
                        .suggested_topic_id
                        .map_or_else(|| "inconnue".to_owned(), |id| id.short_ref())
                )
            });
            let summary = format!(
                "Confiance indicative : {:.0} % · {}",
                suggestion.confidence * 100.0,
                suggestion.reason
            );
            let details = serde_json::json!({
                "suggestion_id": suggestion.id.to_string(),
                "session_id": suggestion.target_session_id.to_string(),
                "suggested_topic_id": suggestion.suggested_topic_id.map(|id| id.to_string()),
                "suggested_label": suggestion.suggested_label,
                "confidence": suggestion.confidence,
                "reason": suggestion.reason,
                "evidence": suggestion.evidence,
                "model_run_id": suggestion.model_run_id,
            });
            items.push(ReviewIterationItem::new(
                suggestion.id.to_string(),
                "topic_suggestion",
                title,
                summary,
                details,
                options.clone(),
            )?);
        }
        let scope_type = if session.is_some() { "session" } else { "course" };
        let scope_ref =
            session.as_ref().map_or_else(|| course.id.to_string(), |value| value.id.to_string());
        let scope_title =
            session.as_ref().map_or_else(|| course.name.clone(), |value| value.title.clone());
        let iteration = ReviewIteration::new(
            "topic_suggestions",
            scope_type,
            scope_ref,
            format!("Revue des suggestions de notions — {scope_title}"),
            items,
        )?;
        self.repository.create_review_iteration(&iteration)?;
        Ok(iteration)
    }

    /// Démarre une revue itérative générique des éléments d'un digest en attente.
    /// Les choix et corrections sont provisoires jusqu'au récapitulatif confirmé.
    pub fn start_digest_review_iteration(
        &self,
        run_reference: &str,
    ) -> Result<ReviewIteration, AppError> {
        if let Some(current) = self.repository.current_review_iteration()? {
            return Err(CoreError::Conflict(format!(
                "une itération {} est déjà {} ; reprenez-la ou terminez-la avant d'en démarrer une autre",
                current.id.short_ref(), current.state
            )).into());
        }
        let review = self.load_digest_review(run_reference)?;
        let options = vec![
            ReviewOption::new("approve", "Approuver", Some("Valider le contenu actuellement affiché".to_owned()), true)?,
            ReviewOption::new("reject", "Rejeter", Some("Écarter cet élément avec un motif conservé".to_owned()), false)?,
            ReviewOption::new("correct", "Corriger", Some("Saisir une correction humaine ; la correction sera approuvée à la confirmation".to_owned()), false)?,
            ReviewOption::new("defer", "Reporter", Some("Laisser cet élément en attente pour une prochaine revue".to_owned()), false)?,
            ReviewOption::new("respond", "Donner un avis", Some("Conserver un commentaire sans modifier le digest".to_owned()), false)?,
        ];
        let mut items = Vec::new();
        for reviewed in review
            .items
            .iter()
            .filter(|item| !matches!(item.review_state.as_str(), "approved" | "rejected"))
        {
            let kind = serde_json::to_value(reviewed.item.kind).map_err(|error| {
                CoreError::Persistence(format!("sérialisation du type de digest : {error}"))
            })?;
            let kind_label = kind.as_str().unwrap_or("élément");
            let origin_type = reviewed.item.effective_origin_type();
            let origin_label = super::digest_origin_label(origin_type);
            let derived_from_item_ids = reviewed
                .item
                .origin
                .as_ref()
                .map(|origin| origin.derived_from_item_ids.as_slice())
                .unwrap_or_default();
            let excerpt = reviewed.item.content.chars().take(220).collect::<String>();
            let summary = format!(
                "{} · {} · {} preuve(s) · {}",
                kind_label,
                origin_label,
                reviewed.item.evidence.len(),
                excerpt
            );
            let details = serde_json::json!({
                "digest_item_id": reviewed.item.id,
                "kind": kind,
                "subtype": reviewed.item.subtype,
                "origin": {
                    "type": origin_type,
                    "derived_from_item_ids": derived_from_item_ids,
                },
                "content": reviewed.item.content,
                "latex": reviewed.item.latex,
                "explanation": reviewed.item.explanation,
                "purposes": reviewed.item.purposes,
                "importance": reviewed.item.importance,
                "presentation": reviewed.item.presentation,
                "topic_ids": reviewed.item.topic_ids,
                "evidence": reviewed.item.evidence,
                "review_state": reviewed.review_state,
                "review_reason": reviewed.review_reason,
            });
            items.push(ReviewIterationItem::new(
                reviewed.item.id.clone(),
                "digest_item",
                format!("{} — {}", kind_label, reviewed.item.id),
                summary,
                details,
                options.clone(),
            )?);
        }
        if items.is_empty() {
            return Err(CoreError::Conflict(
                "ce digest ne contient aucun élément en attente de revue".to_owned(),
            )
            .into());
        }
        let iteration = ReviewIteration::new(
            "digest_items",
            "digest_run",
            review.run_reference.clone(),
            format!("Revue du digest {} — {}", review.run_reference, review.session_title),
            items,
        )?;
        self.repository.create_review_iteration(&iteration)?;
        Ok(iteration)
    }

    /// Retourne l'itération unique actuellement ouverte, quel que soit son état.
    pub fn current_review_iteration(&self) -> Result<Option<ReviewIteration>, AppError> {
        Ok(self.repository.current_review_iteration()?)
    }

    /// Cas d'usage typé de lecture de l'itération courante.
    #[tracing::instrument(skip_all, fields(operation = "review.current"))]
    pub fn current_review_iteration_use_case(
        &self,
        _input: &crate::CurrentReviewIterationInput,
    ) -> Result<ApplicationResult<Option<ReviewIteration>>, AppError> {
        self.current_review_iteration().map(ApplicationResult::ok)
    }

    /// Consulte les itérations récentes, y compris leurs réponses et corrections humaines.
    pub fn review_iteration_history(&self, limit: usize) -> Result<Vec<ReviewIteration>, AppError> {
        if !(1..=100).contains(&limit) {
            return Err(CoreError::Conflict(
                "la limite de l'historique doit être comprise entre 1 et 100".to_owned(),
            )
            .into());
        }
        Ok(self.repository.list_review_iterations(limit)?)
    }

    /// Cas d'usage typé de consultation de l'historique des itérations.
    #[tracing::instrument(skip_all, fields(operation = "review.history"))]
    pub fn review_iteration_history_use_case(
        &self,
        input: &crate::ListReviewIterationHistoryInput,
    ) -> Result<ApplicationResult<Vec<ReviewIteration>>, AppError> {
        self.review_iteration_history(input.limit).map(ApplicationResult::ok)
    }

    /// Enregistre le choix courant sans appliquer encore l'action métier.
    pub fn choose_review_iteration_item(
        &self,
        item_reference: &str,
        option_key: &str,
        payload: Option<serde_json::Value>,
    ) -> Result<ReviewIteration, AppError> {
        let mut iteration =
            self.repository.current_review_iteration()?.ok_or_else(|| CoreError::NotFound {
                entity: "itération de revue courante",
                reference: "aucune".to_owned(),
            })?;
        let item_ref = iteration
            .items
            .iter()
            .find(|item| {
                item.item_ref == item_reference
                    || nemo_domain::short_ref_from_str(&item.item_ref).as_deref()
                        == Some(item_reference)
            })
            .map(|item| item.item_ref.clone())
            .ok_or_else(|| CoreError::NotFound {
                entity: "élément de revue",
                reference: item_reference.to_owned(),
            })?;
        iteration.choose(&item_ref, option_key, payload)?;
        Ok(self.repository.save_review_iteration(&iteration)?)
    }

    /// Enregistre une réponse libre dans l'itération sans la confondre avec une mutation métier.
    pub fn respond_review_iteration_item(
        &self,
        item_reference: &str,
        response: &str,
    ) -> Result<ReviewIteration, AppError> {
        let response = response.trim();
        if response.is_empty()
            || response.chars().count() > 8_000
            || response
                .chars()
                .any(|character| character.is_control() && !matches!(character, '\n' | '\r' | '\t'))
        {
            return Err(CoreError::Conflict(
                "la réponse doit contenir entre 1 et 8000 caractères".to_owned(),
            )
            .into());
        }
        self.choose_review_iteration_item(
            item_reference,
            "respond",
            Some(serde_json::json!({"text": response})),
        )
    }

    /// Enregistre une correction structurée ; son application reste différée jusqu'à confirmation.
    pub fn correct_review_iteration_item(
        &self,
        item_reference: &str,
        content: Option<&str>,
        latex: Option<&str>,
        explanation: Option<&str>,
    ) -> Result<ReviewIteration, AppError> {
        if content.is_none() && latex.is_none() && explanation.is_none() {
            return Err(
                CoreError::Conflict("indique au moins un champ à corriger".to_owned()).into()
            );
        }
        let mut payload = serde_json::Map::new();
        for (name, value, maximum) in [
            ("content", content, MAX_DIGEST_REVIEW_CONTENT_CHARS),
            ("latex", latex, 20_000),
            ("explanation", explanation, 20_000),
        ] {
            if let Some(value) = value {
                let value = value.trim();
                if value.is_empty()
                    || value.chars().count() > maximum
                    || value.chars().any(|character| {
                        character.is_control() && !matches!(character, '\n' | '\r' | '\t')
                    })
                {
                    return Err(CoreError::Conflict(format!(
                        "le champ `{name}` doit contenir entre 1 et {maximum} caractères"
                    ))
                    .into());
                }
                payload.insert(name.to_owned(), serde_json::Value::String(value.to_owned()));
            }
        }
        self.choose_review_iteration_item(
            item_reference,
            "correct",
            Some(serde_json::Value::Object(payload)),
        )
    }

    /// Applique le même choix provisoire à tous les éléments, puis demande une confirmation globale.
    pub fn choose_all_review_iteration_items(
        &self,
        option_key: &str,
    ) -> Result<ReviewIteration, AppError> {
        let mut iteration =
            self.repository.current_review_iteration()?.ok_or_else(|| CoreError::NotFound {
                entity: "itération de revue courante",
                reference: "aucune".to_owned(),
            })?;
        if iteration.state == ReviewIterationState::AwaitingConfirmation {
            iteration.reopen_for_revision(None)?;
        } else if iteration.state == ReviewIterationState::Suspended {
            iteration.resume()?;
            if iteration.state == ReviewIterationState::AwaitingConfirmation {
                iteration.reopen_for_revision(None)?;
            }
        }
        iteration.choose_all(option_key)?;
        Ok(self.repository.save_review_iteration(&iteration)?)
    }

    /// Rouvre le récapitulatif en conservant le dernier choix de chaque élément.
    pub fn reopen_review_iteration(
        &self,
        item_reference: Option<&str>,
    ) -> Result<ReviewIteration, AppError> {
        let mut iteration =
            self.repository.current_review_iteration()?.ok_or_else(|| CoreError::NotFound {
                entity: "itération de revue courante",
                reference: "aucune".to_owned(),
            })?;
        let cursor = item_reference
            .map(|reference| {
                iteration
                    .items
                    .iter()
                    .position(|item| {
                        item.item_ref == reference
                            || nemo_domain::short_ref_from_str(&item.item_ref).as_deref()
                                == Some(reference)
                    })
                    .ok_or_else(|| CoreError::NotFound {
                        entity: "élément de revue",
                        reference: reference.to_owned(),
                    })
            })
            .transpose()?;
        iteration.reopen_for_revision(cursor)?;
        Ok(self.repository.save_review_iteration(&iteration)?)
    }

    /// Suspend l'itération sans perdre le curseur ou les choix provisoires.
    pub fn suspend_review_iteration(&self) -> Result<ReviewIteration, AppError> {
        let mut iteration =
            self.repository.current_review_iteration()?.ok_or_else(|| CoreError::NotFound {
                entity: "itération de revue courante",
                reference: "aucune".to_owned(),
            })?;
        iteration.suspend()?;
        Ok(self.repository.save_review_iteration(&iteration)?)
    }

    /// Reprend l'unique itération suspendue à la position mémorisée.
    pub fn resume_review_iteration(&self) -> Result<ReviewIteration, AppError> {
        let mut iteration =
            self.repository.current_review_iteration()?.ok_or_else(|| CoreError::NotFound {
                entity: "itération de revue courante",
                reference: "aucune".to_owned(),
            })?;
        iteration.resume()?;
        Ok(self.repository.save_review_iteration(&iteration)?)
    }

    /// Annule l'itération ouverte ; les éléments métier restent inchangés.
    pub fn cancel_review_iteration(&self) -> Result<ReviewIteration, AppError> {
        let mut iteration =
            self.repository.current_review_iteration()?.ok_or_else(|| CoreError::NotFound {
                entity: "itération de revue courante",
                reference: "aucune".to_owned(),
            })?;
        iteration.cancel()?;
        Ok(self.repository.save_review_iteration(&iteration)?)
    }

    /// Confirme le récapitulatif et délègue les actions au bon adaptateur métier.
    /// Les réponses libres restent dans l'historique générique de l'itération.
    pub fn confirm_review_iteration(&self) -> Result<ReviewIteration, AppError> {
        let mut iteration =
            self.repository.current_review_iteration()?.ok_or_else(|| CoreError::NotFound {
                entity: "itération de revue courante",
                reference: "aucune".to_owned(),
            })?;
        if iteration.state == ReviewIterationState::Suspended {
            iteration.resume()?;
        }
        if iteration.state != ReviewIterationState::AwaitingConfirmation {
            return Err(CoreError::Conflict(
                "le récapitulatif doit être complet avant confirmation".to_owned(),
            )
            .into());
        }
        match iteration.kind.as_str() {
            "topic_suggestions" => self.apply_topic_suggestion_iteration(&iteration)?,
            "digest_items" => self.apply_digest_review_iteration(&iteration)?,
            "question_versions" => self.apply_question_version_review_iteration(&iteration)?,
            other => {
                return Err(CoreError::Conflict(format!(
                    "aucun adaptateur de finalisation pour l'itération `{other}`"
                ))
                .into());
            }
        }
        iteration.complete()?;
        Ok(self.repository.save_review_iteration(&iteration)?)
    }

    pub(super) fn apply_topic_suggestion_iteration(
        &self,
        iteration: &ReviewIteration,
    ) -> Result<(), AppError> {
        let mut actions = Vec::new();
        for item in &iteration.items {
            let suggestion_id = item.item_ref.parse::<nemo_domain::TopicSuggestionId>()?;
            match item.selected_option.as_deref() {
                Some("accept") | Some("reject") => {
                    let suggestion = self
                        .repository
                        .get_topic_suggestion(suggestion_id)?
                        .ok_or_else(|| CoreError::NotFound {
                            entity: "suggestion topic",
                            reference: item.item_ref.clone(),
                        })?;
                    let (action, proposed_topic) =
                        if item.selected_option.as_deref() == Some("reject") {
                            (TopicSuggestionReviewActionKind::Reject, None)
                        } else if suggestion.state == TopicSuggestionState::Accepted
                            || suggestion.suggested_topic_id.is_some()
                        {
                            (TopicSuggestionReviewActionKind::Accept, None)
                        } else {
                            let label = suggestion.suggested_label.as_deref().ok_or_else(|| {
                                CoreError::Conflict("label proposé absent".to_owned())
                            })?;
                            let session =
                                self.resolve_session(&suggestion.target_session_id.to_string())?;
                            let topic = Topic::new(
                                session.course_id,
                                label,
                                slugify(label),
                                None,
                                Vec::new(),
                                None,
                            )?;
                            self.ensure_topic_terms_unique(&topic, &[])?;
                            (TopicSuggestionReviewActionKind::Accept, Some(topic))
                        };
                    actions.push(TopicSuggestionReviewAction {
                        suggestion_id,
                        action,
                        proposed_topic,
                    });
                }
                Some("defer") | Some("respond") => {}
                Some(other) => {
                    return Err(CoreError::Conflict(format!(
                        "choix non pris en charge par l'adaptateur topics : {other}"
                    ))
                    .into());
                }
                None => {
                    return Err(CoreError::Conflict(
                        "un élément du récapitulatif ne possède pas de décision".to_owned(),
                    )
                    .into());
                }
            }
        }
        if !actions.is_empty() {
            self.repository.apply_topic_suggestion_review_actions(&actions)?;
        }
        Ok(())
    }

    pub(super) fn apply_question_version_review_iteration(
        &self,
        iteration: &ReviewIteration,
    ) -> Result<(), AppError> {
        let course_id = iteration.scope_ref.parse::<CourseId>().map_err(|_| {
            CoreError::Conflict(
                "le cours associé à cette revue de questions est invalide".to_owned(),
            )
        })?;
        let mut actions = Vec::new();
        for item in &iteration.items {
            let version_id = item.item_ref.parse::<QuestionVersionId>()?;
            let version = self.repository.get_question_version(version_id)?.ok_or_else(|| {
                CoreError::NotFound {
                    entity: "version de question",
                    reference: item.item_ref.clone(),
                }
            })?;
            let question = self.repository.get_question(version.question_id)?.ok_or_else(|| {
                CoreError::NotFound {
                    entity: "question",
                    reference: version.question_id.to_string(),
                }
            })?;
            if question.course_id != course_id {
                return Err(CoreError::Conflict(
                    "une question de cette revue n'appartient pas au cours indiqué par son périmètre".to_owned(),
                ).into());
            }

            match item.selected_option.as_deref() {
                Some("approve") => actions.push(QuestionVersionReviewAction {
                    version_id,
                    action: QuestionVersionReviewActionKind::Approve,
                }),
                Some("reject") => actions.push(QuestionVersionReviewAction {
                    version_id,
                    action: QuestionVersionReviewActionKind::Reject,
                }),
                Some("defer") | Some("respond") => {}
                Some(other) => {
                    return Err(CoreError::Conflict(format!(
                        "choix non pris en charge par l'adaptateur questions : {other}"
                    ))
                    .into());
                }
                None => {
                    return Err(CoreError::Conflict(
                        "un élément du récapitulatif ne possède pas de décision".to_owned(),
                    )
                    .into());
                }
            }
        }
        self.repository.apply_question_version_review_actions(&actions)?;
        Ok(())
    }

    pub(super) fn apply_digest_review_iteration(
        &self,
        iteration: &ReviewIteration,
    ) -> Result<(), AppError> {
        let location = self.resolve_digest_run_location(&iteration.scope_ref)?;
        let latest = self.load_latest_digest_review_snapshot(
            &location.run_directory,
            &location.run_id.to_string(),
            &location.digest_sha256,
            &location.digest,
        )?;
        let mut states =
            latest.as_ref().map(|loaded| loaded.snapshot.items.clone()).unwrap_or_default();
        let mut changed = false;
        for review_item in &iteration.items {
            let selected = review_item.selected_option.as_deref().ok_or_else(|| {
                CoreError::Conflict(format!(
                    "l'élément `{}` n'a pas de décision",
                    review_item.title
                ))
            })?;
            if matches!(selected, "defer" | "respond") {
                continue;
            }
            let digest_item = location
                .digest
                .items
                .iter()
                .find(|item| item.id == review_item.item_ref)
                .ok_or_else(|| CoreError::NotFound {
                    entity: "élément de digest",
                    reference: review_item.item_ref.clone(),
                })?;
            let index = states.iter().position(|state| state.item_id == digest_item.id);
            let default_state = match digest_item.review_state {
                nemo_domain::digest::DigestReviewState::NeedsReview => "needs_review",
                nemo_domain::digest::DigestReviewState::Unsupported => "unsupported",
            };
            let mut state = index.map(|value| states[value].clone()).unwrap_or_else(|| {
                StoredDigestReviewItem {
                    item_id: digest_item.id.clone(),
                    review_state: default_state.to_owned(),
                    content_override: None,
                    latex_override: None,
                    explanation_override: None,
                    reason: None,
                    last_action: "pending".to_owned(),
                    updated_at: Utc::now().to_rfc3339(),
                }
            });
            let payload =
                review_item.selection_payload.as_ref().and_then(serde_json::Value::as_object);
            match selected {
                "approve" => {
                    if state.review_state == "approved" {
                        continue;
                    }
                    if state.review_state == "rejected" {
                        return Err(CoreError::Conflict(format!(
                            "l'élément `{}` a déjà été rejeté hors de cette itération",
                            digest_item.id
                        ))
                        .into());
                    }
                    state.review_state = "approved".to_owned();
                    state.reason = None;
                    state.last_action = "approve".to_owned();
                }
                "reject" => {
                    if state.review_state == "rejected" {
                        continue;
                    }
                    if state.review_state == "approved" {
                        return Err(CoreError::Conflict(format!(
                            "l'élément `{}` a déjà été approuvé hors de cette itération",
                            digest_item.id
                        ))
                        .into());
                    }
                    let reason = payload
                        .and_then(|value| value.get("reason"))
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or(DEFAULT_DIGEST_REVIEW_REJECTION_REASON)
                        .trim();
                    validate_digest_review_reason(reason)?;
                    state.review_state = "rejected".to_owned();
                    state.reason = Some(reason.to_owned());
                    state.last_action = "reject".to_owned();
                }
                "correct" => {
                    let content = payload
                        .and_then(|value| value.get("content"))
                        .and_then(serde_json::Value::as_str)
                        .map(str::trim);
                    let latex = payload
                        .and_then(|value| value.get("latex"))
                        .and_then(serde_json::Value::as_str)
                        .map(str::trim);
                    let explanation = payload
                        .and_then(|value| value.get("explanation"))
                        .and_then(serde_json::Value::as_str)
                        .map(str::trim);
                    validate_digest_correction_fields(content, latex, explanation)?;
                    if state.review_state == "approved" {
                        let unchanged = content
                            .is_none_or(|value| state.content_override.as_deref() == Some(value))
                            && latex
                                .is_none_or(|value| state.latex_override.as_deref() == Some(value))
                            && explanation.is_none_or(|value| {
                                state.explanation_override.as_deref() == Some(value)
                            });
                        if unchanged {
                            continue;
                        }
                        return Err(CoreError::Conflict(format!(
                            "l'élément `{}` a déjà été corrigé et approuvé avec un autre contenu",
                            digest_item.id
                        ))
                        .into());
                    }
                    if state.review_state == "rejected" {
                        return Err(CoreError::Conflict(format!(
                            "l'élément `{}` a déjà été rejeté ; rouvrez sa revue avant correction",
                            digest_item.id
                        ))
                        .into());
                    }
                    if let Some(value) = content {
                        state.content_override = Some(value.to_owned());
                    }
                    if let Some(value) = latex {
                        state.latex_override = Some(value.to_owned());
                    }
                    if let Some(value) = explanation {
                        state.explanation_override = Some(value.to_owned());
                    }
                    state.review_state = "approved".to_owned();
                    state.reason = None;
                    state.last_action = "correct_and_approve".to_owned();
                }
                other => {
                    return Err(CoreError::Conflict(format!(
                        "choix non pris en charge par l'adaptateur digest : {other}"
                    ))
                    .into());
                }
            }
            state.updated_at = Utc::now().to_rfc3339();
            if let Some(index) = index {
                states[index] = state;
            } else {
                states.push(state);
            }
            changed = true;
        }
        if changed {
            states.sort_by(|left, right| left.item_id.cmp(&right.item_id));
            self.persist_digest_review_snapshot(&location, latest, states)?;
        }
        Ok(())
    }

    /// Crée une notion canonique manuelle et approuvée.
    pub fn create_topic(
        &self,
        name: &str,
        course_reference: Option<&str>,
        parent_reference: Option<&str>,
        aliases: Vec<String>,
        description: Option<&str>,
    ) -> Result<Topic, AppError> {
        let course = self.resolve_course_for_context(course_reference)?;
        if course.status == CourseStatus::Archived {
            return Err(CoreError::Conflict(
                "un topic ne peut pas être créé dans un cours archivé".to_owned(),
            )
            .into());
        }
        let parent_id = parent_reference
            .map(|reference| {
                self.resolve_topic_for_course(course.id, reference).map(|topic| topic.id)
            })
            .transpose()?;
        let topic = Topic::new(
            course.id,
            name,
            slugify(name),
            parent_id,
            aliases,
            description.map(str::to_owned),
        )?;
        self.ensure_topic_terms_unique(&topic, &[])?;
        self.repository.create_topic(&topic)?;
        Ok(topic)
    }

    /// Renomme une notion en conservant son ancien nom comme alias de compatibilité.
    pub fn rename_topic(
        &self,
        topic_reference: &str,
        name: &str,
        course_reference: Option<&str>,
    ) -> Result<Topic, AppError> {
        let course = self.resolve_course_for_context(course_reference)?;
        let mut topic = self.resolve_topic_for_course(course.id, topic_reference)?;
        topic.rename(name, slugify(name))?;
        self.ensure_topic_terms_unique(&topic, &[topic.id])?;
        self.repository.update_topic(&topic)?;
        Ok(topic)
    }

    /// Fusionne le topic source dans le topic cible en préservant aliases, tags et relations.
    pub fn merge_topics(
        &self,
        source_reference: &str,
        target_reference: &str,
        course_reference: Option<&str>,
    ) -> Result<Topic, AppError> {
        let course = self.resolve_course_for_context(course_reference)?;
        let source = self.resolve_topic_for_course(course.id, source_reference)?;
        let target = self.resolve_topic_for_course(course.id, target_reference)?;
        let mut merged_target = target.clone();
        merged_target.absorb_aliases_from(&source)?;
        self.ensure_topic_terms_unique(&merged_target, &[source.id, target.id])?;
        Ok(self.repository.merge_topics(source.id, target.id)?)
    }

    /// Ajoute une relation manuelle entre deux notions du même cours.
    pub fn relate_topics(
        &self,
        source_reference: &str,
        target_reference: &str,
        relation_kind: &str,
        course_reference: Option<&str>,
    ) -> Result<TopicRelation, AppError> {
        let course = self.resolve_course_for_context(course_reference)?;
        let source = self.resolve_topic_for_course(course.id, source_reference)?;
        let target = self.resolve_topic_for_course(course.id, target_reference)?;
        let relation_kind = relation_kind.parse::<TopicRelationKind>()?;
        let relation = TopicRelation::new(
            source.id,
            target.id,
            relation_kind,
            TopicRelationOrigin::Manual,
            None,
        )?;
        self.repository.create_topic_relation(&relation)?;
        Ok(relation)
    }

    /// Liste les relations entrantes et sortantes d'une notion.
    pub fn list_topic_relations(
        &self,
        topic_reference: &str,
        course_reference: Option<&str>,
    ) -> Result<Vec<TopicRelation>, AppError> {
        let course = self.resolve_course_for_context(course_reference)?;
        let topic = self.resolve_topic_for_course(course.id, topic_reference)?;
        Ok(self.repository.list_topic_relations(topic.id)?)
    }

    /// Cas d'usage typé de consultation des relations d'un topic.
    #[tracing::instrument(skip_all, fields(operation = "topics.list_topic_relations"))]
    pub fn list_topic_relations_use_case(
        &self,
        input: &crate::ListTopicRelationsInput,
    ) -> Result<ApplicationResult<Vec<TopicRelation>>, AppError> {
        self.list_topic_relations(&input.topic_reference, input.course_reference.as_deref())
            .map(ApplicationResult::ok)
    }

    /// Associe manuellement une notion à une séance de son cours.
    pub fn attach_topic_to_session(
        &self,
        topic_reference: &str,
        session_reference: &str,
    ) -> Result<Topic, AppError> {
        let session = self.resolve_session(session_reference)?;
        let topic = self.resolve_topic_for_course(session.course_id, topic_reference)?;
        self.repository.attach_topic_to_session(topic.id, session.id)?;
        Ok(topic)
    }

    /// Retire l'association d'une notion à une séance sans supprimer la notion.
    pub fn detach_topic_from_session(
        &self,
        topic_reference: &str,
        session_reference: &str,
    ) -> Result<Topic, AppError> {
        let session = self.resolve_session(session_reference)?;
        let topic = self.resolve_topic_for_course(session.course_id, topic_reference)?;
        self.repository.detach_topic_from_session(topic.id, session.id)?;
        Ok(topic)
    }

    /// Associe manuellement une notion à une ressource de son cours.
    pub fn attach_topic_to_material(
        &self,
        topic_reference: &str,
        material_reference: &str,
    ) -> Result<Topic, AppError> {
        let material = self.resolve_material(material_reference)?;
        let topic = self.resolve_topic_for_course(material.course_id, topic_reference)?;
        self.repository.attach_topic_to_material(topic.id, material.id)?;
        Ok(topic)
    }

    /// Retire l'association d'une notion à une ressource sans supprimer la notion.
    pub fn detach_topic_from_material(
        &self,
        topic_reference: &str,
        material_reference: &str,
    ) -> Result<Topic, AppError> {
        let material = self.resolve_material(material_reference)?;
        let topic = self.resolve_topic_for_course(material.course_id, topic_reference)?;
        self.repository.detach_topic_from_material(topic.id, material.id)?;
        Ok(topic)
    }

    // ─── Wrappers typés — mutations topics ───────────────────────────────────

    /// Cas d'usage typé de création d'une notion dans la taxonomie d'un cours.
    #[tracing::instrument(skip_all, fields(operation = "topics.create_topic"))]
    pub fn create_topic_use_case(
        &self,
        input: &crate::CreateTopicInput,
    ) -> Result<ApplicationResult<Topic>, AppError> {
        self.create_topic(
            &input.name,
            input.course_reference.as_deref(),
            input.parent_reference.as_deref(),
            input.aliases.clone(),
            input.description.as_deref(),
        )
        .map(ApplicationResult::ok)
    }

    /// Cas d'usage typé de renommage d'une notion.
    #[tracing::instrument(skip_all, fields(operation = "topics.rename_topic"))]
    pub fn rename_topic_use_case(
        &self,
        input: &crate::RenameTopicInput,
    ) -> Result<ApplicationResult<Topic>, AppError> {
        self.rename_topic(&input.topic_reference, &input.name, input.course_reference.as_deref())
            .map(ApplicationResult::ok)
    }

    /// Cas d'usage typé de fusion de deux notions.
    #[tracing::instrument(skip_all, fields(operation = "topics.merge_topics"))]
    pub fn merge_topics_use_case(
        &self,
        input: &crate::MergeTopicsInput,
    ) -> Result<ApplicationResult<Topic>, AppError> {
        self.merge_topics(
            &input.source_reference,
            &input.target_reference,
            input.course_reference.as_deref(),
        )
        .map(ApplicationResult::ok)
    }

    /// Cas d'usage typé de création d'une relation entre deux notions.
    #[tracing::instrument(skip_all, fields(operation = "topics.relate_topics"))]
    pub fn relate_topics_use_case(
        &self,
        input: &crate::RelateTopicsInput,
    ) -> Result<ApplicationResult<TopicRelation>, AppError> {
        self.relate_topics(
            &input.source_reference,
            &input.target_reference,
            input.relation_kind.as_str(),
            input.course_reference.as_deref(),
        )
        .map(ApplicationResult::ok)
    }

    /// Cas d'usage typé d'association d'une notion à une séance.
    #[tracing::instrument(skip_all, fields(operation = "topics.attach_topic_to_session"))]
    pub fn attach_topic_to_session_use_case(
        &self,
        input: &crate::AttachTopicToSessionInput,
    ) -> Result<ApplicationResult<Topic>, AppError> {
        self.attach_topic_to_session(&input.topic_reference, &input.session_reference)
            .map(ApplicationResult::ok)
    }

    /// Cas d'usage typé de retrait de l'association notion ↔ séance.
    #[tracing::instrument(skip_all, fields(operation = "topics.detach_topic_from_session"))]
    pub fn detach_topic_from_session_use_case(
        &self,
        input: &crate::DetachTopicFromSessionInput,
    ) -> Result<ApplicationResult<Topic>, AppError> {
        self.detach_topic_from_session(&input.topic_reference, &input.session_reference)
            .map(ApplicationResult::ok)
    }

    /// Cas d'usage typé d'association d'une notion à une ressource.
    #[tracing::instrument(skip_all, fields(operation = "topics.attach_topic_to_material"))]
    pub fn attach_topic_to_material_use_case(
        &self,
        input: &crate::AttachTopicToMaterialInput,
    ) -> Result<ApplicationResult<Topic>, AppError> {
        self.attach_topic_to_material(&input.topic_reference, &input.material_reference)
            .map(ApplicationResult::ok)
    }

    /// Cas d'usage typé de retrait de l'association notion ↔ ressource.
    #[tracing::instrument(skip_all, fields(operation = "topics.detach_topic_from_material"))]
    pub fn detach_topic_from_material_use_case(
        &self,
        input: &crate::DetachTopicFromMaterialInput,
    ) -> Result<ApplicationResult<Topic>, AppError> {
        self.detach_topic_from_material(&input.topic_reference, &input.material_reference)
            .map(ApplicationResult::ok)
    }
}
