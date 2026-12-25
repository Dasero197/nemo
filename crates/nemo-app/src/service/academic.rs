//! Gestion des années académiques et des cours.

use super::*;

impl NemoApp {
    /// Cas d'usage typé de création d'une année académique.
    #[tracing::instrument(skip_all, fields(operation = "academic.create_year"))]
    pub fn create_year_use_case(
        &self,
        input: &crate::CreateYearInput,
    ) -> Result<ApplicationResult<AcademicYear>, AppError> {
        self.create_year(&input.label, input.start_date, input.end_date, input.timezone.as_deref())
            .map(ApplicationResult::ok)
    }

    /// Cas d'usage typé d'activation d'une année académique.
    #[tracing::instrument(skip_all, fields(operation = "academic.use_year"))]
    pub fn use_year_use_case(
        &self,
        input: &crate::UseYearInput,
    ) -> Result<ApplicationResult<AcademicYear>, AppError> {
        self.use_year(&input.year_reference).map(ApplicationResult::ok)
    }

    /// Cas d'usage typé de consultation d'une année académique.
    #[tracing::instrument(skip_all, fields(operation = "academic.show_year"))]
    pub fn show_year_use_case(
        &self,
        input: &crate::ShowYearInput,
    ) -> Result<ApplicationResult<AcademicYear>, AppError> {
        self.show_year(&input.year_reference).map(ApplicationResult::ok)
    }

    /// Cas d'usage typé de renommage d'une année académique.
    #[tracing::instrument(skip_all, fields(operation = "academic.rename_year"))]
    pub fn rename_year_use_case(
        &self,
        input: &crate::RenameYearInput,
    ) -> Result<ApplicationResult<AcademicYear>, AppError> {
        self.rename_year(&input.year_reference, &input.label).map(ApplicationResult::ok)
    }

    /// Cas d'usage typé d'archivage d'une année académique.
    #[tracing::instrument(skip_all, fields(operation = "academic.archive_year"))]
    pub fn archive_year_use_case(
        &self,
        input: &crate::ArchiveYearInput,
    ) -> Result<ApplicationResult<AcademicYear>, AppError> {
        self.archive_year(&input.year_reference).map(ApplicationResult::ok)
    }

    /// Cas d'usage typé de création d'un cours.
    #[tracing::instrument(skip_all, fields(operation = "academic.create_course"))]
    pub fn create_course_use_case(
        &self,
        input: &crate::CreateCourseInput,
    ) -> Result<ApplicationResult<Course>, AppError> {
        self.create_course(&input.name, input.year_reference.as_deref()).map(ApplicationResult::ok)
    }

    /// Cas d'usage typé de résolution d'un cours sans charger ses statistiques.
    #[tracing::instrument(skip_all, fields(operation = "academic.show_course"))]
    pub fn show_course_use_case(
        &self,
        input: &crate::ShowCourseInput,
    ) -> Result<ApplicationResult<Course>, AppError> {
        self.show_course(&input.course_reference).map(ApplicationResult::ok)
    }

    /// Cas d'usage typé de résolution d'un cours explicite ou du contexte courant.
    #[tracing::instrument(skip_all, fields(operation = "academic.resolve_course_for_context"))]
    pub fn resolve_course_for_context_use_case(
        &self,
        input: &crate::ResolveCourseForContextInput,
    ) -> Result<ApplicationResult<Course>, AppError> {
        self.resolve_course_for_context(input.course_reference.as_deref())
            .map(ApplicationResult::ok)
    }

    /// Cas d'usage typé de consultation détaillée d'un cours.
    #[tracing::instrument(skip_all, fields(operation = "academic.show_course_details"))]
    pub fn show_course_details_use_case(
        &self,
        input: &crate::ShowCourseDetailsInput,
    ) -> Result<ApplicationResult<CourseDetails>, AppError> {
        self.show_course_details(&input.course_reference).map(ApplicationResult::ok)
    }

    /// Cas d'usage typé de renommage d'un cours.
    #[tracing::instrument(skip_all, fields(operation = "academic.rename_course"))]
    pub fn rename_course_use_case(
        &self,
        input: &crate::RenameCourseInput,
    ) -> Result<ApplicationResult<Course>, AppError> {
        self.rename_course(&input.course_reference, &input.name).map(ApplicationResult::ok)
    }

