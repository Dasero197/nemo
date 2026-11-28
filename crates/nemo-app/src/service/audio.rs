//! Inspection, normalisation, lecture et transcription audio.

use super::*;

impl NemoApp {
    /// Inspecte les métadonnées techniques d'une ressource audio importée.
    pub fn inspect_audio(&self, reference: &str) -> Result<AudioInspectOutcome, AppError> {
        let mut no_progress = |_event: ExecutionProgress| {};
        self.inspect_audio_with_progress(reference, &mut no_progress)
    }

    /// Cas d'usage typé d'inspection audio avec progression.
    #[tracing::instrument(skip_all, fields(operation = "audio.inspect"))]
    pub fn inspect_audio_use_case(
        &self,
        input: &crate::InspectAudioInput,
        progress: &mut ProgressCallback<'_>,
    ) -> Result<ApplicationResult<AudioInspectOutcome>, AppError> {
        self.inspect_audio_with_progress(&input.material_reference, progress)
            .map(ApplicationResult::ok)
    }

    /// Liste les ressources audio persistées avec des filtres académiques optionnels.
    pub fn list_audio_resources(
        &self,
        session_reference: Option<&str>,
        course_reference: Option<&str>,
        year_reference: Option<&str>,
    ) -> Result<Vec<AudioResourceSummary>, AppError> {
        let mut materials = if let Some(reference) = session_reference {
            let session = self.resolve_session_for_context(Some(reference))?;
            self.repository.list_session_materials(session.id)?
        } else if let Some(reference) = course_reference {
            let course = self.resolve_course(reference)?;
            self.repository.list_materials(Some(course.id))?
        } else if let Some(reference) = year_reference {
            let year = self.resolve_year(reference)?;
            let mut result = Vec::new();
            for course in self.repository.list_courses(Some(year.id))? {
                result.extend(self.repository.list_materials(Some(course.id))?);
            }
            result
        } else {
            self.repository.list_materials(None)?
        };

        materials.retain(|material| material.media_kind == MediaKind::Audio);
        materials.sort_by(|left, right| {
            left.original_name
                .cmp(&right.original_name)
                .then_with(|| left.id.to_string().cmp(&right.id.to_string()))
        });

        let mut summaries = Vec::with_capacity(materials.len());
        for material in materials {
            let mut session_ids = Vec::new();
            for session in self.repository.list_sessions(None)? {
                if self
                    .repository
                    .list_session_materials(session.id)?
                    .iter()
                    .any(|linked| linked.id == material.id)
                {
                    session_ids.push(session.id);
                }
            }
            summaries.push(AudioResourceSummary { material, session_ids });
        }
        Ok(summaries)
    }

    /// Cas d'usage typé de liste des ressources audio.
    #[tracing::instrument(skip_all, fields(operation = "audio.list_audio_resources"))]
    pub fn list_audio_resources_use_case(
        &self,
        input: &crate::ListAudioResourcesInput,
    ) -> Result<ApplicationResult<Vec<AudioResourceSummary>>, AppError> {
        self.list_audio_resources(
            input.session_reference.as_deref(),
            input.course_reference.as_deref(),
            input.year_reference.as_deref(),
        )
        .map(ApplicationResult::ok)
    }

    /// Cas d'usage typé de consultation d'une ressource audio.
    #[tracing::instrument(skip_all, fields(operation = "audio.show_audio_resource"))]
    pub fn show_audio_resource_use_case(
        &self,
        input: &crate::ShowMaterialInput,
    ) -> Result<ApplicationResult<AudioInspectOutcome>, AppError> {
        self.show_audio_resource(&input.material_reference).map(ApplicationResult::ok)
    }

    /// Affiche les métadonnées techniques persistées d'une ressource audio.
    pub fn show_audio_resource(&self, reference: &str) -> Result<AudioInspectOutcome, AppError> {
        self.inspect_audio(reference)
    }

    /// Inspecte une ressource audio en relayant les battements de vie de FFprobe.
    pub fn inspect_audio_with_progress(
        &self,
        reference: &str,
        progress: &mut ProgressCallback<'_>,
    ) -> Result<AudioInspectOutcome, AppError> {
        progress(ExecutionProgress::activity("Préparation de l'inspection audio"));
        let material = self.resolve_audio_material(reference)?;
        let source_path = self.vault.resolve_relative(&material.stored_path)?;
        let fingerprint = Vault::fingerprint_file(&source_path)?;
        if fingerprint.sha256 != material.sha256 || fingerprint.size_bytes != material.size_bytes {
            return Err(CoreError::Conflict(
                "l'original audio ne correspond plus à l'empreinte enregistrée".to_owned(),
            )
            .into());
        }
        progress(ExecutionProgress::activity("Vérification de la ressource audio"));
        let inspection = self.audio_engine.inspect_with_progress(&source_path, progress)?;
        Ok(AudioInspectOutcome {
            material_id: material.id,
            original_name: material.original_name,
            inspection,
        })
    }

