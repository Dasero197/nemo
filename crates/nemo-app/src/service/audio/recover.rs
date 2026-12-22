//! Récupération d'une transcription à partir de la sortie brute d'un job échoué.

use super::preflight::is_supported_asr_engine;
use super::*;

impl NemoApp {
    /// Récupère localement le JSON brut d'un job ASR échoué sans relancer l'inférence.
    ///
    /// Le job historique et sa sortie brute restent immuables. La récupération crée un nouveau
    /// job/run, met en quarantaine les segments localement incohérents et produit un brouillon
    /// révisable à partir des segments valides et des diagnostics.
    pub fn recover_transcription_from_failed_job(
        &self,
        job_reference: &str,
        progress: &mut ProgressCallback<'_>,
    ) -> Result<TranscriptionOutcome, AppError> {
        progress(ExecutionProgress::activity("Inspection du job de transcription à récupérer"));
        let source_details = self.show_processing_job(job_reference)?;
        if source_details.job.job_type != ProcessingJobType::Transcription {
            return Err(CoreError::Conflict(
                "la récupération exige un job de transcription".to_owned(),
            )
            .into());
        }
        if source_details.job.state == JobState::Running {
            return Err(CoreError::Conflict(
                "ce job de transcription est marqué en cours ; s'il a été tué (arrêt brutal, coupure), annule-le avec `nemo jobs cancel <job>`, puis relance `nemo transcript recover <job>` (ou `nemo transcribe <ressource>` si aucun JSON brut n'a été écrit)"
                    .to_owned(),
            )
            .into());
        }
        if !matches!(
            source_details.job.state,
            JobState::Failed | JobState::Interrupted | JobState::Cancelled
        ) {
            return Err(CoreError::Conflict(
                "la récupération exige un job de transcription échoué, interrompu ou annulé ; relance `nemo transcribe <ressource>` si le traitement n'a pas abouti"
                    .to_owned(),
            )
            .into());
        }
        let material_id = match source_details.job.target {
            ProcessingTarget::Material(material_id) => material_id,
            _ => {
                return Err(CoreError::Conflict(
                    "le job source ne cible pas un matériel audio".to_owned(),
                )
                .into());
            }
        };
        let material =
            self.repository.get_material(material_id)?.ok_or_else(|| CoreError::NotFound {
                entity: "matériel du job de transcription",
                reference: material_id.to_string(),
            })?;
        if material.media_kind != MediaKind::Audio {
            return Err(CoreError::Conflict(
                "le matériel du job source n'est pas audio".to_owned(),
            )
            .into());
        }
        let source_run = source_details
            .runs
            .iter()
            .rev()
            .find(|run| {
                is_supported_asr_engine(&run.engine)
                    && matches!(
                        run.state,
                        ProcessingRunState::Failed
                            | ProcessingRunState::Interrupted
                            | ProcessingRunState::Cancelled
                    )
            })
            .ok_or_else(|| {
                let has_asr_run =
                    source_details.runs.iter().any(|run| is_supported_asr_engine(&run.engine));
                CoreError::Conflict(if has_asr_run {
                    "aucun run ASR échoué à récupérer dans ce job ; relance `nemo transcribe <ressource>`"
                        .to_owned()
                } else {
                    "ce job n'a pas de run de transcription : c'est une normalisation audio (ou un job sans run), pas une transcription ; relance `nemo transcribe <ressource>`"
                        .to_owned()
                })
            })?;

        let material_directory = Path::new(&material.stored_path)
            .parent()
            .ok_or_else(|| CoreError::Conflict("chemin de ressource audio invalide".to_owned()))?;
        let raw_output_relative = material_directory
            .join("derived")
            .join("transcripts")
            .join(format!("run-{}", source_run.id.short_ref()))
            .join("whisper-output.json");
        let raw_output_path = raw_output_relative.to_string_lossy().replace('\\', "/");
        let raw_output_absolute = self.vault.resolve_relative(&raw_output_relative)?;
        if !raw_output_absolute.exists() {
            return Err(CoreError::Conflict(
                "aucun JSON ASR brut pour ce job : rien à récupérer ; relance `nemo transcribe <ressource>` (en distant, les morceaux déjà reçus sont repris)"
                    .to_owned(),
            )
            .into());
        }
        let raw_bytes =
            read_regular_file_limited(&raw_output_absolute, MAX_TRANSCRIPTION_ARTIFACT_BYTES)?;
        if raw_bytes.is_empty() {
            return Err(CoreError::Conflict(
                "le JSON ASR brut est vide ; aucune récupération n'est possible".to_owned(),
            )
            .into());
        }
        let parsed_sha256 = hex::encode(Sha256::digest(&raw_bytes));
        let raw_output_size_bytes = u64::try_from(raw_bytes.len()).map_err(|error| {
            CoreError::Persistence(format!("taille du JSON ASR non représentable : {error}"))
        })?;
        let raw_output_metadata = fs::symlink_metadata(&raw_output_absolute).map_err(|error| {
            CoreError::Persistence(format!("réinspection du JSON ASR impossible : {error}"))
        })?;
        if !raw_output_metadata.is_file()
            || raw_output_metadata.file_type().is_symlink()
            || raw_output_metadata.len() != raw_output_size_bytes
        {
            return Err(CoreError::Conflict(
                "le JSON ASR brut a changé pendant sa récupération".to_owned(),
            )
            .into());
        }
        progress(ExecutionProgress::activity(
            "Récupération des segments exploitables depuis le JSON brut",
        ));
        let (mut parsed, source_json_truncated, discarded_terminal_segment_index) =
            parse_asr_output_for_recovery(&raw_bytes)?;

        let normalization_run_reference = source_run
            .options
            .get("normalization_run_id")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| {
                CoreError::Conflict(
                    "le run ASR ne référence pas son run de normalisation".to_owned(),
                )
            })?;
        let normalized =
            self.load_audio_normalization_outcome(&material, normalization_run_reference)?;
        if source_run
            .options
            .get("normalized_audio_sha256")
            .and_then(serde_json::Value::as_str)
            .is_some_and(|expected| expected != normalized.output_sha256)
        {
            return Err(CoreError::Conflict(
                "le WAV normalisé ne correspond pas à l'empreinte du run ASR source".to_owned(),
            )
            .into());
        }
        let automatic_repairs =
            apply_transcription_audio_bounds(&mut parsed, normalized.audio.duration_ms);
        // La passe courante, avec le contexte que le run source a consigné :
        // prompt réellement reçu, langue fixée, lexique.
        let recorded_context = RecordedCleanupContext::from_run_options(&source_run.options);
        let cleanup = nemo_asr::transcript_cleanup::apply(&mut parsed, &recorded_context.context());
        let transcription = parsed.output;
        transcription.validate()?;
        let recovery_report = build_transcription_recovery_report(
            &transcription,
            source_json_truncated,
            discarded_terminal_segment_index,
            normalized.audio.duration_ms,
        );
        let model_sha256 = source_run
            .options
            .get("model_sha256")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let model_size_bytes = source_run
            .options
            .get("model_size_bytes")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or_default();
        let model_file = source_run
            .options
            .get("model_file")
            .and_then(serde_json::Value::as_str)
            .or(source_run.model_id.as_deref())
            .unwrap_or("modèle inconnu")
            .to_owned();
        // Un run distant n'a pas d'artefact local : sa provenance est le profil
        // et le modèle du fournisseur.
        let remote_model = source_run
            .options
            .get("remote_model")
            .filter(|value| !value.is_null())
            .map(|value| serde_json::from_value::<nemo_core::RemoteModelIdentity>(value.clone()))
            .transpose()
            .map_err(|error| {
                CoreError::Conflict(format!("modèle distant du run ASR source illisible : {error}"))
            })?;
        let (model_sha256, model_size_bytes) = if remote_model.is_some() {
            (None, None)
        } else {
            (Some(model_sha256), Some(model_size_bytes))
        };
        if remote_model.is_none()
            && (model_sha256.as_deref().is_none_or(str::is_empty)
                || model_size_bytes.is_none_or(|size| size == 0))
        {
            return Err(CoreError::Conflict(
                "le run ASR source ne contient pas l'empreinte complète du modèle ; récupération refusée pour préserver la provenance".to_owned(),
            )
            .into());
        }

