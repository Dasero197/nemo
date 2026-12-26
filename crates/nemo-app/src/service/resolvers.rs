//! Résolution des références métier et du contexte.

use super::*;
use nemo_search::same_term;

impl NemoApp {
    pub(super) fn resolve_year(&self, reference: &str) -> Result<AcademicYear, AppError> {
        let query = reference.trim();
        let mut matches = self
            .repository
            .list_years()?
            .into_iter()
            .filter(|year| same_term(&year.label, query) || id_matches(&year.id.to_string(), query))
            .collect::<Vec<_>>();
        // Un libellé exactement celui demandé l'emporte sur ceux qui n'en diffèrent que
        // par la casse ou les accents.
        prefer_closest_name(&mut matches, query, |year| vec![year.label.as_str()]);
        match matches.len() {
            0 => Err(CoreError::NotFound {
                entity: "année académique",
                reference: query.to_owned(),
            }
            .into()),
            1 => take_one(matches, query, "année académique").map_err(Into::into),
            _ => Err(CoreError::AmbiguousReference {
                reference: query.to_owned(),
                matches: matches
                    .into_iter()
                    .map(|year| format!("{} ({})", year.label, year.id.short_ref()))
                    .collect(),
            }
            .into()),
        }
    }

    pub(super) fn resolve_course_for_context(
        &self,
        reference: Option<&str>,
    ) -> Result<Course, AppError> {
        if let Some(reference) = reference {
            return self.resolve_course(reference);
        }
        let context = self.repository.current_context()?;
        if let Some(course_id) = context.course_id {
            self.note_context_used()?;
            return self.repository.get_course(course_id)?.ok_or_else(|| {
                CoreError::NotFound { entity: "cours courant", reference: course_id.to_string() }
                    .into()
            });
        }
        let year_id = match context.academic_year_id {
            Some(id) => Some(id),
            None => self.repository.active_year()?.map(|year| year.id),
        };
        // Les cours archivés ne comptent que si l'année n'a qu'eux : la lecture et
        // les quiz y restent possibles, les écritures sont refusées ensuite.
        let (open, archived): (Vec<_>, Vec<_>) = self
            .repository
            .list_courses(year_id)?
            .into_iter()
            .partition(|course| course.status.accepts_operations());
        let only_archived = open.is_empty();
        let courses = if only_archived { archived } else { open };
        match courses.len() {
            0 => Err(CoreError::NotFound {
                entity: "cours courant",
                reference: "sélectionne un cours avec `nemo context use <cours>` ou indique une référence de cours explicite"
                    .to_owned(),
            }
            .into()),
            1 => {
                let course = take_one(courses, "cours courant", "cours")?;
                self.note_context_deduced(
                    SelectedReference::Course(course.id),
                    if only_archived {
                        "seul cours de l'année, archivé"
                    } else {
                        "seul cours non archivé de l'année"
                    },
                )?;
                Ok(course)
            }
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

    pub(super) fn ensure_topic_terms_unique(
        &self,
        candidate: &Topic,
        ignored_ids: &[nemo_domain::TopicId],
    ) -> Result<(), AppError> {
        for existing in self.repository.list_topics(candidate.course_id)? {
            if ignored_ids.contains(&existing.id) {
                continue;
            }
            if let Some(collision) = candidate.term_collision(&existing) {
                return Err(CoreError::Conflict(format!(
                    "{collision} ; choisis un autre nom ou un autre alias (`nemo topics list` montre les notions)"
                ))
                .into());
            }
        }
        Ok(())
    }

    pub(super) fn resolve_question_for_course(
        &self,
        course_id: nemo_domain::CourseId,
        reference: &str,
    ) -> Result<QuizQuestion, AppError> {
        let query = reference.trim();
        if let Ok(id) = QuestionId::from_str(query)
            && let Some(question) = self.repository.get_question(id)?
            && question.course_id == course_id
        {
            return Ok(question);
        }
        let matches = self
            .all_course_questions(course_id, None)?
            .into_iter()
            .filter(|question| id_matches(&question.id.to_string(), query))
            .collect::<Vec<_>>();
        match matches.len() {
            0 => {
                Err(CoreError::NotFound { entity: "question", reference: query.to_owned() }.into())
            }
            1 => take_one(matches, query, "question").map_err(Into::into),
            _ => Err(CoreError::AmbiguousReference {
                reference: query.to_owned(),
                matches: matches
                    .into_iter()
                    .map(|question| {
                        format!("{} ({})", question.question_type, question.id.short_ref())
                    })
                    .collect(),
            }
            .into()),
        }
    }

    pub(super) fn resolve_topic_suggestion(
        &self,
        reference: &str,
    ) -> Result<TopicSuggestion, AppError> {
        let query = reference.trim();
        let matches = self
            .repository
            .list_topic_suggestions(None, None)?
            .into_iter()
            .filter(|suggestion| id_matches(&suggestion.id.to_string(), query))
            .collect::<Vec<_>>();
        match matches.len() {
            0 => {
                Err(CoreError::NotFound { entity: "suggestion topic", reference: query.to_owned() }
                    .into())
            }
            1 => take_one(matches, query, "suggestion topic").map_err(Into::into),
            _ => Err(CoreError::AmbiguousReference {
                reference: query.to_owned(),
                matches: matches
                    .into_iter()
                    .map(|suggestion| {
                        format!(
                            "{} ({})",
                            suggestion.suggested_label.as_deref().unwrap_or("topic existant"),
                            suggestion.id.short_ref()
                        )
                    })
                    .collect(),
            }
            .into()),
        }
    }

    pub(super) fn resolve_topic_for_course(
        &self,
        course_id: nemo_domain::CourseId,
        reference: &str,
    ) -> Result<Topic, AppError> {
        let query = reference.trim();
        let mut matches = self
            .repository
            .list_topics(course_id)?
            .into_iter()
            .filter(|topic| {
                same_term(&topic.name, query)
                    || same_term(&topic.slug, query)
                    || topic.aliases.iter().any(|alias| same_term(alias, query))
                    || id_matches(&topic.id.to_string(), query)
            })
            .collect::<Vec<_>>();
        prefer_closest_name(&mut matches, query, |topic| {
            let mut names = vec![topic.name.as_str(), topic.slug.as_str()];
            names.extend(topic.aliases.iter().map(String::as_str));
            names
        });
        match matches.len() {
            0 => Err(CoreError::NotFound { entity: "topic", reference: query.to_owned() }.into()),
            1 => take_one(matches, query, "topic").map_err(Into::into),
            _ => Err(CoreError::AmbiguousReference {
                reference: query.to_owned(),
                matches: matches
                    .into_iter()
                    .map(|topic| format!("{} ({})", topic.name, topic.id.short_ref()))
                    .collect(),
            }
            .into()),
        }
    }

    pub(super) fn resolve_course(&self, reference: &str) -> Result<Course, AppError> {
        let query = reference.trim();
        let mut matches = self
            .repository
            .list_courses(None)?
            .into_iter()
            .filter(|course| {
                same_term(&course.name, query)
                    || same_term(&course.slug, query)
                    || id_matches(&course.id.to_string(), query)
            })
            .collect::<Vec<_>>();
        prefer_closest_name(&mut matches, query, |course| {
            vec![course.name.as_str(), course.slug.as_str()]
        });
        match matches.len() {
            0 => Err(CoreError::NotFound { entity: "cours", reference: query.to_owned() }.into()),
            1 => take_one(matches, query, "cours").map_err(Into::into),
            _ => Err(CoreError::AmbiguousReference {
                reference: query.to_owned(),
                matches: matches
                    .into_iter()
                    .map(|course| format!("{} ({})", course.name, course.id.short_ref()))
                    .collect(),
            }
            .into()),
        }
    }

    pub(super) fn resolve_session(&self, reference: &str) -> Result<Session, AppError> {
        let query = reference.trim();
        let mut matches = self
            .repository
            .list_sessions(None)?
            .into_iter()
            .filter(|session| {
                same_term(&session.title, query) || id_matches(&session.id.to_string(), query)
            })
            .collect::<Vec<_>>();
        prefer_closest_name(&mut matches, query, |session| vec![session.title.as_str()]);
        match matches.len() {
            0 => Err(CoreError::NotFound { entity: "séance", reference: query.to_owned() }.into()),
            1 => take_one(matches, query, "séance").map_err(Into::into),
            _ => Err(CoreError::AmbiguousReference {
                reference: query.to_owned(),
                matches: matches
                    .into_iter()
                    .map(|session| format!("{} ({})", session.title, session.id.short_ref()))
                    .collect(),
            }
            .into()),
        }
    }

    pub(super) fn resolve_material(&self, reference: &str) -> Result<Material, AppError> {
        let query = reference.trim();
        let token = query.strip_prefix("material:").unwrap_or(query).trim();
        let mut matches = self
            .repository
            .list_materials(None)?
            .into_iter()
            .filter(|material| {
                same_term(&material.original_name, token)
                    || id_matches(&material.id.to_string(), token)
            })
            .collect::<Vec<_>>();
        prefer_closest_name(&mut matches, token, |material| vec![material.original_name.as_str()]);
        match matches.len() {
            0 => {
                Err(CoreError::NotFound { entity: "ressource", reference: query.to_owned() }.into())
            }
            1 => take_one(matches, query, "ressource").map_err(Into::into),
            _ => Err(CoreError::AmbiguousReference {
                reference: query.to_owned(),
                matches: matches
                    .into_iter()
                    .map(|item| format!("{} ({})", item.original_name, item.id.short_ref()))
                    .collect(),
            }
            .into()),
        }
    }

    pub(super) fn resolve_selected_reference(
        &self,
        reference: &str,
    ) -> Result<SelectedReference, AppError> {
        let query = reference.trim();
        if query.eq_ignore_ascii_case("last") || query.starts_with('@') {
            let index = if query.eq_ignore_ascii_case("last") {
                0
            } else {
                query[1..].parse::<usize>().ok().and_then(|value| value.checked_sub(1)).ok_or_else(
                    || CoreError::NotFound {
                        entity: "sélection récente",
                        reference: query.to_owned(),
                    },
                )?
            };
            return self
                .repository
                .recent_selections(index.saturating_add(1))?
                .get(index)
                .copied()
                .ok_or_else(|| {
                    CoreError::NotFound {
                        entity: "sélection récente", reference: query.to_owned()
                    }
                    .into()
                });
        }
        let (kind, token) = if let Some(value) = query.strip_prefix("course:") {
            (Some("course"), value.trim())
        } else if let Some(value) = query.strip_prefix("session:") {
            (Some("session"), value.trim())
        } else {
            (None, query)
        };
        let mut matches = Vec::new();
        if kind != Some("session") {
            for course in self.repository.list_courses(None)? {
                if same_term(&course.name, token)
                    || same_term(&course.slug, token)
                    || id_matches(&course.id.to_string(), token)
                {
                    matches.push((
                        format!("course:{}", course.id.short_ref()),
                        SelectedReference::Course(course.id),
                    ));
                }
            }
        }
        if kind != Some("course") {
            for session in self.repository.list_sessions(None)? {
                if same_term(&session.title, token) || id_matches(&session.id.to_string(), token) {
                    matches.push((
                        format!("session:{}", session.id.short_ref()),
                        SelectedReference::Session(session.id),
                    ));
                }
            }
        }
        match matches.len() {
            0 => {
                Err(CoreError::NotFound { entity: "cours ou séance", reference: query.to_owned() }
                    .into())
            }
            1 => matches.into_iter().next().map(|(_, value)| value).ok_or_else(|| {
                CoreError::NotFound { entity: "cours ou séance", reference: query.to_owned() }
                    .into()
            }),
            _ => Err(CoreError::AmbiguousReference {
                reference: query.to_owned(),
                matches: matches.into_iter().map(|(label, _)| label).collect(),
            }
            .into()),
        }
    }
}
