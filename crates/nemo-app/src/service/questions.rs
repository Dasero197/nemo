//! Gestion des questions, versions et génération de brouillons.

use super::question_drafts_strategy::{
    QUESTION_DRAFTS_OPERATION_TYPE, QUESTION_DRAFTS_SEMANTIC_VERSION, QuestionDraftsInput,
    QuestionDraftsStrategy, QuestionTopic,
};
use super::*;
use nemo_core::QuestionRepository;

const QUESTION_SCAN_PAGE_SIZE: usize = 500;
/// Dossier des générations de questions dans le vault.
const QUESTION_DRAFT_RUNS_DIRECTORY: &str = ".nemo/assistance/question-drafts";

/// Indexe une paire de références question/version sans jamais écraser une collision.
fn register_question_version_reference(
    index: &mut BTreeMap<(String, String), (QuizQuestion, QuestionVersion)>,
    question_reference: &str,
    version_reference: &str,
    question: &QuizQuestion,
    version: &QuestionVersion,
) -> Result<(), AppError> {
    let key = (question_reference.to_owned(), version_reference.to_owned());
    if let Some((indexed_question, indexed_version)) = index.get(&key) {
        if indexed_question.id != question.id || indexed_version.id != version.id {
            return Err(CoreError::Conflict(format!(
                "référence question/version ambiguë dans les manifests : {question_reference}/{version_reference}"
            ))
            .into());
        }
        return Ok(());
    }
    index.insert(key, (question.clone(), version.clone()));
    Ok(())
}

impl NemoApp {
    /// Crée une question en brouillon dans le cours explicite ou le contexte courant.
    /// Les IDs de topics et de ressources sont revalidés par le repository contre ce cours.
    pub fn create_question_draft(
        &self,
        payload: QuestionPayload,
        course_reference: Option<&str>,
    ) -> Result<(QuizQuestion, QuestionVersion), AppError> {
        payload.validate()?;
        let course = self.resolve_course_for_context(course_reference)?;
        if course.status == CourseStatus::Archived {
            return Err(CoreError::Conflict(
                "impossible de créer une question dans un cours archivé".to_owned(),
            )
            .into());
        }
        Ok(self.repository.create_question_draft(course.id, &payload)?)
    }

    /// Cas d'usage typé de création d'une question brouillon.
    #[tracing::instrument(skip_all, fields(operation = "questions.create"))]
    pub fn create_question_draft_use_case(
        &self,
        input: &crate::CreateQuestionDraftInput,
    ) -> Result<ApplicationResult<(QuizQuestion, QuestionVersion)>, AppError> {
        self.create_question_draft(input.payload.clone(), input.course_reference.as_deref())
            .map(ApplicationResult::ok)
    }

