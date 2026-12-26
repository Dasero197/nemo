//! Session de capture audio : préparation, pause, reprise, arrêt et import de l'enregistrement.

use super::*;

impl NemoApp {
    /// Enregistre un job en attente, prêt à être pris en charge par un moteur.
    pub fn create_processing_job(
        &self,
        target: ProcessingTarget,
        job_type: ProcessingJobType,
    ) -> Result<ProcessingJob, AppError> {
        // Dernier rempart : aucun nouveau traitement dans un cours archivé.
        self.ensure_operations_allowed_on(target)?;
        let job = ProcessingJob::with_max_attempts(
            target,
            job_type,
            nemo_config::defaults().processing.max_job_attempts,
        )?;
        self.repository.create_processing_job(&job)?;
        Ok(job)
    }

    /// Liste les périphériques d'entrée audio visibles par le système.
    pub fn list_audio_input_devices(&self) -> Result<Vec<AudioInputDevice>, AppError> {
        Ok(self.audio_capture_engine.list_input_devices()?)
    }

    /// Cas d'usage typé de découverte des périphériques audio.
    #[tracing::instrument(skip_all, fields(operation = "audio.capture.list_devices"))]
    pub fn list_audio_input_devices_use_case(
        &self,
        _input: &crate::ListAudioInputDevicesInput,
    ) -> Result<ApplicationResult<Vec<AudioInputDevice>>, AppError> {
        self.list_audio_input_devices().map(ApplicationResult::ok)
    }

    /// Prépare un job/run et démarre une capture liée à une séance explicite.
    pub fn begin_audio_capture(
        &self,
        session_reference: &str,
        source_kind: &str,
        device_id: Option<&str>,
    ) -> Result<(AudioCaptureStarted, ActiveAudioCapture), AppError> {
        let mut no_progress = |_event: ExecutionProgress| {};
        self.begin_audio_capture_with_progress(
            session_reference,
            source_kind,
            device_id,
            &mut no_progress,
        )
    }

    /// Démarre une capture et publie le run persistant sur le canal commun de progression.
    pub fn begin_audio_capture_with_progress(
        &self,
        session_reference: &str,
        source_kind: &str,
        device_id: Option<&str>,
        progress: &mut ProgressCallback<'_>,
    ) -> Result<(AudioCaptureStarted, ActiveAudioCapture), AppError> {
        self.begin_audio_capture_with_noise_sample_and_progress(
            session_reference,
            source_kind,
            device_id,
            None,
            false,
            progress,
        )
    }

