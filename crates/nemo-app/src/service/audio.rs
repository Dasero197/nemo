//! Inspection, normalisation, lecture et transcription audio.

use super::*;

struct TranscriptionProcessingArtifacts {
    transcription: TranscriptionOutput,
    transcript_sha256: String,
    transcript_size_bytes: u64,
    raw_output_sha256: String,
    raw_output_size_bytes: u64,
    quarantine_path: Option<String>,
    automatic_repairs: Vec<TranscriptionAutomaticRepair>,
}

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
        // Les filtres sont hiérarchiques (séance ⊂ cours ⊂ année) : tous ceux fournis
        // doivent désigner la même branche, puis le plus étroit délimite la liste.
        let session = session_reference
            .map(|reference| self.resolve_session_for_context(Some(reference)))
            .transpose()?;
        let course =
            course_reference.map(|reference| self.resolve_course(reference)).transpose()?;
        let year = year_reference.map(|reference| self.resolve_year(reference)).transpose()?;
        let session_course = match &session {
            Some(session) => self.repository.get_course(session.course_id)?,
            None => None,
        };
        if let (Some(session), Some(course)) = (&session, &course)
            && session.course_id != course.id
        {
            return Err(CoreError::Conflict(format!(
                "la séance `{}` n'appartient pas au cours `{}`",
                session.title, course.name
            ))
            .into());
        }
        if let Some(year) = &year {
            let scoped_course = course.as_ref().or(session_course.as_ref());
            if let Some(scoped_course) = scoped_course
                && scoped_course.academic_year_id != year.id
            {
                return Err(CoreError::Conflict(format!(
                    "le cours `{}` n'appartient pas à l'année `{}`",
                    scoped_course.name, year.label
                ))
                .into());
            }
        }
        let mut materials = if let Some(session) = &session {
            self.repository.list_session_materials(session.id)?
        } else if let Some(course) = &course {
            self.repository.list_materials(Some(course.id))?
        } else if let Some(year) = &year {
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

        let jobs = self.repository.list_processing_jobs_for_target(
            ProcessingTarget::Material(material.id),
            ProcessingJobType::Transcription,
            100,
        )?;
        let mut candidates: Vec<ProcessingRun> = Vec::new();
        for job in jobs {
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
        let _activity = nemo_shutdown::activity("normalisation audio");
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
        let options = if options.noise_sample_duration_ms.is_none() {
            let inherited_sample = material
                .metadata
                .get("noise_sample_duration_ms")
                .and_then(serde_json::Value::as_u64);
            AudioNormalizationOptions { noise_sample_duration_ms: inherited_sample, ..options }
        } else {
            options
        }
        .validate()?;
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
            "noise_sample_duration_ms": options.noise_sample_duration_ms,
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
                if nemo_shutdown::token().is_requested() {
                    self.interrupt_after_shutdown(&job_reference, &failure_message)?;
                    return Err(error);
                }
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

    /// Recharge et vérifie intégralement un run FFmpeg appartenant à la ressource.
    /// Les chemins, manifestes et empreintes sont revalidés avant toute réutilisation.
    fn load_audio_normalization_outcome(
        &self,
        material: &Material,
        run_reference: &str,
    ) -> Result<AudioNormalizationOutcome, AppError> {
        let requested = run_reference.trim();
        if requested.is_empty() {
            return Err(CoreError::Conflict("référence de normalisation vide".to_owned()).into());
        }
        let jobs = self.repository.list_processing_jobs_for_target(
            ProcessingTarget::Material(material.id),
            ProcessingJobType::Transcription,
            100,
        )?;
        let mut matches = Vec::new();
        for job in jobs {
            for run in self.repository.list_processing_runs(job.id)? {
                let run_matches = run.id.short_ref().eq_ignore_ascii_case(requested)
                    || run.id.to_string().eq_ignore_ascii_case(requested);
                if run_matches {
                    matches.push((job.clone(), run));
                }
            }
        }
        if matches.len() != 1 {
            return Err(CoreError::NotFound {
                entity: "run de normalisation audio réussi",
                reference: requested.to_owned(),
            }
            .into());
        }
        let Some((job, run)) = matches.pop() else {
            return Err(CoreError::NotFound {
                entity: "run de normalisation audio réussi",
                reference: requested.to_owned(),
            }
            .into());
        };
        if run.state != ProcessingRunState::Succeeded || !run.engine.eq_ignore_ascii_case("ffmpeg")
        {
            return Err(CoreError::Conflict(
                "le run demandé n'est pas une normalisation FFmpeg terminée avec succès".to_owned(),
            )
            .into());
        }
        let output_path = run.output_path.as_deref().ok_or_else(|| {
            CoreError::Conflict("run de normalisation sans fichier de sortie".to_owned())
        })?;
        let output_absolute = self.vault.resolve_relative(Path::new(output_path))?;
        let fingerprint = Vault::fingerprint_file(&output_absolute)?;
        let manifest_relative = Path::new(output_path)
            .parent()
            .ok_or_else(|| CoreError::Conflict("chemin de normalisation invalide".to_owned()))?
            .join("normalization.json");
        let manifest_absolute = self.vault.resolve_relative(&manifest_relative)?;
        let manifest_bytes = fs::read(&manifest_absolute).map_err(|error| {
            CoreError::Persistence(format!(
                "lecture du manifeste de normalisation impossible : {error}"
            ))
        })?;
        let manifest: serde_json::Value =
            serde_json::from_slice(&manifest_bytes).map_err(|error| {
                CoreError::Persistence(format!("manifeste de normalisation invalide : {error}"))
            })?;
        if manifest.get("artifact_kind").and_then(serde_json::Value::as_str)
            != Some("normalized_audio")
            || manifest.get("material_id").and_then(serde_json::Value::as_str)
                != Some(material.id.to_string().as_str())
            || manifest.get("run_id").and_then(serde_json::Value::as_str)
                != Some(run.id.to_string().as_str())
            || manifest.get("source_sha256").and_then(serde_json::Value::as_str)
                != Some(material.sha256.as_str())
        {
            return Err(CoreError::Conflict(
                "le manifeste de normalisation ne correspond pas à l'original, au matériel ou au run demandé".to_owned(),
            ).into());
        }
        let output = manifest.get("output").ok_or_else(|| {
            CoreError::Persistence(
                "section output absente du manifeste de normalisation".to_owned(),
            )
        })?;
        let manifest_output_path = output.get("path").and_then(serde_json::Value::as_str);
        let expected_sha = output.get("sha256").and_then(serde_json::Value::as_str);
        let expected_size = output.get("size_bytes").and_then(serde_json::Value::as_u64);
        if manifest_output_path != Some(output_path)
            || expected_sha != Some(fingerprint.sha256.as_str())
            || expected_size != Some(fingerprint.size_bytes)
        {
            return Err(CoreError::Conflict(
                "le WAV normalisé ne correspond plus aux empreintes du manifeste".to_owned(),
            )
            .into());
        }
        let audio = AudioNormalizationResult {
            format_name: output
                .get("format_name")
                .and_then(serde_json::Value::as_str)
                .ok_or_else(|| {
                    CoreError::Persistence("format audio absent du manifeste".to_owned())
                })?
                .to_owned(),
            duration_ms: output.get("duration_ms").and_then(serde_json::Value::as_u64).ok_or_else(
                || CoreError::Persistence("durée audio absente du manifeste".to_owned()),
            )?,
            size_bytes: fingerprint.size_bytes,
            codec_name: output
                .get("codec_name")
                .and_then(serde_json::Value::as_str)
                .ok_or_else(|| {
                    CoreError::Persistence("codec audio absent du manifeste".to_owned())
                })?
                .to_owned(),
            sample_rate_hz: u32::try_from(
                output.get("sample_rate_hz").and_then(serde_json::Value::as_u64).ok_or_else(
                    || CoreError::Persistence("fréquence audio absente du manifeste".to_owned()),
                )?,
            )
            .map_err(|error| {
                CoreError::Persistence(format!("fréquence audio invalide : {error}"))
            })?,
            channels: u16::try_from(
                output.get("channels").and_then(serde_json::Value::as_u64).ok_or_else(|| {
                    CoreError::Persistence("nombre de canaux absent du manifeste".to_owned())
                })?,
            )
            .map_err(|error| {
                CoreError::Persistence(format!("nombre de canaux invalide : {error}"))
            })?,
        };
        let output_path = output_path.to_owned();
        Ok(AudioNormalizationOutcome {
            material_id: material.id,
            job,
            run,
            output_path,
            output_sha256: fingerprint.sha256,
            output_size_bytes: fingerprint.size_bytes,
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
        self.transcribe_audio_with_preflight(
            &input.material_reference,
            &input.preflight,
            input.options.clone(),
            input.normalization_run_reference.as_deref(),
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
        self.transcribe_audio_with_preflight(reference, &preflight, options, None, progress)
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
            progress,
        )
    }

    fn transcribe_audio_with_preflight(
        &self,
        reference: &str,
        preflight: &AsrPreflight,
        options: TranscriptionOptions,
        normalization_run_reference: Option<&str>,
        progress: &mut ProgressCallback<'_>,
    ) -> Result<TranscriptionOutcome, AppError> {
        let _activity = nemo_shutdown::activity("transcription audio");
        progress(ExecutionProgress::activity("Préparation de la transcription"));
        let preferences = &preflight.preferences;
        let engine_id = preferences.default_engine;
        let model_id = preferences.default_model;
        let model_path = &preflight.model_path;
        // Le verrou partagé précède toute validation qui dépend du modèle : une
        // suppression concurrente ne peut pas gagner la course entre preflight et usage.
        // Une suppression doit obtenir le verrou exclusif correspondant.
        let _model_lock =
            AsrModelLock::lock_shared(&self.asr_model_cache_root, engine_id, model_id)?;
        validate_asr_preflight(self, preflight)?;
        let descriptor = artifact_for(engine_id, model_id).ok_or_else(|| {
            CoreError::Conflict(format!(
                "aucun artefact n'est catalogué pour {engine_id} / {model_id}"
            ))
        })?;
        let engine = self.engine_for(engine_id)?;
        // Le moteur est une instance immuable liée à NemoApp : son identité et son
        // chemin d'exécutable sont ceux qui ont réussi la prévalidation avant l'audio.
        let engine_version = preflight.engine_version.clone();

        let options = options.validate()?;
        let requested_language_override = options.language_override.clone();
        let material = self.resolve_audio_material(reference)?;
        // Résoudre depuis le cours propriétaire du matériel, jamais depuis le contexte actif.
        let course =
            self.repository.get_course(material.course_id)?.ok_or_else(|| CoreError::NotFound {
                entity: "cours propriétaire de la ressource audio",
                reference: material.course_id.to_string(),
            })?;
        let options = options.resolve_for_course(&course.transcription_profile)?;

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

        // Un modèle faster-whisper est un répertoire multi-fichiers, alors que
        // whisper.cpp consomme un fichier GGML. Le fingerprint est canonique et
        // refuse les liens symboliques, fichiers spéciaux et arbres démesurés.
        let model_fingerprint = ModelArtifactFingerprint {
            sha256: preflight.model_sha256.clone(),
            size_bytes: preflight.model_size_bytes,
        };
        let model_name = model_path
            .file_name()
            .map(|value| value.to_string_lossy().into_owned())
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(|| CoreError::Conflict("nom d'artefact modèle absent".to_owned()))?;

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
        let transcribe_set_snapshot =
            serde_json::to_value(&preflight.transcribe_set).map_err(|error| {
                CoreError::Persistence(format!("sérialisation du Transcribe Set : {error}"))
            })?;
        let engine_options_snapshot = preflight.engine_options.clone();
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
            "effective_prompt": options.effective_prompt(),
            "device": "cpu",
            "input_format": "wav_pcm_s16le_16000_mono",
            "engine_id": engine_id.as_str(),
            "engine_version": engine_version,
            "engine_options": engine_options_snapshot,
            "asr_preferences": preferences_snapshot,
            "transcribe_set": transcribe_set_snapshot,
            "model_file": model_name,
            "model_id": model_id.as_str(),
            "model_format": descriptor.format,
            "model_sha256": model_fingerprint.sha256,
            "model_size_bytes": model_fingerprint.size_bytes,
            "normalization_run_id": normalized.run.id,
            "normalized_audio_sha256": normalized.output_sha256,
        });
        let schema_version = match engine_id {
            AsrEngineId::FasterWhisper => "faster-whisper-worker-json-v1",
            AsrEngineId::WhisperCpp => "whisper-cli-json-v1",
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

        let processing_result = (|| -> Result<TranscriptionProcessingArtifacts, AppError> {
            self.vault.ensure_directory(&run_directory)?;
            self.update_processing_progress(&job_reference, ProcessingStage::Transcribe, 0.10)?;
            let raw_output_absolute = self.vault.resolve_relative(&raw_output_relative)?;
            let mut progress_error = None;
            let mut last_percent = 0_u8;
            let mut transcription = {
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
                engine.transcribe_with_engine_options_and_progress(
                    &normalized_audio_absolute,
                    model_path,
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
            let model_after = fingerprint_model_artifact(model_path)?;
            if model_after.sha256 != model_fingerprint.sha256
                || model_after.size_bytes != model_fingerprint.size_bytes
            {
                return Err(CoreError::Conflict(
                    "l'artefact modèle ASR a été modifié pendant la transcription".to_owned(),
                )
                .into());
            }
            let raw_output_bytes =
                read_regular_file_limited(&raw_output_absolute, MAX_TRANSCRIPTION_ARTIFACT_BYTES)?;
            if raw_output_bytes.is_empty() {
                return Err(CoreError::Conflict(
                    "le moteur ASR a produit un JSON brut vide".to_owned(),
                )
                .into());
            }
            let automatic_repairs = apply_transcription_audio_bounds(
                &mut transcription,
                &raw_output_bytes,
                normalized.audio.duration_ms,
            );
            transcription.validate()?;
            // Le moteur a fini : quarantaine, transcript et index s'écrivent d'un bloc.
            let _persisting = nemo_shutdown::protect("enregistrement de la transcription");
            let raw_output_sha256 = format!("{:x}", Sha256::digest(&raw_output_bytes));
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
                    "id": model_id.as_str(),
                    "artifact_name": model_name,
                    "format": descriptor.format,
                    "sha256": model_fingerprint.sha256,
                    "size_bytes": model_fingerprint.size_bytes,
                },
                "model_file": model_name,
                "model_sha256": model_fingerprint.sha256,
                "model_size_bytes": model_fingerprint.size_bytes,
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
            let transcript_sha256 = format!("{:x}", Sha256::digest(&bytes));
            let transcript_size_bytes = u64::try_from(bytes.len()).map_err(|error| {
                CoreError::Persistence(format!("taille du transcript non représentable : {error}"))
            })?;
            self.vault.write_atomic(&transcript_relative, &bytes)?;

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

            Ok(TranscriptionProcessingArtifacts {
                transcription,
                transcript_sha256,
                transcript_size_bytes,
                raw_output_sha256,
                raw_output_size_bytes,
                quarantine_path,
                automatic_repairs,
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
        } = match processing_result {
            Ok(result) => result,
            Err(error) => {
                let _remove_transcript = self.vault.remove_file(&transcript_relative);
                let _remove_quarantine = self.vault.remove_file(&quarantine_relative);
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
                                .map(|report| {
                                    format!(
                                        "{:.1} % de couverture temporelle cumulée",
                                        report.covered_timeline_percent
                                    )
                                })
                                .unwrap_or_else(|| "couverture temporelle indisponible".to_owned());
                            progress(ExecutionProgress::warning(format!(
                                "Une sortie exploitable a été récupérée sans relancer le moteur : {coverage}. Le job ASR d'origine reste marqué en échec et son JSON brut est conservé."
                            )));
                            return Ok(recovered);
                        }
                        Err(recovery_error) => {
                            progress(ExecutionProgress::warning(format!(
                                "La récupération automatique n'a pas abouti : {}. Le JSON brut reste conservé. Tu peux inspecter ce fichier et tenter `nemo transcript recover {}` ; si sa structure n'est pas récupérable, une nouvelle transcription complète sera nécessaire.",
                                truncate_failure_message(&recovery_error.to_string()),
                                job_reference,
                            )));
                        }
                    }
                } else {
                    progress(ExecutionProgress::warning(
                        "Aucun fichier JSON ASR exploitable n'a été écrit à l'emplacement attendu. Nemo ne peut pas reconstruire les segments absents ; une nouvelle transcription complète est nécessaire.",
                    ));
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
            model_sha256: model_fingerprint.sha256,
            model_size_bytes: model_fingerprint.size_bytes,
            audio_duration_ms: normalized.audio.duration_ms,
            transcription,
            automatic_repairs,
            recovery_report: None,
        })
    }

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
        if source_details.job.job_type != ProcessingJobType::Transcription
            || !matches!(source_details.job.state, JobState::Failed | JobState::Interrupted)
        {
            return Err(CoreError::Conflict(
                "la récupération exige un job de transcription échoué ou interrompu".to_owned(),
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
                        ProcessingRunState::Failed | ProcessingRunState::Interrupted
                    )
            })
            .ok_or_else(|| CoreError::NotFound {
                entity: "run ASR échoué à récupérer",
                reference: source_details.job.id.short_ref(),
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
        let raw_bytes =
            read_regular_file_limited(&raw_output_absolute, MAX_TRANSCRIPTION_ARTIFACT_BYTES)?;
        if raw_bytes.is_empty() {
            return Err(CoreError::Conflict(
                "le JSON ASR brut est vide ; aucune récupération n'est possible".to_owned(),
            )
            .into());
        }
        let parsed_sha256 = format!("{:x}", Sha256::digest(&raw_bytes));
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
        let (mut transcription, source_json_truncated, discarded_terminal_segment_index) =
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
        let automatic_repairs = apply_transcription_audio_bounds(
            &mut transcription,
            &raw_bytes,
            normalized.audio.duration_ms,
        );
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
        if model_sha256.is_empty() || model_size_bytes == 0 {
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
                "options": source_run.options,
                "raw_output_path": raw_output_path,
                "raw_output_sha256": parsed_sha256,
                "raw_output_size_bytes": raw_output_size_bytes,
                "audio_duration_ms": normalized.audio.duration_ms,
                "recovery_report": recovery_report.clone(),
                "quarantine_path": quarantine_path,
                "automatic_repairs": automatic_repairs,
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
            let transcript_sha256 = format!("{:x}", Sha256::digest(&bytes));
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
            audio_duration_ms: normalized.audio.duration_ms,
            transcription,
            automatic_repairs,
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

    /// Résout la transcription ASR la plus récente d'une ressource audio.
    pub fn resolve_transcription_for_material(
        &self,
        material_reference: &str,
    ) -> Result<(String, String), AppError> {
        let material = self.resolve_audio_material(material_reference)?;
        let jobs = self.repository.list_processing_jobs_for_target(
            ProcessingTarget::Material(material.id),
            ProcessingJobType::Transcription,
            100,
        )?;
        let mut candidates: Vec<(ProcessingJob, ProcessingRun)> = Vec::new();
        for job in jobs {
            let runs = self.repository.list_processing_runs(job.id)?;
            for run in runs {
                if run.state == ProcessingRunState::Succeeded
                    && (is_supported_asr_engine(&run.engine)
                        || run.engine.eq_ignore_ascii_case("nemo-asr-recovery"))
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
        if details.job.job_type != ProcessingJobType::Transcription {
            return Err(CoreError::Conflict(
                "le job ne correspond pas à un traitement de transcription".to_owned(),
            )
            .into());
        }
        let expected_material_id = match details.job.target {
            ProcessingTarget::Material(material_id) => material_id,
            _ => {
                return Err(CoreError::Conflict(
                    "le job de transcription ne cible pas un matériel".to_owned(),
                )
                .into());
            }
        };
        let material = self.repository.get_material(expected_material_id)?.ok_or_else(|| {
            CoreError::NotFound {
                entity: "matériel de transcription",
                reference: expected_material_id.to_string(),
            }
        })?;
        if material.media_kind != MediaKind::Audio {
            return Err(CoreError::Conflict(
                "le matériel associé au job n'est pas audio".to_owned(),
            )
            .into());
        }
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
        if !is_supported_asr_engine(&run.engine)
            && !run.engine.eq_ignore_ascii_case("nemo-asr-recovery")
        {
            return Err(CoreError::Conflict(
                "le run sélectionné ne provient pas d'un moteur de transcription reconnu"
                    .to_owned(),
            )
            .into());
        }
        let transcript_path = run.output_path.as_deref().ok_or_else(|| {
            CoreError::Conflict("le run ne référence aucun artefact de transcription".to_owned())
        })?;
        let transcript_relative = Path::new(transcript_path);
        let transcript_absolute = self.vault.resolve_relative(transcript_relative)?;
        let transcript_bytes =
            read_regular_file_limited(&transcript_absolute, MAX_TRANSCRIPTION_ARTIFACT_BYTES)?;
        let transcript_sha256 = format!("{:x}", Sha256::digest(&transcript_bytes));
        let transcript_size_bytes = u64::try_from(transcript_bytes.len()).map_err(|error| {
            CoreError::Persistence(format!("taille du transcript non représentable : {error}"))
        })?;
        let metadata_after_read = fs::symlink_metadata(&transcript_absolute).map_err(|error| {
            CoreError::Persistence(format!(
                "réinspection du transcript source impossible : {error}"
            ))
        })?;
        if !metadata_after_read.is_file()
            || metadata_after_read.file_type().is_symlink()
            || metadata_after_read.len() != transcript_size_bytes
        {
            return Err(CoreError::Conflict(
                "le transcript source a changé pendant sa lecture ; recharge le brouillon"
                    .to_owned(),
            )
            .into());
        }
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
        if material_id != material.id.to_string()
            || artifact.pointer("/source/original_path").and_then(serde_json::Value::as_str)
                != Some(material.stored_path.as_str())
            || artifact.pointer("/source/original_sha256").and_then(serde_json::Value::as_str)
                != Some(material.sha256.as_str())
        {
            return Err(CoreError::Conflict(
                "le transcript ne correspond pas au matériel audio ciblé par le job".to_owned(),
            )
            .into());
        }
        let detected_language: Option<String> = serde_json::from_value(
            artifact.get("detected_language").cloned().unwrap_or(serde_json::Value::Null),
        )
        .map_err(|error| {
            CoreError::Persistence(format!("langue du transcript invalide : {error}"))
        })?;
        let audio_duration_ms =
            artifact.get("audio_duration_ms").and_then(serde_json::Value::as_u64);
        let raw_segments: Vec<TranscriptionSegment> =
            serde_json::from_value(artifact.get("segments").cloned().ok_or_else(|| {
                CoreError::Persistence("segments absents du transcript brut".to_owned())
            })?)
            .map_err(|error| {
                CoreError::Persistence(format!("segments du transcript invalides : {error}"))
            })?;
        let diagnostics: Vec<nemo_core::TranscriptionDiagnostic> = serde_json::from_value(
            artifact
                .get("diagnostics")
                .cloned()
                .unwrap_or_else(|| serde_json::Value::Array(Vec::new())),
        )
        .map_err(|error| {
            CoreError::Persistence(format!("diagnostics de transcription invalides : {error}"))
        })?;
        let raw_transcription = TranscriptionOutput {
            detected_language: detected_language.clone(),
            diagnostics: diagnostics.clone(),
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
                validate_stored_transcription_revision(&revision, audio_duration_ms)?;
                if revision.source_run_id != run_id
                    || revision.source_transcript_path != transcript_path
                    || revision.source_transcript_sha256 != transcript_sha256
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
                        diagnostics: Vec::new(),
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
            transcript_sha256,
            parent_revision_id,
            detected_language: transcription.detected_language,
            audio_duration_ms,
            diagnostics,
            segments,
        })
    }

    /// Crée une nouvelle révision approuvée sans modifier le transcript brut ni les révisions précédentes.
    pub fn save_transcription_revision(
        &self,
        draft: &TranscriptionEditDraft,
        edits: Vec<TranscriptionSegmentEdit>,
    ) -> Result<TranscriptionRevisionOutcome, AppError> {
        let _guard = nemo_shutdown::protect("enregistrement de la révision de transcription");
        // Première vérification optimiste, puis verrouillage exclusif du run.
        let initial_current =
            self.load_transcription_edit_draft(&draft.job_reference, &draft.run_reference)?;
        ensure_transcription_edit_draft_is_current(draft, &initial_current)?;
        let transcript_relative = Path::new(&initial_current.transcript_path);
        let revision_directory = transcript_relative
            .parent()
            .ok_or_else(|| {
                CoreError::Conflict("chemin du transcript sans dossier parent".to_owned())
            })?
            .join("revisions");
        self.vault.ensure_directory(&revision_directory)?;
        let _revision_lock = acquire_transcription_revision_lock(&self.vault, &revision_directory)?;

        // La seconde lecture sous verrou empêche deux éditeurs de créer des
        // révisions concurrentes partageant le même parent.
        let current =
            self.load_transcription_edit_draft(&draft.job_reference, &draft.run_reference)?;
        ensure_transcription_edit_draft_is_current(draft, &current)?;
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
        let revision_relative = revision_directory.join(format!("revision-{revision_id}.json"));
        let revision_absolute = self.vault.resolve_relative(&revision_relative)?;
        if revision_absolute.exists() {
            return Err(CoreError::Conflict(
                "collision d'identifiant de révision ; aucune donnée n'a été remplacée".to_owned(),
            )
            .into());
        }
        validate_stored_transcription_revision(&revision, current.audio_duration_ms)?;
        let bytes = serde_json::to_vec_pretty(&revision).map_err(|error| {
            CoreError::Persistence(format!("sérialisation de la révision impossible : {error}"))
        })?;
        let revision_size_bytes = u64::try_from(bytes.len()).map_err(|error| {
            CoreError::Persistence(format!("taille de la révision non représentable : {error}"))
        })?;
        if revision_size_bytes > MAX_TRANSCRIPTION_REVISION_BYTES {
            return Err(CoreError::Conflict(
                "la révision de transcription dépasse la limite de 64 Mio".to_owned(),
            )
            .into());
        }
        let revision_sha256 = format!("{:x}", Sha256::digest(&bytes));
        self.vault.write_atomic(&revision_relative, &bytes)?;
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
        if let Err(error) =
            self.search_repository.index_document("transcript", &current.run_id, &title, &content)
        {
            let cleanup_result = self.vault.remove_file(&revision_relative);
            if let Err(cleanup_error) = cleanup_result {
                return Err(CoreError::Persistence(format!(
                    concat!(
                        "indexation de la révision impossible ({}) et nettoyage du fichier ",
                        "échoué ({}) ; la révision reste dans {}"
                    ),
                    error, cleanup_error, revision_path
                ))
                .into());
            }
            return Err(error.into());
        }

        Ok(TranscriptionRevisionOutcome {
            revision_id,
            parent_revision_id: revision.parent_revision_id,
            run_id: current.run_id,
            revision_path,
            revision_sha256,
            revision_size_bytes,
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

    /// Réévalue une quarantaine éditée et intègre uniquement les corrections valides.
    /// Cette opération ne crée aucune révision approuvée : l'appelant doit ensuite
    /// demander explicitement `save_transcription_revision_use_case`.
    pub fn reconcile_transcription_quarantine(
        &self,
        draft: &crate::TranscriptionEditDraft,
        main_segments: Vec<crate::TranscriptionSegmentEdit>,
        mut quarantine: serde_json::Value,
    ) -> Result<crate::TranscriptionQuarantineReconciliationOutcome, AppError> {
        let current =
            self.load_transcription_edit_draft(&draft.job_reference, &draft.run_reference)?;
        ensure_transcription_edit_draft_is_current(draft, &current)?;

        if quarantine.get("schema_version").and_then(serde_json::Value::as_u64) != Some(1)
            || quarantine.get("artifact_kind").and_then(serde_json::Value::as_str)
                != Some("transcription_quarantine")
        {
            return Err(CoreError::Conflict(
                "document de quarantaine absent, invalide ou de version non prise en charge"
                    .to_owned(),
            )
            .into());
        }
        if !quarantine.is_object() {
            return Err(CoreError::Conflict(
                "la racine du document de quarantaine doit être un objet".to_owned(),
            )
            .into());
        }
        let mut resolved = quarantine
            .get("resolved_entries")
            .and_then(serde_json::Value::as_array)
            .cloned()
            .unwrap_or_default();
        let entries = quarantine
            .get_mut("entries")
            .and_then(serde_json::Value::as_array_mut)
            .ok_or_else(|| {
                CoreError::Conflict(
                    "le document de quarantaine doit contenir un tableau `entries`".to_owned(),
                )
            })?;
        if entries.len() > 250_000 {
            return Err(CoreError::Conflict(
                "le document de quarantaine contient trop d'entrées".to_owned(),
            )
            .into());
        }
        let source_entries = std::mem::take(entries);

        let mut accepted = main_segments;
        let mut remaining = Vec::with_capacity(source_entries.len());
        let mut imported_count = 0_usize;
        let mut discarded_count = 0_usize;
        let mut automatic_repairs = Vec::new();

        for mut entry in source_entries {
            if entry.get("decision").and_then(serde_json::Value::as_str) == Some("discard") {
                discarded_count = discarded_count.saturating_add(1);
                let mut record = entry;
                if let Some(object) = record.as_object_mut() {
                    object.insert(
                        "status".to_owned(),
                        serde_json::Value::String("discarded".to_owned()),
                    );
                }
                resolved.push(record);
                continue;
            }

            let candidate = entry
                .get("correction")
                .cloned()
                .ok_or_else(|| CoreError::Conflict("correction absente".to_owned()))
                .and_then(|value| {
                    serde_json::from_value::<crate::TranscriptionSegmentEdit>(value).map_err(
                        |error| CoreError::Conflict(format!("correction invalide : {error}")),
                    )
                });
            let validation_error = match candidate {
                Err(error) => Some(error.to_string()),
                Ok(mut candidate) => {
                    let source_segment_index = entry
                        .get("source_segment_index")
                        .and_then(serde_json::Value::as_u64)
                        .and_then(|value| usize::try_from(value).ok())
                        .unwrap_or(0);
                    let mut candidate_repairs = Vec::new();
                    let duration_error = if let Some(duration) = draft.audio_duration_ms {
                        if candidate.start_ms >= duration {
                            Some(format!("le début corrigé est hors de l'audio ({duration} ms)"))
                        } else if candidate.end_ms > duration {
                            let overshoot = candidate.end_ms.saturating_sub(duration);
                            if overshoot <= 1 {
                                let original_end = candidate.end_ms;
                                candidate.end_ms = duration;
                                candidate_repairs.push(TranscriptionAutomaticRepair {
                                    source_segment_index,
                                    field: "end_ms".to_owned(),
                                    original_value_ms: original_end,
                                    repaired_value_ms: duration,
                                    reason: "dépassement d'au plus 1 ms, compatible avec un arrondi de conversion ; borne ajustée à la durée audio exacte".to_owned(),
                                });
                                None
                            } else {
                                Some(format!(
                                    "le segment corrigé dépasse la durée audio ({duration} ms) de {overshoot} ms"
                                ))
                            }
                        } else {
                            None
                        }
                    } else {
                        None
                    };
                    let canonical = TranscriptionSegment {
                        start_ms: candidate.start_ms,
                        end_ms: candidate.end_ms,
                        text: candidate.text.clone(),
                        speaker_label: candidate.speaker_label.clone(),
                        confidence: candidate.confidence,
                    };
                    let single = TranscriptionOutput {
                        detected_language: None,
                        diagnostics: Vec::new(),
                        segments: vec![canonical],
                    };
                    let single_error = single.validate().err().map(|error| error.to_string());
                    if let Some(error) = single_error.or(duration_error) {
                        Some(error)
                    } else {
                        let mut proposed = accepted.clone();
                        proposed.push(candidate.clone());
                        // L'ordre est recalculé par timestamp avant la validation globale.
                        proposed.sort_by_key(|segment| segment.start_ms);
                        let canonical_segments = proposed
                            .iter()
                            .map(|segment| TranscriptionSegment {
                                start_ms: segment.start_ms,
                                end_ms: segment.end_ms,
                                text: segment.text.clone(),
                                speaker_label: segment.speaker_label.clone(),
                                confidence: segment.confidence,
                            })
                            .collect();
                        let whole = TranscriptionOutput {
                            detected_language: draft.detected_language.clone(),
                            diagnostics: Vec::new(),
                            segments: canonical_segments,
                        };
                        match whole.validate() {
                            Ok(()) => {
                                accepted = proposed;
                                imported_count = imported_count.saturating_add(1);
                                automatic_repairs.extend(candidate_repairs.iter().cloned());
                                if let Some(object) = entry.as_object_mut() {
                                    object.insert(
                                        "status".to_owned(),
                                        serde_json::Value::String("reintegrated".to_owned()),
                                    );
                                    object.insert(
                                        "correction".to_owned(),
                                        serde_json::to_value(&candidate)
                                            .unwrap_or(serde_json::Value::Null),
                                    );
                                    if !candidate_repairs.is_empty() {
                                        object.insert(
                                            "automatic_repairs".to_owned(),
                                            serde_json::to_value(&candidate_repairs)
                                                .unwrap_or(serde_json::Value::Array(Vec::new())),
                                        );
                                    }
                                }
                                resolved.push(entry.clone());
                                None
                            }
                            Err(error) => Some(error.to_string()),
                        }
                    }
                }
            };

            if let Some(message) = validation_error {
                if let Some(object) = entry.as_object_mut() {
                    object.insert(
                        "status".to_owned(),
                        serde_json::Value::String("needs_correction".to_owned()),
                    );
                    object.insert(
                        "validation_issues".to_owned(),
                        serde_json::Value::Array(vec![serde_json::Value::String(message)]),
                    );
                }
                remaining.push(entry);
            }
        }

        accepted.sort_by_key(|segment| segment.start_ms);
        let remaining_count = remaining.len();
        if let Some(object) = quarantine.as_object_mut() {
            object.insert("entries".to_owned(), serde_json::Value::Array(remaining));
            object.insert("resolved_entries".to_owned(), serde_json::Value::Array(resolved));
            object.insert(
                "status".to_owned(),
                serde_json::Value::String(if remaining_count == 0 {
                    "reconciled".to_owned()
                } else {
                    "pending_review".to_owned()
                }),
            );
        }

        Ok(crate::TranscriptionQuarantineReconciliationOutcome {
            segments: accepted,
            quarantine,
            imported_count,
            discarded_count,
            remaining_count,
            automatic_repairs,
        })
    }

    /// Cas d'usage typé de réconciliation d'une quarantaine éditée.
    #[tracing::instrument(skip_all, fields(operation = "audio.reconcile_transcription_quarantine"))]
    pub fn reconcile_transcription_quarantine_use_case(
        &self,
        input: &crate::ReconcileTranscriptionQuarantineInput,
    ) -> Result<ApplicationResult<crate::TranscriptionQuarantineReconciliationOutcome>, AppError>
    {
        self.reconcile_transcription_quarantine(
            &input.draft,
            input.main_segments.clone(),
            input.quarantine.clone(),
        )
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

fn is_supported_asr_engine(engine: &str) -> bool {
    engine.eq_ignore_ascii_case(AsrEngineId::FasterWhisper.as_str())
        || engine.eq_ignore_ascii_case(AsrEngineId::WhisperCpp.as_str())
}

/// Compare le snapshot ASR aux préférences de l'instance en autorisant uniquement
/// l'ID de modèle remplacé pour une commande `transcribe --model <id>`.
fn preflight_preferences_match(
    app_preferences: &AsrPreferences,
    preflight_preferences: &AsrPreferences,
) -> bool {
    let mut expected = app_preferences.clone();
    expected.default_model = preflight_preferences.default_model;
    expected == *preflight_preferences
}

fn validate_asr_preflight(app: &NemoApp, preflight: &AsrPreflight) -> Result<(), AppError> {
    if preflight.preflight_token != app.asr_preflight_token {
        return Err(CoreError::Conflict(
            "le snapshot ASR ne provient pas de la prévalidation de cette instance NemoApp"
                .to_owned(),
        )
        .into());
    }
    if !preflight_preferences_match(app.asr_preferences(), &preflight.preferences) {
        return Err(CoreError::Conflict(
            "le snapshot ASR ne correspond pas aux préférences chargées par cette instance de Nemo, hors override de modèle ponctuel".to_owned(),
        )
        .into());
    }
    preflight.preferences.validate().map_err(|error| CoreError::Conflict(error.to_string()))?;
    let engine = preflight.preferences.default_engine;
    let descriptor =
        artifact_for(engine, preflight.preferences.default_model).ok_or_else(|| {
            CoreError::Conflict(format!(
                "aucun artefact n'est catalogué pour {engine} / {}",
                preflight.preferences.default_model,
            ))
        })?;
    descriptor.validate_path(&preflight.model_path)?;
    if preflight.model_sha256.len() != 64
        || !preflight.model_sha256.bytes().all(|byte| byte.is_ascii_hexdigit())
        || preflight.model_size_bytes == 0
    {
        return Err(CoreError::Conflict(
            "l'empreinte du modèle dans le snapshot ASR est absente ou invalide".to_owned(),
        )
        .into());
    }
    if preflight.transcribe_set.id != preflight.preferences.default_transcribe_set {
        return Err(CoreError::Conflict(
            "le Transcribe Set du snapshot ne correspond pas au set sélectionné dans les préférences".to_owned(),
        )
        .into());
    }
    preflight
        .transcribe_set
        .validate_for_engine(engine)
        .map_err(|error| CoreError::Conflict(error.to_string()))?;
    let resolved_options = preflight
        .transcribe_set
        .engine_options(engine)
        .map_err(|error| CoreError::Conflict(error.to_string()))?;
    if resolved_options != preflight.engine_options {
        return Err(CoreError::Conflict(
            "les options moteur du snapshot ne correspondent plus au Transcribe Set".to_owned(),
        )
        .into());
    }
    if preflight.engine_version.trim().is_empty()
        || preflight.engine_version.len() > 128
        || preflight.engine_version.chars().any(char::is_control)
    {
        return Err(CoreError::Conflict(
            "la version du moteur ASR prévalidée est absente ou invalide".to_owned(),
        )
        .into());
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ModelArtifactFingerprint {
    pub(super) sha256: String,
    pub(super) size_bytes: u64,
}

const MAX_MODEL_ARTIFACT_ENTRIES: usize = 100_000;
const MAX_MODEL_ARTIFACT_BYTES: u64 = 64 * 1024 * 1024 * 1024;
const MAX_MODEL_ARTIFACT_DEPTH: usize = 64;

/// Empreinte stable d'un fichier modèle ou de l'arbre CTranslate2 complet.
/// Les liens symboliques et fichiers spéciaux sont refusés pour ne jamais suivre
/// silencieusement une cible extérieure au modèle.
pub(super) fn fingerprint_model_artifact(
    path: &Path,
) -> Result<ModelArtifactFingerprint, AppError> {
    let metadata = fs::symlink_metadata(path).map_err(|error| {
        CoreError::Persistence(format!(
            "inspection de l'artefact modèle {} : {error}",
            path.display()
        ))
    })?;
    if metadata.file_type().is_symlink() {
        return Err(CoreError::Conflict(
            "l'artefact modèle ne peut pas être un lien symbolique".to_owned(),
        )
        .into());
    }
    if metadata.is_file() {
        if metadata.len() == 0 || metadata.len() > MAX_MODEL_ARTIFACT_BYTES {
            return Err(CoreError::Conflict(format!(
                "la taille du modèle fichier doit être comprise entre 1 octet et {} Gio",
                MAX_MODEL_ARTIFACT_BYTES / (1024 * 1024 * 1024)
            ))
            .into());
        }
        let fingerprint = Vault::fingerprint_file(path)?;
        let final_metadata = fs::symlink_metadata(path).map_err(|error| {
            CoreError::Persistence(format!("réinspection du modèle fichier : {error}"))
        })?;
        if !final_metadata.is_file()
            || final_metadata.file_type().is_symlink()
            || final_metadata.len() != metadata.len()
            || fingerprint.size_bytes != metadata.len()
        {
            return Err(CoreError::Conflict(
                "le fichier modèle a changé pendant son empreinte".to_owned(),
            )
            .into());
        }
        return Ok(ModelArtifactFingerprint {
            sha256: fingerprint.sha256,
            size_bytes: fingerprint.size_bytes,
        });
    }
    if !metadata.is_dir() {
        return Err(CoreError::Conflict(
            "l'artefact modèle doit être un fichier GGML ou un répertoire CTranslate2".to_owned(),
        )
        .into());
    }

    let mut hasher = Sha256::new();
    hasher.update(b"NEMO-ASR-MODEL-TREE-V1\0");
    let mut total_size = 0_u64;
    let mut entry_count = 0_usize;
    fingerprint_model_directory(path, path, 0, &mut hasher, &mut total_size, &mut entry_count)?;
    if total_size == 0 {
        return Err(CoreError::Conflict("le répertoire modèle est vide".to_owned()).into());
    }
    Ok(ModelArtifactFingerprint {
        sha256: format!("{:x}", hasher.finalize()),
        size_bytes: total_size,
    })
}

fn fingerprint_model_directory(
    root: &Path,
    directory: &Path,
    depth: usize,
    hasher: &mut Sha256,
    total_size: &mut u64,
    entry_count: &mut usize,
) -> Result<(), AppError> {
    if depth > MAX_MODEL_ARTIFACT_DEPTH {
        return Err(CoreError::Conflict(format!(
            "l'arborescence du modèle dépasse {MAX_MODEL_ARTIFACT_DEPTH} niveaux"
        ))
        .into());
    }
    let read_dir = fs::read_dir(directory).map_err(|error| {
        CoreError::Persistence(format!(
            "lecture du répertoire modèle {} : {error}",
            directory.display()
        ))
    })?;
    let mut entries = Vec::new();
    for entry in read_dir {
        let entry = entry.map_err(|error| {
            CoreError::Persistence(format!(
                "lecture d'une entrée modèle {} : {error}",
                directory.display()
            ))
        })?;
        *entry_count = (*entry_count).checked_add(1).ok_or_else(|| {
            CoreError::Conflict("nombre d'entrées du modèle non représentable".to_owned())
        })?;
        if *entry_count > MAX_MODEL_ARTIFACT_ENTRIES {
            return Err(CoreError::Conflict(format!(
                "le modèle dépasse la limite de {MAX_MODEL_ARTIFACT_ENTRIES} entrées"
            ))
            .into());
        }
        entries.push(entry.path());
    }
    entries.sort_by(|left, right| left.file_name().cmp(&right.file_name()));

    for entry_path in entries {
        let relative = entry_path.strip_prefix(root).map_err(|error| {
            CoreError::Persistence(format!("chemin de modèle incohérent : {error}"))
        })?;
        let relative = relative.to_str().ok_or_else(|| {
            CoreError::Conflict(
                "un nom de fichier du modèle n'est pas représentable en UTF-8".to_owned(),
            )
        })?;
        let relative = relative.replace('\\', "/");
        let metadata = fs::symlink_metadata(&entry_path).map_err(|error| {
            CoreError::Persistence(format!(
                "inspection de l'entrée modèle {} : {error}",
                entry_path.display()
            ))
        })?;
        if metadata.file_type().is_symlink() {
            return Err(CoreError::Conflict(format!(
                "le modèle contient un lien symbolique interdit : {relative}"
            ))
            .into());
        }
        let entry_kind = if metadata.is_dir() {
            b'D'
        } else if metadata.is_file() {
            b'F'
        } else {
            return Err(CoreError::Conflict(format!(
                "le modèle contient un fichier spécial interdit : {relative}"
            ))
            .into());
        };
        hasher.update([entry_kind]);
        let relative_bytes = relative.as_bytes();
        let relative_size = u64::try_from(relative_bytes.len()).map_err(|error| {
            CoreError::Persistence(format!("longueur de chemin modèle non représentable : {error}"))
        })?;
        hasher.update(relative_size.to_le_bytes());
        hasher.update(relative_bytes);

        if metadata.is_dir() {
            fingerprint_model_directory(
                root,
                &entry_path,
                depth + 1,
                hasher,
                total_size,
                entry_count,
            )?;
            continue;
        }

        let next_total = total_size.checked_add(metadata.len()).ok_or_else(|| {
            CoreError::Conflict("taille totale du modèle non représentable".to_owned())
        })?;
        if next_total > MAX_MODEL_ARTIFACT_BYTES {
            return Err(CoreError::Conflict(format!(
                "le modèle dépasse la limite de {} Gio",
                MAX_MODEL_ARTIFACT_BYTES / (1024 * 1024 * 1024)
            ))
            .into());
        }
        hasher.update(metadata.len().to_le_bytes());
        let mut file = File::open(&entry_path).map_err(|error| {
            CoreError::Persistence(format!(
                "ouverture du fichier modèle {} : {error}",
                entry_path.display()
            ))
        })?;
        let opened_metadata = file.metadata().map_err(|error| {
            CoreError::Persistence(format!("inspection du fichier modèle ouvert : {error}"))
        })?;
        if !opened_metadata.is_file() || opened_metadata.len() != metadata.len() {
            return Err(CoreError::Conflict(format!(
                "le fichier modèle a changé pendant son ouverture : {relative}"
            ))
            .into());
        }
        let mut bytes_read = 0_u64;
        let mut buffer = [0_u8; 1024 * 1024];
        loop {
            let count = file.read(&mut buffer).map_err(|error| {
                CoreError::Persistence(format!("lecture du fichier modèle {relative} : {error}"))
            })?;
            if count == 0 {
                break;
            }
            let count_u64 = u64::try_from(count).map_err(|error| {
                CoreError::Persistence(format!("taille lue du modèle non représentable : {error}"))
            })?;
            bytes_read = bytes_read.checked_add(count_u64).ok_or_else(|| {
                CoreError::Conflict("taille lue du modèle non représentable".to_owned())
            })?;
            if bytes_read > metadata.len() {
                return Err(CoreError::Conflict(format!(
                    "le fichier modèle a grandi pendant sa lecture : {relative}"
                ))
                .into());
            }
            hasher.update(&buffer[..count]);
        }
        if bytes_read != metadata.len() {
            return Err(CoreError::Conflict(format!(
                "le fichier modèle a changé pendant sa lecture : {relative}"
            ))
            .into());
        }
        let final_metadata = fs::symlink_metadata(&entry_path).map_err(|error| {
            CoreError::Persistence(format!("réinspection du fichier modèle {relative} : {error}"))
        })?;
        if !final_metadata.is_file()
            || final_metadata.file_type().is_symlink()
            || final_metadata.len() != metadata.len()
        {
            return Err(CoreError::Conflict(format!(
                "le fichier modèle a changé pendant son empreinte : {relative}"
            ))
            .into());
        }
        *total_size = next_total;
    }
    Ok(())
}

#[cfg(test)]
mod asr_artifact_tests {
    use super::{fingerprint_model_artifact, preflight_preferences_match};
    use nemo_core::{AsrEngineId, AsrModelId, AsrPreferences};
    use std::fs;

    #[test]
    fn ctranslate2_fingerprint_is_stable_and_covers_the_full_tree()
    -> Result<(), Box<dyn std::error::Error>> {
        let root = tempfile::tempdir()?;
        let model = root.path().join("model");
        fs::create_dir(&model)?;
        fs::write(model.join("config.json"), br#"{"model_type":"whisper"}"#)?;
        fs::write(model.join("model.bin"), b"weights")?;

        let first = fingerprint_model_artifact(&model)?;
        let second = fingerprint_model_artifact(&model)?;
        assert_eq!(first, second);
        assert_eq!(first.size_bytes, br#"{"model_type":"whisper"}"#.len() as u64 + 7);

        fs::write(model.join("tokenizer.json"), b"tokenizer")?;
        let with_tokenizer = fingerprint_model_artifact(&model)?;
        assert_ne!(first.sha256, with_tokenizer.sha256);
        assert_eq!(with_tokenizer.size_bytes, first.size_bytes + 9);
        Ok(())
    }

    #[test]
    fn preflight_preferences_allow_only_a_per_run_model_override() {
        let app_preferences = AsrPreferences {
            default_engine: AsrEngineId::FasterWhisper,
            default_model: AsrModelId::Small,
            default_transcribe_set: "standard".to_owned(),
            language: "auto".to_owned(),
            timeout_seconds: 21_600,
            whisper_cpp_program: "whisper-cli".to_owned(),
        };
        let mut preflight_preferences = app_preferences.clone();
        preflight_preferences.default_model = AsrModelId::Medium;
        assert!(preflight_preferences_match(&app_preferences, &preflight_preferences));

        preflight_preferences.language = "fr".to_owned();
        assert!(!preflight_preferences_match(&app_preferences, &preflight_preferences));
        preflight_preferences.language = app_preferences.language.clone();
        preflight_preferences.default_engine = AsrEngineId::WhisperCpp;
        assert!(!preflight_preferences_match(&app_preferences, &preflight_preferences));
    }

    #[cfg(unix)]
    #[test]
    fn ctranslate2_fingerprint_rejects_symbolic_links() -> Result<(), Box<dyn std::error::Error>> {
        use std::os::unix::fs::symlink;

        let root = tempfile::tempdir()?;
        let model = root.path().join("model");
        fs::create_dir(&model)?;
        fs::write(model.join("config.json"), b"config")?;
        fs::write(model.join("model.bin"), b"weights")?;
        let outside = root.path().join("outside.bin");
        fs::write(&outside, b"outside")?;
        symlink(&outside, model.join("linked.bin"))?;

        assert!(fingerprint_model_artifact(&model).is_err());
        Ok(())
    }
}