        let recovery_options = serde_json::json!({
            "recovered_from_job_id": source_details.job.id.to_string(),
            "recovered_from_run_id": source_run.id.to_string(),
            "raw_output_path": raw_output_path,
            "raw_output_sha256": parsed_sha256,
            "normalization_run_id": normalized.run.id.to_string(),
            "normalized_audio_sha256": normalized.output_sha256,
            "recovery_policy": "app-layer-safe-prefix-recovery-v2",
            "recovery_report": recovery_report.clone(),
            "automatic_repairs": automatic_repairs,
            "transcript_cleanup": nemo_asr::transcript_cleanup::cleanup_policy_record(),
            // Le prompt du run source, tel que le modèle l'a reçu : le résumé
            // de la récupération le montre comme celui de la transcription.
            "effective_prompt": source_run.options.get("effective_prompt"),
            "prompt_delivery": source_run.options.get("prompt_delivery"),
            "submitted_prompt": source_run.options.get("submitted_prompt"),
        });
        let metadata = RunMetadata::new(
            "nemo-asr-recovery",
            Some("recovery-v1".to_owned()),
            source_run.model_id.clone(),
            recovery_options,
            source_run.prompt_version.clone(),
            source_run.input_manifest_path.clone(),
            Some("nemo-transcript-recovery-v1".to_owned()),
        )?;
        let recovery_job = self.create_processing_job(
            ProcessingTarget::Material(material.id),
            ProcessingJobType::Transcription,
        )?;
        let recovery_job_reference = recovery_job.id.short_ref();
        let recovery_run = self.start_processing_attempt(&recovery_job_reference, metadata)?;
        super::processing::report_processing_run_started(&recovery_run, progress);
        let recovery_run_directory = material_directory
            .join("derived")
            .join("transcripts")
            .join(format!("run-{}", recovery_run.id.short_ref()));
        let transcript_relative = recovery_run_directory.join("transcript.json");
        let quarantine_relative = recovery_run_directory.join("transcript-quarantine.json");
        let transcript_path = transcript_relative.to_string_lossy().replace('\\', "/");

