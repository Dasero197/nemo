//! Vues des années, cours et séances : états affichés par leur libellé lisible.
//!
//! La sortie JSON reste le contrat applicatif inchangé (valeurs stables `active`,
//! `ended`, `archived`…) ; seul le rendu terminal traduit les états.

use super::*;
use nemo_domain::{AcademicYear, Course, Session};

fn date_or_dash(date: Option<chrono::NaiveDate>) -> String {
    date.map_or_else(|| "—".to_owned(), |value| value.to_string())
}

pub(crate) fn emit_years(json: bool, years: &[AcademicYear]) -> Result<()> {
    let mut model = presentation_from_data("Années académiques", years)?;
    if years.is_empty() {
        model.add_paragraph("Aucune année ; crée-en une avec `nemo year new <LIBELLÉ>`.");
        return emit_presentation(json, &model);
    }
    let mut table =
        PresentationTable::new(["Réf.", "Année", "Début", "Fin", "Fuseau", "Sélection"]);
    for year in years {
        table.add_row([
            year.id.short_ref(),
            year.label.clone(),
            date_or_dash(year.start_date),
            date_or_dash(year.end_date),
            year.timezone.clone(),
            if year.is_active { "active".to_owned() } else { "—".to_owned() },
        ]);
    }
    model.add_table(table);
    emit_presentation(json, &model)
}

pub(crate) fn emit_year(json: bool, year: &AcademicYear) -> Result<()> {
    let mut model = presentation_from_data(format!("Année {}", year.label), year)?;
    let mut kv = KeyValueGroup::new();
    kv.add("Référence", year.id.short_ref())
        .add("Identifiant", year.id.to_string())
        .add("Début", date_or_dash(year.start_date))
        .add("Fin", date_or_dash(year.end_date))
        .add("Fuseau", year.timezone.clone())
        .add(
            "Sélection",
            if year.is_active { "année active" } else { "non sélectionnée (`nemo year use`)" },
        );
    model.add_key_values(kv);
    emit_presentation(json, &model)
}

pub(crate) fn emit_courses(
    json: bool,
    courses: &[Course],
    year_label: impl Fn(&Course) -> Option<String>,
) -> Result<()> {
    let mut model = presentation_from_data("Cours", courses)?;
    if courses.is_empty() {
        model.add_paragraph("Aucun cours ; crée-en un avec `nemo course new <NOM>`.");
        return emit_presentation(json, &model);
    }
    let mut table =
        PresentationTable::new(["Réf.", "Nom", "Slug", "Année", "État"]).with_status_columns([4]);
    for course in courses {
        table.add_row([
            course.id.short_ref(),
            course.name.clone(),
            course.slug.clone(),
            year_label(course).unwrap_or_else(|| "—".to_owned()),
            course.status.label().to_owned(),
        ]);
    }
    model.add_table(table);
    emit_presentation(json, &model)
}

/// Vue d'un cours ; `details` vient de `course show`, absent après une mutation.
pub(crate) fn emit_course(
    json: bool,
    data: &impl Serialize,
    course: &Course,
    year_label: Option<String>,
    active_session_count: Option<usize>,
) -> Result<()> {
    let mut model = presentation_from_data(format!("Cours {}", course.name), data)?;
    let mut kv = KeyValueGroup::new();
    kv.add("Référence", course.id.short_ref())
        .add("Identifiant", course.id.to_string())
        .add("Slug", course.slug.clone())
        .add("Année", year_label.unwrap_or_else(|| course.academic_year_id.short_ref()))
        .add("État", course.status.label());
    if let Some(count) = active_session_count {
        kv.add("Séances actives", count.to_string());
    }
    let profile = &course.transcription_profile;
    if let Some(language) = &profile.language {
        kv.add("Langue ASR", language.clone());
    }
    if !profile.lexicon_terms.is_empty() {
        kv.add("Lexique ASR", profile.lexicon_terms.join(", "));
    }
    kv.add("Créé le", course.created_at.format("%Y-%m-%d %H:%M UTC").to_string())
        .add("Modifié le", course.updated_at.format("%Y-%m-%d %H:%M UTC").to_string());
    model.add_key_values(kv);
    if let Some(hint) = course_status_hint(course.status) {
        model.add_paragraph(hint);
    }
    emit_presentation(json, &model)
}

fn course_status_hint(status: nemo_domain::CourseStatus) -> Option<&'static str> {
    match status {
        nemo_domain::CourseStatus::Active => None,
        nemo_domain::CourseStatus::Ended => Some(
            "Cours terminé : documents et séances figés ; traitements, lecture et quiz restent \
             possibles. `nemo course reopen` le remet en cours.",
        ),
        nemo_domain::CourseStatus::Archived => Some(
            "Cours archivé : lecture seule, quiz exceptés. `nemo course reopen` ou \
             `nemo course end` le désarchive.",
        ),
    }
}

pub(crate) fn emit_sessions(json: bool, sessions: &[Session]) -> Result<()> {
    let mut model = presentation_from_data("Séances", sessions)?;
    if sessions.is_empty() {
        model.add_paragraph("Aucune séance ; crée-en une avec `nemo session new`.");
        return emit_presentation(json, &model);
    }
    let mut table =
        PresentationTable::new(["Réf.", "Date", "Titre", "État"]).with_status_columns([3]);
    for session in sessions {
        table.add_row([
            session.id.short_ref(),
            session.session_date.to_string(),
            session.title.clone(),
            session.status.label().to_owned(),
        ]);
    }
    model.add_table(table);
    emit_presentation(json, &model)
}

pub(crate) fn emit_session(json: bool, session: &Session, course: Option<&Course>) -> Result<()> {
    let mut model = presentation_from_data(session.title.clone(), session)?;
    let mut kv = KeyValueGroup::new();
    kv.add("Référence", session.id.short_ref())
        .add("Identifiant", session.id.to_string())
        .add("Date", session.session_date.to_string())
        .add(
            "Cours",
            course.map_or_else(
                || session.course_id.short_ref(),
                |course| format!("{} ({})", course.name, course.id.short_ref()),
            ),
        )
        .add("État", session.status.label());
    if let Some(summary) = &session.summary {
        kv.add("Résumé", summary.clone());
    }
    model.add_key_values(kv);
    if session.status == nemo_domain::SessionStatus::Archived {
        model.add_paragraph(
            "Séance archivée : `nemo session unarchive` la rend de nouveau utilisable.",
        );
    }
    emit_presentation(json, &model)
}
