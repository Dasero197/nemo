//! Résolution, édition et enregistrement des révisions d'une transcription.

use super::preflight::is_supported_asr_engine;
use super::*;

impl NemoApp {
    /// Runs de transcription réussis d'une ressource audio, du plus récent au
    /// plus ancien, tous jobs confondus.
    fn successful_transcription_runs(
        &self,
        material_reference: &str,
    ) -> Result<Vec<(ProcessingJob, ProcessingRun)>, AppError> {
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
        Ok(candidates)
    }

    /// Résout la transcription ASR la plus récente d'une ressource audio.
    pub fn resolve_transcription_for_material(
        &self,
        material_reference: &str,
    ) -> Result<(String, String), AppError> {
        let (job, run) =
            self.successful_transcription_runs(material_reference)?.into_iter().next().ok_or_else(
                || CoreError::NotFound {
                    entity: "transcription",
                    reference: material_reference.to_owned(),
                },
            )?;
        Ok((job.id.short_ref(), run.id.short_ref()))
    }

    /// Transcription la plus récente déjà réussie pour la ressource, s'il y en a
    /// une, et si une révision en a été approuvée. Sert à prévenir avant de tout
    /// recalculer (temps de calcul local, requêtes et quota du moteur distant).
    pub fn existing_transcription_for_material(
        &self,
        material_reference: &str,
    ) -> Result<Option<ExistingTranscription>, AppError> {
        let candidates = self.successful_transcription_runs(material_reference)?;
        let Some((job, run)) = candidates.first() else {
            return Ok(None);
        };
        let job_reference = job.id.short_ref();
        let run_reference = run.id.short_ref();
        // Un artefact illisible n'empêche pas l'avertissement : il compte comme
        // non approuvé.
        let is_approved = |job: &ProcessingJob, run: &ProcessingRun| {
            self.load_transcription_edit_draft(&job.id.short_ref(), &run.id.short_ref())
                .is_ok_and(|draft| draft.parent_revision_id.is_some())
        };
        let approved = is_approved(job, run);
        // Les digests lisent la révision approuvée de n'importe quel run, pas
        // seulement du plus récent : un run plus ancien approuvé compte aussi.
        let approved_in_any_run =
            approved || candidates.iter().skip(1).any(|(job, run)| is_approved(job, run));
        Ok(Some(ExistingTranscription {
            job_reference,
            run_reference,
            engine: run.engine.clone(),
            model: run.model_id.clone(),
            created_at: run.created_at,
            approved,
            approved_in_any_run,
        }))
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
        self.ensure_operations_allowed_on(ProcessingTarget::Material(expected_material_id))?;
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
            return Err(CoreError::InvalidArgument(
                "la référence du run est vide ; donne la référence courte d'un run".to_owned(),
            )
            .into());
        }
        let run = details
            .runs
            .iter()
            .find(|candidate| {
                candidate.id.short_ref().eq_ignore_ascii_case(wanted_run)
                    || candidate.id.to_string().eq_ignore_ascii_case(wanted_run)
            })
            .ok_or_else(|| CoreError::NotFound {
                entity: "run de transcription",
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
        let transcript_sha256 = hex::encode(Sha256::digest(&transcript_bytes));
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

    /// Segments retirés automatiquement dont la quarantaine attend encore une
    /// décision (`decision: null` d'un document v2). Ils ne figureraient pas
    /// dans une révision approuvée.
    pub fn pending_transcription_removals(
        &self,
        draft: &TranscriptionEditDraft,
    ) -> Result<PendingTranscriptionRemovals, AppError> {
        let quarantine_relative = Path::new(&draft.transcript_path)
            .parent()
            .ok_or_else(|| {
                CoreError::Conflict("chemin du transcript sans dossier parent".to_owned())
            })?
            .join("transcript-quarantine.json");
        let quarantine_absolute = self.vault.resolve_relative(&quarantine_relative)?;
        if !safe_regular_file_exists(&quarantine_absolute) {
            return Ok(PendingTranscriptionRemovals::default());
        }
        let bytes =
            read_regular_file_limited(&quarantine_absolute, MAX_TRANSCRIPTION_ARTIFACT_BYTES)?;
        let quarantine: serde_json::Value = serde_json::from_slice(&bytes).map_err(|error| {
            CoreError::Conflict(format!("document de quarantaine illisible : {error}"))
        })?;
        // En v1, `null` réintègre : rien n'y attend de décision.
        if quarantine.get("schema_version").and_then(serde_json::Value::as_u64) != Some(2) {
            return Ok(PendingTranscriptionRemovals::default());
        }
        let mut pending = PendingTranscriptionRemovals::default();
        for entry in quarantine
            .get("entries")
            .and_then(serde_json::Value::as_array)
            .into_iter()
            .flatten()
            .filter(|entry| entry.get("decision").is_none_or(serde_json::Value::is_null))
        {
            let detector = entry
                .get("proposal")
                .and_then(|proposal| proposal.get("detector"))
                .and_then(serde_json::Value::as_str)
                .unwrap_or("other");
            pending.total += 1;
            *pending.by_detector.entry(detector.to_owned()).or_default() += 1;
        }
        Ok(pending)
    }

    /// Crée une nouvelle révision approuvée sans modifier le transcript brut ni les révisions précédentes.
    ///
    /// Tant que des segments retirés automatiquement attendent une décision,
    /// la révision les laisserait de côté sans le dire : elle est refusée,
    /// sauf si l'appelant a fait confirmer qu'ils restent hors de la révision
    /// (`leave_pending_removals_out`).
    pub fn save_transcription_revision(
        &self,
        draft: &TranscriptionEditDraft,
        edits: Vec<TranscriptionSegmentEdit>,
        leave_pending_removals_out: bool,
    ) -> Result<TranscriptionRevisionOutcome, AppError> {
        let pending = self.pending_transcription_removals(draft)?;
        if pending.total > 0 && !leave_pending_removals_out {
            return Err(CoreError::Conflict(format!(
                "{} segment(s) retiré(s) automatiquement attendent une décision dans la \
                 quarantaine ({}) et ne figureraient pas dans la révision approuvée ; \
                 décide-les, ou confirme la validation sans eux",
                pending.total,
                pending.summary()
            ))
            .into());
        }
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
        let revision_sha256 = hex::encode(Sha256::digest(&bytes));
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
        self.save_transcription_revision(
            &input.draft,
            input.edits.clone(),
            input.leave_pending_removals_out,
        )
        .map(ApplicationResult::ok)
    }
}