    /// Accumule les questions validées issues de plusieurs runs d'une même séance en préservant la provenance.
    #[tracing::instrument(skip_all, fields(operation = "questions.accumulate"))]
    pub fn accumulate_questions_from_runs_use_case(
        &self,
        input: &crate::AccumulateQuestionsInput,
    ) -> Result<ApplicationResult<AccumulatedQuestionsOutcome>, AppError> {
        let session = self.resolve_session(&input.session_reference)?;
        let mut versions_by_reference = BTreeMap::new();
        let mut legacy_active_by_id = BTreeMap::new();
        let mut question_offset = 0_usize;
        loop {
            // Inclure les questions archivées : une version approuvée dans un run
            // reste une preuve historique même si elle n'est plus la version active.
            let question_page = self.store.list_questions_page(
                Some(session.course_id),
                None,
                question_offset,
                QUESTION_SCAN_PAGE_SIZE,
            )?;
            let page_len = question_page.len();
            for question in question_page {
                let versions = self.store.list_question_versions(question.id)?;
                if let Some(active_version_id) = question.active_version_id
                    && let Some(active_version) = versions.iter().find(|version| {
                        version.id == active_version_id && version.approved_at.is_some()
                    })
                {
                    // Compatibilité avec les manifests historiques qui ne contiennent
                    // qu'un question_id et ne peuvent donc pas identifier une version.
                    legacy_active_by_id.insert(
                        question.id.to_string(),
                        (question.clone(), active_version.clone()),
                    );
                    legacy_active_by_id.insert(
                        question.id.short_ref(),
                        (question.clone(), active_version.clone()),
                    );
                }

                for version in versions {
                    // approved_at reste renseigné lorsqu'une version approuvée est
                    // ensuite archivée : cela permet de conserver l'historique exact.
                    if version.approved_at.is_none() {
                        continue;
                    }
                    let question_references = [question.id.to_string(), question.id.short_ref()];
                    let version_references = [version.id.to_string(), version.id.short_ref()];
                    for question_reference in &question_references {
                        for version_reference in &version_references {
                            register_question_version_reference(
                                &mut versions_by_reference,
                                question_reference,
                                version_reference,
                                &question,
                                &version,
                            )?;
                        }
                    }
                }
            }
            if page_len < QUESTION_SCAN_PAGE_SIZE {
                break;
            }
            question_offset = question_offset.checked_add(page_len).ok_or_else(|| {
                CoreError::Conflict("accumulation des questions trop volumineuse".to_owned())
            })?;
        }

        let drafts_dir_rel = PathBuf::from(".nemo/assistance/question-drafts");
        let drafts_dir_abs = self.vault.resolve_relative(&drafts_dir_rel)?;
        let mut seen_prompts = HashSet::new();
        let mut runs_used = Vec::new();
        let mut questions = Vec::new();
        let mut deduplicated_count = 0_usize;

        if drafts_dir_abs.is_dir() {
            let mut entries = fs::read_dir(&drafts_dir_abs)
                .map_err(|e| CoreError::Persistence(format!("lecture des runs questions : {e}")))?
                .filter_map(Result::ok)
                .collect::<Vec<_>>();
            entries.sort_by_key(|entry| entry.file_name());
            for entry in entries {
                let manifest_path = entry.path().join("manifest.json");
                if !manifest_path.is_file() {
                    continue;
                }
                let bytes = match read_regular_file_limited(
                    &manifest_path,
                    MAX_DIGEST_REVIEW_ARTIFACT_BYTES,
                ) {
                    Ok(bytes) => bytes,
                    Err(_) => continue,
                };
                let Ok(manifest) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
                    continue;
                };
                if manifest.get("session_id").and_then(serde_json::Value::as_str)
                    != Some(session.id.to_string().as_str())
                {
                    continue;
                }
                let run_id = manifest
                    .get("digest_run_id")
                    .and_then(serde_json::Value::as_str)
                    .or_else(|| {
                        manifest.get("digest_run_reference").and_then(serde_json::Value::as_str)
                    })
                    .or_else(|| manifest.get("generation_id").and_then(serde_json::Value::as_str))
                    .unwrap_or_default()
                    .to_owned();
                if run_id.is_empty() {
                    continue;
                }
                if !input.run_references.is_empty()
                    && !input.run_references.iter().any(|reference| {
                        let needle = reference.trim().to_ascii_lowercase();
                        !needle.is_empty() && run_id.to_ascii_lowercase().starts_with(&needle)
                    })
                {
                    continue;
                }
                let Some(created) = manifest.get("questions").and_then(serde_json::Value::as_array)
                else {
                    continue;
                };
                for item in created {
                    let question_reference = item
                        .get("question_reference")
                        .and_then(serde_json::Value::as_str)
                        .or_else(|| item.get("question_id").and_then(serde_json::Value::as_str));
                    let Some(question_reference) = question_reference else {
                        continue;
                    };
                    let resolved = if let Some(version_reference) =
                        item.get("version_reference").and_then(serde_json::Value::as_str)
                    {
                        versions_by_reference
                            .get(&(question_reference.to_owned(), version_reference.to_owned()))
                    } else if item.get("question_reference").is_none() {
                        // Ancien format : on ne peut faire qu'une résolution vers la version
                        // active au moment de l'accumulation. Les manifests récents portent
                        // toujours question_reference + version_reference.
                        legacy_active_by_id.get(question_reference)
                    } else {
                        None
                    };
                    let Some((question, version)) = resolved else {
                        continue;
                    };
                    let fingerprint = normalize_question_prompt(&version.payload.prompt);
                    let is_duplicate = !seen_prompts.insert(fingerprint);
                    if is_duplicate {
                        deduplicated_count = deduplicated_count.saturating_add(1);
                    }
                    if !runs_used.contains(&run_id) {
                        runs_used.push(run_id.clone());
                    }
                    let preview = version.payload.prompt.chars().take(80).collect::<String>();
                    questions.push(AccumulatedQuestionEntry {
                        question_id: question.id.to_string(),
                        version_id: version.id.to_string(),
                        version_reference: version.id.short_ref(),
                        question_type: question.question_type.to_string(),
                        prompt_preview: preview,
                        source_run_id: run_id.clone(),
                        is_duplicate,
                    });
                }
            }
        }

