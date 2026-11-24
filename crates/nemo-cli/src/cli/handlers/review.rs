use super::*;

pub(crate) fn print_review_iteration_history(iterations: &[nemo_app::ReviewIteration]) {
    if iterations.is_empty() {
        println!("{}", pretty::status_label("Aucune itération enregistrée."));
        return;
    }
    print!("{}", pretty::heading("Historique des revues"));
    let rows = iterations
        .iter()
        .map(|iteration| {
            vec![
                iteration.id.short_ref(),
                iteration.kind.to_string(),
                iteration.state.to_string(),
                format!("{}/{}", iteration.decided_count(), iteration.items.len()),
                iteration.title.clone(),
            ]
        })
        .collect::<Vec<_>>();
    print!(
        "{}",
        pretty::render_table(&["Réf.", "Type", "État", "Décisions", "Titre"], &rows, &[2],)
    );
    for iteration in iterations {
        if iteration.items.iter().any(|item| item.selected_option.is_some()) {
            println!("\nDécisions — {}", iteration.id.short_ref());
        }
        for item in &iteration.items {
            if let Some(option) = item.selected_option.as_deref() {
                print!("    {} → {}", item.title, option);
                if let Some(payload) = item.selection_payload.as_ref() {
                    if let Some(text) = payload.get("text").and_then(serde_json::Value::as_str) {
                        print!(" · Avis : {text}");
                    }
                    if let Some(reason) = payload.get("reason").and_then(serde_json::Value::as_str)
                    {
                        print!(" · Motif : {reason}");
                    }
                    if let Some(content) =
                        payload.get("content").and_then(serde_json::Value::as_str)
                    {
                        print!(" · Correction : {content}");
                    }
                    if let Some(latex) = payload.get("latex").and_then(serde_json::Value::as_str) {
                        print!(" · LaTeX : {latex}");
                    }
                    if let Some(explanation) =
                        payload.get("explanation").and_then(serde_json::Value::as_str)
                    {
                        print!(" · Explication : {explanation}");
                    }
                }
                println!();
            }
        }
    }
}