        let processing_result = (|| -> Result<(
            String,
            u64,
            Option<String>,
            Vec<TranscriptionAutomaticRepair>,
        ), AppError> {
            self.vault.ensure_directory(&recovery_run_directory)?;
            self.update_processing_progress(
                &recovery_job_reference,
                ProcessingStage::Validate,
                0.25,
            )?;
            let quarantine_path = if let Some(quarantine) = build_transcription_quarantine_artifact(
                &raw_bytes,
                &transcription,
                &raw_output_path,
                &parsed_sha256,
                normalized.audio.duration_ms,
            ) {
                let quarantine_bytes = serde_json::to_vec_pretty(&quarantine).map_err(|error| {
                    CoreError::Persistence(format!("sérialisation de la quarantaine : {error}"))
                })?;
                if quarantine_bytes.len() as u64 > MAX_TRANSCRIPTION_ARTIFACT_BYTES {
                    return Err(CoreError::Conflict(
                        "le document de quarantaine dépasse la limite de 64 Mio".to_owned(),
                    ).into());
                }
                self.vault.write_atomic(&quarantine_relative, &quarantine_bytes)?;
                Some(quarantine_relative.to_string_lossy().replace('\\', "/"))
            } else {
                None
            };
            let artifact = serde_json::json!({
                "schema_version": 1,
                "artifact_kind": "transcription",
                "job_id": recovery_job.id,
                "run_id": recovery_run.id,
                "material_id": material.id,
                "source": {
                    "original_path": material.stored_path,
                    "original_sha256": material.sha256,
                    "normalized_audio_path": normalized.output_path,
                    "normalized_audio_sha256": normalized.output_sha256,
                    "normalization_run_id": normalized.run.id,
                },
                "engine": {
                    "id": "nemo-asr-recovery",
                    "version": "recovery-v1",
                },
                "recovered_from": {
                    "job_id": source_details.job.id,
                    "run_id": source_run.id,
                    "raw_output_path": raw_output_path,
                    "raw_output_sha256": parsed_sha256,
                },
                "model_file": model_file,
                "model_sha256": model_sha256,
                "model_size_bytes": model_size_bytes,
                "remote_model": remote_model,
                "options": source_run.options,
                "raw_output_path": raw_output_path,
                "raw_output_sha256": parsed_sha256,
                "raw_output_size_bytes": raw_output_size_bytes,
                "audio_duration_ms": normalized.audio.duration_ms,
                "recovery_report": recovery_report.clone(),
                "quarantine_path": quarantine_path,
                "automatic_repairs": automatic_repairs,
                "transcript_cleanup": cleanup,
                "detected_language": transcription.detected_language,
                "review_state": "needs_review",
                "diagnostics": transcription.diagnostics,
                "segments": transcription.segments,
            });
            let bytes = serde_json::to_vec_pretty(&artifact).map_err(|error| {
                CoreError::Persistence(format!("sérialisation du transcript récupéré : {error}"))
            })?;
            let transcript_size_bytes = u64::try_from(bytes.len()).map_err(|error| {
                CoreError::Persistence(format!(
                    "taille du transcript récupéré non représentable : {error}"
                ))
            })?;
            if transcript_size_bytes > MAX_TRANSCRIPTION_ARTIFACT_BYTES {
                return Err(CoreError::Conflict(
                    "le transcript récupéré dépasse la limite de 64 Mio".to_owned(),
                )
                .into());
            }
            let transcript_sha256 = hex::encode(Sha256::digest(&bytes));
            self.vault.write_atomic(&transcript_relative, &bytes)?;

            const MAX_INDEXED_TRANSCRIPT_BYTES: usize = 2 * 1024 * 1024;
            let transcript_text_bytes = transcription
                .segments
                .iter()
                .fold(0_usize, |total, segment| total.saturating_add(segment.text.len() + 1));
            let transcript_title = format!("Transcription récupérée — {}", material.original_name);
            let mut search_content =
                format!("{}\n{}\n", transcript_title, material.source_kind.as_str());
            if transcript_text_bytes <= MAX_INDEXED_TRANSCRIPT_BYTES {
                for segment in &transcription.segments {
                    search_content.push_str(&segment.text);
                    search_content.push('\n');
                }
            } else {
                search_content.push_str("contenu de transcription volumineux non indexé");
            }
            self.search_repository.index_document(
                "transcript",
                &recovery_run.id.to_string(),
                &transcript_title,
                &search_content,
            )?;
            Ok((transcript_sha256, transcript_size_bytes, quarantine_path, automatic_repairs))
        })();

