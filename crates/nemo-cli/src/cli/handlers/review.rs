use super::*;

pub(crate) fn emit_review_iteration_history(
    json: bool,
    iterations: &[nemo_app::ReviewIteration],
) -> Result<()> {
    let mut model = presentation_from_data("Historique des revues", iterations)?;
    if iterations.is_empty() {
        model.add_paragraph("Aucune itération enregistrée.");
        return emit_presentation(json, &model);
    }

    let mut table = presentation::PresentationTable::new([
        "Réf.",
        "Type",
        "État",
        "Décisions",
        "Titre",
    ])
    .with_status_columns([2]);
    for iteration in iterations {
        table.add_row([
            iteration.id.short_ref(),
            iteration.kind.clone(),
            iteration.state.to_string(),
            format!("{}/{}", iteration.decided_count(), iteration.items.len()),
            iteration.title.clone(),
        ]);
    }
    model.add_table(table);

    for iteration in iterations {
        let decisions = iteration
            .items
            .iter()
            .filter_map(|item| item.selected_option.as_deref().map(|option| (item, option)))
            .collect::<Vec<_>>();
        if decisions.is_empty() {
            continue;
        }
        model.add_heading(format!("Décisions — {}", iteration.id.short_ref()));
        let mut table = presentation::PresentationTable::new(["Élément", "Choix", "Détails"]);
        for (item, option) in decisions {
            table.add_row([
                item.title.clone(),
                option.to_owned(),
                review_selection_summary(item.selection_payload.as_ref()),
            ]);
        }
        model.add_table(table);
    }

    emit_presentation(json, &model)
}

pub(crate) fn emit_review_iteration(json: bool, iteration: &nemo_app::ReviewIteration) -> Result<()> {
    let mut model = presentation_from_data(iteration.title.clone(), iteration)?;
    let mut summary = presentation::KeyValueGroup::with_title("Itération");
    summary
        .add("Référence", iteration.id.short_ref())
        .add("Type", iteration.kind.clone())
        .add("État", iteration.state.to_string())
        .add(
            "Progression",
            format!(
                "{}/{} choix · {} restant(s)",
                iteration.decided_count(),
                iteration.items.len(),
                iteration.pending_count()
            ),
        );
    model.add_key_values(summary);

    if iteration.state == nemo_app::ReviewIterationState::AwaitingConfirmation {
        model.add_heading("Récapitulatif des décisions");
        let mut table = presentation::PresentationTable::new(["Élément", "Choix", "Résumé"]);
        for item in &iteration.items {
            table.add_row([
                item.title.clone(),
                item.selected_option.as_deref().unwrap_or("sans choix").to_owned(),
                item.summary.clone(),
            ]);
        }
        model.add_table(table);
        for item in &iteration.items {
            if let Some(payload) = item.selection_payload.as_ref() {
                add_review_selection_details(&mut model, &item.title, payload);
            }
        }
        model.add_paragraph(
            "Actions : `nemo iter confirm --yes` · `nemo iter revise` · `nemo iter all <option>` · `nemo iter pause` · `nemo iter history`",
        );
        return emit_presentation(json, &model);
    }

    if let Some(item) = iteration.current_item() {
        model.add_heading(format!(
            "Élément {}/{} — {}",
            iteration.cursor + 1,
            iteration.items.len(),
            item.title
        ));
        model.add_paragraph(item.summary.clone());
        let details = presentation::presentation_model(&item.details);
        for section in details.sections {
            model.sections.push(section);
        }
        if let Some(selected) = item.selected_option.as_deref() {
            let mut selected_group = presentation::KeyValueGroup::new();
            selected_group.add("Dernier choix", format!("{selected} (Entrée pour le conserver)"));
            model.add_key_values(selected_group);
        }
        let mut options = presentation::PresentationTable::new([
            "Clé",
            "Choix",
            "Recommandé",
            "Description",
        ]);
        for option in &item.options {
            options.add_row([
                option.key.clone(),
                option.label.clone(),
                if option.recommended { "oui" } else { "non" }.to_owned(),
                option.description.clone().unwrap_or_default(),
            ]);
        }
        model.add_table(options);
    }

    model.add_paragraph("Commandes : `nemo iter resume` · `nemo iter pause` · `nemo iter show`");
    emit_presentation(json, &model)
}

fn emit_review_item_details(details: &serde_json::Value) -> Result<()> {
    let model = presentation::presentation_model(details);
    emit_presentation(false, &model)
}

fn review_selection_summary(payload: Option<&serde_json::Value>) -> String {
    let Some(payload) = payload else {
        return String::new();
    };
    ["text", "reason", "content", "latex", "explanation"]
        .into_iter()
        .filter_map(|key| payload.get(key).and_then(serde_json::Value::as_str))
        .collect::<Vec<_>>()
        .join(" · ")
}

