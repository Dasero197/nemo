use super::*;

pub(crate) fn run_quiz_flow(
    app: &NemoApp,
    details: nemo_app::QuizSessionDetails,
    scripted_answers: &[String],
    interactive: bool,
    json: bool,
) -> Result<()> {
    escape_pauses_quiz(quiz_flow(app, details, scripted_answers, interactive, json))
}

/// Échap devant une question est une pause voulue : l'avis « Quiz interrompu » (avec les
/// commandes de reprise) a déjà été donné, la commande se termine donc normalement, sans la
/// ligne d'erreur « sélection annulée ». Ctrl+C et les vraies erreurs gardent leur code.
fn escape_pauses_quiz(result: Result<()>) -> Result<()> {
    match result {
        Err(error) if crate::cli::interactions::is_cancelled(&error) => Ok(()),
        other => other,
    }
}

fn quiz_flow(
    app: &NemoApp,
    mut details: nemo_app::QuizSessionDetails,
    scripted_answers: &[String],
    interactive: bool,
    json: bool,
) -> Result<()> {
    if details.session.state == nemo_app::QuizSessionState::Completed {
        emit_quiz_session(json, &details)?;
        return Ok(());
    }
    if details.session.state == nemo_app::QuizSessionState::Abandoned {
        bail!(
            "la session {} est abandonnée et ne peut pas être reprise",
            details.session.id.short_ref()
        );
    }

    if let Some(problem) = scripted_answers_problem(&details, scripted_answers) {
        let reference = details.session.id.short_ref();
        bail!(
            "{problem}. La session {reference} est conservée : reprends-la avec `{}` ou abandonne-la avec `{}`.",
            crate::cli::hints::quiz_resume(&reference),
            crate::cli::hints::quiz_abandon(&reference),
        );
    }
    let mut script_index = 0_usize;
    // En mode ligne, Ctrl+C est un signal : l'avis passe par le hook de sortie.
    let _advice = crate::cli::interactions::advise_on_interrupt(quiz_interrupted_notice(
        &details.session.id.short_ref(),
    ));
    for (index, planned) in details.plan.ordered_questions.iter().enumerate() {
        if details.answers.iter().any(|answer| answer.question_id == planned.question_id) {
            continue;
        }
        let scripted = scripted_answers.get(script_index);
        if scripted.is_none() && !interactive {
            break;
        }
        if !json {
            crate::nemo_println!(
                "\nQuestion {} / {} · {} · v{}",
                index + 1,
                details.plan.question_count(),
                planned.payload.question_type.label(),
                planned.version_no
            );
            crate::nemo_println!("{}", planned.payload.prompt);
            for option in &planned.payload.options {
                crate::nemo_println!("  {}. {}", option.key, option.text);
            }
        }
        let started = Instant::now();
        let raw_answer = match scripted {
            Some(value) => value.clone(),
            None if planned.payload.question_type == QuestionType::MultiSelect => {
                let place =
                    format!("la question {} / {}", index + 1, details.plan.question_count());
                crate::cli::interactions::prompt_text(
                    "Réponse multiple (clés séparées par des virgules, vide pour passer) > ",
                    |typed| match answer_problem(&planned.payload, typed, &place) {
                        Some(problem) => Err(problem),
                        None => Ok(typed.to_owned()),
                    },
                )
                .map_err(|error| interrupted_quiz(error, &details.session.id.short_ref()))?
            }
            None => {
                let mut choices = planned
                    .payload
                    .options
                    .iter()
                    .map(|option| format!("{} — {}", option.key, option.text))
                    .collect::<Vec<_>>();
                let pass_index = choices.len();
                choices.push("Passer cette question".to_owned());
                let selected = prompt_function_key_choice(
                    &format!("Question {} — sélectionne une réponse", index + 1),
                    &choices,
                )
                .map_err(|error| interrupted_quiz(error, &details.session.id.short_ref()))?;
                if selected == pass_index {
                    "-".to_owned()
                } else {
                    planned
                        .payload
                        .options
                        .get(selected)
                        .map(|option| option.key.clone())
                        .context("réponse sélectionnée indisponible")?
                }
            }
        };
        let selected_option_ids = parse_quiz_answer(&raw_answer);
        let elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        let session_reference = details.session.id.short_ref();
        // La session existe déjà : un échec ici la laisse ouverte, et la commande le dit.
        let graded = app
            .answer_quiz_use_case(&AnswerQuizInput {
                session_reference: session_reference.clone(),
                question_id: planned.question_id.to_string(),
                version_id: planned.version_id.to_string(),
                selected_option_ids,
                elapsed_ms: Some(elapsed_ms),
            })
            .map_err(|error| {
                if scripted.is_some() {
                    anyhow::Error::from(error)
                } else {
                    interrupted_quiz(anyhow::Error::from(error), &session_reference)
                }
            })?
            .data;
        if !json {
            crate::nemo_println!(
                "{}",
                if graded.is_correct {
                    "✓ Bonne réponse"
                } else {
                    "✗ Réponse incorrecte ou passée"
                }
            );
            crate::nemo_println!("{}", graded.explanation);
        }
        if scripted.is_some() {
            script_index += 1;
        }
    }

    let session_reference = details.session.id.short_ref();
    details = app
        .show_quiz_session_use_case(&ShowQuizSessionInput {
            session_reference: session_reference.clone(),
        })?
        .data;
    if details.answers.len() == details.plan.question_count() {
        let completed = app.finish_quiz_use_case(&FinishQuizInput { session_reference })?.data;
        emit_quiz_session(json, &completed)?;
    } else if json {
        emit_quiz_session(true, &details)?;
    } else {
        let remaining = details.plan.question_count().saturating_sub(details.answers.len());
        crate::nemo_println!(
            "\nSession {} enregistrée ; {} question(s) restante(s).",
            details.session.id.short_ref(),
            remaining
        );
        crate::nemo_println!(
            "Reprise : `{}`",
            crate::cli::hints::quiz_resume(&details.session.id.short_ref())
        );
    }
    Ok(())
}

