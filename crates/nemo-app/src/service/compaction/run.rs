//! Cas d'usage de la compaction IA des sources (`nemo compact run|show`).
//!
//! Les extraits sont ceux de la préparation du Digest (mêmes ressources, même
//! OCR, mêmes exclusions), segments de transcription fusionnés en blocs. Une
//! compaction est persistée par extrait et adressée par l'empreinte de son
//! texte brut : une source modifiée n'est plus compactée, et une compaction
//! déjà faite n'est pas refaite sans `recompute`.

use super::checks::check_compaction;
use super::mode::CompactionMode;
use super::normalisation::{TextLayout, normalize_text, split_timestamp_prefix};
use super::record::{
    CompactionLookup, CompactionRecordAi, CompactionRecordSource, lookup_compaction,
    new_compaction_record, sha256_text, write_compaction_record,
};
use super::select::{COMPACTION_TRANSCRIPT_BLOCK_CHARS, merge_transcript_fragments};
use super::strategy::{
    CompactedPiece, CompactionInput, CompactionStageValue, CompactionStrategy, CompactionUnitInput,
    SOURCE_COMPACTION_SEMANTIC_VERSION, assemble_unit, stage_value,
};
use super::*;
use crate::service::digest_sources::ExclusionOffer;

/// Extrait écarté par les contrôles de fidélité : il garde sa normalisation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CompactionRejection {
    pub chunk_id: String,
    pub source_title: String,
    pub reason: String,
}

/// Résultat de `nemo compact run`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceCompactionOutcome {
    pub session_id: String,
    pub session_title: String,
    pub mode: CompactionMode,
    /// Opération `nemo-ai` ; absente quand aucun extrait n'était à compacter.
    pub ai_operation_id: Option<String>,
    /// Extraits non vides de la séance.
    pub unit_count: usize,
    /// Extraits compactés par cette exécution.
    pub compacted: usize,
    /// Extraits dont la compaction existait déjà.
    pub reused: usize,
    pub rejected: Vec<CompactionRejection>,
    /// Caractères normalisés des extraits compactés (nouveaux et réutilisés).
    pub source_chars: usize,
    /// Caractères de leurs compactions.
    pub compacted_chars: usize,
}

/// État de compaction d'un extrait de la séance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceCompactionEntry {
    pub chunk_id: String,
    pub source_title: String,
    pub source_sha256: String,
    /// Caractères après normalisation déterministe.
    pub normalized_chars: usize,
    /// Caractères de la compaction `nettoyage`, si elle existe.
    pub cleaned_chars: Option<usize>,
    /// Caractères de la compaction `condensation`, si elle existe.
    pub condensed_chars: Option<usize>,
    /// Modes dont le fichier existe mais ne passe plus les contrôles de fidélité : la
    /// préparation du Digest l'ignore, `compact run` le refait.
    #[serde(default)]
    pub unusable_modes: Vec<CompactionMode>,
}

/// Résultat de `nemo compact show`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceCompactionStatus {
    pub session_id: String,
    pub session_title: String,
    pub entries: Vec<SourceCompactionEntry>,
}

/// Extrait de la séance prêt à compacter.
struct CompactionCandidate {
    chunk: DigestContextChunk,
    source_sha256: String,
    normalized: String,
}

impl NemoApp {
    fn compaction_candidates(
        &self,
        session_reference: &str,
        ocr: bool,
        ocr_languages: &str,
        excluded_material_references: &[String],
    ) -> Result<(Session, Vec<CompactionCandidate>), AppError> {
        let collected = self.collect_digest_sources(
            session_reference,
            ocr,
            ocr_languages,
            excluded_material_references,
            ExclusionOffer::Offered,
        )?;
        let hesitations = self.spoken_hesitations();
        let candidates =
            merge_transcript_fragments(collected.chunks, COMPACTION_TRANSCRIPT_BLOCK_CHARS)
                .into_iter()
                .filter_map(|chunk| {
                    let normalized = normalize_text(
                        split_timestamp_prefix(&chunk.content).1,
                        TextLayout::of(&chunk.source_format),
                        &hesitations,
                    );
                    (!normalized.is_empty()).then(|| CompactionCandidate {
                        source_sha256: sha256_text(&chunk.content),
                        normalized,
                        chunk,
                    })
                })
                .collect();
        Ok((collected.session, candidates))
    }

