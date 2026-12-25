//! Transcription audio d'une ressource, du run au transcript indexé.

use super::model_fingerprint::fingerprint_model_artifact;
use super::preflight::{RunModel, validate_asr_preflight};
use super::*;

struct TranscriptionProcessingArtifacts {
    transcription: TranscriptionOutput,
    transcript_sha256: String,
    transcript_size_bytes: u64,
    raw_output_sha256: String,
    raw_output_size_bytes: u64,
    quarantine_path: Option<String>,
    automatic_repairs: Vec<TranscriptionAutomaticRepair>,
    cleanup: nemo_core::TranscriptCleanupReport,
}

impl NemoApp {
    /// Cas d'usage typé de transcription ASR avec progression.
    #[tracing::instrument(skip_all, fields(operation = "audio.transcribe"))]
    pub fn transcribe_audio_use_case(
        &self,
        input: &crate::TranscribeAudioInput,
        progress: &mut ProgressCallback<'_>,
    ) -> Result<ApplicationResult<TranscriptionOutcome>, AppError> {
        self.transcribe_audio_with_preflight(
            &input.material_reference,
            &input.preflight,
            input.options.clone(),
            input.normalization_run_reference.as_deref(),
            input.allow_sensitive_remote,
            progress,
        )
        .map(ApplicationResult::ok)
    }

    /// Transcrit une ressource audio avec le moteur sélectionné dans les préférences ASR.
    ///
    /// La factory ne bascule jamais vers un autre moteur en cas d'échec. Le chemin
    /// du modèle est vérifié contre le format physique attendu par ce moteur.
    pub fn transcribe_audio(
        &self,
        reference: &str,
        model_path: &Path,
        options: TranscriptionOptions,
    ) -> Result<TranscriptionOutcome, AppError> {
        let mut no_progress = |_event: ExecutionProgress| {};
        self.transcribe_audio_with_progress(reference, model_path, options, &mut no_progress)
    }

    /// Transcrit une ressource et relaie la progression de la normalisation puis de l'ASR.
    pub fn transcribe_audio_with_progress(
        &self,
        reference: &str,
        model_path: &Path,
        options: TranscriptionOptions,
        progress: &mut ProgressCallback<'_>,
    ) -> Result<TranscriptionOutcome, AppError> {
        let preflight = self.preflight_transcription_with_explicit_path(model_path, progress)?;
        self.transcribe_audio_with_preflight(reference, &preflight, options, None, false, progress)
    }

    /// Transcrit en réutilisant un run FFmpeg déjà validé, sans refaire la normalisation.
    pub fn transcribe_audio_with_prepared_normalization(
        &self,
        reference: &str,
        model_path: &Path,
        options: TranscriptionOptions,
        normalization_run_reference: &str,
        progress: &mut ProgressCallback<'_>,
    ) -> Result<TranscriptionOutcome, AppError> {
        let preflight = self.preflight_transcription_with_explicit_path(model_path, progress)?;
        self.transcribe_audio_with_preflight(
            reference,
            &preflight,
            options,
            Some(normalization_run_reference),
            false,
            progress,
        )
    }

