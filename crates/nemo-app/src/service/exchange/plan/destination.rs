//! Résolution de la destination d'un import (année, cours, séance) et dossiers de cours.

use super::validate::Indexed;
use super::*;

/// Contexte cible résolu.
#[derive(Default)]
pub(super) struct Destination {
    pub(super) year: Option<String>,
    pub(super) course: Option<String>,
    pub(super) session: Option<String>,
    pub(super) description: String,
    pub(super) target_key: String,
}

impl NemoApp {
    pub(super) fn resolve_destination(
        &self,
        indexed: &Indexed<'_>,
        target: &ImportTargetInput,
        tokens: &mut BTreeMap<String, String>,
        merges: &mut Vec<String>,
    ) -> Result<Destination, AppError> {
        let scope = indexed.scope;
        let root_id = indexed.root.origin_id.clone();
        let data = object(indexed.root);
        let exchange = self.exchange();
        let existing = |table: ExchangeTable| -> Result<Option<ExchangeRow>, AppError> {
            Ok(exchange
                .exchange_rows(table, "id", std::slice::from_ref(&root_id))?
                .into_iter()
                .next())
        };
        let conflict =
            |message: &str| -> AppError { CoreError::Conflict(message.to_owned()).into() };
        let mut destination = Destination::default();
        match scope {
            ExchangeScope::AcademicYear => {
                Self::check_target_compatibility(scope, target)?;
                let label = column_label(&data, "label").unwrap_or_default();
                if let Some(reference) = &target.into_year {
                    let year = self.resolve_year(reference)?;
                    if year.id.to_string() != root_id {
                        tokens.insert(root_id.clone(), year.id.to_string());
                        merges.push(format!(
                            "année « {label} » fusionnée dans « {} »",
                            display_line(&year.label)
                        ));
                    }
                    destination.year = Some(year.id.to_string());
                    destination.description =
                        format!("année existante « {} »", display_line(&year.label));
                } else {
                    let already = existing(ExchangeTable::AcademicYears)?.is_some();
                    if !already
                        && let Some(year) = self
                            .repository
                            .list_years()?
                            .into_iter()
                            .find(|year| AcademicYear::labels_collide(&year.label, &label))
                    {
                        return Err(CoreError::Conflict(format!(
                            "l'année « {} » existe déjà ; ajoute --into-year \"{}\" pour fusionner",
                            year.label, year.label
                        ))
                        .into());
                    }
                    destination.year = Some(root_id.clone());
                    destination.description = if already {
                        format!("année « {label} » déjà présente (import précédent)")
                    } else {
                        format!("nouvelle année « {label} » (non activée)")
                    };
                }
                destination.target_key =
                    format!("academic_year:{}", destination.year.clone().unwrap_or_default());
            }
            ExchangeScope::Course => {
                Self::check_target_compatibility(scope, target)?;
                let name = column_label(&data, "name").unwrap_or_default();
                let slug = column_text(&data, "slug").unwrap_or_default();
                if let Some(reference) = &target.into_course {
                    let course = self.resolve_course(reference)?;
                    if let Some(year) = &target.into_year
                        && self.resolve_year(year)?.id != course.academic_year_id
                    {
                        return Err(conflict("le cours cible n'appartient pas à l'année indiquée"));
                    }
                    if course.id.to_string() != root_id {
                        tokens.insert(root_id.clone(), course.id.to_string());
                        merges.push(format!(
                            "cours « {name} » fusionné dans « {} »",
                            display_line(&course.name)
                        ));
                    }
                    destination.course = Some(course.id.to_string());
                    destination.year = Some(course.academic_year_id.to_string());
                    destination.description =
                        format!("cours existant « {} »", display_line(&course.name));
                } else if let Some(local) = existing(ExchangeTable::Courses)? {
                    let year = column_text(&local, "academic_year_id").unwrap_or_default();
                    if let Some(reference) = &target.into_year
                        && self.resolve_year(reference)?.id.to_string() != year
                    {
                        return Err(conflict(
                            "ce cours existe déjà dans une autre année de ce vault ; importe-le avec --into-course",
                        ));
                    }
                    destination.course = Some(root_id.clone());
                    destination.year = Some(year);
                    destination.description = format!("cours déjà présent « {name} » (complété)");
                } else {
                    let reference = target.into_year.as_deref().ok_or_else(|| {
                        conflict("indique l'année de destination avec --into-year, ou un cours existant avec --into-course")
                    })?;
                    let year = self.resolve_year(reference)?;
                    if let Some(course) =
                        self.repository.list_courses(Some(year.id))?.into_iter().find(|course| {
                            course.slug == slug || nemo_search::same_term(&course.name, &name)
                        })
                    {
                        return Err(CoreError::Conflict(format!(
                            "un cours « {} » existe déjà dans « {} » ; ajoute --into-course \"{}\" pour fusionner",
                            course.name, year.label, course.name
                        ))
                        .into());
                    }
                    destination.course = Some(root_id.clone());
                    destination.year = Some(year.id.to_string());
                    destination.description =
                        format!("nouveau cours « {name} » dans « {} »", display_line(&year.label));
                }
                destination.target_key =
                    format!("course:{}", destination.course.clone().unwrap_or_default());
            }
            ExchangeScope::Session | ExchangeScope::Document => {
                Self::check_target_compatibility(scope, target)?;
                let table = if scope == ExchangeScope::Session {
                    ExchangeTable::Sessions
                } else {
                    ExchangeTable::Materials
                };
                let local = existing(table)?;
                let course = match &target.into_course {
                    Some(reference) => self.resolve_course(reference)?,
                    None => {
                        let local_course = local
                            .as_ref()
                            .and_then(|row| column_text(row, "course_id"))
                            .and_then(|id| CourseId::from_str(&id).ok())
                            .ok_or_else(|| {
                                conflict("indique le cours de destination avec --into-course")
                            })?;
                        self.repository
                            .get_course(local_course)?
                            .ok_or_else(|| conflict("cours de l'élément local introuvable"))?
                    }
                };
                if scope == ExchangeScope::Session
                    && let Some(local) = &local
                    && column_text(local, "course_id") != Some(course.id.to_string())
                {
                    let holder = self.course_label_of(column_text(local, "course_id"))?;
                    return Err(conflict(&format!(
                        "cette séance existe déjà dans {holder} ; importe le package sans --into-course pour la compléter à sa place"
                    )));
                }
                destination.course = Some(course.id.to_string());
                destination.year = Some(course.academic_year_id.to_string());
                destination.description = format!("cours « {} »", display_line(&course.name));
                if let Some(reference) = &target.into_session {
                    let session = self.resolve_session(reference)?;
                    if session.course_id != course.id {
                        return Err(conflict(
                            "la séance cible n'appartient pas au cours de destination",
                        ));
                    }
                    destination.description.push_str(&format!(
                        ", séance du {} « {} »",
                        session.session_date, session.title
                    ));
                    destination.session = Some(session.id.to_string());
                }
                destination.target_key = format!(
                    "{}:{}:{}",
                    scope.entity_type(),
                    course.id,
                    destination.session.clone().unwrap_or_default()
                );
            }
        }
        Ok(destination)
    }

