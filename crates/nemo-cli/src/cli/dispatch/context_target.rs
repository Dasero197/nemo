//! Cible de contexte d'une commande : l'objet académique désigné explicitement
//! par ses arguments. `dispatch_vault_command` la lit avant l'exécution et la
//! sélectionne après un succès ; la dernière commande terminée l'emporte.
//!
//! Ne figurent pas ici :
//! - les commandes qui gèrent elles-mêmes le contexte parce que leur cible
//!   n'est connue qu'après l'opération (`ingest add/record/recover`, `doc add`,
//!   `doc link`, `review`, `course new`, `session new`, `build --session`) ;
//! - `year` et `context`, qui sont la gestion du contexte elle-même ;
//! - les archivages, suppressions, abandons et annulations : sélectionner un
//!   objet qu'on vient d'écarter n'aurait pas de sens ;
//! - les exports, imports, sauvegardes, l'historique, la configuration.

use nemo_app::ContextTarget;

use super::*;

fn session(reference: &str) -> ContextTarget {
    ContextTarget::Session(reference.to_owned())
}

fn course(reference: &str) -> ContextTarget {
    ContextTarget::Course(reference.to_owned())
}

fn material(reference: &str) -> ContextTarget {
    ContextTarget::Material(reference.to_owned())
}

fn digest_run(reference: &str) -> ContextTarget {
    ContextTarget::DigestRun(reference.to_owned())
}

/// Séance, sinon cours.
fn session_or_course(
    session_ref: Option<&String>,
    course_ref: Option<&String>,
) -> Option<ContextTarget> {
    session_ref.map(|value| session(value)).or_else(|| course_ref.map(|value| course(value)))
}

/// Séance, sinon run Digest unique (plusieurs runs : pas de choix arbitraire).
fn session_or_single_run(session_ref: Option<&String>, runs: &[String]) -> Option<ContextTarget> {
    session_ref.map(|value| session(value)).or(match runs {
        [only] => Some(digest_run(only)),
        _ => None,
    })
}

/// Transcription désignée par sa ressource ; l'ancienne forme `<job> <run>`
/// désigne un job de transcription.
fn transcript_target(reference: &str, legacy_run: Option<&String>) -> ContextTarget {
    if legacy_run.is_some() {
        ContextTarget::ProcessingJob(reference.to_owned())
    } else {
        material(reference)
    }
}