    /// Démarre une capture avec un préambule de bruit facultatif.
    /// Le préambule reste dans le WAV et n'est marqué comme exploitable qu'après
    /// confirmation explicite de la fin du compte à rebours par l'adaptateur CLI.
    pub fn begin_audio_capture_with_noise_sample_and_progress(
        &self,
        session_reference: &str,
        source_kind: &str,
        device_id: Option<&str>,
        noise_sample_duration_ms: Option<u64>,
        sensitive: bool,
        progress: &mut ProgressCallback<'_>,
    ) -> Result<(AudioCaptureStarted, ActiveAudioCapture), AppError> {
        if let Some(duration_ms) = noise_sample_duration_ms
            && !matches!(duration_ms, 5_000 | 10_000 | 15_000 | 20_000)
        {
            return Err(CoreError::Conflict(
                "la durée du préambule de bruit doit être de 5, 10, 15 ou 20 secondes".to_owned(),
            )
            .into());
        }
        let source_kind = SourceKind::from_str(source_kind.trim())?;
        let session = self.resolve_session(session_reference)?;
        if session.status == SessionStatus::Archived {
            return Err(super::super::resource_helpers::archived_session_refusal(
                &session,
                "impossible d'y enregistrer",
            ));
        }
        let course = self.repository.get_course(session.course_id)?.ok_or_else(|| {
            CoreError::NotFound { entity: "cours", reference: session.course_id.to_string() }
        })?;
        // Un enregistrement devient une source du cours : refusé dès le départ
        // plutôt qu'au moment de l'import final.
        ensure_course_accepts_sources(&course)?;

        let devices = self.audio_capture_engine.list_input_devices()?;
        let device = match device_id {
            Some(requested) => devices
                .into_iter()
                .find(|device| device.id.as_deref() == Some(requested))
                .ok_or_else(|| CoreError::NotFound {
                    entity: "périphérique d'entrée audio",
                    reference: requested.to_owned(),
                })?,
            None => devices.into_iter().find(|device| device.is_default).ok_or_else(|| {
                CoreError::Conflict(
                    "aucun périphérique d'entrée audio par défaut disponible ; indique --device"
                        .to_owned(),
                )
            })?,
        };
        let configuration = device.default_config.clone().ok_or_else(|| {
            CoreError::Conflict(format!(
                "configuration d'entrée indisponible pour `{}` : {}",
                device.name,
                device.configuration_error.as_deref().unwrap_or("raison inconnue"),
            ))
        })?;

        let capture_id = Uuid::now_v7().to_string();
        let relative_directory = Path::new(".nemo").join("captures").join(&capture_id);
        self.vault.ensure_directory(&relative_directory)?;
        let partial_relative = relative_directory.join("capture.partial.wav");
        let ready_relative = relative_directory.join("capture.ready.wav");
        let manifest_relative = relative_directory.join("capture.json");
        let partial_path = self.vault.resolve_relative(&partial_relative)?;
        let ready_path = self.vault.resolve_relative(&ready_relative)?;
        let manifest_path = manifest_relative.to_string_lossy().replace('\\', "/");
        let now = Utc::now().to_rfc3339();

        let job = self.create_processing_job(
            ProcessingTarget::Session(session.id),
            ProcessingJobType::AudioCapture,
        )?;
        let job_reference = job.id.short_ref();
        let metadata = RunMetadata::new(
            "cpal",
            Some("0.18.2".to_owned()),
            None,
            serde_json::json!({
                "capture_id": capture_id.clone(),
                "device_id": device.id.clone(),
                "device_name": device.name.clone(),
                "sample_rate_hz": configuration.sample_rate_hz,
                "channels": configuration.channels,
                "input_sample_format": configuration.sample_format.clone(),
                "source_kind": source_kind.as_str(),
            }),
            None,
            manifest_path.clone(),
            Some("1".to_owned()),
        )?;
        let run = self.start_processing_attempt(&job_reference, metadata)?;
        super::processing::report_processing_run_started(&run, progress);

        let manifest = AudioCaptureManifest {
            schema_version: 1,
            artifact_kind: "audio_capture".to_owned(),
            capture_id: capture_id.clone(),
            state: "recording".to_owned(),
            session_id: session.id.to_string(),
            session_title: session.title.clone(),
            course_id: course.id.to_string(),
            source_kind: source_kind.as_str().to_owned(),
            sensitive,
            started_at: now.clone(),
            updated_at: now,
            process_id: std::process::id(),
            job_id: job.id.to_string(),
            run_id: run.id.to_string(),
            device_id: device.id.clone(),
            device_name: device.name.clone(),
            sample_rate_hz: configuration.sample_rate_hz,
            channels: configuration.channels,
            input_sample_format: configuration.sample_format.clone(),
            noise_sample_duration_ms,
            noise_sample_completed: false,
            partial_path: partial_relative.to_string_lossy().replace('\\', "/"),
            ready_path: ready_relative.to_string_lossy().replace('\\', "/"),
            manifest_path: manifest_path.clone(),
            frames_written: 0,
            duration_ms: None,
            size_bytes: None,
            sha256: None,
            material_id: None,
            material_path: None,
            failure: None,
        };
        if let Err(error) = self.write_audio_capture_manifest(&manifest) {
            let _job_result = self.fail_processing_job(
                &job_reference,
                "audio_capture_manifest_failed",
                &error.to_string(),
            );
            return Err(error);
        }
        if let Err(error) =
            self.update_processing_progress(&job_reference, ProcessingStage::Capture, 0.0)
        {
            let mut failed_manifest = manifest;
            failed_manifest.state = "failed".to_owned();
            failed_manifest.failure = Some(error.to_string());
            failed_manifest.updated_at = Utc::now().to_rfc3339();
            let _manifest_result = self.write_audio_capture_manifest(&failed_manifest);
            let _job_result = self.fail_processing_job(
                &job_reference,
                "audio_capture_initialization_failed",
                &error.to_string(),
            );
            return Err(error);
        }

        let mut options = AudioCaptureOptions::new(partial_path, ready_path);
        options.device_id = device.id.clone();
        let capture_session = match self.audio_capture_engine.start_capture(options) {
            Ok(session) => session,
            Err(error) => {
                let mut failed_manifest = manifest;
                failed_manifest.state = "failed".to_owned();
                failed_manifest.failure = Some(error.to_string());
                failed_manifest.updated_at = Utc::now().to_rfc3339();
                let _manifest_result = self.write_audio_capture_manifest(&failed_manifest);
                self.fail_processing_job(
                    &job_reference,
                    "audio_capture_start_failed",
                    &error.to_string(),
                )?;
                return Err(error.into());
            }
        };

        let started = AudioCaptureStarted {
            capture_id,
            job_reference,
            run_id: run.id.to_string(),
            course_name: course.name,
            session_title: session.title,
            session_reference: session.id.short_ref(),
            source_kind: source_kind.as_str().to_owned(),
            device,
            manifest_path,
        };
        Ok((
            started,
            ActiveAudioCapture {
                session: Some(capture_session),
                manifest,
                _activity: nemo_shutdown::graceful_activity("capture audio"),
            },
        ))
    }

