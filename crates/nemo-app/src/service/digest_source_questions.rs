use super::*;

const SOURCE_QUESTION_SCAN_PAGE_SIZE: usize = 500;
const SOURCE_QUESTION_MAX_REQUESTS: usize = 10_000;
const SOURCE_QUESTION_OUTPUT_BUDGET_CAP: u32 = 1_024;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct SourceQuestionPersistenceSummary {
    pub created_count: usize,
    pub revised_count: usize,
    pub duplicate_count: usize,
}

struct ValidatedSourceQuestion {
    proposal: SourceQuestionProposal,
    source_revision_id: Option<String>,
}

impl NemoApp {
    pub(super) fn extract_and_persist_source_questions(
        &self,
        packet: &DigestPreparedPacket,
        run_directory: &Path,
        run_id: &str,
        provider_profile: &ProviderProfile,
        provider: &dyn LlmProvider,
    ) -> Result<SourceQuestionPersistenceSummary, AppError> {
        let artifact_directory = run_directory.join("source-questions");
        self.vault.ensure_directory(&artifact_directory)?;
        let topics =
            self.repository.list_topics(self.resolve_session(&packet.session_id)?.course_id)?;
        let authorized_topics = topics
            .iter()
            .filter(|topic| topic.review_state == nemo_domain::TopicReviewState::Approved)
            .map(|topic| {
                serde_json::json!({
                    "id": topic.id.to_string(),
                    "name": topic.name,
                })
            })
            .collect::<Vec<_>>();
        let allowed_topic_ids = authorized_topics
            .iter()
            .filter_map(|topic| topic["id"].as_str().map(str::to_owned))
            .collect::<Vec<_>>();
        let schema = source_questions_schema()?;
        let budgets = provider_profile.digest_token_budgets().map_err(|error| {
            CoreError::Conflict(format!("budgets d'extraction des questions invalides : {error}"))
        })?;
        let mut validated_questions = Vec::new();
        let mut request_paths = Vec::with_capacity(packet.chunks.len());
        let mut response_paths = Vec::with_capacity(packet.chunks.len());
        let mut estimated_input_tokens = 0_u64;
        let mut reported_input_tokens = 0_u64;
        let mut reported_output_tokens = 0_u64;
        let mut request_number = 0_usize;
        for chunk in &packet.chunks {
            let mut pending_slices = source_question_text_slices(&chunk.content);
            while let Some(content_slice) = pending_slices.pop_front() {
                if request_number >= SOURCE_QUESTION_MAX_REQUESTS {
                    return Err(CoreError::Conflict(format!(
                    "l'extraction des questions dépasserait {SOURCE_QUESTION_MAX_REQUESTS} requêtes"
                ))
                .into());
                }
                let evidence_source =
                    source_question_evidence_source(packet, chunk, &content_slice)?;
                let prompt_context = serde_json::json!({
                    "session_id": packet.session_id,
                    "session_title": packet.session_title,
                    "authorized_topics": authorized_topics,
                    "chunk": {
                        "chunk_id": chunk.chunk_id,
                        "resource_id": chunk.source_id,
                        "session_id": packet.session_id,
                        "source_title": chunk.source_title,
                        "source_format": chunk.source_format,
                        "source_revision_id": chunk.source_revision_id,
                        "page_number": chunk.page_number,
                        "start_ms": chunk.start_ms,
                        "end_ms": chunk.end_ms,
                        "content": content_slice,
                    },
                });
                let user_prompt =
                    serde_json::to_string_pretty(&prompt_context).map_err(|error| {
                        CoreError::Persistence(format!(
                            "sérialisation du contexte d'extraction des questions : {error}"
                        ))
                    })?;
                let request = StructuredRequest {
                    model: provider_profile.model.clone(),
                    prompt_version: SOURCE_QUESTIONS_PROMPT_VERSION.to_owned(),
                    system_prompt: source_questions_system_prompt().to_owned(),
                    user_prompt,
                    response_schema: schema.clone(),
                    temperature: provider_profile.temperature,
                    max_output_tokens: budgets
                        .map_output_tokens
                        .clamp(1, SOURCE_QUESTION_OUTPUT_BUDGET_CAP),
                };
                request.validate()?;
                let canonical_prompt = CanonicalPrompt {
                    system_instructions: request.system_prompt.clone(),
                    user_prompt: request.user_prompt.clone(),
                    source_content: content_slice.clone(),
                    json_schema: serde_json::to_string(&request.response_schema).map_err(
                        |error| {
                            CoreError::Persistence(format!(
                                "sérialisation du schéma des questions sources : {error}"
                            ))
                        },
                    )?,
                    metadata: String::new(),
                    tools: String::new(),
                    conversation_overhead: "{\"role\":\"user\"}".to_owned(),
                    multimodal_descriptors: String::new(),
                };
                let (safe, accounting, _) = BudgetEngine::safe_request(
                    provider_profile,
                    &canonical_prompt,
                    u64::from(request.max_output_tokens),
                )
                .map_err(|error| {
                    CoreError::Conflict(format!(
                        "comptabilisation du prompt d'extraction des questions : {error}"
                    ))
                })?;
                if !safe {
                    let Some((left, right)) = split_source_question_text(&content_slice) else {
                        return Err(CoreError::Conflict(format!(
                        "le prompt de l'extrait `{}` dépasse le budget d'extraction des questions sources même après découpage",
                        chunk.chunk_id
                    ))
                    .into());
                    };
                    pending_slices.push_front(right);
                    pending_slices.push_front(left);
                    continue;
                }
                estimated_input_tokens =
                    estimated_input_tokens.saturating_add(accounting.upper_bound_total_tokens);

                let attempt_directory = artifact_directory
                    .join(format!("chunk-{:06}", request_number.saturating_add(1)));
                self.vault.ensure_directory(&attempt_directory)?;
                let request_path = attempt_directory.join("request.json");
                self.write_new_digest_artifact(
                    &request_path,
                    &serde_json::to_vec_pretty(&request).map_err(|error| {
                        CoreError::Persistence(format!(
                            "sérialisation de la requête questions sources : {error}"
                        ))
                    })?,
                )?;
                let response = provider.generate_structured(&request)?;
                let raw_response_path = attempt_directory.join("raw-response.json");
                self.write_new_digest_artifact(
                    &raw_response_path,
                    &serde_json::to_vec_pretty(&response).map_err(|error| {
                        CoreError::Persistence(format!(
                            "sérialisation de la réponse brute questions sources : {error}"
                        ))
                    })?,
                )?;
                provider.validate_response(&response, &request.model)?;
                if let Some(usage) = response.usage {
                    reported_input_tokens = reported_input_tokens
                        .saturating_add(usage.input_tokens.unwrap_or_default());
                    reported_output_tokens = reported_output_tokens
                        .saturating_add(usage.output_tokens.unwrap_or_default());
                }
                let batch = SourceQuestionBatch::parse_and_validate(
                    &response.output_text,
                    &[evidence_source],
                    &allowed_topic_ids,
                )?;
                let validated_path = attempt_directory.join("validated.json");
                self.write_new_digest_artifact(
                    &validated_path,
                    &serde_json::to_vec_pretty(&batch).map_err(|error| {
                        CoreError::Persistence(format!(
                            "sérialisation des questions sources validées : {error}"
                        ))
                    })?,
                )?;
                request_paths.push(request_path.to_string_lossy().replace('\\', "/"));
                response_paths.push(raw_response_path.to_string_lossy().replace('\\', "/"));
                validated_questions.extend(batch.questions.into_iter().map(|proposal| {
                    ValidatedSourceQuestion {
                        proposal,
                        source_revision_id: chunk.source_revision_id.clone(),
                    }
                }));
                request_number = request_number.saturating_add(1);
            }
        }

        let mut existing_by_fingerprint = BTreeMap::new();
        let course_id = self.resolve_session(&packet.session_id)?.course_id;
        let mut offset = 0_usize;
        loop {
            let questions = self.repository.list_questions_page(
                Some(course_id),
                None,
                offset,
                SOURCE_QUESTION_SCAN_PAGE_SIZE,
            )?;
            let page_len = questions.len();
            for question in questions {
                if question.state == QuestionState::Archived {
                    continue;
                }
                if let Some(version) =
                    self.repository.list_question_versions(question.id)?.into_iter().next()
                {
                    let fingerprint = question_payload_fingerprint(&version.payload);
                    existing_by_fingerprint.entry(fingerprint).or_insert((question, version));
                }
            }
            if page_len < SOURCE_QUESTION_SCAN_PAGE_SIZE {
                break;
            }
            offset = offset.checked_add(page_len).ok_or_else(|| {
                CoreError::Conflict("banque de questions trop volumineuse".to_owned())
            })?;
        }

        let mut summary = SourceQuestionPersistenceSummary::default();
        let mut question_references = Vec::with_capacity(validated_questions.len());
        for validated in validated_questions {
            let fingerprint = source_question_fingerprint(&validated.proposal);
            let payload = source_question_payload(validated, run_id, &fingerprint)?;
            let (question, version, action) = if let Some((question, existing_version)) =
                existing_by_fingerprint.get(&fingerprint).cloned()
            {
                let mut merged =
                    if existing_version.payload.origin == QuestionOrigin::SourceExtracted {
                        payload.clone()
                    } else {
                        existing_version.payload.clone()
                    };
                merge_question_source_metadata(
                    &mut merged,
                    &existing_version.payload,
                    &payload,
                    &fingerprint,
                );
                if merged == existing_version.payload {
                    summary.duplicate_count = summary.duplicate_count.saturating_add(1);
                    question_references.push(serde_json::json!({
                        "question_id": question.id.to_string(),
                        "version_id": existing_version.id.to_string(),
                        "action": "duplicate_already_linked",
                        "fingerprint": fingerprint,
                    }));
                    continue;
                }
                merged.validate()?;
                let version = self.repository.create_question_revision(question.id, &merged)?;
                summary.revised_count = summary.revised_count.saturating_add(1);
                existing_by_fingerprint
                    .insert(fingerprint.clone(), (question.clone(), version.clone()));
                (question, version, "source_attached")
            } else {
                let (question, version) =
                    self.repository.create_question_draft(course_id, &payload)?;
                summary.created_count = summary.created_count.saturating_add(1);
                existing_by_fingerprint
                    .insert(fingerprint.clone(), (question.clone(), version.clone()));
                (question, version, "created")
            };
            question_references.push(serde_json::json!({
                "question_id": question.id.to_string(),
                "version_id": version.id.to_string(),
                "action": action,
                "fingerprint": fingerprint,
            }));
        }

        let artifact = serde_json::json!({
            "schema_version": 1,
            "artifact_kind": "digest_source_questions",
            "run_id": run_id,
            "packet_id": packet.packet_id,
            "prompt_version": SOURCE_QUESTIONS_PROMPT_VERSION,
            "schema_version_contract": nemo_llm::SOURCE_QUESTIONS_SCHEMA_VERSION,
            "chunk_count": packet.chunks.len(),
            "request_count": request_number,
            "candidate_count": question_references.len(),
            "created_count": summary.created_count,
            "revised_count": summary.revised_count,
            "duplicate_count": summary.duplicate_count,
            "estimated_input_tokens": estimated_input_tokens,
            "reported_input_tokens": reported_input_tokens,
            "reported_output_tokens": reported_output_tokens,
            "request_paths": request_paths,
            "response_paths": response_paths,
            "questions": question_references,
        });
        self.write_new_digest_artifact(
            &artifact_directory.join("manifest.json"),
            &serde_json::to_vec_pretty(&artifact).map_err(|error| {
                CoreError::Persistence(format!(
                    "sérialisation du manifeste des questions sources : {error}"
                ))
            })?,
        )?;
        Ok(summary)
    }
}