    fn transcribe_audio_with_preflight(
        &self,
        reference: &str,
        preflight: &AsrPreflight,
        options: TranscriptionOptions,
        normalization_run_reference: Option<&str>,
        allow_sensitive_remote: bool,
        progress: &mut ProgressCallback<'_>,
    ) -> Result<TranscriptionOutcome, AppError> {
        let _privacy = crate::privacy_lock::shared_or_refuse(&self.vault)?;
        let _activity = nemo_shutdown::activity("transcription audio");
        progress(ExecutionProgress::activity("Préparation de la transcription"));
        let preferences = &preflight.preferences;
        let engine_id = preferences.default_engine;
        let model_id = preferences.default_model;
        // Le verrou partagé précède toute validation qui dépend du modèle : une
        // suppression concurrente ne peut pas gagner la course entre preflight et usage.
        // Une suppression doit obtenir le verrou exclusif correspondant.
        let _model_lock = match &preflight.model {
            AsrModelRequirement::Local { .. } => {
                Some(AsrModelLock::lock_shared(&self.asr()?.model_cache_root, engine_id, model_id)?)
            }
            AsrModelRequirement::Remote { .. } => None,
        };
        // Les fichiers lus à côté du modèle (VAD de whisper.cpp) sont tenus de la
        // même façon : leur retrait ou leur réparation est refusé jusqu'à la fin
        // du run.
        let _auxiliary_locks =
            lock_auxiliary_files(&self.asr()?.model_cache_root, &preflight.auxiliary_files)?;
        validate_asr_preflight(self, preflight)?;
        let run_model = RunModel::from_preflight(preflight)?;
        let engine = self.engine_for(engine_id)?;
        // Le moteur est une instance immuable liée à NemoApp : son identité et son
        // chemin d'exécutable sont ceux qui ont réussi la prévalidation avant l'audio.
        let engine_version = preflight.engine_version.clone();

        let options = options.validate()?;
        let requested_language_override = options.language_override.clone();
        let material = self.resolve_audio_material(reference)?;
        if material.sensitive
            && engine_id == nemo_core::AsrEngineId::Remote
            && !allow_sensitive_remote
        {
            return Err(AppError::Refused(format!(
                "« {} » est marqué confidentiel : le moteur ASR distant ne peut pas recevoir cet audio sans consentement explicite ; après accord, relance avec l’option `--allow-sensitive-remote`",
                material.original_name,
            )));
        }
        // Résoudre depuis le cours propriétaire du matériel, jamais depuis le contexte actif.
        let course =
            self.repository.get_course(material.course_id)?.ok_or_else(|| CoreError::NotFound {
                entity: "cours propriétaire de la ressource audio",
                reference: material.course_id.to_string(),
            })?;
        ensure_course_accepts_operations(&course)?;
        let options = options.resolve_for_course(&course.transcription_profile)?;
        // Sort du prompt du cours avec ce moteur et ce set : consigné dans le
        // run, et dit à l'utilisateur avant la normalisation.
        let invocation = engine.invocation(&options, &preflight.engine_options)?;
        if let Some(note) = nemo_asr::prompt_delivery_note(
            engine_id,
            &preflight.transcribe_set.id,
            invocation.prompt_delivery,
            &options,
        ) {
            progress(if note.warning {
                ExecutionProgress::warning(note.message)
            } else {
                ExecutionProgress::informational(note.message)
            });
        }

        // Cette opération crée et vérifie le WAV d'interopérabilité en conservant
        // l'original. Son job/run reste séparé du run ASR ci-dessous.
        let normalized = match normalization_run_reference {
            Some(run_reference) => {
                progress(ExecutionProgress::activity("Réutilisation de la normalisation validée"));
                self.load_audio_normalization_outcome(&material, run_reference)?
            }
            None => self.normalize_audio_with_progress(reference, progress)?,
        };
        let normalized_audio_absolute = self.vault.resolve_relative(&normalized.output_path)?;
        let normalized_fingerprint = Vault::fingerprint_file(&normalized_audio_absolute)?;
        if normalized_fingerprint.sha256 != normalized.output_sha256
            || normalized_fingerprint.size_bytes != normalized.output_size_bytes
        {
            return Err(CoreError::Conflict(
                "le WAV normalisé ne correspond plus à son empreinte enregistrée".to_owned(),
            )
            .into());
        }

        let model_name = run_model.name.clone();

        let normalized_directory = Path::new(&normalized.output_path)
            .parent()
            .ok_or_else(|| CoreError::Conflict(
                "le chemin du WAV normalisé est invalide ; relance la transcription, et vérifie le coffre avec `nemo doctor`"
                    .to_owned(),
            ))?;
        let normalization_manifest = normalized_directory.join("normalization.json");
        let normalization_manifest_absolute =
            self.vault.resolve_relative(&normalization_manifest)?;
        if !normalization_manifest_absolute.is_file() {
            return Err(CoreError::Conflict(
                "le manifeste de normalisation audio est absent".to_owned(),
            )
            .into());
        }
        let normalization_manifest_path =
            normalization_manifest.to_string_lossy().replace('\\', "/");
        let transcribe_set_snapshot =
            serde_json::to_value(&preflight.transcribe_set).map_err(|error| {
                CoreError::Persistence(format!("sérialisation du profil technique : {error}"))
            })?;
        let engine_options_snapshot = preflight.engine_options.clone();
        let effective_prompt = options.effective_prompt();
        let submitted_prompt = invocation.prompt_delivery.submitted(effective_prompt.as_deref());
        let cleanup_context = nemo_asr::transcript_cleanup::CleanupContext {
            requested_language: (options.language != "auto").then_some(options.language.as_str()),
            prompt: submitted_prompt.map(|text| nemo_asr::transcript_cleanup::CleanupPrompt {
                text,
                delivery: invocation.prompt_delivery,
            }),
            lexicon_terms: &options.lexicon_terms,
            initial_prompt: options.initial_prompt.as_deref(),
        };
        let preferences_snapshot = serde_json::to_value(preferences).map_err(|error| {
            CoreError::Persistence(format!("sérialisation des préférences ASR : {error}"))
        })?;
        let run_options = serde_json::json!({
            "language": options.language,
            "requested_language_override": requested_language_override,
            "course_transcription_profile": course.transcription_profile,
            "threads": options.threads,
            "initial_prompt": options.initial_prompt,
            "lexicon_terms": options.lexicon_terms,
            "effective_prompt": effective_prompt,
            // Ce que le modèle reçoit réellement : la récupération et la
            // détection des échos lisent ces valeurs.
            "prompt_delivery": invocation.prompt_delivery,
            "submitted_prompt": submitted_prompt,
            "engine_arguments": invocation.arguments,
            "device": "cpu",
            "input_format": "wav_pcm_s16le_16000_mono",
            "engine_id": engine_id.as_str(),
            "engine_version": engine_version,
            "engine_options": engine_options_snapshot,
            "asr_preferences": preferences_snapshot,
            "transcribe_set": transcribe_set_snapshot,
            "model_file": model_name,
            "model_id": run_model.id,
            "model_format": run_model.format,
            "model_sha256": run_model.sha256,
            "model_size_bytes": run_model.size_bytes,
            "remote_model": run_model.remote,
            "auxiliary_artifacts": preflight
                .auxiliary_files
                .iter()
                .map(|file| serde_json::json!({
                    "id": file.id,
                    "revision": file.revision,
                    "sha256": file.sha256,
                    "size_bytes": file.size_bytes,
                }))
                .collect::<Vec<_>>(),
            "normalization_run_id": normalized.run.id,
            "normalized_audio_sha256": normalized.output_sha256,
            "transcript_cleanup": nemo_asr::transcript_cleanup::cleanup_policy_record(),
        });
        let schema_version = match engine_id {
            AsrEngineId::FasterWhisper => "faster-whisper-worker-json-v1",
            AsrEngineId::WhisperCpp => "whisper-cli-json-v1",
            AsrEngineId::Remote => "nemo-remote-asr-whisper-json-v1",
        };
        let metadata = RunMetadata::new(
            engine_id.as_str(),
            Some(engine_version.clone()),
            Some(model_name.clone()),
            run_options,
            None,
            normalization_manifest_path,
            Some(schema_version.to_owned()),
        )?;
        let job = self.create_processing_job(
            ProcessingTarget::Material(material.id),
            ProcessingJobType::Transcription,
        )?;
        let job_reference = job.id.short_ref();
        let run = self.start_processing_attempt(&job_reference, metadata)?;
        // `nemo jobs cancel` arrête le moteur (processus local, morceaux distants)
        // au lieu de le laisser finir puis d'écarter son résultat.
        let _cancel_watch = self.watch_job_cancellation(&job_reference)?;
        super::processing::report_processing_run_started(&run, progress);
        let material_directory = Path::new(&material.stored_path)
            .parent()
            .ok_or_else(|| CoreError::Conflict("chemin de ressource audio invalide".to_owned()))?;
        let run_directory = material_directory
            .join("derived")
            .join("transcripts")
            .join(format!("run-{}", run.id.short_ref()));
        // Conserver le nom historique garantit la récupération des runs déjà persistés.
        let raw_output_relative = run_directory.join("whisper-output.json");
        let transcript_relative = run_directory.join("transcript.json");
        let quarantine_relative = run_directory.join("transcript-quarantine.json");
        let raw_output_path = raw_output_relative.to_string_lossy().replace('\\', "/");
        let transcript_path = transcript_relative.to_string_lossy().replace('\\', "/");

        // Le moteur distant annonce un pourcentage à chaque morceau reçu (ou
        // réutilisé) : leur nombre dit ce que la reprise n'aura pas à redemander.
        let pieces_received = std::cell::Cell::new(0_usize);
        let processing_result = (|| -> Result<TranscriptionProcessingArtifacts, AppError> {
            self.vault.ensure_directory(&run_directory)?;
            self.update_processing_progress(&job_reference, ProcessingStage::Transcribe, 0.10)?;
            let raw_output_absolute = self.vault.resolve_relative(&raw_output_relative)?;
            let mut progress_error = None;
            let mut last_percent = 0_u8;
            // Le JSON brut fait foi : la sortie du moteur confirme seulement
            // qu'il l'a validé, puis Nemo le relit plus bas.
            let _engine_output = {
                let mut report_asr_progress = |event: ExecutionProgress| {
                    if event.percent.is_some() {
                        pieces_received.set(pieces_received.get().saturating_add(1));
                    }
                    if let Some(percent) = event.percent
                        && percent > last_percent
                    {
                        let mapped = 0.10 + (f64::from(percent) * 0.80 / 100.0);
                        if let Err(error) = self.update_processing_progress(
                            &job_reference,
                            ProcessingStage::Transcribe,
                            mapped.min(0.90),
                        ) && progress_error.is_none()
                        {
                            progress_error = Some(error.to_string());
                        }
                        last_percent = percent;
                    }
                    progress(event);
                };
                engine.transcribe_with_engine_options_and_progress(
                    &normalized_audio_absolute,
                    run_model.path.as_deref().unwrap_or(Path::new("")),
                    &raw_output_absolute,
                    options.clone(),
                    &preflight.engine_options,
                    &mut report_asr_progress,
                )?
            };
            if let Some(error) = progress_error {
                progress(ExecutionProgress::activity(format!(
                    "Attention : progression ASR non enregistrée en base ({}) ; le traitement continue",
                    truncate_failure_message(&error),
                )));
            }
            let normalized_after = Vault::fingerprint_file(&normalized_audio_absolute)?;
            if normalized_after.sha256 != normalized_fingerprint.sha256
                || normalized_after.size_bytes != normalized_fingerprint.size_bytes
            {
                return Err(CoreError::Conflict(
                    "le WAV normalisé a été modifié pendant la transcription".to_owned(),
                )
                .into());
            }
            if let Some(path) = &run_model.path {
                let model_after = fingerprint_model_artifact(path)?;
                if Some(&model_after.sha256) != run_model.sha256.as_ref()
                    || Some(model_after.size_bytes) != run_model.size_bytes
                {
                    return Err(CoreError::Conflict(
                        "l'artefact modèle ASR a été modifié pendant la transcription".to_owned(),
                    )
                    .into());
                }
            }
            for file in &preflight.auxiliary_files {
                ensure_auxiliary_unchanged(file, "pendant la transcription")?;
            }
            let raw_output_bytes =
                read_regular_file_limited(&raw_output_absolute, MAX_TRANSCRIPTION_ARTIFACT_BYTES)?;
            if raw_output_bytes.is_empty() {
                return Err(CoreError::Conflict(
                    "le moteur ASR a produit un JSON brut vide".to_owned(),
                )
                .into());
            }
            let mut parsed = nemo_asr::parse_whisper_json(&raw_output_bytes)?;
            let automatic_repairs =
                apply_transcription_audio_bounds(&mut parsed, normalized.audio.duration_ms);
            let cleanup = nemo_asr::transcript_cleanup::apply(&mut parsed, &cleanup_context);
            let transcription = parsed.output;
            transcription.validate()?;
            // Le moteur a fini : quarantaine, transcript et index s'écrivent d'un bloc.
            let _persisting = nemo_shutdown::protect("enregistrement de la transcription");
            let raw_output_sha256 = hex::encode(Sha256::digest(&raw_output_bytes));
            let quarantine_path = if let Some(quarantine) = build_transcription_quarantine_artifact(
                &raw_output_bytes,
                &transcription,
                &raw_output_path,
                &raw_output_sha256,
                normalized.audio.duration_ms,
            ) {
                let quarantine_bytes = serde_json::to_vec_pretty(&quarantine).map_err(|error| {
                    CoreError::Persistence(format!("sérialisation de la quarantaine : {error}"))
                })?;
                if quarantine_bytes.len() as u64 > MAX_TRANSCRIPTION_ARTIFACT_BYTES {
                    return Err(CoreError::Conflict(
                        "le document de quarantaine dépasse la limite de 64 Mio".to_owned(),
                    )
                    .into());
                }
                self.vault.write_atomic(&quarantine_relative, &quarantine_bytes)?;
                Some(quarantine_relative.to_string_lossy().replace('\\', "/"))
            } else {
                None
            };
            let raw_output_size_bytes = u64::try_from(raw_output_bytes.len()).map_err(|error| {
                CoreError::Persistence(format!("taille du JSON ASR non représentable : {error}"))
            })?;
            self.update_processing_progress(&job_reference, ProcessingStage::Validate, 0.95)?;

            let artifact = serde_json::json!({
                "schema_version": 1,
                "artifact_kind": "transcription",
                "material_id": material.id,
                "source": {
                    "original_path": material.stored_path,
                    "original_sha256": material.sha256,
                    "normalized_audio_path": normalized.output_path,
                    "normalized_audio_sha256": normalized.output_sha256,
                    "normalization_run_id": normalized.run.id,
                },
                "engine": {
                    "id": engine_id.as_str(),
                    "version": engine_version,
                },
                "model": {
                    "id": run_model.id,
                    "artifact_name": model_name,
                    "format": run_model.format,
                    "sha256": run_model.sha256,
                    "size_bytes": run_model.size_bytes,
                    "remote": run_model.remote,
                },
                "remote_model": run_model.remote,
                "model_file": model_name,
                "model_sha256": run_model.sha256,
                "model_size_bytes": run_model.size_bytes,
                "asr_preferences": preferences,
                "transcribe_set": preflight.transcribe_set,
                "engine_options": preflight.engine_options,
                "options": options,
                "raw_output_path": raw_output_path,
                "raw_output_sha256": raw_output_sha256,
                "raw_output_size_bytes": raw_output_size_bytes,
                "audio_duration_ms": normalized.audio.duration_ms,
                "detected_language": transcription.detected_language,
                "review_state": if transcription.diagnostics.is_empty() { "pending_approval" } else { "needs_review" },
                "quarantine_path": quarantine_path,
                "automatic_repairs": automatic_repairs,
                "transcript_cleanup": cleanup,
                "diagnostics": transcription.diagnostics,
                "segments": transcription.segments,
            });
            let bytes = serde_json::to_vec_pretty(&artifact).map_err(|error| {
                CoreError::Persistence(format!("sérialisation du transcript : {error}"))
            })?;
            if u64::try_from(bytes.len()).map_err(|error| {
                CoreError::Persistence(format!("taille du transcript non représentable : {error}"))
            })? > MAX_TRANSCRIPTION_ARTIFACT_BYTES
            {
                return Err(CoreError::Conflict(
                    "le transcript sérialisé dépasse la limite de 64 Mio".to_owned(),
                )
                .into());
            }
            let transcript_sha256 = hex::encode(Sha256::digest(&bytes));
            let transcript_size_bytes = u64::try_from(bytes.len()).map_err(|error| {
                CoreError::Persistence(format!("taille du transcript non représentable : {error}"))
            })?;
            self.vault.write_atomic(&transcript_relative, &bytes)?;

            // Les transcriptions approuvables restent des artefacts versionnés ;
            // leur texte est aussi indexé localement pour `nemo search`. Comme pour
            // l'indexation des textes importés, les contenus volumineux ne sont
            // pas copiés intégralement dans FTS5.
            const MAX_INDEXED_TRANSCRIPT_BYTES: usize = 2 * 1024 * 1024;
            let transcript_text_bytes = transcription
                .segments
                .iter()
                .fold(0_usize, |total, segment| total.saturating_add(segment.text.len() + 1));
            let transcript_title = format!("Transcription — {}", material.original_name);
            let mut search_content = format!("{transcript_title}\n");
            if transcript_text_bytes <= MAX_INDEXED_TRANSCRIPT_BYTES {
                for segment in &transcription.segments {
                    search_content.push_str(&segment.text);
                    search_content.push('\n');
                }
            } else {
                search_content.push_str("contenu de transcription volumineux non indexé");
            }
            self.search_repository.replace_run_documents(
                "transcript",
                &material.id.to_string(),
                &run.id.to_string(),
                &transcript_title,
                &search_content,
            )?;

            Ok(TranscriptionProcessingArtifacts {
                transcription,
                transcript_sha256,
                transcript_size_bytes,
                raw_output_sha256,
                raw_output_size_bytes,
                quarantine_path,
                automatic_repairs,
                cleanup,
            })
        })();

        let TranscriptionProcessingArtifacts {
            transcription,
            transcript_sha256,
            transcript_size_bytes,
            raw_output_sha256,
            raw_output_size_bytes,
            quarantine_path,
            automatic_repairs,
            cleanup,
        } = match processing_result {
            Ok(result) => result,
            Err(error) => {
                let _remove_transcript = self.vault.remove_file(&transcript_relative);
                let _remove_quarantine = self.vault.remove_file(&quarantine_relative);
                // Le JSON brut de l'ASR, s'il existe, garde le dossier : il sert à la récupération.
                let _remove_directory = self.vault.remove_empty_directory(&run_directory);
                if self.processing_job_is_cancelled(&job_reference) {
                    return Err(Self::cancelled_processing_error());
                }
                let mut failure_message = truncate_failure_message(&error.to_string());
                let raw_output_exists = self
                    .vault
                    .resolve_relative(&raw_output_relative)
                    .is_ok_and(|path| safe_regular_file_exists(&path));
                if raw_output_exists {
                    failure_message.push_str(&format!(
                        " ; JSON ASR brut conservé pour récupération : {raw_output_path}"
                    ));
                }
                if nemo_shutdown::token().is_requested() {
                    self.interrupt_after_shutdown(&job_reference, &failure_message)?;
                    // L'activité de cette fonction retient la sortie du processus
                    // jusqu'ici : le conseil de reprise est affiché avant l'arrêt.
                    if !engine_id.uses_local_model() {
                        progress(ExecutionProgress::warning(remote_resume_notice(
                            pieces_received.get(),
                            true,
                        )));
                        // Cet avis dit déjà ce que la reprise réutilise : l'avis générique
                        // de la commande ne doit pas affirmer le contraire.
                        nemo_shutdown::note_resume_advice_given();
                    }
                    return Err(error);
                }
                self.fail_processing_job(&job_reference, "transcription_failed", &failure_message)?;
                if raw_output_exists {
                    progress(ExecutionProgress::activity(
                        "Le moteur ASR a échoué ; inspection de sa sortie brute par Nemo",
                    ));
                    match self.recover_transcription_from_failed_job(&job_reference, progress) {
                        Ok(recovered) => {
                            let coverage = recovered
                                .recovery_report
                                .as_ref()
                                .map(|report| coverage_sentence(report.covered_timeline_percent))
                                .unwrap_or_else(|| "couverture temporelle indisponible".to_owned());
                            progress(ExecutionProgress::warning(format!(
                                "Une sortie exploitable a été récupérée sans relancer le moteur : {coverage}. Le job ASR d'origine reste marqué en échec et son JSON brut est conservé."
                            )));
                            return Ok(recovered);
                        }
                        Err(recovery_error) => {
                            progress(ExecutionProgress::warning(format!(
                                "La récupération automatique n'a pas abouti : {}. Le JSON brut reste conservé. Tu peux inspecter ce fichier et tenter `nemo transcript recover {job_ref}` ; si sa structure n'est pas récupérable, une nouvelle transcription complète sera nécessaire.",
                                truncate_failure_message(&recovery_error.to_string()),
                                job_ref = job_reference,
                            )));
                        }
                    }
                } else {
                    progress(ExecutionProgress::warning(if engine_id.uses_local_model() {
                        "Aucun fichier JSON ASR exploitable n'a été écrit à l'emplacement attendu. Nemo ne peut pas reconstruire les segments absents ; une nouvelle transcription complète est nécessaire.".to_owned()
                    } else {
                        remote_resume_notice(pieces_received.get(), false)
                    }));
                }
                return Err(error);
            }
        };

        let completed_job = self.succeed_processing_job(
            &job_reference,
            Some(transcript_path.clone()),
            RunValidationState::Valid,
        )?;
        let completed_run =
            self.repository.list_processing_runs(completed_job.id)?.into_iter().last().ok_or_else(
                || {
                    CoreError::Conflict(
                        "run de transcription introuvable après finalisation".to_owned(),
                    )
                },
            )?;

        Ok(TranscriptionOutcome {
            material_id: material.id,
            job: completed_job,
            run: completed_run,
            normalized_audio_path: normalized.output_path,
            raw_output_path,
            transcript_path,
            quarantine_path,
            transcript_sha256,
            transcript_size_bytes,
            raw_output_sha256,
            raw_output_size_bytes,
            model_sha256: run_model.sha256,
            model_size_bytes: run_model.size_bytes,
            remote_model: run_model.remote,
            audio_duration_ms: normalized.audio.duration_ms,
            transcription,
            automatic_repairs,
            cleanup: Some(cleanup),
            recovery_report: None,
        })
    }
}