/// Saisie interrompue (Ctrl+C, Ctrl+D, Échap) : la session reste ouverte, ce que l'on dit avant
/// de rendre l'erreur d'origine intacte (le code de sortie ne change pas).
fn interrupted_quiz(error: anyhow::Error, reference: &str) -> anyhow::Error {
    let lead = crate::cli::interactions::line_break_after_prompt(&error);
    crate::nemo_eprintln!("{lead}{}", quiz_interrupted_notice(reference));
    error
}

fn quiz_interrupted_notice(reference: &str) -> String {
    format!(
        "Quiz interrompu : la session {reference} reste en cours ; reprends-la avec `{}` ou abandonne-la avec `{}`.",
        crate::cli::hints::quiz_resume(reference),
        crate::cli::hints::quiz_abandon(reference),
    )
}

/// Session qui vient d'être créée par `nemo quiz` : si les réponses de `--answer` sont
/// refusées avant la première, la session, qui ne contient encore rien, est abandonnée au lieu
/// de rester ouverte sans que personne ne l'ait voulu.
pub(crate) fn check_new_session_answers(
    app: &NemoApp,
    details: &nemo_app::QuizSessionDetails,
    scripted_answers: &[String],
) -> Result<()> {
    let Some(problem) = scripted_answers_problem(details, scripted_answers) else {
        return Ok(());
    };
    let reference = details.session.id.short_ref();
    match app
        .abandon_quiz_use_case(&nemo_app::AbandonQuizInput { session_reference: reference.clone() })
    {
        Ok(_) => bail!("{problem}. La session {reference} créée a été abandonnée."),
        Err(error) => bail!(
            "{problem}. La session {reference} reste ouverte ({}) : abandonne-la avec `{}`.",
            crate::cli::support::typed_error_text(&error),
            crate::cli::hints::quiz_abandon(&reference),
        ),
    }
}

/// Vérifie les réponses fournies par `--answer` (nombre, clés connues, règles de sélection
/// du type de question) avant d'en enregistrer une : une réponse refusée ne laisse pas une
/// session à moitié répondue. Renvoie la phrase du premier problème.
fn scripted_answers_problem(
    details: &nemo_app::QuizSessionDetails,
    scripted_answers: &[String],
) -> Option<String> {
    let unanswered: Vec<_> = details
        .plan
        .ordered_questions
        .iter()
        .enumerate()
        .filter(|(_, planned)| {
            !details.answers.iter().any(|answer| answer.question_id == planned.question_id)
        })
        .collect();
    if scripted_answers.len() > unanswered.len() {
        return Some(format!(
            "{} pour seulement {} sans réponse",
            count_noun(scripted_answers.len() as u64, "réponse fournie", "réponses fournies"),
            count_noun(unanswered.len() as u64, "question", "questions")
        ));
    }
    for ((index, planned), raw) in unanswered.into_iter().zip(scripted_answers) {
        let place = format!("la question {} / {}", index + 1, details.plan.question_count());
        if let Some(problem) = answer_problem(&planned.payload, raw, &place) {
            return Some(problem);
        }
    }
    None
}