fn source_question_evidence_source(
    packet: &DigestPreparedPacket,
    chunk: &DigestContextChunk,
    content: &str,
) -> Result<DigestEvidenceSource, AppError> {
    let mut source = DigestEvidenceSource {
        resource_id: chunk.source_id.clone(),
        session_id: Some(packet.session_id.clone()),
        page_numbers: Vec::new(),
        time_ranges: Vec::new(),
        text_chunks: Vec::new(),
        allow_resource_only: false,
    };
    match chunk.source_format.as_str() {
        "pdf_page" => {
            let page = chunk.page_number.ok_or_else(|| {
                CoreError::Conflict("page absente d'un extrait PDF du paquet".to_owned())
            })?;
            source.page_numbers.push(page);
        }
        "approved_transcript" => {
            let (Some(start_ms), Some(end_ms)) = (chunk.start_ms, chunk.end_ms) else {
                return Err(CoreError::Conflict(
                    "intervalle absent d'un extrait de transcription du paquet".to_owned(),
                )
                .into());
            };
            source.time_ranges.push(DigestTimeRange { start_ms, end_ms });
        }
        "text_file" => {
            source.text_chunks.push(content.to_owned());
            source.allow_resource_only = true;
        }
        other => {
            return Err(CoreError::Conflict(format!(
                "format de source Digest non pris en charge pour les questions : {other}"
            ))
            .into());
        }
    }
    Ok(source)
}