    /// Retourne le chemin absolu de l'original audio ou de sa dernière dérivation normalisée.
    pub fn resolve_audio_playback_path(
        &self,
        reference: &str,
        normalized: bool,
    ) -> Result<PathBuf, AppError> {
        let material = self.resolve_audio_material(reference)?;
        if !normalized {
            return Ok(self.vault.resolve_relative(&material.stored_path)?);
        }

        let jobs = self.repository.list_processing_jobs(None, 100)?;
        let mut candidates: Vec<ProcessingRun> = Vec::new();
        for job in jobs {
            if job.target != ProcessingTarget::Material(material.id)
                || job.job_type != ProcessingJobType::Transcription
            {
                continue;
            }
            for run in self.repository.list_processing_runs(job.id)? {
                if run.state == ProcessingRunState::Succeeded
                    && run.engine.eq_ignore_ascii_case("ffmpeg")
                    && run.output_path.is_some()
                {
                    candidates.push(run);
                }
            }
        }
        candidates.sort_by_key(|run| std::cmp::Reverse(run.created_at));
        let run = candidates.into_iter().next().ok_or_else(|| CoreError::NotFound {
            entity: "dérivation audio normalisée",
            reference: reference.to_owned(),
        })?;
        let relative = run.output_path.as_deref().ok_or_else(|| {
            CoreError::Conflict("run de normalisation sans fichier de sortie".to_owned())
        })?;
        Ok(self.vault.resolve_relative(relative)?)
    }

    /// Cas d'usage typé de normalisation audio avec progression.
    #[tracing::instrument(skip_all, fields(operation = "audio.normalize"))]
    pub fn normalize_audio_use_case(
        &self,
        input: &crate::NormalizeAudioInput,
        progress: &mut ProgressCallback<'_>,
    ) -> Result<ApplicationResult<AudioNormalizationOutcome>, AppError> {
        self.normalize_audio_with_options_and_progress(
            &input.material_reference,
            input.options,
            progress,
        )
        .map(ApplicationResult::ok)
    }

    /// Convertit une ressource audio vers WAV PCM signé 16 kHz mono sans toucher à l'original.
    ///
    /// La préparation est tracée par un job de transcription et un run immuable. Le fichier
    /// dérivé est publié atomiquement dans un dossier propre à cette tentative.
    pub fn normalize_audio(&self, reference: &str) -> Result<AudioNormalizationOutcome, AppError> {
        let mut no_progress = |_event: ExecutionProgress| {};
        self.normalize_audio_with_options_and_progress(
            reference,
            AudioNormalizationOptions::default(),
            &mut no_progress,
        )
    }

    pub fn normalize_audio_with_options(
        &self,
        reference: &str,
        options: AudioNormalizationOptions,
    ) -> Result<AudioNormalizationOutcome, AppError> {
        let mut no_progress = |_event: ExecutionProgress| {};
        self.normalize_audio_with_options_and_progress(reference, options, &mut no_progress)
    }

    /// Normalise une ressource tout en relayant les événements de l'adaptateur audio.
    pub fn normalize_audio_with_progress(
        &self,
        reference: &str,
        progress: &mut ProgressCallback<'_>,
    ) -> Result<AudioNormalizationOutcome, AppError> {
        self.normalize_audio_with_options_and_progress(
            reference,
            AudioNormalizationOptions::default(),
            progress,
        )
    }

