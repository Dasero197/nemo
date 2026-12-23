//! Gestion des séances et du contexte de travail actif.

use super::*;

impl NemoApp {
    /// Cas d'usage typé de création d'une séance dans le contexte explicite ou actif.
    #[tracing::instrument(skip_all, fields(operation = "session.create_session"))]
    pub fn create_session_use_case(
        &self,
        input: &crate::CreateSessionInput,
    ) -> Result<ApplicationResult<Session>, AppError> {
        let (session, warnings) = self.create_session_in_context_reporting(
            input.course_reference.as_deref(),
            input.date,
            input.title.clone(),
        )?;
        Ok(warnings
            .into_iter()
            .fold(ApplicationResult::ok(session), |result, warning| result.with_warning(warning)))
    }

    /// Cas d'usage typé de renommage d'une séance.
    #[tracing::instrument(skip_all, fields(operation = "session.rename_session"))]
    pub fn rename_session_use_case(
        &self,
        input: &crate::RenameSessionInput,
    ) -> Result<ApplicationResult<Session>, AppError> {
        self.rename_session(&input.session_reference, &input.title).map(ApplicationResult::ok)
    }

    /// Cas d'usage typé d'archivage d'une séance.
    #[tracing::instrument(skip_all, fields(operation = "session.archive_session"))]
    pub fn archive_session_use_case(
        &self,
        input: &crate::ArchiveSessionInput,
    ) -> Result<ApplicationResult<Session>, AppError> {
        self.archive_session(&input.session_reference).map(ApplicationResult::ok)
    }

    /// Cas d'usage typé de désarchivage d'une séance.
    #[tracing::instrument(skip_all, fields(operation = "session.unarchive_session"))]
    pub fn unarchive_session_use_case(
        &self,
        input: &crate::UnarchiveSessionInput,
    ) -> Result<ApplicationResult<Session>, AppError> {
        self.unarchive_session(&input.session_reference).map(ApplicationResult::ok)
    }

    /// Cas d'usage typé de sélection d'un cours ou d'une séance.
    #[tracing::instrument(skip_all, fields(operation = "session.use_reference"))]
    pub fn use_reference_use_case(
        &self,
        input: &crate::UseReferenceInput,
    ) -> Result<ApplicationResult<SelectedReference>, AppError> {
        self.use_reference(&input.reference).map(ApplicationResult::ok)
    }

    /// Cas d'usage typé de sélection groupée de l'année, du cours et de la séance.
    #[tracing::instrument(skip_all, fields(operation = "session.set_context"))]
    pub fn set_context_use_case(
        &self,
        input: &crate::SetContextInput,
    ) -> Result<ApplicationResult<CurrentContext>, AppError> {
        self.set_context(
            input.year_reference.as_deref(),
            input.course_reference.as_deref(),
            input.session_reference.as_deref(),
        )
        .map(ApplicationResult::ok)
    }

    /// Cas d'usage typé de lecture du contexte courant.
    #[tracing::instrument(skip_all, fields(operation = "session.current_context"))]
    pub fn current_context_use_case(
        &self,
        _input: &crate::CurrentContextInput,
    ) -> Result<ApplicationResult<CurrentContext>, AppError> {
        self.current_context().map(ApplicationResult::ok)
    }

    /// Cas d'usage typé d'effacement du contexte courant.
    #[tracing::instrument(skip_all, fields(operation = "session.clear_current_context"))]
    pub fn clear_current_context_use_case(
        &self,
        _input: &crate::ClearCurrentContextInput,
    ) -> Result<ApplicationResult<()>, AppError> {
        self.clear_current_context().map(ApplicationResult::ok)
    }

    /// Cas d'usage typé du résumé quotidien.
    #[tracing::instrument(skip_all, fields(operation = "session.today"))]
    pub fn today_use_case(
        &self,
        _input: &crate::TodayInput,
    ) -> Result<ApplicationResult<TodaySummary>, AppError> {
        self.today().map(ApplicationResult::ok)
    }