    /// Options de destination incompatibles avec la portée du package.
    fn check_target_compatibility(
        scope: ExchangeScope,
        target: &ImportTargetInput,
    ) -> Result<(), AppError> {
        let conflict =
            |message: &str| -> AppError { CoreError::Conflict(message.to_owned()).into() };
        match scope {
            ExchangeScope::AcademicYear
                if target.into_course.is_some() || target.into_session.is_some() =>
            {
                Err(conflict("une année s'importe avec --into-year (fusion) ou sans destination"))
            }
            ExchangeScope::Course if target.into_session.is_some() => {
                Err(conflict("--into-session ne s'applique qu'à un document"))
            }
            ExchangeScope::Session if target.into_session.is_some() => Err(conflict(
                "la fusion de deux séances n'est pas prise en charge : la séance est importée comme séance du cours choisi",
            )),
            ExchangeScope::Session | ExchangeScope::Document if target.into_year.is_some() => {
                Err(conflict("--into-year ne s'applique qu'à une année ou un cours"))
            }
            _ => Ok(()),
        }
    }

    /// Contrôle, sans lire le contenu du package, que la portée accepte les options
    /// de destination et que les références `--into-*` existent.
    pub(super) fn precheck_destination(
        &self,
        scope: ExchangeScope,
        target: &ImportTargetInput,
    ) -> Result<(), AppError> {
        Self::check_target_compatibility(scope, target)?;
        if let Some(reference) = &target.into_year {
            self.resolve_year(reference)?;
        }
        if let Some(reference) = &target.into_course {
            self.resolve_course(reference)?;
        }
        if let Some(reference) = &target.into_session {
            self.resolve_session(reference)?;
        }
        Ok(())
    }

    /// « le cours « Maths » » pour le cours qui porte une ligne locale, « un autre
    /// cours de ce vault » si le cours est introuvable.
    pub(super) fn course_label_of(&self, course_id: Option<String>) -> Result<String, AppError> {
        let course = match course_id.and_then(|id| CourseId::from_str(&id).ok()) {
            Some(id) => self.repository.get_course(id)?,
            None => None,
        };
        Ok(course.map_or_else(
            || "un autre cours de ce vault".to_owned(),
            |course| format!("le cours « {} »", display_line(&course.name)),
        ))
    }

    /// Dossier d'année et cours (slug, référence courte) d'un cours de destination, local
    /// ou créé par ce même import.
    pub(super) fn course_path_parts(
        &self,
        indexed: &Indexed<'_>,
        course_id: &str,
        destination: &Destination,
    ) -> Result<(String, String, String), AppError> {
        if let Ok(id) = CourseId::from_str(course_id)
            && let Some(course) = self.repository.get_course(id)?
        {
            let year = self.repository.get_year(course.academic_year_id)?.ok_or_else(|| {
                CoreError::NotFound {
                    entity: "année académique",
                    reference: course.academic_year_id.to_string(),
                }
            })?;
            return Ok((
                self.year_directory(&year.label, &year.id.short_ref()),
                course.slug,
                course.id.short_ref(),
            ));
        }
        let record = indexed
            .records(ExchangeTable::Courses)
            .into_iter()
            .find(|record| record.origin_id == course_id)
            .ok_or_else(|| refuse("cours de destination inconnu"))?;
        let row = object(record);
        let year_id = indexed
            .target(record, "academic_year_id")
            .map(|year| year.origin_id.clone())
            .or_else(|| destination.year.clone())
            .unwrap_or_default();
        let (label, year_reference) = match indexed
            .records(ExchangeTable::AcademicYears)
            .into_iter()
            .find(|year| year.origin_id == year_id)
        {
            Some(year) => (
                column_text(&object(year), "label").unwrap_or_default(),
                nemo_domain::short_ref_from_str(&year.origin_id).unwrap_or_default(),
            ),
            None => YearId::from_str(&year_id)
                .ok()
                .and_then(|id| self.repository.get_year(id).ok().flatten())
                .map(|year| (year.label, year.id.short_ref()))
                .unwrap_or_default(),
        };
        Ok((
            self.year_directory(&label, &year_reference),
            column_text(&row, "slug").unwrap_or_default(),
            nemo_domain::short_ref_from_str(course_id).unwrap_or_default(),
        ))
    }
}