    pub fn normalize_audio_with_options_and_progress(
        &self,
        reference: &str,
        options: AudioNormalizationOptions,
        progress: &mut ProgressCallback<'_>,
    ) -> Result<AudioNormalizationOutcome, AppError> {
        progress(ExecutionProgress::activity("Préparation de la normalisation audio"));
        let material = self.resolve_audio_material(reference)?;
        let source_path = self.vault.resolve_relative(&material.stored_path)?;
        let input_fingerprint = Vault::fingerprint_file(&source_path)?;
        if input_fingerprint.sha256 != material.sha256
            || input_fingerprint.size_bytes != material.size_bytes
        {
            return Err(CoreError::Conflict(
                "l'original audio ne correspond plus à l'empreinte enregistrée".to_owned(),
            )
            .into());
        }

        let versions: AudioToolchainVersion = self.audio_engine.versions_with_progress(progress)?;
        let options = options.validate()?;
        let material_directory = Path::new(&material.stored_path)
            .parent()
            .ok_or_else(|| CoreError::Conflict("chemin de ressource audio invalide".to_owned()))?;
        let input_manifest = material_directory.join("metadata.json");
        let input_manifest_absolute = self.vault.resolve_relative(&input_manifest)?;
        if !input_manifest_absolute.is_file() {
            return Err(CoreError::Conflict(
                "le manifeste de la ressource audio est absent".to_owned(),
            )
            .into());
        }
        let input_manifest_path = input_manifest.to_string_lossy().replace('\\', "/");
        let run_options = serde_json::json!({
            "output_container": "wav",
            "output_codec": "pcm_s16le",
            "sample_rate_hz": options.sample_rate_hz,
            "channels": options.channels,
            "enhancement": options.enhancement,
            "source_sha256": material.sha256.clone(),
            "ffprobe_version": versions.ffprobe.clone(),
        });
        let metadata = RunMetadata::new(
            "ffmpeg",
            Some(versions.ffmpeg.clone()),
            None,
            run_options,
            None,
            input_manifest_path,
            Some("audio-normalization-v1".to_owned()),
        )?;

        let job = self.create_processing_job(
            ProcessingTarget::Material(material.id),
            ProcessingJobType::Transcription,
        )?;
        let job_reference = job.id.short_ref();
        let run = self.start_processing_attempt(&job_reference, metadata)?;
        super::processing::report_processing_run_started(&run, progress);
        let run_directory = material_directory
            .join("derived")
            .join("audio")
            .join(format!("run-{}", run.id.short_ref()));
        let output_relative = run_directory.join("normalized.wav");
        let output_manifest_relative = run_directory.join("normalization.json");
        let output_relative_string = output_relative.to_string_lossy().replace('\\', "/");

        let processing_result =
            (|| -> Result<(AudioNormalizationResult, String, u64), AppError> {
                self.vault.ensure_directory(&run_directory)?;
                self.update_processing_progress(&job_reference, ProcessingStage::Inspect, 0.05)?;
                let source_inspection =
                    self.audio_engine.inspect_with_progress(&source_path, progress)?;
                if source_inspection.audio_streams.is_empty() {
                    return Err(CoreError::Conflict(
                        "aucun flux audio exploitable dans la ressource".to_owned(),
                    )
                    .into());
                }
                self.update_processing_progress(&job_reference, ProcessingStage::Normalize, 0.10)?;
                let output_path = self.vault.resolve_relative(&output_relative)?;
                let mut progress_error = None;
                let mut last_percent = 0_u8;
                let normalized = {
                    let mut report_audio_progress = |event: ExecutionProgress| {
                        if let Some(percent) = event.percent {
                            if percent > last_percent {
                                let mapped = 0.10 + (f64::from(percent) * 0.80 / 100.0);
                                if let Err(error) = self.update_processing_progress(
                                    &job_reference,
                                    ProcessingStage::Normalize,
                                    mapped.min(0.90),
                                ) {
                                    if progress_error.is_none() {
                                        progress_error = Some(error.to_string());
                                    }
                                }
                                last_percent = percent;
                            }
                        }
                        progress(event);
                    };
                    self.audio_engine.normalize_with_progress(
                        &source_path,
                        &output_path,
                        options,
                        &mut report_audio_progress,
                    )?
                };
                if let Some(error) = progress_error {
                    progress(ExecutionProgress::activity(format!(
                        "Attention : progression FFmpeg non enregistrée en base ({}) ; le traitement continue",
                        truncate_failure_message(&error),
                    )));
                }
                self.update_processing_progress(&job_reference, ProcessingStage::Normalize, 0.95)?;

                // Vérifie une seconde fois l'original : un fichier externe modifié pendant
                // la conversion ne doit pas être associé au hash enregistré à l'import.
                let final_source_fingerprint = Vault::fingerprint_file(&source_path)?;
                if final_source_fingerprint.sha256 != material.sha256
                    || final_source_fingerprint.size_bytes != material.size_bytes
                {
                    return Err(CoreError::Conflict(
                    "l'original audio a changé pendant la normalisation ; la dérivation est rejetée".to_owned(),
                )
                .into());
                }

                let fingerprint = Vault::fingerprint_file(&output_path)?;
                let manifest = serde_json::json!({
                    "schema_version": 1,
                    "artifact_kind": "normalized_audio",
                    "job_id": job.id,
                    "run_id": run.id,
                    "material_id": material.id,
                    "source_path": material.stored_path.clone(),
                    "source_sha256": material.sha256.clone(),
                    "source_inspection": source_inspection,
                    "engine": "ffmpeg",
                    "engine_version": versions.ffmpeg.clone(),
                    "ffprobe_version": versions.ffprobe.clone(),
                    "options": options,
                    "output": {
                        "path": output_relative_string.clone(),
                        "sha256": fingerprint.sha256.clone(),
                        "size_bytes": fingerprint.size_bytes,
                        "format_name": normalized.format_name.clone(),
                        "codec_name": normalized.codec_name.clone(),
                        "duration_ms": normalized.duration_ms,
                        "sample_rate_hz": normalized.sample_rate_hz,
                        "channels": normalized.channels,
                    },
                });
                let manifest_bytes = serde_json::to_vec_pretty(&manifest).map_err(|error| {
                    CoreError::Persistence(format!("sérialisation du manifeste audio : {error}"))
                })?;
                self.vault.write_atomic(&output_manifest_relative, &manifest_bytes)?;
                Ok((normalized, fingerprint.sha256, fingerprint.size_bytes))
            })();

        let (audio, output_sha256, output_size_bytes) = match processing_result {
            Ok(result) => result,
            Err(error) => {
                let _remove_audio = self.vault.remove_file(&output_relative);
                let _remove_manifest = self.vault.remove_file(&output_manifest_relative);
                let failure_message = truncate_failure_message(&error.to_string());
                self.fail_processing_job(
                    &job_reference,
                    "audio_normalization_failed",
                    &failure_message,
                )?;
                return Err(error);
            }
        };

        let completed_job = self.succeed_processing_job(
            &job_reference,
            Some(output_relative_string.clone()),
            RunValidationState::Valid,
        )?;
        let completed_run =
            self.repository.list_processing_runs(completed_job.id)?.into_iter().last().ok_or_else(
                || CoreError::Conflict("run audio introuvable après finalisation".to_owned()),
            )?;

        Ok(AudioNormalizationOutcome {
            material_id: material.id,
            job: completed_job,
            run: completed_run,
            output_path: output_relative_string,
            output_sha256,
            output_size_bytes,
            audio,
        })
    }