/// Ce qui empêche d'enregistrer `raw` comme réponse à `planned` : clé inconnue ou règle de
/// sélection du type de question. `None` si la réponse est acceptable.
fn answer_problem(payload: &nemo_app::QuestionPayload, raw: &str, place: &str) -> Option<String> {
    let keys: Vec<&str> = payload.options.iter().map(|option| option.key.as_str()).collect();
    let given = parse_quiz_answer(raw);
    if let Some(unknown) = given.iter().find(|given| !keys.contains(&given.as_str())) {
        return Some(format!(
            "réponse `{unknown}` inconnue pour {place} ; clés acceptées : {} (`-` pour passer)",
            keys.join(", "),
        ));
    }
    nemo_app::selection_rule_problem(payload, &given).map(|rule| {
        format!(
            "réponse `{raw}` refusée pour {place} : {rule} ; clés acceptées : {} (`-` pour passer)",
            keys.join(", "),
        )
    })
}

pub(crate) fn parse_quiz_answer(value: &str) -> Vec<String> {
    let value = value.trim();
    if value.is_empty() || value.eq_ignore_ascii_case("pass") || value == "-" {
        return Vec::new();
    }
    value
        .split(',')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(str::to_ascii_lowercase)
        .collect()
}

pub(crate) fn emit_quiz_session(json: bool, details: &nemo_app::QuizSessionDetails) -> Result<()> {
    let mut model = presentation_from_data(
        format!("Quiz {} · {}", details.session.id.short_ref(), details.session.state.label()),
        details,
    )?;
    let mut summary = presentation::KeyValueGroup::with_title("Session");
    summary
        .add("Cours", details.session.course_id.short_ref())
        .add("Réponses", format!("{}/{}", details.answers.len(), details.plan.question_count()));
    if let Some(grade) = &details.session.grade {
        summary.add(
            "Résultat",
            format!(
                "{}/{} · {} · durée {} ms",
                grade.correct_count,
                grade.total_count,
                format_percent(grade.percentage()),
                grade.elapsed_total_ms
            ),
        );
    }
    model.add_key_values(summary);

    if let Some(grade) = &details.session.grade {
        model.add_heading("Correction");
        let mut answers =
            presentation::PresentationTable::new(["Résultat", "Question", "Réponse attendue"])
                .with_status_columns([0]);
        for answer in &grade.answers {
            answers.add_row([
                if answer.is_correct { "Correct" } else { "Incorrect" }.to_owned(),
                answer.prompt.clone(),
                answer.correct_option_ids.join(", "),
            ]);
        }
        model.add_table(answers);
    } else if details.session.state == nemo_app::QuizSessionState::InProgress {
        model.add_paragraph(format!(
            "Session en cours ; reprise avec `{}`.",
            crate::cli::hints::quiz_resume(&details.session.id.short_ref())
        ));
    }

    emit_presentation(json, &model)
}

/// Date lisible, comme les autres tableaux de la ligne de commande.
fn format_session_instant(instant: &chrono::DateTime<chrono::Utc>) -> String {
    crate::cli::format_instant(instant)
}