    /// Marque le préambule de bruit comme complet après son enregistrement intégral.
    pub fn complete_audio_capture_noise_sample(
        &self,
        capture: &mut ActiveAudioCapture,
    ) -> Result<(), AppError> {
        let expected_ms = capture.manifest.noise_sample_duration_ms.ok_or_else(|| {
            CoreError::Conflict(
                "aucun préambule de bruit n'a été demandé pour cette capture".to_owned(),
            )
        })?;
        if capture.manifest.noise_sample_completed {
            return Ok(());
        }
        let session = capture
            .session
            .as_ref()
            .ok_or_else(|| CoreError::Conflict("la capture est déjà terminée".to_owned()))?;
        let frames = session.frames_written();
        let captured_ms =
            frames.saturating_mul(1_000) / u64::from(capture.manifest.sample_rate_hz.max(1));
        if captured_ms < expected_ms {
            return Err(CoreError::Conflict(format!(
                "le préambule de bruit n'est pas complet : {captured_ms} ms enregistrées sur {expected_ms} ms"
            )).into());
        }
        capture.manifest.noise_sample_completed = true;
        capture.manifest.frames_written = frames;
        capture.manifest.updated_at = Utc::now().to_rfc3339();
        self.write_audio_capture_manifest(&capture.manifest)?;
        Ok(())
    }

    /// Met en pause le flux et synchronise les informations de capture connues.
    pub fn pause_audio_capture(&self, capture: &mut ActiveAudioCapture) -> Result<u64, AppError> {
        let session = capture
            .session
            .as_mut()
            .ok_or_else(|| CoreError::Conflict("la capture est déjà terminée".to_owned()))?;
        session.check_status()?;
        session.pause()?;
        capture.manifest.state = "paused".to_owned();
        capture.manifest.frames_written = session.frames_written();
        capture.manifest.updated_at = Utc::now().to_rfc3339();
        self.write_audio_capture_manifest(&capture.manifest)?;
        Ok(capture.manifest.frames_written)
    }