    /// Crée une séance dans le cours explicitement référencé.
    pub fn create_session(
        &self,
        course_reference: &str,
        date: Option<NaiveDate>,
        title: Option<String>,
    ) -> Result<Session, AppError> {
        let course = self.resolve_course(course_reference)?;
        ensure_course_accepts_sessions(&course)?;
        self.create_session_for(&course, date, title).map(|(session, _warnings)| session)
    }

    /// Crée la séance d'un cours. Sans date, la séance prend la date du jour dans le
    /// fuseau de l'année du cours ; « today » garde celui du vault.
    fn create_session_for(
        &self,
        course: &Course,
        date: Option<NaiveDate>,
        title: Option<String>,
    ) -> Result<(Session, Vec<String>), AppError> {
        let year = self.repository.get_year(course.academic_year_id)?;
        let date = match (date, &year) {
            (Some(date), _) => date,
            (None, Some(year)) => self.vault.local_date_in(&year.timezone),
            (None, None) => self.vault.local_date(),
        };
        let session = Session::new(course.id, date, title)?;
        // La date et le titre restent permis (rattrapage, séance préparée d'avance), mais
        // une date hors de l'année ou une séance identique sont signalées, pas passées sous silence.
        let mut warnings = Vec::new();
        if let Some(year) = &year {
            let before_start = year.start_date.is_some_and(|start| date < start);
            let after_end = year.end_date.is_some_and(|end| date > end);
            if before_start || after_end {
                let bounds = match (year.start_date, year.end_date) {
                    (Some(start), Some(end)) => format!("du {start} au {end}"),
                    (Some(start), None) => format!("à partir du {start}"),
                    (None, Some(end)) => format!("jusqu'au {end}"),
                    (None, None) => String::new(),
                };
                warnings.push(format!(
                    "la date {date} sort de l'année « {} » ({bounds}) ; la séance est créée \
                     quand même. Si la date est une erreur, archive-la avec \
                     `nemo session archive <séance>` et recrée-la avec `--date`.",
                    year.label
                ));
            }
        }
        let duplicate = self.repository.list_sessions(Some(course.id))?.into_iter().any(|other| {
            other.session_date == date && nemo_search::same_term(&other.title, &session.title)
        });
        if duplicate {
            warnings.push(format!(
                "une séance « {} » du {date} existe déjà dans ce cours ; elles ne se distinguent \
                 que par leur référence courte. Renomme l'une avec \
                 `nemo session rename <séance> <titre>`.",
                session.title
            ));
        }
        self.repository.create_session(&session)?;
        Ok((session, warnings))
    }

    /// Crée une séance dans le cours explicite ou le cours courant.
    /// Si aucun cours n'est actif, une seule option dans l'année active peut être inférée.
    pub fn create_session_in_context(
        &self,
        course_reference: Option<&str>,
        date: Option<NaiveDate>,
        title: Option<String>,
    ) -> Result<Session, AppError> {
        self.create_session_in_context_reporting(course_reference, date, title)
            .map(|(session, _warnings)| session)
    }

    /// Comme [`Self::create_session_in_context`], et rend aussi les avertissements : date
    /// hors de l'année du cours, séance identique déjà présente.
    pub fn create_session_in_context_reporting(
        &self,
        course_reference: Option<&str>,
        date: Option<NaiveDate>,
        title: Option<String>,
    ) -> Result<(Session, Vec<String>), AppError> {
        if let Some(reference) = course_reference {
            let course = self.resolve_course(reference)?;
            ensure_course_accepts_sessions(&course)?;
            return self.create_session_for(&course, date, title);
        }
        let context = self.repository.current_context()?;
        if let Some(course_id) = context.course_id {
            self.note_context_used()?;
            let course = self.repository.get_course(course_id)?.ok_or_else(|| {
                CoreError::NotFound { entity: "cours courant", reference: course_id.to_string() }
            })?;
            ensure_course_accepts_sessions(&course)?;
            self.create_session_for(&course, date, title)
        } else {
            let courses = self
                .repository
                .list_courses(context.academic_year_id)?
                .into_iter()
                // Une nouvelle séance ne peut naître que dans un cours en cours.
                .filter(|course| course.status.accepts_source_changes())
                .collect::<Vec<_>>();
            match courses.as_slice() {
                [course] => self.create_session_for(course, date, title),
                [] => Err(CoreError::NotFound {
                    entity: "cours courant",
                    reference: "utilise `nemo context use <cours>` ou passe --course".to_owned(),
                }
                .into()),
                _ => Err(CoreError::AmbiguousReference {
                    reference: nemo_core::CURRENT_COURSE_REFERENCE.to_owned(),
                    matches: courses
                        .iter()
                        .map(|course| format!("{} ({})", course.name, course.id.short_ref()))
                        .collect(),
                }
                .into()),
            }
        }
    }

