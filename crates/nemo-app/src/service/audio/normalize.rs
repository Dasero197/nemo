//! Normalisation audio d'une ressource : job, run, artefact normalisé et reprise d'un résultat existant.

use super::*;
use nemo_core::{VoiceEnhancement, VoiceEnhancementTool};

/// Version de la chaîne de normalisation (filtres, préréglages, format de sortie).
/// À incrémenter dès qu'elle change : une normalisation d'une autre version n'est
/// jamais réutilisée.
const NORMALIZATION_PIPELINE_VERSION: &str = "audio-normalization-v2";

impl NemoApp {
    /// Retire les restes de travail audio des versions sans verrou (WAV partiels
    /// de la 0.5.2 dans `derived/audio/run-*`). Meilleur effort, journalisé et
    /// jamais affiché : un reste qui résiste n'empêche pas de normaliser.
    fn sweep_legacy_audio_scratch(&self) {
        let report = self.vault.sweep_legacy_audio_scratch(super::legacy_scratch_min_age());
        if report.removed > 0 {
            tracing::info!(
                removed = report.removed,
                bytes = report.bytes,
                "restes de travail audio anciens retirés"
            );
        }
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
        let _privacy = crate::privacy_lock::shared_or_refuse(&self.vault)?;
        let _activity = nemo_shutdown::activity("normalisation audio");
        progress(ExecutionProgress::activity("Préparation de la normalisation audio"));
        let material = self.resolve_audio_material(reference)?;
        self.ensure_operations_allowed(material.course_id)?;
        self.sweep_legacy_audio_scratch();
        let source_path = self.original_for(&material, OriginalUse::AudioNormalization)?;
        verify_material_fingerprint(&material, &source_path, OriginalUse::AudioNormalization)?;

        let versions: AudioToolchainVersion = self.audio_engine.versions_with_progress(progress)?;
        let options = effective_normalization_options(&material, options)?;
        // Le débruitage vocal demandé doit être exécutable avant le job : outil
        // présent, modèle intègre. L'outil vérifié entre dans la trace du run.
        let voice_tool = self.check_voice_enhancement(options, progress)?;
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
        let run_options = normalization_run_options(
            options,
            &material.sha256,
            &versions.ffprobe,
            voice_tool.as_ref(),
        );
        let metadata = RunMetadata::new(
            "ffmpeg",
            Some(versions.ffmpeg.clone()),
            None,
            run_options,
            None,
            input_manifest_path,
            Some(NORMALIZATION_PIPELINE_VERSION.to_owned()),
        )?;

        let job = self.create_processing_job(
            ProcessingTarget::Material(material.id),
            ProcessingJobType::Transcription,
        )?;
        let job_reference = job.id.short_ref();
        let run = self.start_processing_attempt(&job_reference, metadata)?;
        // `nemo jobs cancel` arrête FFmpeg au lieu de le laisser finir.
        let _cancel_watch = self.watch_job_cancellation(&job_reference)?;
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
                let source_inspection = self
                    .audio_engine
                    .inspect_with_progress(&source_path, progress)
                    .map_err(|error| super::inspect::unreadable_audio_error(&material, error))?;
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
                        if let Some(percent) = event.percent
                            && percent > last_percent
                        {
                            let mapped = 0.10 + (f64::from(percent) * 0.80 / 100.0);
                            if let Err(error) = self.update_processing_progress(
                                &job_reference,
                                ProcessingStage::Normalize,
                                mapped.min(0.90),
                            ) && progress_error.is_none()
                            {
                                progress_error = Some(error.to_string());
                            }
                            last_percent = percent;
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
                // L'outil exécuté doit être celui vérifié avant le job ; sinon la
                // dérivation est retirée par la branche d'échec ci-dessous.
                ensure_same_voice_tool(
                    voice_tool.as_ref(),
                    normalized.voice_enhancement_tool.as_ref(),
                )?;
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
                let mut manifest = serde_json::json!({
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
                if let (Some(tool), Some(map)) = (&voice_tool, manifest.as_object_mut()) {
                    map.insert("voice_enhancement_tool".to_owned(), serde_json::json!(tool));
                }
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
                let _remove_directory = self.vault.remove_empty_directory(&run_directory);
                if self.processing_job_is_cancelled(&job_reference) {
                    return Err(Self::cancelled_processing_error());
                }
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

    /// Normalisation déjà réussie de cette ressource avec exactement les mêmes
    /// réglages effectifs, le même original et la même version de FFmpeg. Son
    /// WAV et son manifeste sont revérifiés contre leurs empreintes ; une
    /// dérivation altérée ou supprimée est ignorée. `None` : il faut normaliser.
    ///
    /// La sortie de FFmpeg est déterministe à réglages et version égaux : relancer
    /// la normalisation produirait le même fichier, sans rien apporter.
    pub fn find_reusable_audio_normalization(
        &self,
        reference: &str,
        options: AudioNormalizationOptions,
        progress: &mut ProgressCallback<'_>,
    ) -> Result<Option<AudioNormalizationOutcome>, AppError> {
        let _privacy = crate::privacy_lock::shared_or_refuse(&self.vault)?;
        let material = self.resolve_audio_material(reference)?;
        // L'original doit être celui que la base décrit, comme pour une normalisation.
        let source = self.original_for(&material, OriginalUse::AudioNormalization)?;
        verify_material_fingerprint(&material, &source, OriginalUse::AudioNormalization)?;
        let options = effective_normalization_options(&material, options)?;
        let versions: AudioToolchainVersion = self.audio_engine.versions_with_progress(progress)?;
        let voice_tool = self.check_voice_enhancement(options, progress)?;
        let expected = normalization_run_options(
            options,
            &material.sha256,
            &versions.ffprobe,
            voice_tool.as_ref(),
        );
        let jobs = self.repository.list_processing_jobs_for_target(
            ProcessingTarget::Material(material.id),
            ProcessingJobType::Transcription,
            100,
        )?;
        let mut candidates = Vec::new();
        for job in jobs {
            for run in self.repository.list_processing_runs(job.id)? {
                if run.state == ProcessingRunState::Succeeded
                    && run.engine.eq_ignore_ascii_case("ffmpeg")
                    && run.engine_version.as_deref() == Some(versions.ffmpeg.as_str())
                    && run.schema_version.as_deref() == Some(NORMALIZATION_PIPELINE_VERSION)
                    && run.options == expected
                {
                    candidates.push(run);
                }
            }
        }
        candidates.sort_by_key(|run| std::cmp::Reverse(run.created_at));
        for run in candidates {
            match self.load_audio_normalization_outcome(&material, &run.id.short_ref()) {
                Ok(outcome) => return Ok(Some(outcome)),
                Err(error) => tracing::debug!(
                    run_id = %run.id,
                    %error,
                    "normalisation existante non réutilisable"
                ),
            }
        }
        Ok(None)
    }

    /// Recharge et vérifie intégralement un run FFmpeg appartenant à la ressource.
    /// Les chemins, manifestes et empreintes sont revalidés avant toute réutilisation.
    pub(super) fn load_audio_normalization_outcome(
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
        let manifest_bytes = nemo_fs::read_bounded_required(&manifest_absolute, 16 * 1024 * 1024)
            .map_err(|error| {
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
            voice_enhancement_tool: manifest
                .get("voice_enhancement_tool")
                .and_then(|tool| serde_json::from_value(tool.clone()).ok()),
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
}

/// L'outil de débruitage exécuté est celui vérifié avant le job.
fn ensure_same_voice_tool(
    expected: Option<&VoiceEnhancementTool>,
    executed: Option<&VoiceEnhancementTool>,
) -> Result<(), AppError> {
    if expected == executed {
        return Ok(());
    }
    let name = expected.or(executed).map_or("l'outil de débruitage", |tool| tool.name.as_str());
    Err(CoreError::Conflict(format!(
        "{name} a changé entre la vérification et l'exécution ; relance la commande"
    ))
    .into())
}

/// Options consignées dans le run d'une normalisation, et comparées pour la
/// réutiliser. Le débruitage vocal n'y apparaît que s'il est demandé : les
/// normalisations faites sans lui gardent exactement leurs options.
fn normalization_run_options(
    options: AudioNormalizationOptions,
    source_sha256: &str,
    ffprobe_version: &str,
    voice_tool: Option<&VoiceEnhancementTool>,
) -> serde_json::Value {
    let mut run_options = serde_json::json!({
        "output_container": "wav",
        "output_codec": "pcm_s16le",
        "sample_rate_hz": options.sample_rate_hz,
        "channels": options.channels,
        "enhancement": options.enhancement,
        "noise_sample_duration_ms": options.noise_sample_duration_ms,
        "source_sha256": source_sha256,
        "ffprobe_version": ffprobe_version,
    });
    if let (Some(enhancement), Some(map)) = (options.voice_enhancement, run_options.as_object_mut())
    {
        map.insert("voice_enhancement".to_owned(), serde_json::json!(enhancement));
        map.insert("voice_enhancement_tool".to_owned(), serde_json::json!(voice_tool));
    }
    run_options
}

impl NemoApp {
    /// Vérifie qu'un débruitage vocal est exécutable (outil présent, modèle
    /// intègre) avant toute normalisation, et retourne l'outil qui l'exécutera.
    pub fn preflight_voice_enhancement(
        &self,
        enhancement: VoiceEnhancement,
        progress: &mut ProgressCallback<'_>,
    ) -> Result<VoiceEnhancementTool, AppError> {
        Ok(self.audio_engine.check_voice_enhancement(enhancement, progress)?)
    }

    fn check_voice_enhancement(
        &self,
        options: AudioNormalizationOptions,
        progress: &mut ProgressCallback<'_>,
    ) -> Result<Option<VoiceEnhancementTool>, AppError> {
        options
            .voice_enhancement
            .map(|enhancement| self.preflight_voice_enhancement(enhancement, progress))
            .transpose()
    }
}

/// Réglages réellement appliqués : le préambule de bruit hérite de la ressource
/// quand l'appel n'en précise pas. Avec un débruitage vocal, qui remplace la
/// réduction de bruit qu'il règle, il n'est pas hérité.
fn effective_normalization_options(
    material: &Material,
    options: AudioNormalizationOptions,
) -> Result<AudioNormalizationOptions, AppError> {
    let options = if options.noise_sample_duration_ms.is_none()
        && options.voice_enhancement.is_none()
    {
        let inherited_sample =
            material.metadata.get("noise_sample_duration_ms").and_then(serde_json::Value::as_u64);
        AudioNormalizationOptions { noise_sample_duration_ms: inherited_sample, ..options }
    } else {
        options
    };
    Ok(options.validate()?)
}
