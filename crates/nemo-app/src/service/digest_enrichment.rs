use super::*;

const DIGEST_ENRICHMENT_OUTPUT_BUDGET_CAP: u32 = 2_048;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct DigestEnrichmentSummary {
    pub item_count: usize,
    pub estimated_input_tokens: u64,
    pub reported_input_tokens: Option<u64>,
    pub reported_output_tokens: Option<u64>,
}

impl NemoApp {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn enrich_digest_if_requested(
        &self,
        draft: &mut DigestDraft,
        run_directory: &Path,
        run_id: &str,
        instructions: Option<&str>,
        provider_profile: &ProviderProfile,
        provider: &dyn LlmProvider,
        evidence_sources: &[DigestEvidenceSource],
    ) -> Result<DigestEnrichmentSummary, AppError> {
        let Some(instructions) = instructions.filter(|text| requests_explicit_enrichment(text))
        else {
            return Ok(DigestEnrichmentSummary::default());
        };
        let source_items = draft
            .items
            .iter()
            .filter(|item| item.effective_origin_type() != nemo_llm::DigestOriginType::AiEnriched)
            .cloned()
            .collect::<Vec<_>>();
        if source_items.is_empty() {
            return Ok(DigestEnrichmentSummary::default());
        }

        let allowed_topics = source_items
            .iter()
            .flat_map(|item| item.topic_ids.iter().cloned())
            .collect::<std::collections::BTreeSet<_>>();
        let allowed_topic_ids = allowed_topics.iter().cloned().collect::<Vec<_>>();
        let context = serde_json::json!({
            "user_instructions": instructions,
            "source_items": source_items.iter().map(|item| serde_json::json!({
                "id": item.id,
                "kind": item.kind,
                "subtype": item.subtype,
                "content": item.content,
                "topic_ids": item.topic_ids,
                "purposes": item.purposes,
                "importance": item.importance,
            })).collect::<Vec<_>>(),
            "authorized_topics": allowed_topics,
        });
        let user_prompt = serde_json::to_string_pretty(&context).map_err(|error| {
            CoreError::Persistence(format!("sérialisation du contexte d'enrichissement : {error}"))
        })?;
        let response_schema = nemo_llm::digest_enrichment_schema()?;
        let budgets = provider_profile.digest_token_budgets().map_err(|error| {
            CoreError::Conflict(format!("budgets d'enrichissement invalides : {error}"))
        })?;
        let request = StructuredRequest {
            model: provider_profile.model.clone(),
            prompt_version: nemo_llm::DIGEST_ENRICHMENT_PROMPT_VERSION.to_owned(),
            system_prompt: nemo_llm::digest_enrichment_system_prompt().to_owned(),
            user_prompt,
            response_schema,
            temperature: provider_profile.temperature,
            max_output_tokens: budgets
                .single_shot_output_tokens
                .clamp(1, DIGEST_ENRICHMENT_OUTPUT_BUDGET_CAP),
        };
        request.validate()?;
        let canonical_prompt = CanonicalPrompt {
            system_instructions: request.system_prompt.clone(),
            user_prompt: request.user_prompt.clone(),
            source_content: String::new(),
            json_schema: serde_json::to_string(&request.response_schema).map_err(|error| {
                CoreError::Persistence(format!(
                    "sérialisation du schéma d'enrichissement : {error}"
                ))
            })?,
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
            CoreError::Conflict(format!("comptabilisation du prompt d'enrichissement : {error}"))
        })?;
        if !safe {
            return Err(CoreError::Conflict(
                "le prompt d'enrichissement dépasse le budget sûr du profil fournisseur".to_owned(),
            )
            .into());
        }

        let artifact_directory = run_directory.join("enrichment");
        self.vault.ensure_directory(&artifact_directory)?;
        self.write_new_digest_artifact(
            &artifact_directory.join("request.json"),
            &serde_json::to_vec_pretty(&request).map_err(|error| {
                CoreError::Persistence(format!(
                    "sérialisation de la requête d'enrichissement : {error}"
                ))
            })?,
        )?;
        let response = provider.generate_structured(&request)?;
        self.write_new_digest_artifact(
            &artifact_directory.join("raw-response.json"),
            &serde_json::to_vec_pretty(&response).map_err(|error| {
                CoreError::Persistence(format!(
                    "sérialisation de la réponse brute d'enrichissement : {error}"
                ))
            })?,
        )?;
        provider.validate_response(&response, &request.model)?;
        let batch = nemo_llm::DigestEnrichmentBatch::parse_and_validate(
            &response.output_text,
            &source_items,
            &allowed_topic_ids,
        )?;
        let enriched_items = batch.into_digest_items(Some("user_instructions"));
        let mut item_ids = draft.items.iter().map(|item| item.id.as_str()).collect::<HashSet<_>>();
        if enriched_items.iter().any(|item| !item_ids.insert(item.id.as_str())) {
            return Err(CoreError::Conflict(
                "un identifiant d'enrichissement entre en collision avec un élément du digest"
                    .to_owned(),
            )
            .into());
        }
        let summary = DigestEnrichmentSummary {
            item_count: enriched_items.len(),
            estimated_input_tokens: accounting.upper_bound_total_tokens,
            reported_input_tokens: response.usage.and_then(|usage| usage.input_tokens),
            reported_output_tokens: response.usage.and_then(|usage| usage.output_tokens),
        };
        let artifact = serde_json::json!({
            "schema_version": 1,
            "artifact_kind": "digest_enrichment",
            "run_id": run_id,
            "prompt_version": nemo_llm::DIGEST_ENRICHMENT_PROMPT_VERSION,
            "instruction_sha256": hex::encode(Sha256::digest(instructions.as_bytes())),
            "source_item_ids": source_items.iter().map(|item| item.id.as_str()).collect::<Vec<_>>(),
            "item_count": summary.item_count,
            "estimated_input_tokens": summary.estimated_input_tokens,
            "reported_input_tokens": summary.reported_input_tokens,
            "reported_output_tokens": summary.reported_output_tokens,
            "items": enriched_items,
        });
        self.write_new_digest_artifact(
            &artifact_directory.join("validated.json"),
            &serde_json::to_vec_pretty(&artifact).map_err(|error| {
                CoreError::Persistence(format!(
                    "sérialisation des enrichissements validés : {error}"
                ))
            })?,
        )?;
        draft.items.extend(enriched_items);
        draft.validate(evidence_sources)?;
        Ok(summary)
    }
}

fn requests_explicit_enrichment(instructions: &str) -> bool {
    let normalized = instructions
        .chars()
        .flat_map(char::to_lowercase)
        .map(|character| match character {
            'à' | 'á' | 'â' | 'ä' => 'a',
            'ç' => 'c',
            'è' | 'é' | 'ê' | 'ë' => 'e',
            'ì' | 'í' | 'î' | 'ï' => 'i',
            'ñ' => 'n',
            'ò' | 'ó' | 'ô' | 'ö' => 'o',
            'ù' | 'ú' | 'û' | 'ü' => 'u',
            'ý' | 'ÿ' => 'y',
            other => other,
        })
        .collect::<String>();
    [
        "hors des sources",
        "au dela des sources",
        "connaissances generales",
        "complement pedagogique",
        "enrichissement pedagogique",
        "exemple complementaire",
        "analogie complementaire",
        "exercice supplementaire",
        "complement genere",
        "generer des complements",
        "genere des complements",
    ]
    .iter()
    .any(|phrase| normalized.contains(phrase))
}