    /// Cas d'usage typé de transcription ASR avec progression.
    #[tracing::instrument(skip_all, fields(operation = "audio.transcribe"))]
    pub fn transcribe_audio_use_case(
        &self,
        input: &crate::TranscribeAudioInput,
        progress: &mut ProgressCallback<'_>,
    ) -> Result<ApplicationResult<TranscriptionOutcome>, AppError> {
        self.transcribe_audio_with_progress(
            &input.material_reference,
            &input.model_path,
            input.options.clone(),
            progress,
        )
        .map(ApplicationResult::ok)
    }

    /// Transcrit une ressource audio via l'adaptateur ASR configuré.
    ///
    /// La normalisation et la transcription sont deux jobs distincts : chaque run
    /// conserve ses propres options, ses entrées et ses artefacts immuables.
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
        progress(ExecutionProgress::activity("Préparation de la transcription"));
        let options = options.validate()?;
        let material = self.resolve_audio_material(reference)?;
        let model_metadata =
            std::fs::symlink_metadata(model_path).map_err(|error| CoreError::External {
                component: "whisper.cpp",
                operation: "validate_model",
                message: format!("accès au modèle {} : {error}", model_path.display()),
            })?;
        if !model_metadata.is_file()
            || model_metadata.file_type().is_symlink()
            || model_metadata.len() == 0
        {
            return Err(CoreError::Conflict(format!(
                "le modèle Whisper doit être un fichier régulier non vide : {}",
                model_path.display()
            ))
            .into());
        }
        let model_fingerprint = Vault::fingerprint_file(model_path)?;
        let model_name = model_path
            .file_name()
            .map(|value| value.to_string_lossy().into_owned())
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(|| {
                CoreError::Conflict("nom de fichier du modèle Whisper absent".to_owned())
            })?;
        let engine_version = self.transcription_engine.version_with_progress(progress)?;

        // Cette opération crée et vérifie le WAV d'interopérabilité en conservant
        // l'original. Son job/run reste séparé du run ASR ci-dessous.
        let normalized = self.normalize_audio_with_progress(reference, progress)?;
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

