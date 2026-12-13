//! Cumul des questions validées issues de plusieurs runs de génération d'une séance.

use super::questions::QUESTION_SCAN_PAGE_SIZE;
use super::*;
use nemo_core::QuestionRepository;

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
}