    /// Reprend le flux et synchronise les informations de capture connues.
    pub fn resume_audio_capture(&self, capture: &mut ActiveAudioCapture) -> Result<u64, AppError> {
        let session = capture
            .session
            .as_mut()
            .ok_or_else(|| CoreError::Conflict("la capture est déjà terminée".to_owned()))?;
        session.check_status()?;
        session.resume()?;
        capture.manifest.state = "recording".to_owned();
        capture.manifest.frames_written = session.frames_written();
        capture.manifest.updated_at = Utc::now().to_rfc3339();
        self.write_audio_capture_manifest(&capture.manifest)?;
        Ok(capture.manifest.frames_written)
    }

    /// Renvoie le nombre de frames écrites par le writer, sans inventer de pourcentage.
    pub fn audio_capture_frames_written(
        &self,
        capture: &ActiveAudioCapture,
    ) -> Result<u64, AppError> {
        let session = capture
            .session
            .as_ref()
            .ok_or_else(|| CoreError::Conflict("la capture est déjà terminée".to_owned()))?;
        session.check_status()?;
        Ok(session.frames_written())
    }

    /// Vrai quand tout ce qui a été capturé jusqu'ici n'est que du silence numérique exact :
    /// le système fournit des zéros quand l'accès au microphone est refusé à l'application.
    #[must_use]
    pub fn audio_capture_is_silent(&self, capture: &ActiveAudioCapture) -> bool {
        capture.session.as_ref().is_some_and(|session| {
            session.frames_written() > 0 && session.peak_amplitude() == Some(0)
        })
    }