pub(crate) fn emit_quiz_sessions(json: bool, sessions: &[nemo_app::QuizSession]) -> Result<()> {
    let mut model = presentation_from_data("Sessions de quiz", sessions)?;
    if sessions.is_empty() {
        model.add_paragraph("Aucune session de quiz enregistrée.");
        return emit_presentation(json, &model);
    }

    let completed = sessions
        .iter()
        .filter(|session| session.state == nemo_app::QuizSessionState::Completed)
        .count();
    let in_progress = sessions
        .iter()
        .filter(|session| session.state == nemo_app::QuizSessionState::InProgress)
        .count();
    let abandoned = sessions
        .iter()
        .filter(|session| session.state == nemo_app::QuizSessionState::Abandoned)
        .count();
    let mut summary = presentation::KeyValueGroup::with_title("Historique");
    summary
        .add("Total", sessions.len().to_string())
        .add("Terminées", completed.to_string())
        .add("En cours", in_progress.to_string())
        .add("Abandonnées", abandoned.to_string());
    model.add_key_values(summary);

    let mut table = presentation::PresentationTable::new([
        "Réf.",
        "État",
        "Résultat",
        "Démarrée le",
        "Terminée le",
    ])
    .with_status_columns([1]);
    for session in sessions {
        let (state_label, missing_grade) = match session.state {
            nemo_app::QuizSessionState::InProgress => ("en cours", "pas encore terminée"),
            nemo_app::QuizSessionState::Completed => ("terminée", "—"),
            nemo_app::QuizSessionState::Abandoned => ("abandonnée", "—"),
        };
        let score = session.grade.as_ref().map_or_else(
            || missing_grade.to_owned(),
            |grade| {
                format!(
                    "{} / {} · {}",
                    grade.correct_count,
                    grade.total_count,
                    format_percent(grade.percentage())
                )
            },
        );
        table.add_row([
            session.id.short_ref(),
            state_label.to_owned(),
            score,
            format_session_instant(&session.started_at),
            session.finished_at.as_ref().map_or_else(|| "—".to_owned(), format_session_instant),
        ]);
    }
    model.add_table(table);
    emit_presentation(json, &model)
}

pub(crate) fn emit_quiz_statistics(
    json: bool,
    statistics: &nemo_app::QuizStatistics,
    include_sessions: bool,
) -> Result<()> {
    let mut model =
        presentation_from_data(format!("Statistiques — {}", statistics.course_name), statistics)?;
    let total_attempts = statistics.history.questions.iter().map(|item| item.attempts).sum::<u32>();
    let total_correct =
        statistics.history.questions.iter().map(|item| item.correct_answers).sum::<u32>();
    let mut summary = presentation::KeyValueGroup::with_title("Résultat global");
    if total_attempts == 0 {
        model.add_paragraph("Aucune tentative terminée n'est encore comptabilisée.");
    } else {
        summary.add(
            "Réponses correctes",
            format!(
                "{total_correct}/{total_attempts} · {}",
                format_percent(f64::from(total_correct) * 100.0 / f64::from(total_attempts))
            ),
        );
        model.add_key_values(summary);
    }

    model.add_heading("Par notion");
    let mut topic_performances = statistics.history.topics.iter().collect::<Vec<_>>();
    topic_performances.sort_by_key(|item| item.accuracy_basis_points().unwrap_or(u16::MAX));
    if topic_performances.is_empty() {
        model.add_paragraph("Aucune donnée thématique.");
    } else {
        let mut table =
            presentation::PresentationTable::new(["Notion", "Bonnes / tentatives", "Exactitude"]);
        for performance in topic_performances {
            let name = statistics
                .topics
                .iter()
                .find(|topic| topic.id == performance.topic_id)
                .map_or_else(|| performance.topic_id.short_ref(), |topic| topic.name.clone());
            let accuracy = performance
                .accuracy_basis_points()
                .map_or_else(|| "—".to_owned(), |value| format_percent(f64::from(value) / 100.0));
            table.add_row([
                name,
                format!("{}/{}", performance.correct_answers, performance.attempts),
                accuracy,
            ]);
        }
        model.add_table(table);
    }

    model.add_heading("Par question (versions distinctes)");
    let mut question_performances = statistics.history.questions.iter().collect::<Vec<_>>();
    question_performances.sort_by_key(|item| item.accuracy_basis_points().unwrap_or(u16::MAX));
    if question_performances.is_empty() {
        model.add_paragraph("Aucune question comptabilisée.");
    } else {
        let mut table =
            presentation::PresentationTable::new(["Question", "Bonnes / tentatives", "Exactitude"]);
        for question in question_performances {
            let accuracy = question
                .accuracy_basis_points()
                .map_or_else(|| "—".to_owned(), |value| format_percent(f64::from(value) / 100.0));
            table.add_row([
                format!(
                    "{} · version {}",
                    question.question_id.short_ref(),
                    question.version_id.short_ref()
                ),
                format!("{}/{}", question.correct_answers, question.attempts),
                accuracy,
            ]);
        }
        model.add_table(table);
    }

    if include_sessions {
        model.add_heading("Sessions");
        if statistics.sessions.is_empty() {
            model.add_paragraph("Aucune session.");
        } else {
            let mut table = presentation::PresentationTable::new(["Session", "État", "Résultat"])
                .with_status_columns([1]);
            for session in &statistics.sessions {
                let score = session.grade.as_ref().map_or_else(
                    || "—".to_owned(),
                    |grade| {
                        format!(
                            "{}/{} ({})",
                            grade.correct_count,
                            grade.total_count,
                            format_percent(grade.percentage())
                        )
                    },
                );
                table.add_row([session.id.short_ref(), session.state.label().to_owned(), score]);
            }
            model.add_table(table);
        }
    }

    emit_presentation(json, &model)
}