    /// Compacte par l'IA les extraits d'une séance dans un mode IA.
    #[tracing::instrument(skip_all, fields(operation = "compact.run", mode = input.mode.as_str()))]
    pub fn compact_sources_use_case(
        &self,
        input: &crate::CompactSourcesInput,
        route: nemo_ai::AiRoute<'_>,
        progress: &mut ProgressCallback<'_>,
    ) -> Result<ApplicationResult<SourceCompactionOutcome>, AppError> {
        let mode = input.mode;
        if !mode.uses_ai() {
            return Err(CoreError::Conflict(
                "la normalisation s'applique déjà à chaque préparation, sans IA ; choisis nettoyage ou condensation".to_owned(),
            )
            .into());
        }
        let (provider_profile, provider) = (route.profile, route.provider);
        provider_profile
            .validate()
            .map_err(|error| nemo_ai::LlmError::InvalidRequest(error.to_string()))?;
        if !provider.capabilities().structured_json {
            return Err(nemo_ai::LlmError::Unsupported(
                "le fournisseur ne prend pas en charge les sorties JSON structurées".to_owned(),
            )
            .into());
        }
        ensure_nemo_ai_route(provider)?;
        progress(ExecutionProgress::activity("Collecte des extraits de la séance"));
        let (session, candidates) = self.compaction_candidates(
            &input.session_reference,
            input.ocr,
            &input.ocr_languages,
            &input.excluded_material_references,
        )?;
        let mut outcome = SourceCompactionOutcome {
            session_id: session.id.to_string(),
            session_title: session.title.clone(),
            mode,
            ai_operation_id: None,
            unit_count: candidates.len(),
            compacted: 0,
            reused: 0,
            rejected: Vec::new(),
            source_chars: 0,
            compacted_chars: 0,
        };
        let mut pending = Vec::new();
        for candidate in candidates {
            // Un enregistrement qui ne passe plus les contrôles de fidélité compte
            // comme absent : il est refait, comme la préparation du Digest l'ignore.
            let existing = if input.recompute {
                None
            } else {
                match lookup_compaction(
                    &self.vault,
                    mode,
                    &candidate.source_sha256,
                    &candidate.normalized,
                )? {
                    CompactionLookup::Usable(found) => Some(found.1),
                    CompactionLookup::Absent => None,
                    CompactionLookup::Unusable(reason) => {
                        tracing::warn!(%reason, "compaction enregistrée inutilisable : refaite");
                        None
                    }
                }
            };
            match existing {
                Some(record) => {
                    outcome.reused = outcome.reused.saturating_add(1);
                    outcome.source_chars =
                        outcome.source_chars.saturating_add(candidate.normalized.chars().count());
                    outcome.compacted_chars =
                        outcome.compacted_chars.saturating_add(record.text.chars().count());
                }
                None => pending.push(candidate),
            }
        }
        progress(ExecutionProgress::activity(format!(
            "{} extrait(s) à compacter, {} déjà compacté(s)",
            pending.len(),
            outcome.reused
        )));
        if pending.is_empty() {
            return Ok(ApplicationResult::ok(outcome));
        }

        let strategy_input = CompactionInput {
            mode,
            hesitations: self.spoken_hesitations(),
            units: pending
                .iter()
                .map(|candidate| CompactionUnitInput {
                    id: candidate.chunk.chunk_id.clone(),
                    text: candidate.normalized.clone(),
                    layout: TextLayout::of(&candidate.chunk.source_format),
                })
                .collect(),
        };
        let input_value = strategy_input.to_value()?;
        let strategy = CompactionStrategy::new(strategy_input, provider_profile.temperature);
        let run_id = Uuid::now_v7().to_string();
        let run_engine =
            |policy: nemo_ai::AiRunPolicy,
             progress: &mut ProgressCallback<'_>|
             -> Result<(CompactionStageValue, nemo_ai::AiExecutionReport), AppError> {
                let (engine_outcome, _observed_operation_id) =
                    crate::service::ai_engine_call::execute_on_engine(
                        crate::service::ai_engine_call::EngineCall {
                            vault: &self.vault,
                            route,
                            strategy: &strategy,
                            input: &input_value,
                            operation_id: None,
                            policy,
                            label: "Compaction IA des sources",
                        },
                        &run_id,
                        progress,
                    );
                let (value, report) = engine_outcome?;
                Ok((stage_value(&value)?, report))
            };
        let (mut result, mut report) = run_engine(
            if input.recompute {
                nemo_ai::AiRunPolicy::RecomputeOrResume
            } else {
                nemo_ai::AiRunPolicy::ReuseOrResume
            },
            progress,
        )?;
        // Ne restent que des extraits déjà refusés : le résultat enregistré
        // redonnerait les mêmes refus sans appeler le modèle. Ces seuls
        // extraits sont recalculés une fois.
        if !input.recompute
            && report.reused_result
            && result.pieces.iter().all(|piece| piece.rejection.is_some())
        {
            progress(ExecutionProgress::activity(
                "Extraits déjà refusés : nouvelle tentative auprès du modèle",
            ));
            (result, report) = run_engine(nemo_ai::AiRunPolicy::Recompute, progress)?;
        }
        outcome.ai_operation_id = Some(report.operation_id.clone());
        let ai = CompactionRecordAi {
            operation_id: Some(report.operation_id),
            provider_kind: provider_profile.kind.as_str().to_owned(),
            model: provider_profile.model.clone(),
        };
        let mode_version = format!("{}@{SOURCE_COMPACTION_SEMANTIC_VERSION}", mode.as_str());
        for candidate in pending {
            let pieces = result
                .pieces
                .iter()
                .filter(|piece| piece.unit_id == candidate.chunk.chunk_id)
                .collect::<Vec<&CompactedPiece>>();
            let checked = assemble_unit(&candidate.normalized, &pieces).and_then(|text| {
                check_compaction(mode, &candidate.normalized, &text).map(|checks| (text, checks))
            });
            let (text, checks) = match checked {
                Ok(checked) => checked,
                Err(reason) => {
                    outcome.rejected.push(CompactionRejection {
                        chunk_id: candidate.chunk.chunk_id.clone(),
                        source_title: candidate.chunk.source_title.clone(),
                        reason,
                    });
                    continue;
                }
            };
            outcome.compacted = outcome.compacted.saturating_add(1);
            outcome.source_chars =
                outcome.source_chars.saturating_add(candidate.normalized.chars().count());
            outcome.compacted_chars = outcome.compacted_chars.saturating_add(text.chars().count());
            let chunk = candidate.chunk;
            let record = new_compaction_record(
                mode,
                &mode_version,
                CompactionRecordSource {
                    material_id: chunk.source_id,
                    chunk_id: chunk.chunk_id,
                    source_format: chunk.source_format,
                    source_revision_id: chunk.source_revision_id,
                    page_number: chunk.page_number,
                    start_ms: chunk.start_ms,
                    end_ms: chunk.end_ms,
                    source_sha256: candidate.source_sha256,
                    normalized_sha256: sha256_text(&candidate.normalized),
                },
                text,
                checks,
                ai.clone(),
            );
            write_compaction_record(&self.vault, &record)?;
        }
        progress(ExecutionProgress::activity(format!(
            "Compaction {} : {} extrait(s) compacté(s), {} écarté(s)",
            mode.as_str(),
            outcome.compacted,
            outcome.rejected.len()
        )));
        Ok(ApplicationResult::ok(outcome))
    }

