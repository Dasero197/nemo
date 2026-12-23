//! Inspection d'une ressource audio, liste des ressources et chemin de lecture.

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
        let inspection = self
            .audio_engine
            .inspect_with_progress(&source_path, progress)
            .map_err(|error| unreadable_audio_error(&material, error))?;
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
}

/// ffprobe qui refuse le fichier (en-tête tronqué, données aléatoires, aucun flux) :
/// le message nomme la ressource et la sortie, sans l'erreur brute de l'outil ni le
/// chemin interne du vault, qui restent dans le journal. Les autres erreurs (outil
/// absent, délai, arrêt) gardent leur message.
pub(super) fn unreadable_audio_error(material: &Material, error: CoreError) -> CoreError {
    let CoreError::External { component: "ffprobe", operation, message } = &error else {
        return error;
    };
    let rejected = match *operation {
        "parse_output" => true,
        "inspect" => message.contains(" a terminé avec le code "),
        _ => false,
    };
    if !rejected {
        return error;
    }
    tracing::warn!(material = %material.id, detail = %message, "audio illisible pour ffprobe");
    CoreError::Conflict(format!(
        "`{name}` n'est pas un audio lisible : ffprobe n'y trouve aucun flux audio exploitable ; \
         retire-le avec `nemo doc remove {material_ref} --yes`, puis réimporte un fichier valide \
         avec `nemo ingest add <fichier> --source <type>`",
        name = material.original_name,
        material_ref = material.id.short_ref(),
    ))
}