    /// Résout une séance explicite ou le contexte courant sans modifier ce contexte.
    /// À défaut de séance active, une séance unique dans le cours/année/vault peut être inférée.
    /// Cas d'usage typé de résolution d'une séance explicite ou du contexte courant.
    #[tracing::instrument(skip_all, fields(operation = "session.resolve_session_for_context"))]
    pub fn resolve_session_for_context_use_case(
        &self,
        input: &crate::ResolveSessionForContextInput,
    ) -> Result<ApplicationResult<Session>, AppError> {
        self.resolve_session_for_context(input.session_reference.as_deref())
            .map(ApplicationResult::ok)
    }

    pub fn resolve_session_for_context(
        &self,
        reference: Option<&str>,
    ) -> Result<Session, AppError> {
        if let Some(reference) = reference {
            return self.resolve_session(reference);
        }
        let context = self.repository.current_context()?;
        if let Some(session_id) = context.session_id {
            self.note_context_used()?;
            return self.repository.get_session(session_id)?.ok_or_else(|| {
                CoreError::NotFound {
                    entity: "séance courante", reference: session_id.to_string()
                }
                .into()
            });
        }

        let scope = if context.course_id.is_some() {
            "seule séance du cours courant"
        } else if context.academic_year_id.is_some() {
            "seule séance de l'année courante"
        } else {
            "seule séance du vault"
        };
        // Hors cours courant explicite, les séances d'un cours archivé ne servent
        // pas de cible implicite : ses traitements sont refusés.
        let sessions = if let Some(course_id) = context.course_id {
            self.repository.list_sessions(Some(course_id))?
        } else {
            let mut matches = Vec::new();
            for course in self.repository.list_courses(context.academic_year_id)? {
                if course.status.accepts_operations() {
                    matches.extend(self.repository.list_sessions(Some(course.id))?);
                }
            }
            matches
        };
        let sessions = sessions
            .into_iter()
            .filter(|session| session.status != SessionStatus::Archived)
            .collect::<Vec<_>>();
        if sessions.len() == 1 {
            let session = sessions.into_iter().next().ok_or_else(|| {
                CoreError::Persistence("la séance unique du contexte a disparu".to_owned())
            })?;
            self.note_context_deduced(SelectedReference::Session(session.id), scope)?;
            return Ok(session);
        }
        match sessions.len() {
            0 => Err(CoreError::NotFound {
                entity: "séance cible",
                reference: "aucune séance dans le contexte courant ; utilise `nemo context use <séance>` ou passe une référence".to_owned(),
            }.into()),
            _ => Err(CoreError::AmbiguousReference {
                reference: nemo_core::CURRENT_SESSION_REFERENCE.to_owned(),
                matches: sessions.into_iter().map(|session| format!("{} ({})", session.title, session.id.short_ref())).collect(),
            }.into()),
        }
    }

    /// Efface le contexte actif ; l'historique des dernières sélections reste consultable.
    pub fn clear_current_context(&self) -> Result<(), AppError> {
        self.repository.clear_current_context()?;
        Ok(())
    }