        Ok(ApplicationResult::ok(AccumulatedQuestionsOutcome {
            session_id: session.id.to_string(),
            total_accumulated: questions.len(),
            deduplicated_count,
            runs_used,
            questions,
        }))
    }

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

        let location = self.resolve_digest_run_location(run_reference)?;
        if location.course.status == CourseStatus::Archived
            || location.session.status == SessionStatus::Archived
        {
            return Err(CoreError::Conflict(
                "impossible de générer des questions dans un cours ou une séance archivé"
                    .to_owned(),
            )
            .into());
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
                "aucun topic accepté pour cette séance ; lance `nemo topics suggest <session-ref>`, accepte les propositions, puis réessaie"
                    .to_owned(),
            )
            .into());
        }

        let (mut existing_prompt_keys, existing_prompts) =
            self.load_question_prompt_history(location.course.id)?;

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
                label: "Génération IA des questions candidates",
            },
            &generation_id,
            progress,
        );
        let (value, report) = match outcome {
            Ok(result) => result,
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
                questions,
                manifest_path: previous_manifest_path,
                reused_existing: true,
            });
        }
        create_run_directory()?;
        let batch = super::question_drafts_strategy::stage_batch(&value)?;
        let parsed_batch = serde_json::to_value(&batch).map_err(|error| {
            CoreError::Persistence(format!("sérialisation des questions parsées : {error}"))
        })?;
        write_json(&output_relative, &parsed_batch)?;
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
            questions: summaries,
            manifest_path,
            reused_existing: false,
        })
    }

    fn load_question_prompt_history(
        &self,
        course_id: CourseId,
    ) -> Result<(HashSet<String>, Vec<String>), AppError> {
        let mut prompt_keys = HashSet::new();
        let mut prompt_examples = Vec::new();
        let mut offset = 0_usize;
        loop {
            let questions = self.repository.list_questions_page(
                Some(course_id),
                None,
                offset,
                QUESTION_SCAN_PAGE_SIZE,
            )?;
            let page_len = questions.len();
            for question in questions {
                if let Some(version) =
                    self.repository.list_question_versions(question.id)?.into_iter().next()
                {
                    prompt_keys.insert(normalize_question_prompt(&version.payload.prompt));
                    if prompt_examples.len() < 100 {
                        prompt_examples.push(version.payload.prompt);
                    }
                }
            }
            if page_len < QUESTION_SCAN_PAGE_SIZE {
                break;
            }
            offset = offset.checked_add(page_len).ok_or_else(|| {
                CoreError::Conflict("historique de questions trop volumineux".to_owned())
            })?;
        }
        Ok((prompt_keys, prompt_examples))
    }

    /// Liste les questions du cours ciblé, avec un aperçu de leur version la plus récente.
    pub fn list_questions(
        &self,
        course_reference: Option<&str>,
        state: Option<QuestionState>,
        limit: usize,
    ) -> Result<Vec<QuestionListEntry>, AppError> {
        let course = self.resolve_course_for_context(course_reference)?;
        let questions = self.repository.list_questions(Some(course.id), state, limit)?;
        questions
            .into_iter()
            .map(|question| {
                let latest =
                    self.repository.list_question_versions(question.id)?.into_iter().next();
                Ok(QuestionListEntry {
                    question,
                    latest_version_no: latest.as_ref().map(|version| version.version_no),
                    latest_version_state: latest.as_ref().map(|version| version.state),
                    latest_prompt: latest.map(|version| version.payload.prompt),
                })
            })
            .collect()
    }

    /// Cas d'usage typé de consultation de la banque de questions.
    #[tracing::instrument(skip_all, fields(operation = "questions.list_questions"))]
    pub fn list_questions_use_case(
        &self,
        input: &crate::ListQuestionsInput,
    ) -> Result<ApplicationResult<Vec<QuestionListEntry>>, AppError> {
        self.list_questions(input.course_reference.as_deref(), input.state, input.limit)
            .map(ApplicationResult::ok)
    }

    /// Compare les formulations de questions du cours sans supprimer ni fusionner les ressources.
    /// Cas d'usage typé de comparaison non destructive des formulations de questions.
    #[tracing::instrument(skip_all, fields(operation = "questions.compare_question_formulations"))]
    pub fn compare_question_formulations_use_case(
        &self,
        input: &crate::CompareQuestionFormulationsInput,
    ) -> Result<ApplicationResult<Vec<ResourceSimilarity>>, AppError> {
        self.compare_question_formulations(input.course_reference.as_deref(), input.limit)
            .map(ApplicationResult::ok)
    }

    pub fn compare_question_formulations(
        &self,
        course_reference: Option<&str>,
        limit: usize,
    ) -> Result<Vec<ResourceSimilarity>, AppError> {
        let entries = self.list_questions(course_reference, None, limit)?;
        let mut comparisons = Vec::new();
        for left_index in 0..entries.len() {
            let left = &entries[left_index];
            let Some(left_text) = left.latest_prompt.as_deref() else {
                continue;
            };
            for right in entries.iter().skip(left_index + 1) {
                let Some(right_text) = right.latest_prompt.as_deref() else {
                    continue;
                };
                let result = crate::compare_resource_text(
                    &left.question.id.to_string(),
                    left_text,
                    &right.question.id.to_string(),
                    right_text,
                );
                if result.exact_duplicate || result.similarity_percent >= 60 {
                    comparisons.push(result);
                }
            }
        }
        Ok(comparisons)
    }

    /// Affiche une question et toutes ses versions sans modifier le contexte courant.
    pub fn show_question(
        &self,
        reference: &str,
        course_reference: Option<&str>,
    ) -> Result<QuestionDetails, AppError> {
        let course = self.resolve_course_for_context(course_reference)?;
        let question = self.resolve_question_for_course(course.id, reference)?;
        let versions = self.repository.list_question_versions(question.id)?;
        Ok(QuestionDetails { question, versions })
    }

    /// Cas d'usage typé de consultation détaillée d'une question.
    #[tracing::instrument(skip_all, fields(operation = "questions.show_question"))]
    pub fn show_question_use_case(
        &self,
        input: &crate::ShowQuestionInput,
    ) -> Result<ApplicationResult<QuestionDetails>, AppError> {
        self.show_question(&input.question_reference, input.course_reference.as_deref())
            .map(ApplicationResult::ok)
    }

    /// Crée une nouvelle version brouillon ; les versions antérieures restent immuables.
    pub fn revise_question(
        &self,
        reference: &str,
        payload: QuestionPayload,
        course_reference: Option<&str>,
    ) -> Result<QuestionVersion, AppError> {
        payload.validate()?;
        let course = self.resolve_course_for_context(course_reference)?;
        if course.status == CourseStatus::Archived {
            return Err(CoreError::Conflict(
                "impossible de réviser une question dans un cours archivé".to_owned(),
            )
            .into());
        }
        let question = self.resolve_question_for_course(course.id, reference)?;
        Ok(self.repository.create_question_revision(question.id, &payload)?)
    }

    /// Cas d'usage typé de création d'une nouvelle version brouillon.
    #[tracing::instrument(skip_all, fields(operation = "questions.revise_question"))]
    pub fn revise_question_use_case(
        &self,
        input: &crate::ReviseQuestionInput,
    ) -> Result<ApplicationResult<QuestionVersion>, AppError> {
        self.revise_question(
            &input.question_reference,
            input.payload.clone(),
            input.course_reference.as_deref(),
        )
        .map(ApplicationResult::ok)
    }

    /// Archive une question et toutes ses versions sans effacer son historique.
    pub fn archive_question(
        &self,
        reference: &str,
        course_reference: Option<&str>,
    ) -> Result<QuizQuestion, AppError> {
        let course = self.resolve_course_for_context(course_reference)?;
        let question = self.resolve_question_for_course(course.id, reference)?;
        Ok(self.repository.archive_question(question.id)?)
    }

    /// Cas d'usage typé d'archivage d'une question sans suppression d'historique.
    #[tracing::instrument(skip_all, fields(operation = "questions.archive_question"))]
    pub fn archive_question_use_case(
        &self,
        input: &crate::ArchiveQuestionInput,
    ) -> Result<ApplicationResult<QuizQuestion>, AppError> {
        self.archive_question(&input.question_reference, input.course_reference.as_deref())
            .map(ApplicationResult::ok)
    }

    /// Liste les versions immuables d'une question.
    pub fn list_question_versions(
        &self,
        reference: &str,
        course_reference: Option<&str>,
    ) -> Result<Vec<QuestionVersion>, AppError> {
        let course = self.resolve_course_for_context(course_reference)?;
        let question = self.resolve_question_for_course(course.id, reference)?;
        Ok(self.repository.list_question_versions(question.id)?)
    }

    /// Cas d'usage typé de consultation des versions immuables d'une question.
    #[tracing::instrument(skip_all, fields(operation = "questions.list_question_versions"))]
    pub fn list_question_versions_use_case(
        &self,
        input: &crate::ListQuestionVersionsInput,
    ) -> Result<ApplicationResult<Vec<QuestionVersion>>, AppError> {
        self.list_question_versions(&input.question_reference, input.course_reference.as_deref())
            .map(ApplicationResult::ok)
    }

    /// Cas d'usage typé de démarrage d'une revue humaine des versions de questions.
    #[tracing::instrument(
        skip_all,
        fields(operation = "questions.start_question_review_iteration")
    )]
    pub fn start_question_review_iteration_use_case(
        &self,
        input: &crate::StartQuestionReviewIterationInput,
    ) -> Result<ApplicationResult<ReviewIteration>, AppError> {
        self.start_question_review_iteration(input.course_reference.as_deref())
            .map(ApplicationResult::ok)
    }

    /// Démarre une revue humaine itérative des dernières versions de questions en brouillon.
    /// Les décisions restent provisoires jusqu'à la confirmation du récapitulatif.
    pub fn start_question_review_iteration(
        &self,
        course_reference: Option<&str>,
    ) -> Result<ReviewIteration, AppError> {
        if let Some(current) = self.repository.current_review_iteration()? {
            return Err(CoreError::Conflict(format!(
                "une itération {} est déjà {} ; reprenez-la, terminez-la ou annulez-la avant d'en démarrer une autre",
                current.id.short_ref(), current.state
            )).into());
        }

        let course = self.resolve_course_for_context(course_reference)?;
        if course.status == CourseStatus::Archived {
            return Err(CoreError::Conflict(
                "impossible de revoir ou d'activer des questions dans un cours archivé".to_owned(),
            )
            .into());
        }
        let options = vec![
            ReviewOption::new(
                "approve",
                "Approuver",
                Some("Activer cette version dans la banque de questions".to_owned()),
                true,
            )?,
            ReviewOption::new(
                "reject",
                "Rejeter",
                Some("Refuser cette version sans supprimer son historique".to_owned()),
                false,
            )?,
            ReviewOption::new(
                "defer",
                "Reporter",
                Some("Laisser cette version en brouillon pour une revue ultérieure".to_owned()),
                false,
            )?,
            ReviewOption::new(
                "respond",
                "Donner un avis",
                Some("Conserver une remarque sans modifier la question".to_owned()),
                false,
            )?,
        ];

        let mut items = Vec::new();
        for question in self.repository.list_questions(Some(course.id), None, 500)? {
            if question.state == QuestionState::Archived {
                continue;
            }
            let Some(version) =
                self.repository.list_question_versions(question.id)?.into_iter().next()
            else {
                continue;
            };
            if !matches!(
                version.state,
                QuestionVersionState::Draft | QuestionVersionState::PendingReview
            ) {
                continue;
            }

            let prompt_preview = version.payload.prompt.chars().take(220).collect::<String>();
            let summary = format!(
                "{} · {} notion(s) · {} preuve(s) · {}",
                question.question_type,
                version.payload.topic_ids.len(),
                version.payload.evidence.len(),
                prompt_preview,
            );
            let details = serde_json::json!({
                "question_id": question.id.to_string(),
                "question_version_id": version.id.to_string(),
                "version_no": version.version_no,
                "question_type": question.question_type.as_str(),
                "prompt": version.payload.prompt,
                "options": version.payload.options,
                "correct_option_ids": version.payload.correct_option_ids,
                "explanation": version.payload.explanation,
                "topic_ids": version.payload.topic_ids,
                "evidence": version.payload.evidence,
                "question_state": question.state.as_str(),
                "version_state": version.state.as_str(),
                "active_version_id": question.active_version_id.map(|id| id.to_string()),
            });
            items.push(ReviewIterationItem::new(
                version.id.to_string(),
                "question_version",
                format!(
                    "{} · {} · v{}",
                    question.question_type,
                    question.id.short_ref(),
                    version.version_no,
                ),
                summary,
                details,
                options.clone(),
            )?);
        }

        if items.is_empty() {
            return Err(CoreError::NotFound {
                entity: "version de question en attente de revue",
                reference: course.name,
            }
            .into());
        }

        let iteration = ReviewIteration::new(
            "question_versions",
            "course",
            course.id.to_string(),
            format!("Revue des questions — {}", course.name),
            items,
        )?;
        self.repository.create_review_iteration(&iteration)?;
        Ok(iteration)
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