    /// Arrête normalement, valide, importe et lie la capture à sa séance.
    /// En cas d'échec d'import, le fichier `.ready.wav` et le manifeste sont conservés.
    pub fn stop_audio_capture(
        &self,
        mut capture: ActiveAudioCapture,
    ) -> Result<AudioCaptureOutcome, AppError> {
        // La finalisation (WAV, manifeste, import) ne doit pas être coupée en route.
        let _finalizing = nemo_shutdown::protect("finalisation de la capture audio");
        let session = capture
            .session
            .take()
            .ok_or_else(|| CoreError::Conflict("la capture est déjà terminée".to_owned()))?;
        let stop_result = match session.check_status() {
            Ok(()) => session.stop(),
            Err(error) => {
                drop(session);
                Err(error)
            }
        };
        let audio = match stop_result {
            Ok(audio) => audio,
            Err(error) => {
                capture.manifest.state = "interrupted".to_owned();
                capture.manifest.failure = Some(error.to_string());
                capture.manifest.updated_at = Utc::now().to_rfc3339();
                let _manifest_result = self.write_audio_capture_manifest(&capture.manifest);
                let failure =
                    ProcessingFailure::new("audio_capture_interrupted", error.to_string())?;
                self.interrupt_processing_job(&capture.manifest.job_id, Some(failure))?;
                return Err(error.into());
            }
        };

        let expected_ready = match self.vault.resolve_relative(&capture.manifest.ready_path) {
            Ok(path) => path,
            Err(error) => {
                let message = format!("chemin de capture finalisé invalide : {error}");
                self.mark_audio_capture_failed(
                    &mut capture.manifest,
                    "audio_capture_invalid_output",
                    &message,
                )?;
                return Err(error.into());
            }
        };
        if audio.output_path != expected_ready {
            let message = "le moteur a publié un fichier hors du répertoire de staging attendu";
            self.mark_audio_capture_failed(
                &mut capture.manifest,
                "audio_capture_invalid_output",
                message,
            )?;
            return Err(CoreError::Conflict(message.to_owned()).into());
        }
        let inspection = match Vault::inspect_file(&expected_ready) {
            Ok(inspection) => inspection,
            Err(error) => {
                let message =
                    format!("impossible de vérifier le fichier de capture finalisé : {error}");
                self.mark_audio_capture_failed(
                    &mut capture.manifest,
                    "audio_capture_invalid_wav",
                    &message,
                )?;
                return Err(error.into());
            }
        };
        if inspection.kind != FileKind::Audio {
            let message = "le fichier finalisé ne possède pas une signature audio reconnue";
            self.mark_audio_capture_failed(
                &mut capture.manifest,
                "audio_capture_invalid_wav",
                message,
            )?;
            return Err(CoreError::Conflict(message.to_owned()).into());
        }
        if let Err(error) = validate_pcm_capture_wav(&expected_ready, &audio) {
            let message = format!("validation du WAV finalisé impossible : {error}");
            self.mark_audio_capture_failed(
                &mut capture.manifest,
                "audio_capture_invalid_wav",
                &message,
            )?;
            return Err(CoreError::Conflict(message).into());
        }
        let fingerprint = match Vault::fingerprint_file(&expected_ready) {
            Ok(fingerprint) => fingerprint,
            Err(error) => {
                let message = format!("impossible de calculer l'empreinte du WAV : {error}");
                self.mark_audio_capture_failed(
                    &mut capture.manifest,
                    "audio_capture_fingerprint_failed",
                    &message,
                )?;
                return Err(error.into());
            }
        };
        if fingerprint.size_bytes != audio.size_bytes || audio.frames_written == 0 {
            let message = "taille ou nombre de frames incohérent dans le fichier de capture";
            self.mark_audio_capture_failed(
                &mut capture.manifest,
                "audio_capture_invalid_output",
                message,
            )?;
            return Err(CoreError::Conflict(message.to_owned()).into());
        }

        capture.manifest.state = "importing".to_owned();
        capture.manifest.device_id = audio.device_id.clone();
        capture.manifest.device_name.clone_from(&audio.device_name);
        capture.manifest.input_sample_format.clone_from(&audio.input_sample_format);
        capture.manifest.sample_rate_hz = audio.sample_rate_hz;
        capture.manifest.channels = audio.channels;
        capture.manifest.frames_written = audio.frames_written;
        capture.manifest.duration_ms = Some(audio.duration_ms);
        capture.manifest.size_bytes = Some(fingerprint.size_bytes);
        capture.manifest.sha256 = Some(fingerprint.sha256.clone());
        capture.manifest.updated_at = Utc::now().to_rfc3339();
        self.write_audio_capture_manifest(&capture.manifest)?;
        self.succeed_processing_job(
            &capture.manifest.job_id,
            Some(capture.manifest.ready_path.clone()),
            RunValidationState::Valid,
        )?;

        let noise_sample_duration_ms = capture
            .manifest
            .noise_sample_completed
            .then_some(capture.manifest.noise_sample_duration_ms)
            .flatten();
        let ingest = match self.ingest_add_with_noise_sample(
            &expected_ready,
            &capture.manifest.source_kind,
            None,
            Some(&capture.manifest.session_id),
            noise_sample_duration_ms,
        ) {
            Ok(ingest) => ingest,
            Err(error) => {
                capture.manifest.state = "ready".to_owned();
                capture.manifest.process_id = 0;
                capture.manifest.failure = Some(format!("import en attente : {error}"));
                capture.manifest.updated_at = Utc::now().to_rfc3339();
                let _manifest_result = self.write_audio_capture_manifest(&capture.manifest);
                return Err(error);
            }
        };
        if capture.manifest.sensitive {
            self.set_material_sensitive(&ingest.material.id.short_ref(), true)?;
        }
        capture.manifest.state = "imported".to_owned();
        capture.manifest.process_id = 0;
        capture.manifest.material_id = Some(ingest.material.id.to_string());
        capture.manifest.material_path = Some(ingest.material.stored_path.clone());
        capture.manifest.updated_at = Utc::now().to_rfc3339();
        self.write_audio_capture_manifest(&capture.manifest)?;
        self.vault.remove_file(&capture.manifest.ready_path)?;

        let job_details = self.show_processing_job(&capture.manifest.job_id)?;
        let run = job_details.runs.into_iter().last().ok_or_else(|| {
            CoreError::Persistence("run de capture absent après finalisation".to_owned())
        })?;
        Ok(AudioCaptureOutcome {
            capture_id: capture.manifest.capture_id,
            job: job_details.job,
            run,
            audio,
            ingest,
            manifest_path: capture.manifest.manifest_path,
        })
    }
}