    /// Liste les séances, en utilisant le cours courant si aucun filtre n'est donné.
    pub fn list_sessions(&self, course_reference: Option<&str>) -> Result<Vec<Session>, AppError> {
        let course_id = match course_reference {
            Some(reference) => Some(self.resolve_course(reference)?.id),
            None => {
                let course_id = self.repository.current_context()?.course_id;
                if course_id.is_some() {
                    self.note_context_used()?;
                }
                course_id
            }
        };
        Ok(self.repository.list_sessions(course_id)?)
    }

    /// Cas d'usage typé ; la sémantique du contexte actif reste celle de l'API historique.
    #[tracing::instrument(skip_all, fields(operation = "session.list_sessions"))]
    pub fn list_sessions_use_case(
        &self,
        input: &crate::ListSessionsInput,
    ) -> Result<ApplicationResult<Vec<Session>>, AppError> {
        self.list_sessions(input.course_reference.as_deref()).map(ApplicationResult::ok)
    }

    /// Résout une séance sans ambiguïté.
    pub fn show_session(&self, reference: &str) -> Result<Session, AppError> {
        self.resolve_session(reference)
    }

    /// Cas d'usage typé de consultation d'une séance.
    #[tracing::instrument(skip_all, fields(operation = "session.show_session"))]
    pub fn show_session_use_case(
        &self,
        input: &crate::ShowSessionInput,
    ) -> Result<ApplicationResult<Session>, AppError> {
        self.show_session(&input.session_reference).map(ApplicationResult::ok)
    }

    /// Renomme une séance sans changer son UUID.
    pub fn rename_session(&self, reference: &str, title: &str) -> Result<Session, AppError> {
        let mut session = self.resolve_session(reference)?;
        self.ensure_operations_allowed(session.course_id)?;
        session.rename(title)?;
        self.repository.update_session(&session)?;
        Ok(session)
    }

    /// Archive une séance sans supprimer ses ressources.
    pub fn archive_session(&self, reference: &str) -> Result<Session, AppError> {
        let mut session = self.resolve_session(reference)?;
        ensure_course_accepts_sessions(&self.course_of(session.course_id)?)?;
        session.archive();
        self.repository.update_session(&session)?;
        self.leave_archived_context(SelectedReference::Session(session.id))?;
        Ok(session)
    }

    /// Désarchive une séance : elle redevient utilisable avec ses ressources.
    /// Comme une création de séance, ce n'est possible que dans un cours en cours.
    pub fn unarchive_session(&self, reference: &str) -> Result<Session, AppError> {
        let mut session = self.resolve_session(reference)?;
        if session.status != SessionStatus::Archived {
            return Ok(session);
        }
        ensure_course_accepts_sessions(&self.course_of(session.course_id)?)?;
        let has_sources = !self.repository.list_session_materials(session.id)?.is_empty();
        session.unarchive(has_sources);
        self.repository.update_session(&session)?;
        Ok(session)
    }

    /// Sélectionne un cours ou une séance : ID, préfixe, nom unique, `last` ou `@N`.
    pub fn use_reference(&self, reference: &str) -> Result<SelectedReference, AppError> {
        let selected = self.resolve_selected_reference(reference)?;
        match selected {
            SelectedReference::Course(id) => self.repository.set_current_course(id)?,
            SelectedReference::Session(id) => self.repository.set_current_session(id)?,
        }
        self.repository.record_selection(selected)?;
        Ok(selected)
    }

