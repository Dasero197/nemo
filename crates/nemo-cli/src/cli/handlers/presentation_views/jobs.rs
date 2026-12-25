//! Vues des traitements enregistrés : `nemo jobs list|show|cancel|retry`.

use super::*;

/// Cible d'un traitement, lue « séance 01a2… » ou « ressource 01a2… ».
fn job_target(job: &nemo_domain::ProcessingJob) -> String {
    match job.target {
        nemo_domain::ProcessingTarget::Session(id) => format!("séance {}", id.short_ref()),
        nemo_domain::ProcessingTarget::Material(id) => format!("ressource {}", id.short_ref()),
    }
}

fn job_started(job: &nemo_domain::ProcessingJob) -> String {
    crate::cli::format_instant(&job.started_at.unwrap_or(job.created_at))
}

/// Durée d'un traitement terminé ou, à défaut, « — ».
fn job_duration(job: &nemo_domain::ProcessingJob) -> String {
    let (Some(start), Some(end)) = (job.started_at, job.finished_at) else {
        return "—".to_owned();
    };
    let seconds = (end - start).num_milliseconds().max(0) as f64 / 1_000.0;
    if seconds >= 60.0 {
        let whole = seconds as u64;
        format!("{} min {:02} s", whole / 60, whole % 60)
    } else {
        format!("{} s", format_decimal(seconds))
    }
}

pub(crate) fn emit_jobs_list(json: bool, jobs: &[nemo_domain::ProcessingJob]) -> Result<()> {
    emit_presentation(json, &jobs_list_model(jobs)?)
}

fn jobs_list_model(jobs: &[nemo_domain::ProcessingJob]) -> Result<PresentationModel> {
    let mut model = presentation_from_data("Traitements enregistrés", jobs)?;
    if jobs.is_empty() {
        model.add_paragraph("Aucun traitement enregistré pour ce filtre.");
        return Ok(model);
    }
    let mut table = PresentationTable::new(["Réf.", "Type", "Cible", "État", "Début", "Durée"])
        .with_status_columns([3]);
    for job in jobs {
        table.add_row([
            job.id.short_ref(),
            job.job_type.label().to_owned(),
            job_target(job),
            job.state.label().to_owned(),
            job_started(job),
            job_duration(job),
        ]);
    }
    model.add_table(table);
    Ok(model)
}

fn add_job_card(model: &mut PresentationModel, job: &nemo_domain::ProcessingJob) {
    let mut kv = KeyValueGroup::new();
    kv.add("Référence", job.id.short_ref())
        .add("Type", job.job_type.label())
        .add("Cible", job_target(job))
        .add("État", job.state.label())
        .add("Avancement", format!("{} %", (job.progress * 100.0).round() as u64))
        .add("Étape", job.stage.map_or_else(|| "—".to_owned(), |stage| stage.label().to_owned()))
        .add("Tentatives", format!("{} sur {}", job.attempt_count, job.max_attempts))
        .add("Début", job_started(job))
        .add("Durée", job_duration(job));
    if let Some(failure) = &job.failure {
        kv.add("Échec", failure.message.clone());
    }
    model.add_key_values(kv);
}

/// Fiche d'un traitement ; `title` dit ce qui vient d'arriver (consultation, annulation, relance).
pub(crate) fn emit_job_card(
    json: bool,
    title: &str,
    job: &nemo_domain::ProcessingJob,
    sentences: Vec<String>,
) -> Result<()> {
    emit_presentation(json, &job_card_model(title, job, sentences)?)
}

fn job_card_model(
    title: &str,
    job: &nemo_domain::ProcessingJob,
    sentences: Vec<String>,
) -> Result<PresentationModel> {
    let mut model = presentation_from_data(title, job)?;
    add_job_card(&mut model, job);
    for sentence in sentences {
        model.add_paragraph(sentence);
    }
    Ok(model)
}

pub(crate) fn emit_job_details(json: bool, details: &nemo_app::ProcessingJobDetails) -> Result<()> {
    let mut model = presentation_from_data("Traitement", details)?;
    add_job_card(&mut model, &details.job);
    if details.runs.is_empty() {
        model.add_paragraph("Aucune exécution enregistrée pour ce traitement.");
    } else {
        model.add_heading("Exécutions");
        let mut table = PresentationTable::new([
            "Réf.",
            "Tentative",
            "Moteur",
            "Modèle",
            "État",
            "SHA-256 sortie",
        ])
        .with_status_columns([4]);
        for run in &details.runs {
            table.add_row([
                run.id.short_ref(),
                run.attempt_number.to_string(),
                run.engine.clone(),
                run.model_id.clone().unwrap_or_else(|| "—".to_owned()),
                match run.state {
                    nemo_domain::ProcessingRunState::Unknown => "inconnu",
                    nemo_domain::ProcessingRunState::Running => "en cours",
                    nemo_domain::ProcessingRunState::Succeeded => "terminée",
                    nemo_domain::ProcessingRunState::Failed => "échouée",
                    nemo_domain::ProcessingRunState::Cancelled => "annulée",
                    nemo_domain::ProcessingRunState::Interrupted => "interrompue",
                }
                .to_owned(),
                run.output_sha256.clone().unwrap_or_else(|| "—".to_owned()),
            ]);
        }
        model.add_table(table);
    }
    emit_presentation(json, &model)
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use nemo_domain::{ProcessingJob, ProcessingJobType, ProcessingTarget, SessionId};

    use super::{job_card_model, job_duration, job_target, jobs_list_model};

    fn job() -> Result<ProcessingJob, Box<dyn std::error::Error>> {
        Ok(ProcessingJob::with_max_attempts(
            ProcessingTarget::Session(SessionId::new()),
            ProcessingJobType::Transcription,
            3,
        )?)
    }

    fn render(model: &nemo_core::PresentationModel) -> Result<String, Box<dyn std::error::Error>> {
        let mut output = Cursor::new(Vec::new());
        crate::cli::output::render_model_to(&mut output, false, model, false)?;
        Ok(String::from_utf8(output.into_inner())?)
    }

    #[test]
    fn the_list_shows_type_target_and_french_state_not_only_ref_and_state()
    -> Result<(), Box<dyn std::error::Error>> {
        let job = job()?;
        assert!(job_target(&job).starts_with("séance "), "{}", job_target(&job));
        assert_eq!(job_duration(&job), "—");
        let text = render(&jobs_list_model(std::slice::from_ref(&job))?)?;
        for expected in ["Type", "Cible", "transcription", "séance", "en attente"] {
            assert!(text.contains(expected), "{expected} absent de :\n{text}");
        }
        assert!(!text.contains("queued"), "{text}");
        Ok(())
    }

    #[test]
    fn a_cancelled_card_is_french_pairs_and_the_json_keeps_the_technical_state()
    -> Result<(), Box<dyn std::error::Error>> {
        let job = job()?;
        let model = job_card_model("Traitement annulé", &job, Vec::new())?;
        let text = render(&model)?;
        for expected in ["Tentatives", "0 sur 3", "Avancement", "0 %"] {
            assert!(text.contains(expected), "{expected} absent de :\n{text}");
        }
        assert!(!text.contains("job.attempt_count") && !text.contains("Champ"), "{text}");
        assert_eq!(model.data().map(|data| data["state"].clone()), Some("queued".into()));
        Ok(())
    }
}