        let (transcript_sha256, transcript_size_bytes, quarantine_path, automatic_repairs) =
            match processing_result {
                Ok(result) => result,
                Err(error) => {
                    let _remove_transcript = self.vault.remove_file(&transcript_relative);
                    let _remove_quarantine = self.vault.remove_file(&quarantine_relative);
                    let _remove_directory =
                        self.vault.remove_empty_directory(&recovery_run_directory);
                    self.fail_processing_job(
                        &recovery_job_reference,
                        "transcription_recovery_failed",
                        &truncate_failure_message(&error.to_string()),
                    )?;
                    return Err(error);
                }
            };
        let completed_job = self.succeed_processing_job(
            &recovery_job_reference,
            Some(transcript_path.clone()),
            RunValidationState::Valid,
        )?;
        let completed_run = self
            .repository
            .list_processing_runs(completed_job.id)?
            .into_iter()
            .last()
            .ok_or_else(|| {
                CoreError::Conflict("run de récupération introuvable après finalisation".to_owned())
            })?;

        Ok(TranscriptionOutcome {
            material_id: material.id,
            job: completed_job,
            run: completed_run,
            normalized_audio_path: normalized.output_path,
            raw_output_path,
            raw_output_sha256: parsed_sha256,
            raw_output_size_bytes,
            transcript_path,
            quarantine_path,
            transcript_sha256,
            transcript_size_bytes,
            model_sha256,
            model_size_bytes,
            remote_model,
            audio_duration_ms: normalized.audio.duration_ms,
            transcription,
            automatic_repairs,
            cleanup: Some(cleanup),
            recovery_report: Some(recovery_report),
        })
    }

    /// Cas d'usage typé de récupération d'une sortie brute ASR conservée.
    #[tracing::instrument(skip_all, fields(operation = "audio.recover_transcription"))]
    pub fn recover_transcription_use_case(
        &self,
        input: &crate::RecoverTranscriptionInput,
        progress: &mut ProgressCallback<'_>,
    ) -> Result<ApplicationResult<TranscriptionOutcome>, AppError> {
        self.recover_transcription_from_failed_job(&input.job_reference, progress)
            .map(ApplicationResult::ok)
    }
}