pub(crate) fn print_review_item_details(details: &serde_json::Value) {
    let Some(object) = details.as_object() else {
        return;
    };
    for (key, label) in [
        ("question_type", "Type de question"),
        ("prompt", "Question"),
        ("suggested_label", "Notion proposée"),
        ("reason", "Justification proposée"),
        ("content", "Contenu proposé"),
        ("latex", "Formule LaTeX"),
        ("explanation", "Explication"),
        ("review_state", "État actuel"),
        ("review_reason", "Motif actuel"),
    ] {
        if let Some(value) = object.get(key).and_then(serde_json::Value::as_str) {
            println!("  {label} : {value}");
        }
    }
    if let Some(version_no) = object.get("version_no").and_then(serde_json::Value::as_u64) {
        println!("  Version : v{version_no}");
    }
    if let Some(options) = object.get("options").and_then(serde_json::Value::as_array) {
        println!("  Choix proposés :");
        for option in options {
            let Some(option) = option.as_object() else {
                continue;
            };
            let key = option.get("key").and_then(serde_json::Value::as_str).unwrap_or("?");
            let text =
                option.get("text").and_then(serde_json::Value::as_str).unwrap_or("(texte absent)");
            let correctness =
                if option.get("is_correct").and_then(serde_json::Value::as_bool).unwrap_or(false) {
                    " · bonne réponse"
                } else {
                    ""
                };
            println!("    [{key}] {text}{correctness}");
        }
    }
    if let Some(correct_option_ids) =
        object.get("correct_option_ids").and_then(serde_json::Value::as_array)
    {
        let values =
            correct_option_ids.iter().filter_map(serde_json::Value::as_str).collect::<Vec<_>>();
        if !values.is_empty() {
            println!("  Clé attendue : {}", values.join(", "));
        }
    }
    if let Some(confidence) = object.get("confidence").and_then(serde_json::Value::as_f64) {
        println!("  Confiance indicative : {:.0} %", confidence * 100.0);
    }
    if let Some(topic_id) = object.get("suggested_topic_id").and_then(serde_json::Value::as_str) {
        let reference = short_ref_from_str(topic_id).unwrap_or_else(|| topic_id.to_owned());
        println!("  Notion canonique cible : {reference}");
    }
    if let Some(topic_ids) = object
        .get("topic_ids")
        .and_then(serde_json::Value::as_array)
        .filter(|values| !values.is_empty())
    {
        let references = topic_ids
            .iter()
            .filter_map(serde_json::Value::as_str)
            .map(|value| short_ref_from_str(value).unwrap_or_else(|| value.to_owned()))
            .collect::<Vec<_>>()
            .join(", ");
        println!("  Notions liées : {references}");
    }
    if let Some(evidence_items) = object
        .get("evidence")
        .and_then(serde_json::Value::as_array)
        .filter(|values| !values.is_empty())
    {
        println!("  Preuves :");
        for (index, evidence) in evidence_items.iter().enumerate() {
            let Some(evidence) = evidence.as_object() else {
                continue;
            };
            let resource = evidence
                .get("resource_id")
                .or_else(|| evidence.get("material_id"))
                .and_then(serde_json::Value::as_str)
                .map(|value| short_ref_from_str(value).unwrap_or_else(|| value.to_owned()))
                .unwrap_or_else(|| "ressource inconnue".to_owned());
            let mut location = Vec::new();
            if let Some(page) = evidence.get("page_number").and_then(serde_json::Value::as_u64) {
                location.push(format!("page {page}"));
            }
            if let Some(pages) = evidence.get("page_numbers").and_then(serde_json::Value::as_array)
            {
                let values = pages
                    .iter()
                    .filter_map(serde_json::Value::as_u64)
                    .map(|page| page.to_string())
                    .collect::<Vec<_>>();
                if !values.is_empty() {
                    location.push(format!("pages {}", values.join(", ")));
                }
            }
            if let (Some(start), Some(end)) = (
                evidence.get("start_ms").and_then(serde_json::Value::as_u64),
                evidence.get("end_ms").and_then(serde_json::Value::as_u64),
            ) {
                location.push(format!(
                    "{}–{}",
                    format_transcript_timestamp(start, ','),
                    format_transcript_timestamp(end, ',')
                ));
            }
            let location = if location.is_empty() {
                String::new()
            } else {
                format!(" · {}", location.join(" · "))
            };
            println!("    {}. {}{}", index + 1, resource, location);
            if let Some(quote) =
                evidence.get("quote_or_excerpt").and_then(serde_json::Value::as_str)
            {
                let excerpt = quote.chars().take(500).collect::<String>();
                println!(
                    "       «{}{}»",
                    excerpt,
                    if quote.chars().count() > 500 { "…" } else { "" }
                );
            }
        }
    }
}

pub(crate) fn print_review_iteration(iteration: &nemo_app::ReviewIteration) {
    print!("{}", pretty::heading(&iteration.title));
    print!(
        "{}",
        pretty::label_value(
            "Itération",
            &format!(
                "{} · type {} · état {}",
                iteration.id.short_ref(),
                iteration.kind,
                iteration.state
            ),
        )
    );
    print!(
        "{}",
        pretty::label_value(
            "Progression",
            &format!(
                "{}/{} choix · {} restant(s)",
                iteration.decided_count(),
                iteration.items.len(),
                iteration.pending_count()
            ),
        )
    );
    if iteration.state == nemo_app::ReviewIterationState::AwaitingConfirmation {
        println!();
        print!("{}", pretty::heading("Récapitulatif des décisions"));
        for (index, item) in iteration.items.iter().enumerate() {
            let choice = item.selected_option.as_deref().unwrap_or("sans choix");
            print!(
                "{}",
                pretty::label_value(
                    &format!("{}. {} → {}", index + 1, item.title, choice),
                    &item.summary,
                )
            );
            if let Some(payload) = item.selection_payload.as_ref() {
                if let Some(text) = payload.get("text").and_then(serde_json::Value::as_str) {
                    print!("{}", pretty::label_value("Avis", text));
                }
                if let Some(reason) = payload.get("reason").and_then(serde_json::Value::as_str) {
                    print!("{}", pretty::label_value("Motif", reason));
                }
                if let Some(content) = payload.get("content").and_then(serde_json::Value::as_str) {
                    print!("{}", pretty::label_value("Correction", content));
                }
                if let Some(latex) = payload.get("latex").and_then(serde_json::Value::as_str) {
                    print!("{}", pretty::label_value("LaTeX", latex));
                }
                if let Some(explanation) =
                    payload.get("explanation").and_then(serde_json::Value::as_str)
                {
                    print!("{}", pretty::label_value("Explication", explanation));
                }
            }
        }
        println!();
        print!(
            "{}",
            pretty::label_value(
                "Actions",
                "`nemo iter confirm --yes` · `nemo iter revise` · `nemo iter all <option>` · `nemo iter pause` · `nemo iter history`",
            )
        );
        return;
    }
    if let Some(item) = iteration.current_item() {
        println!();
        print!(
            "{}",
            pretty::heading(&format!(
                "Élément {}/{} — {}",
                iteration.cursor + 1,
                iteration.items.len(),
                item.title
            ))
        );
        println!("{}", item.summary);
        print_review_item_details(&item.details);
        if let Some(selected) = item.selected_option.as_deref() {
            print!(
                "{}",
                pretty::label_value(
                    "Dernier choix",
                    &format!("{selected} (Entrée pour le conserver)")
                )
            );
        }
        for option in &item.options {
            println!(
                "  [{}] {}{} — {}",
                option.key,
                option.label,
                if option.recommended { " · recommandé" } else { "" },
                option.description.as_deref().unwrap_or("")
            );
        }
    }
    println!();
    print!(
        "{}",
        pretty::label_value(
            "Commandes",
            "`nemo iter resume` · `nemo iter pause` · `nemo iter show`",
        )
    );
}