fn add_review_selection_details(
    model: &mut presentation::PresentationModel,
    title: &str,
    payload: &serde_json::Value,
) {
    let mut group = presentation::KeyValueGroup::with_title(title);
    for (key, label) in [
        ("text", "Avis"),
        ("reason", "Motif"),
        ("content", "Correction"),
        ("latex", "LaTeX"),
        ("explanation", "Explication"),
    ] {
        if let Some(value) = payload.get(key).and_then(serde_json::Value::as_str) {
            group.add(label, value);
        }
    }
    if !group.pairs.is_empty() {
        model.add_key_values(group);
    }
}

pub(crate) fn run_review_iteration_interactive(app: &NemoApp) -> Result<()> {
    loop {
        let Some(iteration) = app
            .current_review_iteration_use_case(&CurrentReviewIterationInput {})?
            .data
        else {
            crate::nemo_println!("Aucune itération ouverte.");
            return Ok(());
        };
        match iteration.state {
            nemo_app::ReviewIterationState::Suspended => {
                let _iteration = app.resume_review_iteration_use_case()?.data;
            }
            nemo_app::ReviewIterationState::AwaitingConfirmation => {
                emit_review_iteration(false, &iteration)?;
                crate::nemo_println!(
                    "\nTout est correct ? [o] confirmer · [r] revoir les choix · [t] appliquer une action groupée · [s] suspendre · [x] annuler"
                );
                let answer = prompt_line("Récapitulatif > ")?.to_ascii_lowercase();
                match answer.as_str() {
                    "o" | "oui" => {
                        let completed = run_with_cli_interaction_events("review.confirm", |context| {
                            app.confirm_review_iteration_with_interaction_use_case(context)
                                .map(|result| result.data)
                        })?;
                        if let Some(completed) = completed {
                            crate::nemo_println!(
                                "Revue confirmée : {} éléments traités.",
                                completed.items.len()
                            );
                            return Ok(());
                        }
                        crate::nemo_println!(
                            "Confirmation annulée ; l'itération reste en attente."
                        );
                    }
                    "r" | "revoir" => {
                        let _iteration = app
                            .reopen_review_iteration_use_case(&ReopenReviewIterationInput {
                                item_reference: None,
                            })?
                            .data;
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
                        let _iteration = app
                            .choose_all_review_items_use_case(&ChooseAllReviewItemsInput {
                                option_key: bulk_key.to_owned(),
                            })?
                            .data;
                    }
                    "s" | "suspendre" | "q" => {
                        let paused = app.suspend_review_iteration_use_case()?.data;
                        crate::nemo_println!(
                            "Itération suspendue : {}. Reprise avec `nemo iter resume`.",
                            paused.id.short_ref()
                        );
                        return Ok(());
                    }
                    "x" | "annuler" => {
                        let cancelled = app.cancel_review_iteration_use_case()?.data;
                        crate::nemo_println!("Itération annulée : {}.", cancelled.id.short_ref());
                        return Ok(());
                    }
                    _ => crate::nemo_eprintln!("Choix invalide ; le récapitulatif est conservé."),
                }
            }
            nemo_app::ReviewIterationState::InProgress => {
                let Some(item) = iteration.current_item() else {
                    anyhow::bail!("itération incohérente : curseur sans élément courant");
                };
                crate::nemo_println!("\n{}", iteration.title);
                crate::nemo_println!(
                    "Élément {}/{} — {}",
                    iteration.cursor + 1,
                    iteration.items.len(),
                    item.title
                );
                crate::nemo_println!("{}", item.summary);
                emit_review_item_details(&item.details)?;
                if let Some(selected) = item.selected_option.as_deref() {
                    crate::nemo_println!(
                        "Dernier choix : {selected} · Entrée conserve le choix et la réponse."
                    );
                }
                if let Some(payload) = item.selection_payload.as_ref() {
                    if let Some(text) = payload.get("text").and_then(serde_json::Value::as_str) {
                        crate::nemo_println!("Dernier avis : {text}");
                    }
                    if let Some(reason) = payload.get("reason").and_then(serde_json::Value::as_str)
                    {
                        crate::nemo_println!("Dernier motif : {reason}");
                    }
                    if let Some(content) =
                        payload.get("content").and_then(serde_json::Value::as_str)
                    {
                        crate::nemo_println!("Dernier contenu corrigé : {content}");
                    }
                    if let Some(latex) = payload.get("latex").and_then(serde_json::Value::as_str) {
                        crate::nemo_println!("Dernier LaTeX corrigé : {latex}");
                    }
                    if let Some(explanation) =
                        payload.get("explanation").and_then(serde_json::Value::as_str)
                    {
                        crate::nemo_println!("Dernière explication corrigée : {explanation}");
                    }
                }
                for option in &item.options {
                    crate::nemo_println!(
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
                    let paused = app.suspend_review_iteration_use_case()?.data;
                    crate::nemo_println!(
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
                app.choose_review_item_use_case(&ChooseReviewItemInput {
                    item_reference: item.item_ref.clone(),
                    option_key: selected,
                    payload,
                })?;
            }
            nemo_app::ReviewIterationState::Completed
            | nemo_app::ReviewIterationState::Cancelled => {
                crate::nemo_println!("Cette itération est déjà terminée.");
                return Ok(());
            }
        }
    }
}