fn source_question_text_slices(text: &str) -> std::collections::VecDeque<String> {
    let mut slices = std::collections::VecDeque::new();
    if text.is_empty() {
        return slices;
    }
    let mut start = 0;
    while start < text.len() {
        let mut end = text.len().min(start.saturating_add(4_000));
        while !text.is_char_boundary(end) {
            end = end.saturating_sub(1);
        }
        slices.push_back(text[start..end].to_owned());
        if end == text.len() {
            break;
        }
        let overlap_start =
            text[..end].char_indices().rev().nth(256).map_or(end, |(position, _)| position);
        start = overlap_start.max(start.saturating_add(1));
    }
    slices
}

fn split_source_question_text(text: &str) -> Option<(String, String)> {
    let char_count = text.chars().count();
    if char_count < 512 {
        return None;
    }
    let midpoint = char_count / 2;
    let split_at = text.char_indices().nth(midpoint)?.0;
    let right_start = text
        .char_indices()
        .nth(midpoint.saturating_sub(128))
        .map_or(split_at, |(position, _)| position);
    Some((text[..split_at].to_owned(), text[right_start..].to_owned()))
}

fn source_question_fingerprint(proposal: &SourceQuestionProposal) -> String {
    let normalized = serde_json::json!({
        "question_type": proposal.question_type,
        "prompt": normalize_source_question_text(&proposal.prompt),
        "options": proposal.options.iter().map(|option| {
            serde_json::json!({
                "key": normalize_source_question_text(&option.key),
                "text": normalize_source_question_text(&option.text),
            })
        }).collect::<Vec<_>>(),
    });
    hex::encode(Sha256::digest(normalized.to_string().as_bytes()))
}