pub(crate) fn run_review_iteration_interactive(app: &NemoApp) -> Result<()> {
    loop {
        let Some(iteration) = app.current_review_iteration()? else {
            println!("Aucune itération ouverte.");
            return Ok(());
        };
        match iteration.state {
            nemo_app::ReviewIterationState::Suspended => {
                let _iteration = app.resume_review_iteration()?;
            }
            nemo_app::ReviewIterationState::AwaitingConfirmation => {
                print_review_iteration(&iteration);
                println!(
                    "\nTout est correct ? [o] confirmer · [r] revoir les choix · [t] appliquer une action groupée · [s] suspendre · [x] annuler"
                );
                let answer = prompt_line("Récapitulatif > ")?.to_ascii_lowercase();
                match answer.as_str() {
                    "o" | "oui" => {
                        if prompt_yes_no("Appliquer définitivement toutes les décisions ?")? {
                            let completed = app.confirm_review_iteration()?;
                            println!(
                                "Revue confirmée : {} éléments traités.",
                                completed.items.len()
                            );
                            return Ok(());
                        }
                    }
                    "r" | "revoir" => {
                        let _iteration = app.reopen_review_iteration(None)?;
                    }
                    "t" | "tout" => {
                        let bulk_key = if iteration
                            .items
                            .iter()
                            .all(|item| item.options.iter().any(|option| option.key == "accept"))
                        {
                            "accept"
                        } else if iteration
                            .items
                            .iter()
                            .all(|item| item.options.iter().any(|option| option.key == "approve"))
                        {
                            "approve"
                        } else {
                            anyhow::bail!(
                                "aucune action positive commune ; utilisez `nemo iter all <option>`"
                            );
                        };
                        let _iteration = app.choose_all_review_iteration_items(bulk_key)?;
                    }
                    "s" | "suspendre" | "q" => {
                        let paused = app.suspend_review_iteration()?;
                        println!(
                            "Itération suspendue : {}. Reprise avec `nemo iter resume`.",
                            paused.id.short_ref()
                        );
                        return Ok(());
                    }
                    "x" | "annuler" => {
                        let cancelled = app.cancel_review_iteration()?;
                        println!("Itération annulée : {}.", cancelled.id.short_ref());
                        return Ok(());
                    }
                    _ => eprintln!("Choix invalide ; le récapitulatif est conservé."),
                }
            }
            nemo_app::ReviewIterationState::InProgress => {
                let Some(item) = iteration.current_item() else {
                    anyhow::bail!("itération incohérente : curseur sans élément courant");
                };
                println!("\n{}", iteration.title);
                println!(
                    "Élément {}/{} — {}",
                    iteration.cursor + 1,
                    iteration.items.len(),
                    item.title
                );
                println!("{}", item.summary);
                print_review_item_details(&item.details);
                if let Some(selected) = item.selected_option.as_deref() {
                    println!(
                        "Dernier choix : {selected} · Entrée conserve le choix et la réponse."
                    );
                }
                if let Some(payload) = item.selection_payload.as_ref() {
                    if let Some(text) = payload.get("text").and_then(serde_json::Value::as_str) {
                        println!("Dernier avis : {text}");
                    }
                    if let Some(reason) = payload.get("reason").and_then(serde_json::Value::as_str)
                    {
                        println!("Dernier motif : {reason}");
                    }
                    if let Some(content) =
                        payload.get("content").and_then(serde_json::Value::as_str)
                    {
                        println!("Dernier contenu corrigé : {content}");
                    }
                    if let Some(latex) = payload.get("latex").and_then(serde_json::Value::as_str) {
                        println!("Dernier LaTeX corrigé : {latex}");
                    }
                    if let Some(explanation) =
                        payload.get("explanation").and_then(serde_json::Value::as_str)
                    {
                        println!("Dernière explication corrigée : {explanation}");
                    }
                }
                for option in &item.options {
                    println!(
                        "  [{}] {}{} — {}",
                        option.key,
                        option.label,
                        if option.recommended { " · recommandé" } else { "" },
                        option.description.as_deref().unwrap_or("")
                    );
                }
                let answer = prompt_line("Choix (clé, Entrée = conserver, p = suspendre) > ")?;
                if answer.eq_ignore_ascii_case("p")
                    || answer.eq_ignore_ascii_case("pause")
                    || answer.eq_ignore_ascii_case("q")
                {
                    let paused = app.suspend_review_iteration()?;
                    println!(
                        "Itération suspendue : {}. Reprise avec `nemo iter resume`.",
                        paused.id.short_ref()
                    );
                    return Ok(());
                }
                let reuse_previous = answer.is_empty();
                let selected = if reuse_previous {
                    item.selected_option.clone().ok_or_else(|| {
                        anyhow::anyhow!("aucun choix précédent ; sélectionnez une option")
                    })?
                } else {
                    let normalized = answer.to_ascii_lowercase();
                    let matches = item
                        .options
                        .iter()
                        .filter(|option| {
                            option.key == normalized || option.key.starts_with(&normalized)
                        })
                        .map(|option| option.key.as_str())
                        .collect::<Vec<_>>();
                    match matches.as_slice() {
                        [only] => (*only).to_owned(),
                        [] => anyhow::bail!("option inconnue `{answer}`"),
                        _ => anyhow::bail!(
                            "préfixe ambigu `{answer}` ; choisissez une clé complète : {}",
                            matches.join(", ")
                        ),
                    }
                };
                let payload = if reuse_previous {
                    item.selection_payload.clone()
                } else {
                    match selected.as_str() {
                        "respond" => {
                            let response = prompt_line("Votre avis / réponse > ")?;
                            if response.trim().is_empty() {
                                anyhow::bail!("la réponse ne peut pas être vide");
                            }
                            Some(serde_json::json!({"text": response}))
                        }
                        "correct" => {
                            let content = prompt_line("Contenu corrigé (vide pour conserver) > ")?;
                            let latex = prompt_line("LaTeX corrigé (vide pour conserver) > ")?;
                            let explanation =
                                prompt_line("Explication corrigée (vide pour conserver) > ")?;
                            let mut fields = serde_json::Map::new();
                            if !content.trim().is_empty() {
                                fields.insert(
                                    "content".to_owned(),
                                    serde_json::Value::String(content),
                                );
                            }
                            if !latex.trim().is_empty() {
                                fields.insert("latex".to_owned(), serde_json::Value::String(latex));
                            }
                            if !explanation.trim().is_empty() {
                                fields.insert(
                                    "explanation".to_owned(),
                                    serde_json::Value::String(explanation),
                                );
                            }
                            if fields.is_empty() {
                                anyhow::bail!(
                                    "aucun champ corrigé ; le choix n'a pas été enregistré"
                                );
                            }
                            Some(serde_json::Value::Object(fields))
                        }
                        "reject" if iteration.kind == "digest_items" => {
                            let reason = prompt_line("Motif du rejet > ")?;
                            if reason.trim().is_empty() {
                                anyhow::bail!("le motif de rejet ne peut pas être vide");
                            }
                            Some(serde_json::json!({"reason": reason}))
                        }
                        "reject" if iteration.kind == "question_versions" => {
                            let reason = prompt_line("Motif du rejet (facultatif) > ")?;
                            if reason.trim().is_empty() {
                                None
                            } else {
                                Some(serde_json::json!({"reason": reason}))
                            }
                        }
                        _ => None,
                    }
                };
                app.choose_review_iteration_item(&item.item_ref, &selected, payload)?;
            }
            nemo_app::ReviewIterationState::Completed
            | nemo_app::ReviewIterationState::Cancelled => {
                println!("Cette itération est déjà terminée.");
                return Ok(());
            }
        }
    }
}
