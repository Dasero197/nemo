//! Récupération ou suppression d'une capture interrompue, d'après son manifeste.

use super::*;

impl NemoApp {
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
            // Un manifeste illisible ou invalide ne prouve aucun import : le staging reste
            // supprimable, sinon la capture serait bloquée à jamais.
            let manifest =
                nemo_fs::read_bounded_required(&manifest_path, MAX_CAPTURE_MANIFEST_BYTES)
                    .ok()
                    .and_then(|bytes| serde_json::from_slice::<AudioCaptureManifest>(&bytes).ok());
            if let Some(manifest) = manifest {
                if manifest.capture_id != capture_id {
                    return Err(CoreError::Conflict(
                        "le manifeste ne correspond pas à l'identifiant de capture demandé"
                            .to_owned(),
                    )
                    .into());
                }
                if manifest.material_id.is_some() {
                    return Err(CoreError::Conflict(
                        "capture déjà importée comme ressource ; utilise `nemo doc remove <resource-ref>`".to_owned(),
                    ).into());
                }
                ensure_creator_not_alive(
                    &manifest.state,
                    manifest.process_id,
                    capture_process_is_running_nemo,
                )?;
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
        let manifest_bytes =
            nemo_fs::read_bounded_required(&manifest_path, MAX_CAPTURE_MANIFEST_BYTES).map_err(
                |error| CoreError::External {
                    component: "audio-capture-recovery",
                    operation: "read_manifest_for_import",
                    message: error.to_string(),
                },
            )?;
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
        if session.course_id.to_string() != manifest.course_id {
            return Err(CoreError::Conflict(
                "la séance du manifeste ne correspond plus au cours".to_owned(),
            )
            .into());
        }
        if session.status == SessionStatus::Archived {
            return Err(super::super::resource_helpers::archived_session_refusal(
                &session,
                "la reprise de l'enregistrement y est impossible",
            ));
        }
        let course = self.repository.get_course(session.course_id)?.ok_or_else(|| {
            CoreError::NotFound { entity: "cours", reference: manifest.course_id.clone() }
        })?;
        ensure_course_accepts_sources(&course)?;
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
            nemo_core::publish_file_new(&source_path, &ready_path).map_err(|error| {
                CoreError::External {
                    component: "audio-capture-recovery",
                    operation: "publish_recovered_ready_without_overwrite",
                    message: error.to_string(),
                }
            })?;
            if let Some(parent) = ready_path.parent()
                && let Ok(directory) = fs::File::open(parent)
            {
                directory.sync_all().map_err(|error| CoreError::External {
                    component: "audio-capture-recovery",
                    operation: "sync_recovered_directory",
                    message: error.to_string(),
                })?;
            }
        }

        let wav_info = inspect_recovery_pcm16_wav(&ready_path, false)?;
        let fingerprint = Vault::fingerprint_file(&ready_path)?;
        if !recovered_from_partial
            && let Some(expected_hash) = manifest.sha256.as_deref()
            && expected_hash != fingerprint.sha256
        {
            return Err(CoreError::Conflict(
                "empreinte du fichier ready différente de celle du manifeste".to_owned(),
            )
            .into());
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
        if manifest.sensitive {
            self.set_material_sensitive(&ingest.material.id.short_ref(), true)?;
        }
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

/// Refuse de supprimer le staging d'un enregistrement dont le processus créateur tourne encore.
fn ensure_creator_not_alive(
    state: &str,
    process_id: u32,
    is_running: impl Fn(u32) -> bool,
) -> Result<(), AppError> {
    let may_be_live = matches!(state, "recording" | "paused" | "interrupted" | "importing");
    if may_be_live && is_running(process_id) {
        return Err(CoreError::Conflict(
            "le processus Nemo créateur est encore actif ; aucune récupération concurrente n'est autorisée".to_owned(),
        )
        .into());
    }
    Ok(())
}

#[cfg(test)]
mod discard_tests {
    use super::*;

    #[test]
    fn live_creator_blocks_discard_only_in_live_states() {
        assert!(ensure_creator_not_alive("recording", 42, |_| true).is_err());
        assert!(ensure_creator_not_alive("paused", 42, |_| true).is_err());
        assert!(ensure_creator_not_alive("recording", 42, |_| false).is_ok());
        assert!(ensure_creator_not_alive("ready", 42, |_| true).is_ok());
    }
}