fn question_payload_fingerprint(payload: &QuestionPayload) -> String {
    let normalized = serde_json::json!({
        "question_type": payload.question_type.as_str(),
        "prompt": normalize_source_question_text(&payload.prompt),
        "options": payload.options.iter().map(|option| {
            serde_json::json!({
                "key": normalize_source_question_text(&option.key),
                "text": normalize_source_question_text(&option.text),
            })
        }).collect::<Vec<_>>(),
    });
    hex::encode(Sha256::digest(normalized.to_string().as_bytes()))
}

fn normalize_source_question_text(text: &str) -> String {
    text.chars()
        .flat_map(char::to_lowercase)
        .filter(|character| character.is_alphanumeric())
        .collect()
}

fn source_question_payload(
    validated: ValidatedSourceQuestion,
    run_id: &str,
    fingerprint: &str,
) -> Result<QuestionPayload, AppError> {
    let proposal = validated.proposal;
    let question_type = proposal.question_type.parse::<QuestionType>()?;
    let answer_status = match proposal.answer_status {
        ExtractedAnswerStatus::PresentInSource => QuestionAnswerStatus::Available,
        ExtractedAnswerStatus::NotInSource => QuestionAnswerStatus::NotInSource,
    };
    let options = proposal
        .options
        .into_iter()
        .map(|option| QuestionOption::from_source(option.key, option.text, option.is_correct))
        .collect::<Result<Vec<_>, _>>()?;
    let topic_ids = proposal
        .topic_ids
        .into_iter()
        .map(|reference| reference.parse().map_err(AppError::from))
        .collect::<Result<Vec<_>, _>>()?;
    let evidence = proposal
        .evidence
        .into_iter()
        .map(|proof| {
            QuestionEvidence::source_extracted(
                proof.resource_id.parse()?,
                proof.page_number,
                proof.start_ms,
                proof.end_ms,
                proof.quote_or_excerpt,
                validated.source_revision_id.clone(),
            )
            .map_err(AppError::from)
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(QuestionPayload::source_extracted(
        question_type,
        proposal.prompt,
        options,
        answer_status,
        proposal.expected_answer,
        proposal.explanation,
        topic_ids,
        evidence,
        run_id,
        fingerprint,
    )?)
}

fn merge_question_source_metadata(
    target: &mut QuestionPayload,
    existing: &QuestionPayload,
    incoming: &QuestionPayload,
    fingerprint: &str,
) {
    for evidence in existing.evidence.iter().chain(&incoming.evidence) {
        let is_present = target.evidence.iter().any(|candidate| {
            candidate.material_id == evidence.material_id
                && candidate.page_number == evidence.page_number
                && candidate.start_ms == evidence.start_ms
                && candidate.end_ms == evidence.end_ms
                && (candidate.page_number.is_some()
                    || candidate.start_ms.is_some()
                    || candidate.quote_or_excerpt == evidence.quote_or_excerpt)
        });
        if !is_present {
            target.evidence.push(evidence.clone());
        }
    }
    for source_run_id in existing.source_run_ids.iter().chain(&incoming.source_run_ids) {
        if !target.source_run_ids.contains(source_run_id) {
            target.source_run_ids.push(source_run_id.clone());
        }
    }
    target.source_fingerprint = Some(fingerprint.to_owned());
}