pub(super) fn explicit_context_target(command: &Command) -> Option<ContextTarget> {
    match command {
        Command::Course { command } => match command {
            CourseCommand::Show { reference } | CourseCommand::Rename { reference, .. } => {
                Some(course(reference))
            }
            CourseCommand::TranscriptionProfileSet { reference, .. }
            | CourseCommand::TranscriptionProfileReset { reference, .. } => {
                reference.as_deref().map(course)
            }
            CourseCommand::New { .. }
            | CourseCommand::List { .. }
            | CourseCommand::Archive { .. } => None,
        },
        Command::Session { command } => match command {
            SessionCommand::Show { reference } | SessionCommand::Rename { reference, .. } => {
                Some(session(reference))
            }
            SessionCommand::List { course: Some(reference) } => Some(course(reference)),
            SessionCommand::List { course: None }
            | SessionCommand::New { .. }
            | SessionCommand::Archive { .. } => None,
        },
        Command::Doc { command } => match command {
            DocCommand::List(args) => {
                session_or_course(args.session.as_ref(), args.course.as_ref())
            }
            DocCommand::Show { reference } | DocCommand::Open { reference } => {
                Some(material(reference))
            }
            DocCommand::Unlink { resource, session: session_ref } => {
                Some(session_ref.as_deref().map_or_else(|| material(resource), session))
            }
            DocCommand::Add(_) | DocCommand::Link { .. } | DocCommand::Remove { .. } => None,
        },
        Command::Audio { command } => match command {
            AudioCommand::List { session: session_ref, course: course_ref, .. } => {
                session_or_course(session_ref.as_ref(), course_ref.as_ref())
            }
            AudioCommand::Show { audio_id, .. } => Some(material(audio_id)),
            AudioCommand::Inspect { reference }
            | AudioCommand::Play { reference, .. }
            | AudioCommand::Normalize { reference, .. } => Some(material(reference)),
            AudioCommand::Devices => None,
        },
        Command::Transcribe(args) => Some(material(&args.reference)),
        Command::Transcript { command } => Some(match command {
            TranscriptCommand::Recover(args) => {
                ContextTarget::ProcessingJob(args.job_reference.clone())
            }
            TranscriptCommand::Show(args) => {
                transcript_target(&args.reference, args.legacy_run_reference.as_ref())
            }
            TranscriptCommand::Edit(args) => {
                transcript_target(&args.reference, args.legacy_run_reference.as_ref())
            }
            TranscriptCommand::Path(args) => {
                transcript_target(&args.reference, args.legacy_run_reference.as_ref())
            }
            TranscriptCommand::Validate(args) => {
                transcript_target(&args.reference, args.legacy_run_reference.as_ref())
            }
            TranscriptCommand::Reconcile(args) => {
                transcript_target(&args.reference, args.legacy_run_reference.as_ref())
            }
        }),
        Command::Extract(args) => Some(material(&args.reference)),
        Command::Compact { command } => match command {
            CompactCommand::Run(args) => args.source.session.as_deref().map(session),
            CompactCommand::Show(args) => args.source.session.as_deref().map(session),
        },
        Command::Digest { command } => match command {
            DigestCommand::Prepare(args) => args.session.as_deref().map(session),
            DigestCommand::Plan(args) => args.session.as_deref().map(session),
            DigestCommand::Estimate(args) => args.session.as_deref().map(session),
            DigestCommand::Run(args) => args
                .session
                .as_deref()
                .map(session)
                .or_else(|| args.resume.as_deref().map(digest_run)),
            DigestCommand::Resume(args) => Some(digest_run(&args.run_reference)),
            DigestCommand::Runs { command } => match command {
                DigestRunsCommand::Show { run_ref, .. } => Some(digest_run(run_ref)),
                DigestRunsCommand::Select { session: session_ref, run, .. } => {
                    session_ref.as_deref().map(session).or_else(|| run.as_deref().map(digest_run))
                }
                DigestRunsCommand::List { .. } => None,
            },
        },
        Command::Runs { command: RunsCommand::Diff { reference, .. } } => {
            Some(digest_run(reference))
        }
        Command::Topics { command } => match command {
            TopicsCommand::List { course: course_ref, .. }
            | TopicsCommand::Compare { course: course_ref, .. }
            | TopicsCommand::Rename { course: course_ref, .. }
            | TopicsCommand::Merge { course: course_ref, .. }
            | TopicsCommand::Relate { course: course_ref, .. }
            | TopicsCommand::Relations { course: course_ref, .. }
            | TopicsCommand::Suggestions { course: course_ref, .. } => {
                course_ref.as_deref().map(course)
            }
            TopicsCommand::New(args) => args.course.as_deref().map(course),
            TopicsCommand::Accumulate { session: session_ref, runs, .. } => {
                session_or_single_run(session_ref.as_ref(), runs)
            }
            TopicsCommand::Attach(args) | TopicsCommand::Detach(args) => args
                .session
                .as_deref()
                .map(session)
                .or_else(|| args.material.as_deref().map(material)),
            TopicsCommand::Suggest { session: session_ref, .. } => {
                session_ref.as_deref().map(session)
            }
            TopicsCommand::Accept { .. } | TopicsCommand::Reject { .. } => None,
        },
        Command::Questions { command } => match command {
            QuestionsCommand::Generate(args) => Some(digest_run(&args.run)),
            QuestionsCommand::New(args) => args.course.as_deref().map(course),
            QuestionsCommand::List(args) => args.course.as_deref().map(course),
            QuestionsCommand::Revise(args) => args.course.as_deref().map(course),
            QuestionsCommand::Compare { course: course_ref, .. }
            | QuestionsCommand::Show { course: course_ref, .. }
            | QuestionsCommand::Versions { course: course_ref, .. } => {
                course_ref.as_deref().map(course)
            }
            QuestionsCommand::Accumulate { session: session_ref, runs, .. } => {
                session_or_single_run(session_ref.as_ref(), runs)
            }
            QuestionsCommand::Archive { .. } => None,
        },
        Command::Iter {
            command: Some(IterCommand::Start { session: session_ref, course: course_ref, run, .. }),
        } => session_ref
            .as_deref()
            .map(session)
            .or_else(|| run.as_deref().map(digest_run))
            .or_else(|| course_ref.as_deref().map(course)),
        Command::Stats(args) => args.course.as_deref().map(course),
        Command::Build { command, args } => match command {
            // `build --session` sélectionne déjà sa séance dans son handler.
            None => args.session.is_none().then(|| args.run.as_deref().map(digest_run)).flatten(),
            Some(PdfBuildCommand::ListBuilds { course: course_ref, .. }) => {
                Some(course(course_ref))
            }
            Some(PdfBuildCommand::ListElements { session: session_ref, run, .. }) => {
                session_ref.as_deref().map(session).or_else(|| run.as_deref().map(digest_run))
            }
        },
        Command::Jobs {
            command: JobsCommand::Show { reference } | JobsCommand::Retry { reference, .. },
        } => Some(ContextTarget::ProcessingJob(reference.clone())),
        _ => None,
    }
}