    /// État de compaction des extraits d'une séance, sans appel IA.
    #[tracing::instrument(skip_all, fields(operation = "compact.show"))]
    pub fn source_compaction_status_use_case(
        &self,
        input: &crate::ShowSourceCompactionsInput,
    ) -> Result<ApplicationResult<SourceCompactionStatus>, AppError> {
        let (session, candidates) = self.compaction_candidates(
            &input.session_reference,
            input.ocr,
            &input.ocr_languages,
            &input.excluded_material_references,
        )?;
        let mut entries = Vec::with_capacity(candidates.len());
        for candidate in candidates {
            let mut unusable_modes = Vec::new();
            let mut chars = |mode| -> Result<Option<usize>, AppError> {
                Ok(
                    match lookup_compaction(
                        &self.vault,
                        mode,
                        &candidate.source_sha256,
                        &candidate.normalized,
                    )? {
                        CompactionLookup::Usable(found) => Some(found.1.text.chars().count()),
                        CompactionLookup::Absent => None,
                        CompactionLookup::Unusable(_) => {
                            unusable_modes.push(mode);
                            None
                        }
                    },
                )
            };
            let cleaned_chars = chars(CompactionMode::Nettoyage)?;
            let condensed_chars = chars(CompactionMode::Condensation)?;
            entries.push(SourceCompactionEntry {
                cleaned_chars,
                condensed_chars,
                unusable_modes,
                normalized_chars: candidate.normalized.chars().count(),
                chunk_id: candidate.chunk.chunk_id,
                source_title: candidate.chunk.source_title,
                source_sha256: candidate.source_sha256,
            });
        }
        Ok(ApplicationResult::ok(SourceCompactionStatus {
            session_id: session.id.to_string(),
            session_title: session.title,
            entries,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nemo_ai::{
        LlmError, LlmProvider, ProviderCapabilities, ProviderKind, ProviderProfile,
        StructuredRequest, StructuredResponse,
    };

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// Nettoie chaque unité reçue en retirant « Alors » ; une unité qui
    /// contient `INVENTE` reçoit un nombre absent de la source.
    struct EchoCompactor;

    impl LlmProvider for EchoCompactor {
        fn manages_retry_policy(&self) -> bool {
            true
        }

        fn id(&self) -> &'static str {
            "openai-compatible"
        }

        fn capabilities(&self) -> ProviderCapabilities {
            ProviderCapabilities {
                structured_json: true,
                json_schema: false,
                streaming: false,
                max_context_tokens: Some(32_768),
            }
        }

        fn generate_structured(
            &self,
            request: &StructuredRequest,
        ) -> Result<StructuredResponse, LlmError> {
            let units_json = request
                .user_prompt
                .split_once("UNITES_JSON\n")
                .and_then(|(_, rest)| rest.split_once("\nFIN_UNITES_JSON"))
                .map(|(units, _)| units)
                .ok_or_else(|| LlmError::InvalidResponse("unités absentes".to_owned()))?;
            let units: Vec<serde_json::Value> = serde_json::from_str(units_json)
                .map_err(|error| LlmError::InvalidResponse(error.to_string()))?;
            let compacted = units
                .iter()
                .map(|unit| {
                    let text = unit["text"].as_str().unwrap_or_default();
                    let text = if text.contains("INVENTE") {
                        format!("{text} 999")
                    } else {
                        text.replacen("Alors euh, ", "", 1)
                    };
                    serde_json::json!({"id": unit["id"], "text": text})
                })
                .collect::<Vec<_>>();
            Ok(StructuredResponse {
                provider_id: self.id().to_owned(),
                provider_profile_id: None,
                model: request.model.clone(),
                output_text: serde_json::json!({"schema_version": 1, "units": compacted})
                    .to_string(),
                raw_response: None,
                usage: None,
                finish_reason: Some("stop".to_owned()),
            })
        }
    }

    fn route<'a>(
        profile: &'a ProviderProfile,
        provider: &'a dyn LlmProvider,
    ) -> nemo_ai::AiRoute<'a> {
        let execution: &'static nemo_ai::AiExecutionEngine =
            Box::leak(Box::new(nemo_ai::AiExecutionEngine::in_memory()));
        nemo_ai::AiRoute { profile, provider, execution }
    }

    fn compact_input(session: &str, mode: CompactionMode) -> crate::CompactSourcesInput {
        crate::CompactSourcesInput {
            session_reference: session.to_owned(),
            mode,
            ocr: false,
            ocr_languages: "fra".to_owned(),
            excluded_material_references: Vec::new(),
            recompute: false,
        }
    }

    fn prepare(
        app: &NemoApp,
        session: &str,
        compaction: crate::CompactionSelection,
    ) -> Result<DigestPreparedPacket, AppError> {
        Ok(app
            .prepare_digest_context_use_case(
                &crate::PrepareDigestContextInput {
                    session_reference: session.to_owned(),
                    ocr: false,
                    ocr_languages: "fra".to_owned(),
                    excluded_material_references: Vec::new(),
                    compaction,
                },
                &mut |_| {},
            )?
            .data
            .packet)
    }

    #[test]
    fn compactions_are_checked_persisted_reused_and_selected_by_the_preparation() -> TestResult {
        let directory = tempfile::tempdir()?;
        let app = NemoApp::initialize(directory.path().join("vault"), None)?;
        let year = app.create_year("2026-2027", None, None, None)?;
        app.use_year(&year.label)?;
        let course = app.create_course("Apprentissage", None)?;
        let session = app.create_session(&course.id.short_ref(), None, None)?;
        let session_ref = session.id.to_string();
        for (name, text) in [
            (
                "fidele.txt",
                "Alors euh, la régularisation L2 pénalise les coefficients de grande amplitude et limite le surapprentissage des modèles linéaires.",
            ),
            (
                "invente.txt",
                "Alors INVENTE : la validation croisée estime l'erreur de généralisation en répétant l'apprentissage sur plusieurs partitions.",
            ),
        ] {
            let path = directory.path().join(name);
            std::fs::write(&path, text)?;
            app.ingest_add(
                &path,
                "professor_material",
                Some(&course.id.short_ref()),
                Some(&session.id.short_ref()),
            )?;
        }
        let mut profile = ProviderProfile::new(
            "compaction-test".to_owned(),
            ProviderKind::OpenAiCompatible,
            "compaction-model".to_owned(),
        );
        profile.max_context_tokens.get_or_insert(32_768);
        profile.max_supported_output_tokens = Some(4_096);
        profile.base_url = Some("http://127.0.0.1:1234/v1".to_owned());

        let normalisation = app.compact_sources_use_case(
            &compact_input(&session_ref, CompactionMode::Normalisation),
            route(&profile, &EchoCompactor),
            &mut |_| {},
        );
        assert!(normalisation.is_err(), "la normalisation ne passe pas par l'IA");

        let first = app
            .compact_sources_use_case(
                &compact_input(&session_ref, CompactionMode::Nettoyage),
                route(&profile, &EchoCompactor),
                &mut |_| {},
            )?
            .data;
        assert_eq!((first.unit_count, first.compacted, first.reused), (2, 1, 0));
        assert_eq!(first.rejected.len(), 1);
        assert!(first.rejected.iter().all(|rejection| rejection.reason.contains("999")));
        assert!(first.ai_operation_id.is_some());

        let second = app
            .compact_sources_use_case(
                &compact_input(&session_ref, CompactionMode::Nettoyage),
                route(&profile, &EchoCompactor),
                &mut |_| {},
            )?
            .data;
        assert_eq!((second.compacted, second.reused), (0, 1), "la compaction est réutilisée");

        let status = app
            .source_compaction_status_use_case(&crate::ShowSourceCompactionsInput {
                session_reference: session_ref.clone(),
                ocr: false,
                ocr_languages: "fra".to_owned(),
                excluded_material_references: Vec::new(),
            })?
            .data;
        assert_eq!(status.entries.iter().filter(|entry| entry.cleaned_chars.is_some()).count(), 1);
        assert!(status.entries.iter().all(|entry| entry.condensed_chars.is_none()));

        let auto = prepare(&app, &session_ref, crate::CompactionSelection::Auto)?;
        let modes = auto
            .chunks
            .iter()
            .filter_map(|chunk| chunk.compaction.as_ref().map(|compaction| compaction.mode))
            .collect::<Vec<_>>();
        assert_eq!(modes.len(), 2);
        assert!(modes.contains(&CompactionMode::Nettoyage));
        assert!(modes.contains(&CompactionMode::Normalisation));
        assert!(auto.chunks.iter().any(|chunk| chunk.content.starts_with("la régularisation L2")));

        let normalised = prepare(
            &app,
            &session_ref,
            crate::CompactionSelection::Only(CompactionMode::Normalisation),
        )?;
        assert!(normalised.chunks.iter().all(|chunk| {
            chunk.compaction.as_ref().is_some_and(|compaction| {
                compaction.mode == CompactionMode::Normalisation
                    && compaction.mode_version == "normalisation@3"
            })
        }));
        assert!(normalised.chunks.iter().any(|chunk| chunk.content.starts_with("Alors euh, la")));
        assert_ne!(auto.input_fingerprint, normalised.input_fingerprint);
        Ok(())
    }

    #[test]
    fn a_stored_compaction_that_fails_the_fidelity_checks_is_unusable_everywhere() -> TestResult {
        let directory = tempfile::tempdir()?;
        let app = NemoApp::initialize(directory.path().join("vault"), None)?;
        let year = app.create_year("2026-2027", None, None, None)?;
        app.use_year(&year.label)?;
        let course = app.create_course("Fidelite", None)?;
        let session = app.create_session(&course.id.short_ref(), None, None)?;
        let session_ref = session.id.to_string();
        let path = directory.path().join("fidele.txt");
        std::fs::write(
            &path,
            "Alors euh, la régularisation L2 pénalise les coefficients de grande amplitude.",
        )?;
        app.ingest_add(
            &path,
            "professor_material",
            Some(&course.id.short_ref()),
            Some(&session.id.short_ref()),
        )?;
        let mut profile = ProviderProfile::new(
            "compaction-test".to_owned(),
            ProviderKind::OpenAiCompatible,
            "compaction-model".to_owned(),
        );
        profile.max_context_tokens.get_or_insert(32_768);
        profile.max_supported_output_tokens = Some(4_096);
        profile.base_url = Some("http://127.0.0.1:1234/v1".to_owned());
        let run = |app: &NemoApp| -> Result<SourceCompactionOutcome, AppError> {
            Ok(app
                .compact_sources_use_case(
                    &compact_input(&session_ref, CompactionMode::Nettoyage),
                    route(&profile, &EchoCompactor),
                    &mut |_| {},
                )?
                .data)
        };
        let status = |app: &NemoApp| -> Result<SourceCompactionStatus, AppError> {
            Ok(app
                .source_compaction_status_use_case(&crate::ShowSourceCompactionsInput {
                    session_reference: session_ref.clone(),
                    ocr: false,
                    ocr_languages: "fra".to_owned(),
                    excluded_material_references: Vec::new(),
                })?
                .data)
        };
        let prepare_unusable = |app: &NemoApp| -> Result<Vec<UnusableCompaction>, AppError> {
            Ok(app
                .prepare_digest_context_use_case(
                    &crate::PrepareDigestContextInput {
                        session_reference: session_ref.clone(),
                        ocr: false,
                        ocr_languages: "fra".to_owned(),
                        excluded_material_references: Vec::new(),
                        compaction: crate::CompactionSelection::Auto,
                    },
                    &mut |_| {},
                )?
                .data
                .unusable_compactions)
        };
        assert_eq!(run(&app)?.compacted, 1);
        assert!(prepare_unusable(&app)?.is_empty());

        // Le fichier de compaction est modifié à la main : un nombre absent de la source.
        let directory_of_records = directory.path().join("vault/.nemo/compactions/nettoyage");
        let record_path = std::fs::read_dir(&directory_of_records)?
            .next()
            .ok_or("un enregistrement attendu")??
            .path();
        let mut record: serde_json::Value = serde_json::from_slice(&std::fs::read(&record_path)?)?;
        let tampered = format!("{} valeur 999", record["text"].as_str().unwrap_or_default());
        record["text"] = serde_json::json!(tampered);
        std::fs::write(&record_path, serde_json::to_vec_pretty(&record)?)?;

        // `compact show` le marque invalide, au lieu d'afficher ses caractères.
        let shown = status(&app)?;
        assert_eq!(shown.entries.len(), 1);
        assert_eq!(shown.entries[0].cleaned_chars, None);
        assert_eq!(shown.entries[0].unusable_modes, vec![CompactionMode::Nettoyage]);
        // La préparation l'écarte et le dit, avec le mode concerné.
        assert_eq!(
            prepare_unusable(&app)?,
            vec![UnusableCompaction { mode: CompactionMode::Nettoyage, count: 1 }]
        );
        // `compact run` ne le compte plus « déjà compacté » : il le refait.
        let redone = run(&app)?;
        assert_eq!((redone.compacted, redone.reused), (1, 0));
        assert!(status(&app)?.entries[0].unusable_modes.is_empty());
        assert!(prepare_unusable(&app)?.is_empty());
        Ok(())
    }

    #[test]
    fn a_window_too_small_for_the_compaction_prompt_is_refused_with_the_fix() -> TestResult {
        let directory = tempfile::tempdir()?;
        let app = NemoApp::initialize(directory.path().join("vault"), None)?;
        let year = app.create_year("2026-2027", None, None, None)?;
        app.use_year(&year.label)?;
        let course = app.create_course("Fenetre compaction", None)?;
        let session = app.create_session(&course.id.short_ref(), None, None)?;
        let path = directory.path().join("cours.txt");
        std::fs::write(
            &path,
            "Alors euh, la régularisation L2 pénalise les coefficients de grande amplitude.",
        )?;
        app.ingest_add(
            &path,
            "professor_material",
            Some(&course.id.short_ref()),
            Some(&session.id.short_ref()),
        )?;
        let mut profile = ProviderProfile::new(
            "compaction-tiny".to_owned(),
            ProviderKind::OpenAiCompatible,
            "compaction-model".to_owned(),
        );
        profile.max_context_tokens = Some(1_024);
        profile.max_supported_output_tokens = Some(256);
        profile.base_url = Some("http://127.0.0.1:1234/v1".to_owned());
        let error = app
            .compact_sources_use_case(
                &compact_input(&session.id.to_string(), CompactionMode::Nettoyage),
                route(&profile, &EchoCompactor),
                &mut |_| {},
            )
            .err()
            .ok_or("une fenêtre minuscule doit être refusée")?
            .to_string();
        assert!(error.contains("est trop petite pour cette opération"), "{error}");
        assert!(error.contains("set-model-limits"), "{error}");
        Ok(())
    }
}
