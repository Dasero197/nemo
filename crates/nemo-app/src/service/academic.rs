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

    /// Cas d'usage typé d'archivage d'un cours.
    #[tracing::instrument(skip_all, fields(operation = "academic.archive_course"))]
    pub fn archive_course_use_case(
        &self,
        input: &crate::ArchiveCourseInput,
    ) -> Result<ApplicationResult<Course>, AppError> {
        self.archive_course(&input.course_reference).map(ApplicationResult::ok)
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
        let course = Course::new(year.id, name, slugify(name))?;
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
        course.rename(name, slugify(name))?;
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
        course.set_transcription_profile(profile)?;
        self.repository.update_course(&course)?;
        Ok(course)
    }

    /// Archive un cours sans supprimer son historique.
    pub fn archive_course(&self, reference: &str) -> Result<Course, AppError> {
        let mut course = self.resolve_course(reference)?;
        course.status = CourseStatus::Archived;
        course.updated_at = Utc::now();
        self.repository.update_course(&course)?;
        self.leave_archived_context(SelectedReference::Course(course.id))?;
        Ok(course)
    }
}