        let normalized_directory = Path::new(&normalized.output_path)
            .parent()
            .ok_or_else(|| CoreError::Conflict("chemin WAV normalisé invalide".to_owned()))?;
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
        let run_options = serde_json::json!({
            "language": options.language,
            "threads": options.threads,
            "initial_prompt": options.initial_prompt,
            "lexicon_terms": options.lexicon_terms,
            "effective_prompt": options.effective_prompt(),
            "device": "cpu",
            "input_format": "wav_pcm_s16le_16000_mono",
            "model_file": model_name,
            "model_sha256": model_fingerprint.sha256,
            "model_size_bytes": model_fingerprint.size_bytes,
            "normalization_run_id": normalized.run.id,
            "normalized_audio_sha256": normalized.output_sha256,
        });
        let metadata = RunMetadata::new(
            "whisper.cpp",
            Some(engine_version.clone()),
            Some(model_name.clone()),
            run_options,
            None,
            normalization_manifest_path,
            Some("whisper-cli-json-v1".to_owned()),
        )?;
        let job = self.create_processing_job(
            ProcessingTarget::Material(material.id),
            ProcessingJobType::Transcription,
        )?;
        let job_reference = job.id.short_ref();
        let run = self.start_processing_attempt(&job_reference, metadata)?;
        super::processing::report_processing_run_started(&run, progress);
        let material_directory = Path::new(&material.stored_path)
            .parent()
            .ok_or_else(|| CoreError::Conflict("chemin de ressource audio invalide".to_owned()))?;
        let run_directory = material_directory
            .join("derived")
            .join("transcripts")
            .join(format!("run-{}", run.id.short_ref()));
        let raw_output_relative = run_directory.join("whisper-output.json");
        let transcript_relative = run_directory.join("transcript.json");
        let raw_output_path = raw_output_relative.to_string_lossy().replace('\\', "/");
        let transcript_path = transcript_relative.to_string_lossy().replace('\\', "/");