    /// Cas d'usage typé de configuration du profil de transcription d'un cours.
    #[tracing::instrument(
        skip_all,
        fields(operation = "academic.set_course_transcription_profile")
    )]
    pub fn set_course_transcription_profile_use_case(
        &self,
        input: &crate::SetCourseTranscriptionProfileInput,
    ) -> Result<ApplicationResult<Course>, AppError> {
        self.set_course_transcription_profile(&input.course_reference, input.profile.clone())
            .map(ApplicationResult::ok)
    }

    /// Cas d'usage typé de fin d'un cours.
    #[tracing::instrument(skip_all, fields(operation = "academic.end_course"))]
    pub fn end_course_use_case(
        &self,
        input: &crate::EndCourseInput,
    ) -> Result<ApplicationResult<Course>, AppError> {
        self.end_course(&input.course_reference).map(ApplicationResult::ok)
    }

    /// Cas d'usage typé de réouverture d'un cours terminé.
    #[tracing::instrument(skip_all, fields(operation = "academic.reopen_course"))]
    pub fn reopen_course_use_case(
        &self,
        input: &crate::ReopenCourseInput,
    ) -> Result<ApplicationResult<Course>, AppError> {
        self.reopen_course(&input.course_reference).map(ApplicationResult::ok)
    }

    /// Cas d'usage typé d'archivage d'un cours.
    #[tracing::instrument(skip_all, fields(operation = "academic.archive_course"))]
    pub fn archive_course_use_case(
        &self,
        input: &crate::ArchiveCourseInput,
    ) -> Result<ApplicationResult<crate::CourseArchiveOutcome>, AppError> {
        self.archive_course_with(&input.course_reference, input.active_jobs)
            .map(ApplicationResult::ok)
    }

    /// Crée une année académique sans l'activer implicitement.
    pub fn create_year(
        &self,
        label: &str,
        start_date: Option<NaiveDate>,
        end_date: Option<NaiveDate>,
        timezone: Option<&str>,
    ) -> Result<AcademicYear, AppError> {
        let timezone = timezone.unwrap_or(&self.vault.config().timezone);
        Vault::validate_timezone(timezone)?;
        let year = AcademicYear::new(label, start_date, end_date, timezone)?;
        self.repository.create_year(&year)?;
        Ok(year)
    }

    /// Liste les années.
    pub fn list_years(&self) -> Result<Vec<AcademicYear>, AppError> {
        Ok(self.repository.list_years()?)
    }

    /// Cas d'usage typé de consultation des années académiques.
    #[tracing::instrument(skip_all, fields(operation = "academic.list_years"))]
    pub fn list_years_use_case(
        &self,
        _input: &crate::ListYearsInput,
    ) -> Result<ApplicationResult<Vec<AcademicYear>>, AppError> {
        self.list_years().map(ApplicationResult::ok)
    }

    /// Résout une année par libellé ou référence UUID (complète ou préfixe unique).
    pub fn show_year(&self, reference: &str) -> Result<AcademicYear, AppError> {
        self.resolve_year(reference)
    }

    /// Active une année explicitement.
    pub fn use_year(&self, reference: &str) -> Result<AcademicYear, AppError> {
        let year = self.resolve_year(reference)?;
        self.repository.set_active_year(year.id)?;
        self.repository.get_year(year.id)?.ok_or_else(|| {
            CoreError::NotFound { entity: "année académique", reference: reference.to_owned() }
                .into()
        })
    }

    /// Renomme une année académique sans modifier ses dates, son timezone ou son identifiant.
    pub fn rename_year(&self, reference: &str, label: &str) -> Result<AcademicYear, AppError> {
        let mut year = self.resolve_year(reference)?;
        year.rename(label)?;
        self.repository.update_year(&year)?;
        Ok(year)
    }

    /// Archive une année en la retirant de la sélection active.
    /// Les cours, séances, documents et autres ressources associés restent conservés.
    pub fn archive_year(&self, reference: &str) -> Result<AcademicYear, AppError> {
        let mut year = self.resolve_year(reference)?;
        year.is_active = false;
        self.repository.update_year(&year)?;
        let context = self.repository.current_context()?;
        if context.academic_year_id == Some(year.id) {
            self.repository.clear_current_context()?;
        }
        Ok(year)
    }

    /// Crée un cours dans l'année ciblée ou l'année active.
    pub fn create_course(
        &self,
        name: &str,
        year_reference: Option<&str>,
    ) -> Result<Course, AppError> {
        let year = match year_reference {
            Some(reference) => self.resolve_year(reference)?,
            None => self.repository.active_year()?.ok_or_else(|| CoreError::NotFound {
                entity: "année académique active",
                reference: "aucune année active ; exécute `nemo year use <ref>`".to_owned(),
            })?,
        };
        let mut course = Course::new(year.id, name, "cours")?;
        self.ensure_course_name_free(&course)?;
        course.slug = self.unique_course_slug(&course)?;
        self.repository.create_course(&course)?;
        Ok(course)
    }

    /// Liste les cours, éventuellement filtrés par année.
    pub fn list_courses(&self, year_reference: Option<&str>) -> Result<Vec<Course>, AppError> {
        let year_id =
            year_reference.map(|value| self.resolve_year(value).map(|year| year.id)).transpose()?;
        Ok(self.repository.list_courses(year_id)?)
    }

    /// Cas d'usage typé utilisé par les adaptateurs CLI et les futures interfaces graphiques.
    #[tracing::instrument(skip_all, fields(operation = "academic.list_courses"))]
    pub fn list_courses_use_case(
        &self,
        input: &crate::ListCoursesInput,
    ) -> Result<ApplicationResult<Vec<Course>>, AppError> {
        self.list_courses(input.year_reference.as_deref()).map(ApplicationResult::ok)
    }

    /// Résout un cours sans ambiguïté.
    pub fn show_course(&self, reference: &str) -> Result<Course, AppError> {
        self.resolve_course(reference)
    }

    /// Retourne les données réelles d'un cours et le nombre de ses séances actives.
    pub fn show_course_details(&self, reference: &str) -> Result<CourseDetails, AppError> {
        let course = self.resolve_course(reference)?;
        let active_session_count = self
            .repository
            .list_sessions(Some(course.id))?
            .into_iter()
            .filter(|session| session.status != SessionStatus::Archived)
            .count();
        Ok(CourseDetails { course, active_session_count })
    }

    /// Renomme un cours sans changer son UUID.
    pub fn rename_course(&self, reference: &str, name: &str) -> Result<Course, AppError> {
        let mut course = self.resolve_course(reference)?;
        ensure_course_accepts_operations(&course)?;
        course.rename(name, "cours")?;
        self.ensure_course_name_free(&course)?;
        course.slug = self.unique_course_slug(&course)?;
        self.repository.update_course(&course)?;
        Ok(course)
    }

    /// Remplace le profil ASR persistant du cours ciblé.
    pub fn set_course_transcription_profile(
        &self,
        reference: &str,
        profile: nemo_domain::CourseTranscriptionProfile,
    ) -> Result<Course, AppError> {
        let mut course = self.resolve_course(reference)?;
        ensure_course_accepts_operations(&course)?;
        course.set_transcription_profile(profile)?;
        self.repository.update_course(&course)?;
        Ok(course)
    }

    /// Archive un cours (en cours ou terminé) sans supprimer son historique ; il
    /// devient en lecture seule, quiz exceptés. Les traitements actifs refusent
    /// l'archivage, sauf à les annuler ou les interrompre. Archiver un cours déjà
    /// archivé ne change rien ; `course reopen` ou `course end` le désarchivent.
    pub fn archive_course(&self, reference: &str) -> Result<Course, AppError> {
        Ok(self.archive_course_with(reference, crate::ActiveJobsOnArchive::Refuse)?.course)
    }

    /// Archive un cours en appliquant le sort choisi à ses traitements actifs.
    pub fn archive_course_with(
        &self,
        reference: &str,
        active_jobs: crate::ActiveJobsOnArchive,
    ) -> Result<crate::CourseArchiveOutcome, AppError> {
        let mut course = self.resolve_course(reference)?;
        let mut cancelled_jobs = Vec::new();
        let mut interrupted_jobs = Vec::new();
        if course.status != CourseStatus::Archived {
            let previous = course.clone();
            if active_jobs == crate::ActiveJobsOnArchive::Refuse {
                ensure_no_active_jobs(&course, &self.active_course_jobs(course.id)?)?;
            }
            // Le cours est archivé avant de solder ses traitements : la création
            // d'un traitement relit l'état du cours dans sa transaction, donc plus
            // aucun ne peut apparaître ensuite, et la liste relue est complète.
            course.archive()?;
            self.repository.update_course(&course)?;
            let jobs = self.active_course_jobs(course.id)?;
            if active_jobs == crate::ActiveJobsOnArchive::Refuse && !jobs.is_empty() {
                // Un traitement créé entre la vérification et l'archivage : on revient.
                self.repository.update_course(&previous)?;
                ensure_no_active_jobs(&previous, &jobs)?;
            }
            for job in jobs {
                let reference = job.id.to_string();
                if active_jobs == crate::ActiveJobsOnArchive::Interrupt
                    && job.state == JobState::Running
                {
                    let failure = ProcessingFailure::new(
                        "course_archived",
                        "cours archivé ; relance ce traitement après désarchivage",
                    )?;
                    self.interrupt_processing_job(&reference, Some(failure))?;
                    interrupted_jobs.push(job.id.short_ref());
                } else {
                    // Annulation demandée, ou job en attente sans tentative à interrompre.
                    self.cancel_processing_job(&reference)?;
                    cancelled_jobs.push(job.id.short_ref());
                }
            }
        }
        self.leave_archived_context(SelectedReference::Course(course.id))?;
        Ok(crate::CourseArchiveOutcome { course, cancelled_jobs, interrupted_jobs })
    }

    /// Traitements en attente ou en cours visant une séance ou une ressource du cours.
    fn active_course_jobs(&self, course_id: CourseId) -> Result<Vec<ProcessingJob>, AppError> {
        Ok(self.repository.list_active_processing_jobs_for_course(course_id)?)
    }

    /// Termine un cours : sa liste de sources est figée, les traitements restent possibles.
    /// Sans effet sur un cours déjà terminé.
    pub fn end_course(&self, reference: &str) -> Result<Course, AppError> {
        let mut course = self.resolve_course(reference)?;
        if course.status == CourseStatus::Ended {
            return Ok(course);
        }
        course.end()?;
        self.repository.update_course(&course)?;
        Ok(course)
    }

    /// Remet un cours terminé en cours pour accepter de nouvelles sources.
    pub fn reopen_course(&self, reference: &str) -> Result<Course, AppError> {
        let mut course = self.resolve_course(reference)?;
        if course.status == CourseStatus::Active {
            return Ok(course);
        }
        course.reopen()?;
        self.repository.update_course(&course)?;
        Ok(course)
    }

    /// Cours propriétaire d'une ressource.
    pub(super) fn course_of(&self, course_id: CourseId) -> Result<Course, AppError> {
        Ok(self.repository.get_course(course_id)?.ok_or_else(|| CoreError::NotFound {
            entity: "cours",
            reference: course_id.to_string(),
        })?)
    }

    /// Refuse un traitement sur un cours archivé (lecture seule).
    pub(super) fn ensure_operations_allowed(&self, course_id: CourseId) -> Result<(), AppError> {
        ensure_course_accepts_operations(&self.course_of(course_id)?)
    }

    /// Refuse un traitement visant une séance ou une ressource d'un cours archivé.
    pub(super) fn ensure_operations_allowed_on(
        &self,
        target: ProcessingTarget,
    ) -> Result<(), AppError> {
        let course_id = match target {
            ProcessingTarget::Session(id) => {
                self.repository.get_session(id)?.map(|session| session.course_id)
            }
            ProcessingTarget::Material(id) => {
                self.repository.get_material(id)?.map(|material| material.course_id)
            }
        };
        // Une cible introuvable est signalée par l'opération elle-même.
        course_id.map_or(Ok(()), |course_id| self.ensure_operations_allowed(course_id))
    }
}

/// Refuse l'archivage d'un cours qui a encore des traitements actifs.
fn ensure_no_active_jobs(course: &Course, jobs: &[ProcessingJob]) -> Result<(), AppError> {
    if jobs.is_empty() {
        return Ok(());
    }
    let listed = jobs
        .iter()
        .map(|job| {
            format!("{} ({}, {})", job.id.short_ref(), job.job_type.as_str(), job.state.as_str())
        })
        .collect::<Vec<_>>()
        .join(", ");
    Err(CoreError::Conflict(format!(
        "le cours `{}` a des traitements actifs : {listed} ; archive avec `--jobs cancel` pour les annuler ou `--jobs interrupt` pour les interrompre (une transcription interrompue se refait après désarchivage avec `nemo transcribe <ressource> --recompute`)",
        course.name
    ))
    .into())
}
