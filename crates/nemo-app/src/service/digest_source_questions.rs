//! Questions déjà présentes dans les sources : extraction par le moteur
//! `nemo-ai`, puis persistance dédupliquée en brouillons.

use super::*;

use super::source_questions_strategy::{
    AuthorizedTopic, SOURCE_QUESTIONS_OPERATION_TYPE, SourceQuestionsInput, SourceQuestionsStrategy,
};
use serde::Deserialize;

/// Taille de page de lecture de la banque de questions (pagination SQLite).
const SOURCE_QUESTION_SCAN_PAGE_SIZE: usize = 500;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct SourceQuestionPersistenceSummary {
    pub created_count: usize,
    pub revised_count: usize,
    pub duplicate_count: usize,
    /// Motif de chaque question extraite écartée car invalide.
    pub dropped: Vec<String>,
}

/// Nombre maximal de preuves et de runs sources d'une question (limite de
/// `QuestionPayload::validate`).
const MAX_SOURCE_QUESTION_LINKS: usize = 16;

impl NemoApp {
    /// Stratégie d'extraction et valeur d'entrée associée, telles que l'extraction
    /// les passe au moteur. `digest run` et `digest plan` partagent ce calcul, pour
    /// que le plan annonce exactement l'opération que le run exécutera.
    pub(super) fn source_questions_strategy(
        &self,
        packet: &DigestPreparedPacket,
        temperature: f32,
    ) -> Result<(SourceQuestionsStrategy, serde_json::Value), AppError> {
        let topics =
            self.repository.list_topics(self.resolve_session(&packet.session_id)?.course_id)?;
        let authorized_topics = topics
            .iter()
            .filter(|topic| topic.review_state == nemo_domain::TopicReviewState::Approved)
            .map(|topic| AuthorizedTopic { id: topic.id.to_string(), name: topic.name.clone() })
            .collect::<Vec<_>>();
        let input = SourceQuestionsInput {
            session_id: packet.session_id.clone(),
            session_title: packet.session_title.clone(),
            authorized_topics,
            chunks: packet.chunks.clone(),
        };
        let input_value = input.to_value()?;
        Ok((SourceQuestionsStrategy::new(input, temperature), input_value))
    }

