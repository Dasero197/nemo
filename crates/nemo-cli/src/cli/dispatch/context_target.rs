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

/// Référence réellement saisie : une option à valeur facultative (`--session` seul)
/// arrive vide et désigne le contexte courant, pas un objet à sélectionner.
fn given(reference: Option<&String>) -> Option<&String> {
    reference.filter(|value| !value.trim().is_empty())
}

/// Séance, sinon cours.
fn session_or_course(
    session_ref: Option<&String>,
    course_ref: Option<&String>,
) -> Option<ContextTarget> {
    given(session_ref)
        .map(|value| session(value))
        .or_else(|| given(course_ref).map(|value| course(value)))
}

/// Séance, sinon run Digest unique (plusieurs runs : pas de choix arbitraire).
fn session_or_single_run(session_ref: Option<&String>, runs: &[String]) -> Option<ContextTarget> {
    given(session_ref).map(|value| session(value)).or(match runs {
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

/// Cibles de contexte d'une commande ; une commande par lots en a une par
/// élément, et la sélection finale est leur cible ou leur cours commun.
pub(super) fn explicit_context_targets(command: &Command) -> Vec<ContextTarget> {
    let materials =
        |references: &[String]| references.iter().map(|value| material(value)).collect();
    match command {
        // Sans `--session`, la séance vient du contexte : il ne change pas.
        Command::Doc { command: DocCommand::Unlink { session: session_ref, .. } } => {
            session_ref.as_deref().map(session).into_iter().collect()
        }
        Command::Audio {
            command:
                AudioCommand::Inspect { references } | AudioCommand::Normalize { references, .. },
        } => materials(references),
        Command::Course {
            command: CourseCommand::End { references } | CourseCommand::Reopen { references },
        } => references.iter().map(|value| course(value)).collect(),
        Command::Session { command: SessionCommand::Unarchive { references } } => {
            references.iter().map(|value| session(value)).collect()
        }
        Command::Transcribe(args) => materials(&args.references),
        Command::Extract(args) => materials(&args.references),
        // L'ancienne forme `<job> <run>` ne désigne pas de ressource : ses cibles
        // ne se résolvent pas et le contexte reste inchangé.
        Command::Transcript { command: TranscriptCommand::Validate(args) } => {
            materials(&args.references)
        }
        Command::Jobs { command: JobsCommand::Retry { references } } => references
            .iter()
            .map(|reference| ContextTarget::ProcessingJob(reference.clone()))
            .collect(),
        _ => explicit_context_target(command).into_iter().collect(),
    }
}

fn explicit_context_target(command: &Command) -> Option<ContextTarget> {
    match command {
        Command::Config {
            command:
                ConfigCommand::Asr {
                    command:
                        AsrConfigCommand::CourseProfile {
                            command:
                                CourseProfileCommand::Set { reference, .. }
                                | CourseProfileCommand::Reset { reference },
                        },
                },
        } => reference.as_deref().map(course),
        Command::Course { command } => match command {
            CourseCommand::Show { reference } | CourseCommand::Rename { reference, .. } => {
                Some(course(reference))
            }
            CourseCommand::New { .. }
            | CourseCommand::TranscriptionProfileSet(_)
            | CourseCommand::TranscriptionProfileReset(_)
            | CourseCommand::List { .. }
            | CourseCommand::End { .. }
            | CourseCommand::Reopen { .. }
            | CourseCommand::Archive { .. } => None,
        },
        Command::Session { command } => match command {
            SessionCommand::Show { reference } | SessionCommand::Rename { reference, .. } => {
                Some(session(reference))
            }
            SessionCommand::List { course: Some(reference) } => Some(course(reference)),
            SessionCommand::List { course: None }
            | SessionCommand::New { .. }
            | SessionCommand::Archive { .. }
            | SessionCommand::Unarchive { .. } => None,
        },
        Command::Doc { command } => match command {
            DocCommand::List(args) => {
                session_or_course(args.session.as_ref(), args.course.as_ref())
            }
            DocCommand::Show { reference } | DocCommand::Open { reference } => {
                Some(material(reference))
            }
            // `doc unlink` : voir `explicit_context_targets`.
            DocCommand::Unlink { .. }
            | DocCommand::Add(_)
            | DocCommand::Link { .. }
            | DocCommand::Refresh { .. }
            | DocCommand::Remove { .. }
            | DocCommand::Sensitive { .. }
            | DocCommand::Normal { .. }
            | DocCommand::Withhold { .. } => None,
        },
        Command::Audio { command } => match command {
            AudioCommand::List { session: session_ref, course: course_ref, .. } => {
                session_or_course(session_ref.as_ref(), course_ref.as_ref())
            }
            AudioCommand::Show { audio_id, .. } => Some(material(audio_id)),
            AudioCommand::Play { reference, .. } => Some(material(reference)),
            // Listes : voir `explicit_context_targets`.
            AudioCommand::Inspect { .. }
            | AudioCommand::Normalize { .. }
            | AudioCommand::Devices => None,
        },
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
            // Liste : voir `explicit_context_targets`.
            TranscriptCommand::Validate(_) => return None,
            TranscriptCommand::Reconcile(args) => {
                transcript_target(&args.reference, args.legacy_run_reference.as_ref())
            }
        }),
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
            | TopicsCommand::Unrelate { course: course_ref, .. }
            | TopicsCommand::Relations { course: course_ref, .. }
            | TopicsCommand::Suggestions { course: course_ref, .. } => {
                course_ref.as_deref().map(course)
            }
            TopicsCommand::Alias {
                command:
                    TopicAliasCommand::Add { course: course_ref, .. }
                    | TopicAliasCommand::Remove { course: course_ref, .. },
            } => course_ref.as_deref().map(course),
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
        Command::Jobs { command: JobsCommand::Show { reference } } => {
            Some(ContextTarget::ProcessingJob(reference.clone()))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_session_or_course_reference_selects_nothing() {
        let empty = String::new();
        let named = "cours-1".to_owned();
        assert!(session_or_course(Some(&empty), None).is_none());
        assert!(session_or_course(None, Some(&empty)).is_none());
        assert!(session_or_course(Some(&empty), Some(&empty)).is_none());
        assert!(matches!(
            session_or_course(Some(&empty), Some(&named)),
            Some(ContextTarget::Course(reference)) if reference == "cours-1"
        ));
        assert!(matches!(
            session_or_course(Some(&named), None),
            Some(ContextTarget::Session(reference)) if reference == "cours-1"
        ));
        assert!(session_or_single_run(Some(&empty), &[]).is_none());
    }
}