/// En-tête de l'importeur Anki : séparateur, champs HTML et colonne des tags déclarés, pour
/// que l'import n'exige aucun réglage manuel.
const ANKI_EXPORT_HEADER: &str = "#separator:tab\n#html:true\n#tags column:3\n";

pub(crate) fn write_anki_export(path: &Path, cards: &[nemo_app::AnkiExportCard]) -> Result<()> {
    let mut contents = String::from(ANKI_EXPORT_HEADER);
    for card in cards {
        let front = anki_tsv_field(&card.front);
        let back = anki_tsv_field(&card.back);
        let tags = card.tags.iter().map(|tag| anki_tsv_field(tag)).collect::<Vec<_>>().join(" ");
        contents.push_str(&format!("{front}\t{back}\t{tags}\n"));
    }
    // Création sans écrasement, droits 0600 et suppression d'un fichier partiel sur erreur.
    write_new_export(path, contents.as_bytes())
}

pub(crate) fn anki_tsv_field(value: &str) -> String {
    let escaped = value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        // Un champ qui commence par `"` serait lu comme champ CSV entre guillemets.
        .replace('"', "&quot;")
        .replace('\t', " ")
        .replace("\r\n", "<br>")
        .replace('\r', "")
        .replace('\n', "<br>");
    // Une ligne qui commence par `#` serait lue comme commentaire ou en-tête par Anki.
    match escaped.strip_prefix('#') {
        Some(rest) => format!("&#35;{rest}"),
        None => escaped,
    }
}

#[cfg(test)]
mod tests {
    use super::escape_pauses_quiz;
    use crate::cli::interactions::SelectionCancelled;

    #[test]
    fn escape_ends_the_quiz_normally_but_other_errors_keep_their_outcome() {
        assert!(escape_pauses_quiz(Err(SelectionCancelled.into())).is_ok());
        assert!(
            escape_pauses_quiz(Err(anyhow::Error::from(SelectionCancelled).context("x"))).is_ok()
        );
        assert!(escape_pauses_quiz(Ok(())).is_ok());
        assert!(escape_pauses_quiz(Err(nemo_shutdown::Interrupted.into())).is_err());
        assert!(escape_pauses_quiz(Err(anyhow::anyhow!("boom"))).is_err());
    }
}

#[cfg(test)]
mod answer_problem_tests {
    use super::answer_problem;

    fn payload(question_type: &str) -> Result<nemo_app::QuestionPayload, serde_json::Error> {
        serde_json::from_value(serde_json::json!({
            "prompt": "Quelles réponses ?",
            "question_type": question_type,
            "options": [
                {"key": "a", "text": "Un"},
                {"key": "b", "text": "Deux"},
                {"key": "c", "text": "Trois"}
            ],
            "correct_option_ids": ["a", "b"],
            "explanation": "Parce que.",
            "topic_ids": [],
            "evidence": []
        }))
    }

    #[test]
    fn a_typo_on_a_multiple_answer_is_explained_instead_of_ending_the_quiz()
    -> Result<(), Box<dyn std::error::Error>> {
        let payload = payload("multi_select")?;
        let problem = answer_problem(&payload, "z", "la question 1 / 2").ok_or("un refus")?;
        assert!(problem.contains("réponse `z` inconnue pour la question 1 / 2"), "{problem}");
        assert!(problem.contains("clés acceptées : a, b, c"), "{problem}");
        // Échap tapé dans la ligne n'arrive plus ici : la saisie le refuse avant.
        assert!(answer_problem(&payload, "a, b", "la question 1 / 2").is_none());
        assert!(answer_problem(&payload, "", "la question 1 / 2").is_none());
        Ok(())
    }
}