/// Conseil de reprise d'une transcription distante interrompue, selon le nombre
/// de morceaux déjà reçus : sans aucun, il n'y a rien de conservé à annoncer.
/// `by_user` distingue l'arrêt demandé (Ctrl+C) de l'échec du fournisseur.
fn remote_resume_notice(received: usize, by_user: bool) -> String {
    let start = if by_user {
        "La transcription distante a été interrompue"
    } else {
        "La transcription distante s'est interrompue"
    };
    match received {
        0 => format!(
            "{start} avant le premier morceau : rien n'a encore été reçu. Relance la même commande pour la refaire."
        ),
        1 => format!(
            "{start}. 1 morceau déjà reçu est conservé : relance la même commande pour reprendre au morceau suivant."
        ),
        count => format!(
            "{start}. {count} morceaux déjà reçus sont conservés : relance la même commande pour reprendre au morceau suivant."
        ),
    }
}

/// Part de la timeline couverte par une sortie récupérée, avec la virgule du français.
fn coverage_sentence(percent: f64) -> String {
    format!("{percent:.1} % de couverture temporelle cumulée").replace('.', ",")
}

/// Verrou partagé sur chaque fichier auxiliaire, puis contrôle qu'il n'a pas
/// changé depuis le préflight : la vérification et l'usage portent sur le même
/// fichier.
fn lock_auxiliary_files(
    models_root: &Path,
    files: &[nemo_core::AuxiliaryFile],
) -> Result<Vec<AsrModelLock>, AppError> {
    files
        .iter()
        .map(|file| {
            let artifact = nemo_asr::auxiliary_artifact(&file.id).ok_or_else(|| {
                CoreError::Conflict(format!(
                    "artefact auxiliaire inconnu du catalogue : {}",
                    file.id
                ))
            })?;
            let lock = AsrModelLock::lock_shared_auxiliary(models_root, &artifact)?;
            ensure_auxiliary_unchanged(file, "depuis la prévalidation")?;
            Ok(lock)
        })
        .collect()
}