    /// Sélectionne l'année, le cours et la séance en une seule opération.
    ///
    /// Les trois références sont d'abord résolues et leur cohérence vérifiée (un cours
    /// de l'année demandée, une séance du cours demandé, `--course` désigne bien un
    /// cours et `--session` une séance) : une référence en échec ne laisse donc rien
    /// de modifié. Le contexte n'est écrit qu'ensuite, une seule fois, au niveau le
    /// plus fin demandé.
    pub fn set_context(
        &self,
        year_reference: Option<&str>,
        course_reference: Option<&str>,
        session_reference: Option<&str>,
    ) -> Result<CurrentContext, AppError> {
        let year = year_reference.map(|reference| self.resolve_year(reference)).transpose()?;
        let course = course_reference
            .map(|reference| -> Result<Course, AppError> {
                match self.resolve_selected_reference(reference)? {
                    SelectedReference::Course(id) => self.course_of(id),
                    SelectedReference::Session(_) => Err(CoreError::Conflict(format!(
                        "`{}` désigne une séance et non un cours : passe-la avec `--session`, \
                     ou liste les cours avec `nemo course list`",
                        reference.trim()
                    ))
                    .into()),
                }
            })
            .transpose()?;
        let session = session_reference
            .map(|reference| -> Result<Session, AppError> {
                match self.resolve_selected_reference(reference)? {
                    SelectedReference::Session(id) => {
                        self.repository.get_session(id)?.ok_or_else(|| {
                            CoreError::NotFound { entity: "séance", reference: id.to_string() }
                                .into()
                        })
                    }
                    SelectedReference::Course(_) => Err(CoreError::Conflict(format!(
                        "`{}` désigne un cours et non une séance : passe-le avec `--course`, \
                     ou liste les séances avec `nemo session list`",
                        reference.trim()
                    ))
                    .into()),
                }
            })
            .transpose()?;
        let session_course = match &session {
            Some(session) => Some(self.course_of(session.course_id)?),
            None => None,
        };
        if let (Some(course), Some(session), Some(owner)) = (&course, &session, &session_course)
            && owner.id != course.id
        {
            return Err(CoreError::Conflict(format!(
                "la séance `{}` appartient au cours `{}` et non au cours `{}` : \
                 retire `--course` ou choisis une séance de ce cours avec `nemo session list`",
                session.title, owner.name, course.name
            ))
            .into());
        }
        if let Some(year) = &year {
            for owner in course.iter().chain(session_course.iter()) {
                if owner.academic_year_id != year.id {
                    return Err(CoreError::Conflict(format!(
                        "le cours `{}` n'appartient pas à l'année `{}` : \
                         retire `--year` ou liste ses cours avec `nemo course list --year <année>`",
                        owner.name, year.label
                    ))
                    .into());
                }
            }
        }
        // Écriture : un seul changement de contexte, au niveau le plus fin.
        if let Some(session) = &session {
            self.repository.set_current_session(session.id)?;
        } else if let Some(course) = &course {
            self.repository.set_current_course(course.id)?;
        } else if let Some(year) = &year {
            self.repository.set_active_year(year.id)?;
        }
        if let Some(course) = &course {
            self.repository.record_selection(SelectedReference::Course(course.id))?;
        }
        if let Some(session) = &session {
            self.repository.record_selection(SelectedReference::Session(session.id))?;
        }
        Ok(self.repository.current_context()?)
    }

    /// Contexte courant persisté.
    pub fn current_context(&self) -> Result<CurrentContext, AppError> {
        Ok(self.repository.current_context()?)
    }

    /// Résumé de la journée construit localement.
    pub fn today(&self) -> Result<TodaySummary, AppError> {
        let context = self.repository.current_context()?;
        let active_year = self.repository.active_year()?;
        let current_course =
            context.course_id.map(|id| self.repository.get_course(id)).transpose()?.flatten();
        let current_session =
            context.session_id.map(|id| self.repository.get_session(id)).transpose()?.flatten();
        let today = self.vault.local_date();
        // « Récentes » : les dernières séances déjà tenues (datées d'aujourd'hui ou avant),
        // jamais une séance archivée ni une séance préparée pour plus tard.
        let recent_sessions = self.repository.list_sessions(None)?;
        let recent_sessions = recent_sessions
            .into_iter()
            .filter(|session| {
                session.session_date <= today && session.status != SessionStatus::Archived
            })
            .take(5)
            .collect::<Vec<_>>();
        let active_year_id = active_year.as_ref().map(|year| year.id);
        let current_course_slug = current_course.as_ref().map(|course| course.slug.clone());
        Ok(TodaySummary {
            date: today,
            active_year: active_year.map(|year| year.label),
            active_year_id,
            current_context: context,
            current_course: current_course.map(|course| course.name),
            current_course_slug,
            current_session: current_session.map(|session| session.title),
            recent_sessions,
        })
    }
}