        let processing_result =
            (|| -> Result<(TranscriptionOutput, String, u64, String, u64), AppError> {
                self.vault.ensure_directory(&run_directory)?;
                self.update_processing_progress(&job_reference, ProcessingStage::Transcribe, 0.10)?;
                let raw_output_absolute = self.vault.resolve_relative(&raw_output_relative)?;
                let mut progress_error = None;
                let mut last_percent = 0_u8;
                let transcription = {
                    let mut report_asr_progress = |event: ExecutionProgress| {
                        if let Some(percent) = event.percent {
                            if percent > last_percent {
                                let mapped = 0.10 + (f64::from(percent) * 0.80 / 100.0);
                                if let Err(error) = self.update_processing_progress(
                                    &job_reference,
                                    ProcessingStage::Transcribe,
                                    mapped.min(0.90),
                                ) {
                                    if progress_error.is_none() {
                                        progress_error = Some(error.to_string());
                                    }
                                }
                                last_percent = percent;
                            }
                        }
                        progress(event);
                    };
                    self.transcription_engine.transcribe_with_progress(
                        &normalized_audio_absolute,
                        model_path,
                        &raw_output_absolute,
                        options.clone(),
                        &mut report_asr_progress,
                    )?
                };
                if let Some(error) = progress_error {
                    progress(ExecutionProgress::activity(format!(
                        "Attention : progression Whisper non enregistrée en base ({}) ; le traitement continue",
                        truncate_failure_message(&error),
                    )));
                }
                transcription.validate()?;
                let normalized_after = Vault::fingerprint_file(&normalized_audio_absolute)?;
                if normalized_after.sha256 != normalized_fingerprint.sha256
                    || normalized_after.size_bytes != normalized_fingerprint.size_bytes
                {
                    return Err(CoreError::Conflict(
                        "le WAV normalisé a été modifié pendant la transcription".to_owned(),
                    )
                    .into());
                }
                let model_after = Vault::fingerprint_file(model_path)?;
                if model_after.sha256 != model_fingerprint.sha256
                    || model_after.size_bytes != model_fingerprint.size_bytes
                {
                    return Err(CoreError::Conflict(
                        "le modèle Whisper a été modifié pendant la transcription".to_owned(),
                    )
                    .into());
                }
                let raw_output_fingerprint = Vault::fingerprint_file(&raw_output_absolute)?;
                if raw_output_fingerprint.size_bytes == 0 {
                    return Err(CoreError::Conflict(
                        "whisper-cli a produit un JSON brut vide".to_owned(),
                    )
                    .into());
                }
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
                        "id": "whisper.cpp",
                        "version": engine_version,
                    },
                    "model_file": model_name,
                    "model_sha256": model_fingerprint.sha256,
                    "model_size_bytes": model_fingerprint.size_bytes,
                    "options": options,
                    "raw_output_path": raw_output_path,
                    "raw_output_sha256": raw_output_fingerprint.sha256,
                    "raw_output_size_bytes": raw_output_fingerprint.size_bytes,
                    "audio_duration_ms": normalized.audio.duration_ms,
                    "detected_language": transcription.detected_language,
                    "segments": transcription.segments,
                });
                let bytes = serde_json::to_vec_pretty(&artifact).map_err(|error| {
                    CoreError::Persistence(format!("sérialisation du transcript : {error}"))
                })?;
                self.vault.write_atomic(&transcript_relative, &bytes)?;
                let transcript_absolute = self.vault.resolve_relative(&transcript_relative)?;
                let fingerprint = Vault::fingerprint_file(&transcript_absolute)?;

                // Les transcriptions approuvables restent des artefacts versionnés ;
                // leur texte est aussi indexé localement pour `nemo find`. Comme pour
                // l'indexation des textes importés, les contenus volumineux ne sont
                // pas copiés intégralement dans FTS5.
                const MAX_INDEXED_TRANSCRIPT_BYTES: usize = 2 * 1024 * 1024;
                let transcript_text_bytes = transcription
                    .segments
                    .iter()
                    .fold(0_usize, |total, segment| total.saturating_add(segment.text.len() + 1));
                let transcript_title = format!("Transcription — {}", material.original_name);
                let mut search_content =
                    format!("{}\n{}\n", transcript_title, material.source_kind.as_str(),);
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
                    &run.id.to_string(),
                    &transcript_title,
                    &search_content,
                )?;

                Ok((
                    transcription,
                    fingerprint.sha256,
                    fingerprint.size_bytes,
                    raw_output_fingerprint.sha256,
                    raw_output_fingerprint.size_bytes,
                ))
            })();

        let (
            transcription,
            transcript_sha256,
            transcript_size_bytes,
            raw_output_sha256,
            raw_output_size_bytes,
        ) = match processing_result {
            Ok(result) => result,
            Err(error) => {
                let _remove_transcript = self.vault.remove_file(&transcript_relative);
                let mut failure_message = truncate_failure_message(&error.to_string());
                let raw_output_exists = self
                    .vault
                    .resolve_relative(&raw_output_relative)
                    .is_ok_and(|path| path.is_file());
                if raw_output_exists {
                    failure_message.push_str(&format!(
                        " ; JSON Whisper brut conservé pour diagnostic : {raw_output_path}"
                    ));
                }
                self.fail_processing_job(&job_reference, "transcription_failed", &failure_message)?;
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
            transcript_sha256,
            transcript_size_bytes,
            raw_output_sha256,
            raw_output_size_bytes,
            model_sha256: model_fingerprint.sha256,
            model_size_bytes: model_fingerprint.size_bytes,
            audio_duration_ms: normalized.audio.duration_ms,
            transcription,
        })
    }

    /// Résout la transcription Whisper la plus récente d'une ressource audio.
    pub fn resolve_transcription_for_material(
        &self,
        material_reference: &str,
    ) -> Result<(String, String), AppError> {
        let material = self.resolve_audio_material(material_reference)?;
        let jobs = self.repository.list_processing_jobs(None, 100)?;
        let mut candidates: Vec<(ProcessingJob, ProcessingRun)> = Vec::new();
        for job in jobs {
            if job.job_type != ProcessingJobType::Transcription {
                continue;
            }
            if job.target != ProcessingTarget::Material(material.id) {
                continue;
            }
            let runs = self.repository.list_processing_runs(job.id)?;
            for run in runs {
                if run.state == ProcessingRunState::Succeeded
                    && run.engine.eq_ignore_ascii_case("whisper.cpp")
                    && run.output_path.is_some()
                {
                    candidates.push((job.clone(), run));
                }
            }
        }
        candidates.sort_by_key(|left| std::cmp::Reverse(left.1.created_at));
        let (job, run) = candidates.into_iter().next().ok_or_else(|| CoreError::NotFound {
            entity: "transcription",
            reference: material_reference.to_owned(),
        })?;
        Ok((job.id.short_ref(), run.id.short_ref()))
    }

    /// Charge un run de transcription réussi et sa dernière révision approuvée éventuelle.
    pub fn load_transcription_edit_draft(
        &self,
        job_reference: &str,
        run_reference: &str,
    ) -> Result<TranscriptionEditDraft, AppError> {
        let details = self.show_processing_job(job_reference)?;
        let wanted_run = run_reference.trim();
        if wanted_run.is_empty() {
            return Err(CoreError::Conflict("référence de run vide".to_owned()).into());
        }
        let run = details
            .runs
            .iter()
            .find(|candidate| {
                candidate.id.short_ref().eq_ignore_ascii_case(wanted_run)
                    || candidate.id.to_string().eq_ignore_ascii_case(wanted_run)
            })
            .ok_or_else(|| CoreError::NotFound {
                entity: "run",
                reference: wanted_run.to_owned(),
            })?;
        if run.state != ProcessingRunState::Succeeded {
            return Err(CoreError::Conflict(
                "seul un run de transcription terminé avec succès peut être corrigé".to_owned(),
            )
            .into());
        }
        let transcript_path = run.output_path.as_deref().ok_or_else(|| {
            CoreError::Conflict("le run ne référence aucun artefact de transcription".to_owned())
        })?;
        let transcript_relative = Path::new(transcript_path);
        let transcript_absolute = self.vault.resolve_relative(transcript_relative)?;
        let transcript_bytes = fs::read(&transcript_absolute).map_err(|error| {
            CoreError::Persistence(format!("lecture du transcript brut impossible : {error}"))
        })?;
        let fingerprint = Vault::fingerprint_file(&transcript_absolute)?;
        let artifact: serde_json::Value =
            serde_json::from_slice(&transcript_bytes).map_err(|error| {
                CoreError::Persistence(format!("JSON du transcript brut invalide : {error}"))
            })?;
        if artifact.get("artifact_kind").and_then(serde_json::Value::as_str)
            != Some("transcription")
        {
            return Err(CoreError::Conflict(
                "l'artefact du run n'est pas une transcription brute reconnue".to_owned(),
            )
            .into());
        }
        let material_id = artifact
            .get("material_id")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| CoreError::Persistence("material_id absent du transcript".to_owned()))?
            .to_owned();
        let detected_language: Option<String> = serde_json::from_value(
            artifact.get("detected_language").cloned().unwrap_or(serde_json::Value::Null),
        )
        .map_err(|error| {
            CoreError::Persistence(format!("langue du transcript invalide : {error}"))
        })?;
        let raw_segments: Vec<TranscriptionSegment> =
            serde_json::from_value(artifact.get("segments").cloned().ok_or_else(|| {
                CoreError::Persistence("segments absents du transcript brut".to_owned())
            })?)
            .map_err(|error| {
                CoreError::Persistence(format!("segments du transcript invalides : {error}"))
            })?;
        let raw_transcription = TranscriptionOutput {
            detected_language: detected_language.clone(),
            segments: raw_segments,
        };
        raw_transcription.validate()?;

        let run_id = run.id.to_string();
        let run_short_ref = run.id.short_ref();
        let revisions_relative = transcript_relative
            .parent()
            .ok_or_else(|| {
                CoreError::Conflict("chemin du transcript sans dossier parent".to_owned())
            })?
            .join("revisions");
        let revisions_absolute = self.vault.resolve_relative(&revisions_relative)?;
        let latest = load_latest_transcription_revision(&revisions_absolute)?;
        let (transcription, parent_revision_id) = match latest {
            Some(revision) => {
                validate_stored_transcription_revision(&revision)?;
                if revision.source_run_id != run_id
                    || revision.source_transcript_path != transcript_path
                    || revision.source_transcript_sha256 != fingerprint.sha256
                    || revision.material_id != material_id
                {
                    return Err(CoreError::Conflict(
                        "la dernière révision ne correspond plus au transcript source de ce run"
                            .to_owned(),
                    )
                    .into());
                }
                (
                    TranscriptionOutput {
                        detected_language: revision.detected_language,
                        segments: revision.segments,
                    },
                    Some(revision.revision_id),
                )
            }
            None => (raw_transcription, None),
        };
        transcription.validate()?;

        let segments = transcription
            .segments
            .iter()
            .map(|segment| TranscriptionSegmentEdit {
                start_ms: segment.start_ms,
                end_ms: segment.end_ms,
                text: segment.text.clone(),
                speaker_label: segment.speaker_label.clone(),
                confidence: segment.confidence,
            })
            .collect();
        Ok(TranscriptionEditDraft {
            job_reference: details.job.id.short_ref(),
            run_reference: run_short_ref,
            run_id,
            material_id,
            transcript_path: transcript_path.to_owned(),
            transcript_sha256: fingerprint.sha256,
            parent_revision_id,
            detected_language: transcription.detected_language,
            segments,
        })
    }

    /// Crée une nouvelle révision approuvée sans modifier le transcript brut ni les révisions précédentes.
    pub fn save_transcription_revision(
        &self,
        draft: &TranscriptionEditDraft,
        edits: Vec<TranscriptionSegmentEdit>,
    ) -> Result<TranscriptionRevisionOutcome, AppError> {
        // Relecture pour détecter une modification concurrente depuis l'ouverture de l'éditeur.
        let current =
            self.load_transcription_edit_draft(&draft.job_reference, &draft.run_reference)?;
        if current.run_id != draft.run_id
            || current.transcript_path != draft.transcript_path
            || current.transcript_sha256 != draft.transcript_sha256
            || current.parent_revision_id != draft.parent_revision_id
        {
            return Err(CoreError::Conflict(
                "le transcript ou sa révision a changé pendant l'édition ; recharge le brouillon"
                    .to_owned(),
            )
            .into());
        }
        let mut transcription = apply_transcription_segment_edits(&current, &edits)?;
        transcription.validate()?;

        let revision_id = Uuid::now_v7().to_string();
        let revision = StoredTranscriptionRevision {
            schema_version: 1,
            artifact_kind: "transcription_revision".to_owned(),
            revision_id: revision_id.clone(),
            created_at: Utc::now().to_rfc3339(),
            review_state: "approved".to_owned(),
            source_run_id: current.run_id.clone(),
            source_transcript_path: current.transcript_path.clone(),
            source_transcript_sha256: current.transcript_sha256.clone(),
            material_id: current.material_id.clone(),
            parent_revision_id: current.parent_revision_id.clone(),
            detected_language: transcription.detected_language.clone(),
            segments: std::mem::take(&mut transcription.segments),
        };
        let transcript_relative = Path::new(&current.transcript_path);
        let revision_directory = transcript_relative
            .parent()
            .ok_or_else(|| {
                CoreError::Conflict("chemin du transcript sans dossier parent".to_owned())
            })?
            .join("revisions");
        self.vault.ensure_directory(&revision_directory)?;
        let revision_relative = revision_directory.join(format!("revision-{revision_id}.json"));
        let revision_absolute = self.vault.resolve_relative(&revision_relative)?;
        if revision_absolute.exists() {
            return Err(CoreError::Conflict(
                "collision d'identifiant de révision ; aucune donnée n'a été remplacée".to_owned(),
            )
            .into());
        }
        let bytes = serde_json::to_vec_pretty(&revision).map_err(|error| {
            CoreError::Persistence(format!("sérialisation de la révision impossible : {error}"))
        })?;
        self.vault.write_atomic(&revision_relative, &bytes)?;
        let fingerprint = Vault::fingerprint_file(&revision_absolute)?;
        let revision_path = revision_relative.to_string_lossy().replace('\\', "/");

        // Le document FTS du run est remplacé par la version humaine approuvée.
        // Le fichier brut et chaque révision restent, eux, conservés séparément.
        let title = format!("Transcription corrigée — {}", current.material_id);
        let mut content = format!("{title}\ntranscription manuelle approuvée\n");
        const MAX_INDEXED_TRANSCRIPT_BYTES: usize = 2 * 1024 * 1024;
        let text_bytes = revision
            .segments
            .iter()
            .fold(0_usize, |total, segment| total.saturating_add(segment.text.len() + 1));
        if text_bytes <= MAX_INDEXED_TRANSCRIPT_BYTES {
            for segment in &revision.segments {
                content.push_str(&segment.text);
                content.push('\n');
            }
        } else {
            content.push_str("contenu de transcription volumineux non indexé");
        }
        self.search_repository.index_document("transcript", &current.run_id, &title, &content)?;

        Ok(TranscriptionRevisionOutcome {
            revision_id,
            parent_revision_id: revision.parent_revision_id,
            run_id: current.run_id,
            revision_path,
            revision_sha256: fingerprint.sha256,
            revision_size_bytes: fingerprint.size_bytes,
            segment_count: revision.segments.len(),
            review_state: revision.review_state,
        })
    }

    pub(super) fn resolve_audio_material(&self, reference: &str) -> Result<Material, AppError> {
        let material = self.resolve_material(reference)?;
        if material.media_kind != MediaKind::Audio {
            return Err(CoreError::Conflict(format!(
                "la ressource `{}` n'est pas un fichier audio",
                material.original_name
            ))
            .into());
        }
        Ok(material)
    }

    /// Cas d'usage typé de résolution de la dernière transcription d'une ressource.
    #[tracing::instrument(skip_all, fields(operation = "audio.resolve_transcription_for_material"))]
    pub fn resolve_transcription_for_material_use_case(
        &self,
        input: &crate::ResolveTranscriptionForMaterialInput,
    ) -> Result<ApplicationResult<(String, String)>, AppError> {
        self.resolve_transcription_for_material(&input.material_reference)
            .map(ApplicationResult::ok)
    }

    /// Cas d'usage typé de chargement d'un brouillon de correction de transcription.
    #[tracing::instrument(skip_all, fields(operation = "audio.load_transcription_edit_draft"))]
    pub fn load_transcription_edit_draft_use_case(
        &self,
        input: &crate::LoadTranscriptionEditDraftInput,
    ) -> Result<ApplicationResult<TranscriptionEditDraft>, AppError> {
        self.load_transcription_edit_draft(&input.job_reference, &input.run_reference)
            .map(ApplicationResult::ok)
    }

    /// Cas d'usage typé de persistance d'une révision de transcription.
    #[tracing::instrument(skip_all, fields(operation = "audio.save_transcription_revision"))]
    pub fn save_transcription_revision_use_case(
        &self,
        input: &crate::SaveTranscriptionRevisionInput,
    ) -> Result<ApplicationResult<TranscriptionRevisionOutcome>, AppError> {
        self.save_transcription_revision(&input.draft, input.edits.clone())
            .map(ApplicationResult::ok)
    }
}
