//! Capture audio, contrôle de session et récupération des captures.

use super::*;

impl NemoApp {
    /// Enregistre un job en attente, prêt à être pris en charge par un moteur.
    pub fn create_processing_job(
        &self,
        target: ProcessingTarget,
        job_type: ProcessingJobType,
    ) -> Result<ProcessingJob, AppError> {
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
        progress: &mut ProgressCallback<'_>,
    ) -> Result<(AudioCaptureStarted, ActiveAudioCapture), AppError> {
        if let Some(duration_ms) = noise_sample_duration_ms {
            if !matches!(duration_ms, 5_000 | 10_000 | 15_000 | 20_000) {
                return Err(CoreError::Conflict(
                    "la durée du préambule de bruit doit être de 5, 10, 15 ou 20 secondes"
                        .to_owned(),
                )
                .into());
            }
        }
        let source_kind = SourceKind::from_str(source_kind.trim())?;
        let session = self.resolve_session(session_reference)?;
        if session.status == SessionStatus::Archived {
            return Err(CoreError::Conflict(
                "impossible d'enregistrer dans une séance archivée".to_owned(),
            )
            .into());
        }
        let course = self.repository.get_course(session.course_id)?.ok_or_else(|| {
            CoreError::NotFound { entity: "cours", reference: session.course_id.to_string() }
        })?;
        if course.status == CourseStatus::Archived {
            return Err(CoreError::Conflict(
                "impossible d'enregistrer dans un cours archivé".to_owned(),
            )
            .into());
        }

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

    /// Découvre les captures partial/ready et remet les opérations orphelines dans un état récupérable.
    /// Aucun fichier n'est importé par cette opération de découverte.
    pub fn list_audio_capture_recoveries(
        &self,
        session_reference: Option<&str>,
    ) -> Result<AudioCaptureRecoveryReport, AppError> {
        let session_filter = session_reference
            .map(|reference| self.resolve_session(reference).map(|session| session.id.to_string()))
            .transpose()?;
        let captures_relative = Path::new(".nemo").join("captures");
        let captures_root = self.vault.resolve_relative(&captures_relative)?;
        if !captures_root.exists() {
            return Ok(AudioCaptureRecoveryReport { candidates: Vec::new(), issues: Vec::new() });
        }
        let root_metadata =
            fs::symlink_metadata(&captures_root).map_err(|error| CoreError::External {
                component: "audio-capture-recovery",
                operation: "inspect_capture_root",
                message: error.to_string(),
            })?;
        if !root_metadata.is_dir() || root_metadata.file_type().is_symlink() {
            return Err(CoreError::Conflict(
                "le répertoire de capture n'est pas un dossier sûr".to_owned(),
            )
            .into());
        }

        let entries = fs::read_dir(&captures_root).map_err(|error| CoreError::External {
            component: "audio-capture-recovery",
            operation: "read_capture_root",
            message: error.to_string(),
        })?;
        let mut report = AudioCaptureRecoveryReport { candidates: Vec::new(), issues: Vec::new() };

        for entry in entries {
            let entry = match entry {
                Ok(entry) => entry,
                Err(error) => {
                    report.issues.push(AudioCaptureRecoveryIssue {
                        capture_id: "<inconnu>".to_owned(),
                        message: format!("lecture d'une entrée de capture impossible : {error}"),
                    });
                    continue;
                }
            };
            let capture_id = entry.file_name().to_string_lossy().into_owned();
            let entry_type = match entry.file_type() {
                Ok(value) => value,
                Err(error) => {
                    report.issues.push(AudioCaptureRecoveryIssue {
                        capture_id,
                        message: format!("type d'entrée illisible : {error}"),
                    });
                    continue;
                }
            };
            if !entry_type.is_dir()
                || entry_type.is_symlink()
                || Uuid::parse_str(&capture_id).is_err()
            {
                continue;
            }

            let directory_relative = captures_relative.join(&capture_id);
            let manifest_relative = directory_relative.join("capture.json");
            let manifest_path = match self.vault.resolve_relative(&manifest_relative) {
                Ok(path) => path,
                Err(error) => {
                    report.issues.push(AudioCaptureRecoveryIssue {
                        capture_id,
                        message: format!("chemin de manifeste non sûr : {error}"),
                    });
                    continue;
                }
            };
            let manifest_bytes = match fs::read(&manifest_path) {
                Ok(bytes) => bytes,
                Err(error) => {
                    report.issues.push(AudioCaptureRecoveryIssue {
                        capture_id,
                        message: format!("lecture du manifeste impossible : {error}"),
                    });
                    continue;
                }
            };
            let mut manifest: AudioCaptureManifest = match serde_json::from_slice(&manifest_bytes) {
                Ok(value) => value,
                Err(error) => {
                    report.issues.push(AudioCaptureRecoveryIssue {
                        capture_id,
                        message: format!("manifeste JSON invalide : {error}"),
                    });
                    continue;
                }
            };
            if manifest.schema_version != 1
                || manifest.artifact_kind != "audio_capture"
                || manifest.capture_id != capture_id
                || manifest.manifest_path != manifest_relative.to_string_lossy().replace('\\', "/")
                || manifest.partial_path
                    != directory_relative
                        .join("capture.partial.wav")
                        .to_string_lossy()
                        .replace('\\', "/")
                || manifest.ready_path
                    != directory_relative
                        .join("capture.ready.wav")
                        .to_string_lossy()
                        .replace('\\', "/")
            {
                report.issues.push(AudioCaptureRecoveryIssue {
                    capture_id,
                    message: "version, identité ou chemins du manifeste incohérents".to_owned(),
                });
                continue;
            }
            if manifest.state == "imported" {
                // Une interruption après la persistance du manifeste mais avant le
                // nettoyage du staging ne doit pas laisser un artefact orphelin.
                if let Some(expected_hash) = manifest.sha256.as_deref() {
                    for relative in [&manifest.ready_path, &manifest.partial_path] {
                        let artifact_path = self.vault.resolve_relative(relative)?;
                        if safe_regular_file_exists(&artifact_path) {
                            match Vault::fingerprint_file(&artifact_path) {
                                Ok(fingerprint) if fingerprint.sha256 == expected_hash => {
                                    self.vault.remove_file(relative)?;
                                }
                                Ok(_) => report.issues.push(AudioCaptureRecoveryIssue {
                                    capture_id: capture_id.clone(),
                                    message: "staging déjà importé mais empreinte différente ; fichier conservé".to_owned(),
                                }),
                                Err(error) => report.issues.push(AudioCaptureRecoveryIssue {
                                    capture_id: capture_id.clone(),
                                    message: format!("nettoyage du staging importé impossible : {error}"),
                                }),
                            }
                        }
                    }
                }
                continue;
            }
            if !matches!(
                manifest.state.as_str(),
                "recording" | "paused" | "interrupted" | "importing" | "ready" | "failed"
            ) {
                report.issues.push(AudioCaptureRecoveryIssue {
                    capture_id,
                    message: format!("état de capture non pris en charge : {}", manifest.state),
                });
                continue;
            }
            if let Some(session_id) = &session_filter {
                if &manifest.session_id != session_id {
                    continue;
                }
            }

            let mut warning = None;
            let creator_is_alive = matches!(
                manifest.state.as_str(),
                "recording" | "paused" | "interrupted" | "importing"
            ) && capture_process_is_running_nemo(manifest.process_id);
            if creator_is_alive {
                warning = Some("le processus Nemo créateur est encore actif ; aucune récupération concurrente n'est autorisée".to_owned());
            } else if matches!(manifest.state.as_str(), "recording" | "paused" | "importing") {
                if manifest.state == "importing" {
                    // L'audio est déjà finalisé ; seul le processus d'import a été interrompu.
                    manifest.state = "ready".to_owned();
                    manifest.process_id = 0;
                    manifest.failure.get_or_insert_with(|| {
                        "processus Nemo terminé pendant l'import ; reprise idempotente possible"
                            .to_owned()
                    });
                } else {
                    manifest.state = "interrupted".to_owned();
                    manifest.failure.get_or_insert_with(|| {
                        "processus Nemo terminé avant la finalisation".to_owned()
                    });
                }
                manifest.updated_at = Utc::now().to_rfc3339();
                if let Err(error) = self.write_audio_capture_manifest(&manifest) {
                    report.issues.push(AudioCaptureRecoveryIssue {
                        capture_id: capture_id.clone(),
                        message: format!(
                            "mise à jour du manifeste interrompu impossible : {error}"
                        ),
                    });
                    continue;
                }
            }

            // Le manifeste ne peut pas autoriser l'interruption d'un autre job/run.
            // Un retry peut exister après l'interruption de la tentative référencée.
            let (job_reference, job_state) = match self.show_processing_job(&manifest.job_id) {
                Ok(details) => {
                    let job_reference = details.job.id.short_ref();
                    let job_state = details.job.state.to_string();
                    match find_matching_audio_capture_run(&manifest, &details) {
                        Some(run) => {
                            if run.state == ProcessingRunState::Running && !creator_is_alive {
                                let latest_is_manifest_run =
                                    details.runs.last().is_some_and(|latest| latest.id == run.id);
                                if details.job.state == JobState::Running && latest_is_manifest_run
                                {
                                    let failure = ProcessingFailure::new(
                                        "audio_capture_process_interrupted",
                                        "le processus ayant ouvert la capture n'est plus actif ; run conservé pour récupération",
                                    )?;
                                    if let Err(error) = self
                                        .interrupt_processing_job(&manifest.job_id, Some(failure))
                                    {
                                        warning = Some(format!(
                                            "run encore actif mais impossible à marquer interrupted : {error}"
                                        ));
                                    }
                                } else {
                                    warning = Some("le run de capture est encore actif mais n'est pas la tentative courante ; récupération différée".to_owned());
                                }
                            } else if matches!(manifest.state.as_str(), "interrupted")
                                && run.state == ProcessingRunState::Running
                            {
                                warning = Some("le manifeste est interrompu mais le run reste actif ; récupération différée".to_owned());
                            }
                            let current_state = self
                                .show_processing_job(&manifest.job_id)
                                .map(|value| value.job.state.to_string())
                                .unwrap_or(job_state);
                            (job_reference, Some(current_state))
                        }
                        None => {
                            warning = Some("le manifeste ne correspond pas au type, à la séance ou au run du job référencé".to_owned());
                            (job_reference, Some(job_state))
                        }
                    }
                }
                Err(error) => {
                    warning.get_or_insert_with(|| {
                        format!("job associé introuvable ou illisible : {error}")
                    });
                    (manifest.job_id.clone(), None)
                }
            };

            if SourceKind::from_str(&manifest.source_kind).is_err() {
                warning.get_or_insert_with(|| {
                    "source_kind du manifeste inconnu ; import refusé".to_owned()
                });
            }
            match self.resolve_session(&manifest.session_id) {
                Ok(session)
                    if session.course_id.to_string() == manifest.course_id
                        && session.status != SessionStatus::Archived =>
                {
                    match self.repository.get_course(session.course_id)? {
                        Some(course) if course.status != CourseStatus::Archived => {}
                        _ => {
                            warning.get_or_insert_with(|| {
                                "le cours associé est absent ou archivé".to_owned()
                            });
                        }
                    }
                }
                Ok(_) => {
                    warning.get_or_insert_with(|| {
                        "la séance est archivée ou ne correspond pas au cours du manifeste"
                            .to_owned()
                    });
                }
                Err(error) => {
                    warning.get_or_insert_with(|| {
                        format!("la séance du manifeste est introuvable : {error}")
                    });
                }
            }

            let ready_path = match self.vault.resolve_relative(&manifest.ready_path) {
                Ok(path) => path,
                Err(error) => {
                    report.issues.push(AudioCaptureRecoveryIssue {
                        capture_id: capture_id.clone(),
                        message: format!("chemin ready non sûr : {error}"),
                    });
                    continue;
                }
            };
            let partial_path = match self.vault.resolve_relative(&manifest.partial_path) {
                Ok(path) => path,
                Err(error) => {
                    report.issues.push(AudioCaptureRecoveryIssue {
                        capture_id: capture_id.clone(),
                        message: format!("chemin partial non sûr : {error}"),
                    });
                    continue;
                }
            };
            let artifact = if safe_regular_file_exists(&ready_path) {
                Some(("ready", ready_path, manifest.ready_path.clone()))
            } else if safe_regular_file_exists(&partial_path) {
                Some(("partial", partial_path, manifest.partial_path.clone()))
            } else {
                None
            };
            let Some((artifact_kind, artifact_path, relative_path)) = artifact else {
                report.issues.push(AudioCaptureRecoveryIssue {
                    capture_id,
                    message: "aucun fichier capture.partial.wav ou capture.ready.wav récupérable"
                        .to_owned(),
                });
                continue;
            };

            let wav_info =
                match inspect_recovery_pcm16_wav(&artifact_path, artifact_kind == "partial") {
                    Ok(info) => info,
                    Err(error) => {
                        report.issues.push(AudioCaptureRecoveryIssue {
                            capture_id,
                            message: format!("WAV non récupérable : {error}"),
                        });
                        continue;
                    }
                };

            let expected_manifest_sha = manifest.sha256.as_deref();
            if artifact_kind == "ready" {
                if let Some(expected) = expected_manifest_sha {
                    match Vault::fingerprint_file(&artifact_path) {
                        Ok(fingerprint) if fingerprint.sha256 == expected => {}
                        Ok(_) => {
                            warning.get_or_insert_with(|| {
                                "empreinte du fichier ready différente du manifeste".to_owned()
                            });
                        }
                        Err(error) => {
                            warning.get_or_insert_with(|| {
                                format!("empreinte impossible à vérifier : {error}")
                            });
                        }
                    }
                }
            }
            let recoverable = !creator_is_alive && warning.is_none();
            let duration_ms =
                wav_info.frames.saturating_mul(1_000) / u64::from(wav_info.sample_rate_hz);
            report.candidates.push(AudioCaptureRecoveryCandidate {
                capture_id,
                manifest_state: manifest.state,
                artifact_kind: artifact_kind.to_owned(),
                artifact_path: relative_path,
                session_id: manifest.session_id,
                session_title: manifest.session_title,
                source_kind: manifest.source_kind,
                started_at: manifest.started_at,
                device_name: manifest.device_name,
                sample_rate_hz: wav_info.sample_rate_hz,
                channels: wav_info.channels,
                frames_recoverable: wav_info.frames,
                duration_ms,
                size_bytes: wav_info.checkpoint_size,
                job_reference,
                job_state,
                recoverable,
                warning,
            });
        }

        report.candidates.sort_by(|left, right| left.started_at.cmp(&right.started_at));
        Ok(report)
    }

    /// Supprime définitivement une capture encore en staging, sans importer de ressource.
    pub fn discard_audio_capture(&self, capture_id: &str) -> Result<bool, AppError> {
        let capture_id = capture_id.trim();
        if Uuid::parse_str(capture_id).is_err() {
            return Err(
                CoreError::Conflict("identifiant de capture UUID invalide".to_owned()).into()
            );
        }
        let relative_directory = Path::new(".nemo").join("captures").join(capture_id);
        let absolute_directory = self.vault.resolve_relative(&relative_directory)?;
        match fs::symlink_metadata(&absolute_directory) {
            Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {}
            Ok(_) => return Ok(false),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(error) => {
                return Err(CoreError::Persistence(format!(
                    "lecture du staging de capture {} : {}",
                    capture_id, error,
                ))
                .into());
            }
        }

        let manifest_relative = relative_directory.join("capture.json");
        let manifest_path = self.vault.resolve_relative(&manifest_relative)?;
        if manifest_path.is_file() {
            let bytes = fs::read(&manifest_path).map_err(|error| {
                CoreError::Persistence(format!("lecture du manifeste de capture : {error}"))
            })?;
            let manifest: AudioCaptureManifest =
                serde_json::from_slice(&bytes).map_err(|error| {
                    CoreError::Persistence(format!("manifeste de capture invalide : {error}"))
                })?;
            if manifest.capture_id != capture_id {
                return Err(CoreError::Conflict(
                    "le manifeste ne correspond pas à l'identifiant de capture demandé".to_owned(),
                )
                .into());
            }
            if manifest.material_id.is_some() {
                return Err(CoreError::Conflict(
                    "capture déjà importée comme ressource ; utilise `nemo doc remove <resource-ref>`".to_owned(),
                ).into());
            }
        }

        fs::remove_dir_all(&absolute_directory).map_err(|error| {
            CoreError::Persistence(format!(
                "suppression du staging de capture {} impossible : {}",
                capture_id, error,
            ))
        })?;
        Ok(true)
    }

    /// Importe explicitement une capture partial/ready après inspection et validation.
    /// Le run d'origine n'est jamais réécrit : un run encore actif est interrompu lors de la découverte.
    /// Cas d'usage typé de découverte des captures à récupérer.
    #[tracing::instrument(skip_all, fields(operation = "audio.capture.list_recoveries"))]
    pub fn list_audio_capture_recoveries_use_case(
        &self,
        input: &crate::ListAudioCaptureRecoveriesInput,
    ) -> Result<ApplicationResult<AudioCaptureRecoveryReport>, AppError> {
        self.list_audio_capture_recoveries(input.session_reference.as_deref())
            .map(ApplicationResult::ok)
    }

    pub fn recover_audio_capture(
        &self,
        capture_id: &str,
    ) -> Result<AudioCaptureRecoveryOutcome, AppError> {
        let report = self.list_audio_capture_recoveries(None)?;
        let candidate = report
            .candidates
            .into_iter()
            .find(|candidate| candidate.capture_id == capture_id)
            .ok_or_else(|| CoreError::NotFound {
                entity: "capture récupérable",
                reference: capture_id.to_owned(),
            })?;
        if !candidate.recoverable {
            return Err(CoreError::Conflict(candidate.warning.unwrap_or_else(|| {
                "cette capture ne peut pas être importée en l'état".to_owned()
            }))
            .into());
        }

        let directory_relative = Path::new(".nemo").join("captures").join(capture_id);
        let manifest_relative = directory_relative.join("capture.json");
        let manifest_path = self.vault.resolve_relative(&manifest_relative)?;
        let manifest_bytes = fs::read(&manifest_path).map_err(|error| CoreError::External {
            component: "audio-capture-recovery",
            operation: "read_manifest_for_import",
            message: error.to_string(),
        })?;
        let mut manifest: AudioCaptureManifest =
            serde_json::from_slice(&manifest_bytes).map_err(|error| {
                CoreError::Persistence(format!("manifeste de capture invalide : {error}"))
            })?;
        let expected_directory = Path::new(".nemo").join("captures").join(capture_id);
        let expected_manifest =
            expected_directory.join("capture.json").to_string_lossy().replace('\\', "/");
        let expected_partial =
            expected_directory.join("capture.partial.wav").to_string_lossy().replace('\\', "/");
        let expected_ready =
            expected_directory.join("capture.ready.wav").to_string_lossy().replace('\\', "/");
        if manifest.capture_id != capture_id
            || manifest.schema_version != 1
            || manifest.artifact_kind != "audio_capture"
            || manifest.manifest_path != expected_manifest
            || manifest.partial_path != expected_partial
            || manifest.ready_path != expected_ready
            || !matches!(manifest.state.as_str(), "interrupted" | "ready" | "failed")
        {
            return Err(CoreError::Conflict(
                "identité, version, état ou chemins du manifeste invalides".to_owned(),
            )
            .into());
        }
        SourceKind::from_str(&manifest.source_kind)?;
        let session = self.resolve_session(&manifest.session_id)?;
        if session.course_id.to_string() != manifest.course_id
            || session.status == SessionStatus::Archived
        {
            return Err(CoreError::Conflict(
                "la séance du manifeste ne correspond plus au cours ou est archivée".to_owned(),
            )
            .into());
        }
        let course = self.repository.get_course(session.course_id)?.ok_or_else(|| {
            CoreError::NotFound { entity: "cours", reference: manifest.course_id.clone() }
        })?;
        if course.status == CourseStatus::Archived {
            return Err(CoreError::Conflict(
                "le cours associé à la capture est archivé".to_owned(),
            )
            .into());
        }
        let job_details = self.show_processing_job(&manifest.job_id)?;
        let matching_run = find_matching_audio_capture_run(&manifest, &job_details)
            .ok_or_else(|| CoreError::Conflict("le manifeste ne correspond pas au type, à la séance ou au run du job référencé".to_owned()))?;
        // Le job peut déjà porter une nouvelle tentative. Seul le run référencé
        // par ce manifeste doit être terminé pour autoriser cette récupération.
        if matching_run.state == ProcessingRunState::Running {
            return Err(CoreError::Conflict(
                "le run de capture référencé est encore actif ; récupération refusée".to_owned(),
            )
            .into());
        }
        if candidate.artifact_path
            != if candidate.artifact_kind == "partial" { expected_partial } else { expected_ready }
        {
            return Err(CoreError::Conflict(
                "l'artefact candidat ne correspond pas au manifeste relu".to_owned(),
            )
            .into());
        }
        manifest.state = "importing".to_owned();
        manifest.process_id = std::process::id();
        manifest.updated_at = Utc::now().to_rfc3339();
        self.write_audio_capture_manifest(&manifest)?;

        let recovered_from_partial = candidate.artifact_kind == "partial";
        let source_relative = if recovered_from_partial {
            Path::new(&manifest.partial_path)
        } else {
            Path::new(&manifest.ready_path)
        };
        let source_path = self.vault.resolve_relative(source_relative)?;
        let wav_info = inspect_recovery_pcm16_wav(&source_path, recovered_from_partial)?;
        let ready_relative = Path::new(&manifest.ready_path);
        let ready_path = self.vault.resolve_relative(ready_relative)?;
        if recovered_from_partial {
            if ready_path.exists() {
                return Err(CoreError::Conflict(
                    "le fichier ready existe déjà ; aucune récupération ne l'écrasera".to_owned(),
                )
                .into());
            }
            let file = fs::OpenOptions::new().write(true).open(&source_path).map_err(|error| {
                CoreError::External {
                    component: "audio-capture-recovery",
                    operation: "open_partial_for_truncate",
                    message: error.to_string(),
                }
            })?;
            file.set_len(wav_info.checkpoint_size).map_err(|error| CoreError::External {
                component: "audio-capture-recovery",
                operation: "truncate_uncheckpointed_tail",
                message: error.to_string(),
            })?;
            file.sync_all().map_err(|error| CoreError::External {
                component: "audio-capture-recovery",
                operation: "sync_recovered_partial",
                message: error.to_string(),
            })?;
            fs::hard_link(&source_path, &ready_path).map_err(|error| CoreError::External {
                component: "audio-capture-recovery",
                operation: "publish_recovered_ready_without_overwrite",
                message: error.to_string(),
            })?;
            fs::remove_file(&source_path).map_err(|error| CoreError::External {
                component: "audio-capture-recovery",
                operation: "remove_recovered_partial_link",
                message: error.to_string(),
            })?;
            if let Some(parent) = ready_path.parent() {
                if let Ok(directory) = fs::File::open(parent) {
                    directory.sync_all().map_err(|error| CoreError::External {
                        component: "audio-capture-recovery",
                        operation: "sync_recovered_directory",
                        message: error.to_string(),
                    })?;
                }
            }
        }

        let wav_info = inspect_recovery_pcm16_wav(&ready_path, false)?;
        let fingerprint = Vault::fingerprint_file(&ready_path)?;
        if !recovered_from_partial {
            if let Some(expected_hash) = manifest.sha256.as_deref() {
                if expected_hash != fingerprint.sha256 {
                    return Err(CoreError::Conflict(
                        "empreinte du fichier ready différente de celle du manifeste".to_owned(),
                    )
                    .into());
                }
            }
        }
        manifest.state = "importing".to_owned();
        manifest.frames_written = wav_info.frames;
        manifest.sample_rate_hz = wav_info.sample_rate_hz;
        manifest.channels = wav_info.channels;
        manifest.duration_ms =
            Some(wav_info.frames.saturating_mul(1_000) / u64::from(wav_info.sample_rate_hz));
        manifest.size_bytes = Some(fingerprint.size_bytes);
        manifest.sha256 = Some(fingerprint.sha256);
        manifest.updated_at = Utc::now().to_rfc3339();
        self.write_audio_capture_manifest(&manifest)?;

        let noise_sample_duration_ms =
            manifest.noise_sample_completed.then_some(manifest.noise_sample_duration_ms).flatten();
        let ingest = match self.ingest_add_with_noise_sample(
            &ready_path,
            &manifest.source_kind,
            None,
            Some(&manifest.session_id),
            noise_sample_duration_ms,
        ) {
            Ok(ingest) => ingest,
            Err(error) => {
                manifest.state = "ready".to_owned();
                manifest.process_id = 0;
                manifest.failure = Some(format!("import de récupération en attente : {error}"));
                manifest.updated_at = Utc::now().to_rfc3339();
                let _manifest_result = self.write_audio_capture_manifest(&manifest);
                return Err(error);
            }
        };
        manifest.state = "imported".to_owned();
        manifest.process_id = 0;
        manifest.failure = None;
        manifest.material_id = Some(ingest.material.id.to_string());
        manifest.material_path = Some(ingest.material.stored_path.clone());
        manifest.updated_at = Utc::now().to_rfc3339();
        self.write_audio_capture_manifest(&manifest)?;
        self.vault.remove_file(&manifest.ready_path)?;
        let partial_path = self.vault.resolve_relative(&manifest.partial_path)?;
        if safe_regular_file_exists(&partial_path)
            && Vault::fingerprint_file(&partial_path).is_ok_and(|partial_fingerprint| {
                Some(partial_fingerprint.sha256.as_str()) == manifest.sha256.as_deref()
            })
        {
            self.vault.remove_file(&manifest.partial_path)?;
        }

        Ok(AudioCaptureRecoveryOutcome {
            capture_id: capture_id.to_owned(),
            recovered_from_partial,
            frames_recovered: wav_info.frames,
            duration_ms: manifest.duration_ms.unwrap_or(0),
            ingest,
            manifest_path: manifest.manifest_path,
        })
    }

    pub(super) fn mark_audio_capture_failed(
        &self,
        manifest: &mut AudioCaptureManifest,
        code: &str,
        message: &str,
    ) -> Result<(), AppError> {
        manifest.state = "failed".to_owned();
        manifest.failure = Some(message.to_owned());
        manifest.updated_at = Utc::now().to_rfc3339();
        let manifest_result = self.write_audio_capture_manifest(manifest);
        let job_result = self.fail_processing_job(&manifest.job_id, code, message);
        manifest_result?;
        job_result?;
        Ok(())
    }

    pub(super) fn write_audio_capture_manifest(
        &self,
        manifest: &AudioCaptureManifest,
    ) -> Result<(), AppError> {
        let bytes = serde_json::to_vec_pretty(manifest).map_err(|error| {
            CoreError::Persistence(format!("sérialisation du manifeste de capture : {error}"))
        })?;
        self.vault.write_atomic(&manifest.manifest_path, &bytes)?;
        Ok(())
    }

    /// Cas d'usage typé de suppression du staging d'une capture.
    #[tracing::instrument(skip_all, fields(operation = "audio.capture.discard"))]
    pub fn discard_audio_capture_use_case(
        &self,
        input: &crate::DiscardAudioCaptureInput,
    ) -> Result<ApplicationResult<bool>, AppError> {
        self.discard_audio_capture(&input.capture_id).map(ApplicationResult::ok)
    }

    /// Cas d'usage typé de récupération et d'import d'une capture.
    #[tracing::instrument(skip_all, fields(operation = "audio.capture.recover"))]
    pub fn recover_audio_capture_use_case(
        &self,
        input: &crate::RecoverAudioCaptureInput,
        progress: &mut ProgressCallback<'_>,
    ) -> Result<ApplicationResult<AudioCaptureRecoveryOutcome>, AppError> {
        progress(ExecutionProgress::activity("Inspection de la capture à récupérer"));
        let outcome = self.recover_audio_capture(&input.capture_id)?;
        progress(ExecutionProgress::percentage(100, "Capture récupérée et importée"));
        Ok(ApplicationResult::ok(outcome))
    }
}