    /// Extrait les questions déjà présentes dans les sources via le moteur
    /// `nemo-ai`, puis les persiste en brouillons dédupliqués. `policy` suit
    /// celle du run Digest : un run neuf lancé avec `--recompute` recalcule aussi
    /// cette étape, alors qu'une reprise (`ReuseOrResume`) réutilise l'opération
    /// déjà terminée, même pour un run démarré avec `--recompute` : une reprise ne
    /// refait pas un travail validé.
    pub(super) fn extract_and_persist_source_questions(
        &self,
        packet: &DigestPreparedPacket,
        run_directory: &Path,
        run_id: &str,
        route: nemo_ai::AiRoute<'_>,
        policy: nemo_ai::AiRunPolicy,
        progress: &mut ProgressCallback<'_>,
    ) -> Result<SourceQuestionPersistenceSummary, AppError> {
        let artifact_directory = run_directory.join("source-questions");
        self.vault.ensure_directory(&artifact_directory)?;
        let (strategy, input_value) =
            self.source_questions_strategy(packet, route.profile.temperature)?;
        let (outcome, _) = super::ai_engine_call::execute_on_engine(
            super::ai_engine_call::EngineCall {
                vault: &self.vault,
                route,
                strategy: &strategy,
                input: &input_value,
                operation_id: None,
                policy,
                label: "Extraction IA des questions présentes dans les sources",
            },
            run_id,
            progress,
        );
        let (value, report) = outcome?;
        let batch = SourceQuestionBatch::deserialize(&value).map_err(|error| {
            CoreError::Persistence(format!("questions sources renvoyées illisibles : {error}"))
        })?;
        // Révision de chaque ressource citée, pour rattacher les preuves.
        let revisions = packet
            .chunks
            .iter()
            .filter_map(|chunk| {
                chunk
                    .source_revision_id
                    .as_ref()
                    .map(|revision| (chunk.source_id.clone(), revision.clone()))
            })
            .collect::<BTreeMap<_, _>>();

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

        let mut summary = SourceQuestionPersistenceSummary {
            dropped: batch.dropped.clone(),
            ..Default::default()
        };
        let mut question_references = Vec::with_capacity(batch.questions.len());
        for proposal in batch.questions {
            let fingerprint = source_question_fingerprint(&proposal);
            let payload = source_question_payload(proposal, &revisions, run_id, &fingerprint)?;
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
                // Un run de plus qui retrouve la même question n'est pas une
                // révision : seuls l'énoncé, les réponses et les preuves comptent.
                // Une fusion invalide ne doit jamais faire échouer le run.
                if same_question_content(&merged, &existing_version.payload)
                    || merged.validate().is_err()
                {
                    summary.duplicate_count = summary.duplicate_count.saturating_add(1);
                    question_references.push(serde_json::json!({
                        "question_id": question.id.to_string(),
                        "version_id": existing_version.id.to_string(),
                        "action": "duplicate_already_linked",
                        "fingerprint": fingerprint,
                    }));
                    continue;
                }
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
            "schema_version": 2,
            "artifact_kind": "digest_source_questions",
            "run_id": run_id,
            "packet_id": packet.packet_id,
            "prompt_version": SOURCE_QUESTIONS_PROMPT_VERSION,
            "schema_version_contract": crate::ai_contracts::SOURCE_QUESTIONS_SCHEMA_VERSION,
            "ai_operation_id": report.operation_id,
            "ai_operation_type": SOURCE_QUESTIONS_OPERATION_TYPE,
            "generation_mode": match report.mode {
                nemo_ai::AiExecutionMode::OneShot => "single_shot",
                nemo_ai::AiExecutionMode::MapReduce => "map_reduce",
            },
            "map_unit_count": report.map_units,
            "reused_checkpoints": report.reused_checkpoints,
            "reused_result": report.reused_result,
            "token_usage": report.usage,
            "chunk_count": packet.chunks.len(),
            "candidate_count": question_references.len(),
            "created_count": summary.created_count,
            "revised_count": summary.revised_count,
            "duplicate_count": summary.duplicate_count,
            "dropped_questions": summary.dropped,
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
    super::normalize_question_prompt(text)
}

/// Même question, au suivi des runs et à l'empreinte près.
fn same_question_content(left: &QuestionPayload, right: &QuestionPayload) -> bool {
    let mut left = left.clone();
    left.source_run_ids.clone_from(&right.source_run_ids);
    left.source_fingerprint.clone_from(&right.source_fingerprint);
    left == *right
}

fn source_question_payload(
    proposal: SourceQuestionProposal,
    revisions: &BTreeMap<String, String>,
    run_id: &str,
    fingerprint: &str,
) -> Result<QuestionPayload, AppError> {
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
                revisions.get(&proof.resource_id).cloned(),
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
        if !is_present && target.evidence.len() < MAX_SOURCE_QUESTION_LINKS {
            target.evidence.push(evidence.clone());
        }
    }
    // Runs du plus ancien au plus récent ; seuls les derniers sont gardés.
    let mut source_run_ids: Vec<String> = Vec::new();
    for source_run_id in existing.source_run_ids.iter().chain(&incoming.source_run_ids) {
        if !source_run_ids.contains(source_run_id) {
            source_run_ids.push(source_run_id.clone());
        }
    }
    let excess = source_run_ids.len().saturating_sub(MAX_SOURCE_QUESTION_LINKS);
    source_run_ids.drain(..excess);
    target.source_run_ids = source_run_ids;
    target.source_fingerprint = Some(fingerprint.to_owned());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn payload(
        material: MaterialId,
        page: u32,
        run_id: &str,
    ) -> Result<QuestionPayload, Box<dyn std::error::Error>> {
        let evidence = QuestionEvidence::source_extracted(
            material,
            Some(page),
            None,
            None,
            Some("Calculer 2+3".to_owned()),
            None,
        )?;
        Ok(QuestionPayload::source_extracted(
            QuestionType::OpenQuestion,
            "Calculer 2+3",
            Vec::new(),
            QuestionAnswerStatus::NotInSource,
            None,
            None,
            Vec::new(),
            vec![evidence],
            run_id,
            "fingerprint",
        )?)
    }

    #[test]
    fn operators_keep_two_exercises_apart_but_punctuation_does_not() {
        assert_ne!(
            normalize_source_question_text("Calculer 2+3"),
            normalize_source_question_text("Calculer 2×3")
        );
        assert_ne!(
            normalize_source_question_text("x > 0 ?"),
            normalize_source_question_text("x < 0 ?")
        );
        assert_eq!(
            normalize_source_question_text("  Qu'est-ce qu'un TLB ?"),
            normalize_source_question_text("Qu’est-ce qu’un TLB !")
        );
    }

    #[test]
    fn a_question_found_by_many_runs_stays_valid_and_is_not_revised()
    -> Result<(), Box<dyn std::error::Error>> {
        let material = MaterialId::new();
        let mut existing = payload(material, 1, "run-0")?;
        for index in 1..=40_u32 {
            let incoming = payload(material, 1, &format!("run-{index}"))?;
            let mut merged = incoming.clone();
            merge_question_source_metadata(&mut merged, &existing, &incoming, "fingerprint");
            merged.validate()?;
            assert!(same_question_content(&merged, &existing));
            // Une preuve nouvelle à chaque run : la liste reste bornée.
            let cited_elsewhere = payload(material, index.saturating_add(1), "run-x")?;
            let mut widened = cited_elsewhere.clone();
            merge_question_source_metadata(&mut widened, &existing, &cited_elsewhere, "f");
            widened.validate()?;
            assert!(merged.source_run_ids.len() <= MAX_SOURCE_QUESTION_LINKS);
            assert_eq!(merged.source_run_ids.last(), Some(&format!("run-{index}")));
            existing = merged;
        }
        Ok(())
    }
}
