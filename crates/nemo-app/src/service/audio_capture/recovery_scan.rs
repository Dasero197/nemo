//! Découverte des captures partielles ou prêtes et remise des opérations orphelines dans un état récupérable.

use super::*;

impl NemoApp {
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
            let manifest_bytes = match nemo_fs::read_bounded_required(
                &manifest_path,
                super::MAX_CAPTURE_MANIFEST_BYTES,
            ) {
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
            if let Some(session_id) = &session_filter
                && &manifest.session_id != session_id
            {
                continue;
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
                        Some(course) if course.status.accepts_source_changes() => {}
                        Some(course) if course.status == CourseStatus::Ended => {
                            warning.get_or_insert_with(|| {
                                format!(
                                    "le cours associé est terminé ; rouvre-le avec `nemo course reopen {course_ref}` pour importer cette capture",
                                    course_ref = course.id.short_ref()
                                )
                            });
                        }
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
            if artifact_kind == "ready"
                && let Some(expected) = expected_manifest_sha
            {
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
                creator_alive: creator_is_alive,
                warning,
            });
        }

        report.candidates.sort_by(|left, right| left.started_at.cmp(&right.started_at));
        Ok(report)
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
}