/// Empreinte du fichier comparée à celle vérifiée au préflight.
fn ensure_auxiliary_unchanged(
    file: &nemo_core::AuxiliaryFile,
    moment: &str,
) -> Result<(), AppError> {
    let current = fingerprint_model_artifact(&file.path)?;
    if current.sha256 != file.sha256 || current.size_bytes != file.size_bytes {
        let repair = nemo_asr::auxiliary_artifact(&file.id)
            .map(|artifact| format!(" ; répare-le avec `{}`", artifact.repair_command()))
            .unwrap_or_default();
        return Err(CoreError::Conflict(format!(
            "l'artefact {} a été modifié {moment}{repair}",
            file.id
        ))
        .into());
    }
    Ok(())
}

#[cfg(test)]
mod coverage_tests {
    use super::{coverage_sentence, remote_resume_notice};

    #[test]
    fn the_resume_notice_counts_the_pieces_really_received() {
        let none = remote_resume_notice(0, false);
        assert!(none.contains("avant le premier morceau"), "{none}");
        assert!(!none.contains("conservé"), "{none}");
        assert!(remote_resume_notice(1, false).contains("1 morceau déjà reçu est conservé"));
        let many = remote_resume_notice(3, true);
        assert!(many.contains("a été interrompue"), "{many}");
        assert!(many.contains("3 morceaux déjà reçus sont conservés"), "{many}");
    }

    #[test]
    fn the_coverage_uses_a_decimal_comma() {
        assert_eq!(coverage_sentence(87.5), "87,5 % de couverture temporelle cumulée");
    }
}
