use super::*;

pub(crate) fn run_quiz_flow(
    app: &NemoApp,
    mut details: nemo_app::QuizSessionDetails,
    scripted_answers: &[String],
    interactive: bool,
    json: bool,
) -> Result<()> {
    if details.session.state == nemo_app::QuizSessionState::Completed {
        if json {
            emit(true, &details)?;
        } else {
            print_quiz_session(&details);
        }
        return Ok(());
    }
    if details.session.state == nemo_app::QuizSessionState::Abandoned {
        bail!(
            "la session {} est abandonnée et ne peut pas être reprise",
            details.session.id.short_ref()
        );
    }

    let unanswered_count = details
        .plan
        .ordered_questions
        .iter()
        .filter(|planned| {
            !details.answers.iter().any(|answer| answer.question_id == planned.question_id)
        })
        .count();
    if scripted_answers.len() > unanswered_count {
        bail!(
            "{} réponses fournies pour seulement {} question(s) sans réponse",
            scripted_answers.len(),
            unanswered_count
        );
    }
    let mut script_index = 0_usize;
    for (index, planned) in details.plan.ordered_questions.iter().enumerate() {
        if details.answers.iter().any(|answer| answer.question_id == planned.question_id) {
            continue;
        }
        let scripted = scripted_answers.get(script_index);
        if scripted.is_none() && !interactive {
            break;
        }
        if !json {
            println!(
                "\nQuestion {} / {} · {} · v{}",
                index + 1,
                details.plan.question_count(),
                planned.payload.question_type,
                planned.version_no
            );
            println!("{}", planned.payload.prompt);
            for option in &planned.payload.options {
                println!("  {}. {}", option.key, option.text);
            }
        }
        let started = Instant::now();
        let raw_answer = match scripted {
            Some(value) => value.clone(),
            None => prompt_line(if planned.payload.question_type == QuestionType::MultiSelect {
                "Réponse (plusieurs clés séparées par des virgules, vide pour passer) > "
            } else {
                "Réponse (clé, vide pour passer) > "
            })?,
        };
        let selected_option_ids = parse_quiz_answer(&raw_answer);
        let elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        let answer = QuizAnswer {
            question_id: planned.question_id,
            version_id: planned.version_id,
            selected_option_ids,
            elapsed_ms: Some(elapsed_ms),
            answered_at: Utc::now(),
        };
        let graded = app.answer_quiz(details.session.id, &answer)?;
        if !json {
            println!(
                "{}",
                if graded.is_correct {
                    "✓ Bonne réponse"
                } else {
                    "✗ Réponse incorrecte ou passée"
                }
            );
            println!("{}", graded.explanation);
        }
        if scripted.is_some() {
            script_index += 1;
        }
    }

    details = app.show_quiz_session(&details.session.id.short_ref())?;
    if details.answers.len() == details.plan.question_count() {
        let completed = app.finish_quiz(details.session.id)?;
        if json {
            emit(true, &completed)?;
        } else {
            print_quiz_session(&completed);
        }
    } else if json {
        emit(true, &details)?;
    } else {
        let remaining = details.plan.question_count().saturating_sub(details.answers.len());
        println!(
            "\nSession {} enregistrée ; {} question(s) restante(s).",
            details.session.id.short_ref(),
            remaining
        );
        println!("Reprise : nemo quiz resume {}", details.session.id.short_ref());
    }
    Ok(())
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

pub(crate) fn print_quiz_session(details: &nemo_app::QuizSessionDetails) {
    print!(
        "{}",
        pretty::heading(&format!(
            "Quiz {} · {}",
            details.session.id.short_ref(),
            details.session.state.as_str()
        ))
    );
    print!("{}", pretty::label_value("Cours", &details.session.course_id.short_ref()));
    print!(
        "{}",
        pretty::label_value(
            "Réponses",
            &format!("{}/{}", details.answers.len(), details.plan.question_count()),
        )
    );
    if let Some(grade) = &details.session.grade {
        print!(
            "{}",
            pretty::label_value(
                "Résultat",
                &format!(
                    "{}/{} · {:.2}% · durée {} ms",
                    grade.correct_count,
                    grade.total_count,
                    grade.percentage(),
                    grade.elapsed_total_ms
                ),
            )
        );
        for answer in &grade.answers {
            let result = if answer.is_correct { "Correct" } else { "Incorrect" };
            println!("{} {}", pretty::status_label(result), answer.prompt);
            if !answer.is_correct {
                print!(
                    "{}",
                    pretty::label_value("  Attendu", &answer.correct_option_ids.join(", "))
                );
            }
        }
    } else if details.session.state == nemo_app::QuizSessionState::InProgress {
        println!(
            "{}",
            pretty::status_label(&format!(
                "Session en cours ; reprise avec `nemo quiz resume {}`.",
                details.session.id.short_ref()
            ))
        );
    }
}

pub(crate) fn print_quiz_statistics(statistics: &nemo_app::QuizStatistics, include_sessions: bool) {
    print!("{}", pretty::heading(&format!("Statistiques — {}", statistics.course_name)));
    let total_attempts = statistics.history.questions.iter().map(|item| item.attempts).sum::<u32>();
    let total_correct =
        statistics.history.questions.iter().map(|item| item.correct_answers).sum::<u32>();
    if total_attempts == 0 {
        println!(
            "{}",
            pretty::status_label("Aucune tentative terminée n'est encore comptabilisée.")
        );
    } else {
        print!(
            "{}",
            pretty::label_value(
                "Réponses correctes",
                &format!(
                    "{total_correct}/{total_attempts} · {:.2}%",
                    f64::from(total_correct) * 100.0 / f64::from(total_attempts)
                ),
            )
        );
    }
    println!("\nPar notion");
    if statistics.history.topics.is_empty() {
        println!("  Aucune donnée thématique.");
    }
    let mut topic_performances = statistics.history.topics.iter().collect::<Vec<_>>();
    topic_performances.sort_by_key(|item| item.accuracy_basis_points().unwrap_or(u16::MAX));
    let topic_rows = topic_performances
        .iter()
        .map(|performance| {
            let name = statistics
                .topics
                .iter()
                .find(|topic| topic.id == performance.topic_id)
                .map_or_else(|| performance.topic_id.short_ref(), |topic| topic.name.clone());
            let accuracy = performance.accuracy_basis_points().map_or_else(
                || "—".to_owned(),
                |value| format!("{:.2}%", f64::from(value) / 100.0),
            );
            vec![
                name,
                format!("{}/{}", performance.correct_answers, performance.attempts),
                accuracy,
            ]
        })
        .collect::<Vec<_>>();
    if !topic_rows.is_empty() {
        print!(
            "{}",
            pretty::render_table(
                &["Notion", "Bonnes / tentatives", "Exactitude"],
                &topic_rows,
                &[]
            )
        );
    }

    println!("\nPar question (versions distinctes)");
    let mut question_performances = statistics.history.questions.iter().collect::<Vec<_>>();
    question_performances.sort_by_key(|item| item.accuracy_basis_points().unwrap_or(u16::MAX));
    let question_rows = question_performances
        .iter()
        .map(|question| {
            let accuracy = question.accuracy_basis_points().map_or_else(
                || "—".to_owned(),
                |value| format!("{:.2}%", f64::from(value) / 100.0),
            );
            vec![
                format!(
                    "{} · v{}",
                    question.question_id.short_ref(),
                    question.version_id.short_ref()
                ),
                format!("{}/{}", question.correct_answers, question.attempts),
                accuracy,
            ]
        })
        .collect::<Vec<_>>();
    if question_rows.is_empty() {
        println!("  Aucune question comptabilisée.");
    } else {
        print!(
            "{}",
            pretty::render_table(
                &["Question", "Bonnes / tentatives", "Exactitude"],
                &question_rows,
                &[]
            )
        );
    }
    if include_sessions {
        println!("\nSessions");
        let session_rows = statistics
            .sessions
            .iter()
            .map(|session| {
                let score = session.grade.as_ref().map_or_else(
                    || "—".to_owned(),
                    |grade| {
                        format!(
                            "{}/{} ({:.2}%)",
                            grade.correct_count,
                            grade.total_count,
                            grade.percentage()
                        )
                    },
                );
                vec![session.id.short_ref(), session.state.as_str().to_owned(), score]
            })
            .collect::<Vec<_>>();
        if session_rows.is_empty() {
            println!("  Aucune session.");
        } else {
            print!(
                "{}",
                pretty::render_table(&["Session", "État", "Résultat"], &session_rows, &[1])
            );
        }
    }
}

pub(crate) fn write_anki_export(path: &Path, cards: &[nemo_app::AnkiExportCard]) -> Result<()> {
    let mut file =
        OpenOptions::new().write(true).create_new(true).open(path).with_context(|| {
            format!("création du fichier Anki sans écrasement {}", path.display())
        })?;
    for card in cards {
        let front = anki_tsv_field(&card.front);
        let back = anki_tsv_field(&card.back);
        let tags = card.tags.iter().map(|tag| anki_tsv_field(tag)).collect::<Vec<_>>().join(" ");
        writeln!(file, "{front}\t{back}\t{tags}")?;
    }
    file.sync_all()?;
    Ok(())
}

pub(crate) fn anki_tsv_field(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('\t', " ")
        .replace("\r\n", "<br>")
        .replace('\r', "")
        .replace('\n', "<br>")
}
