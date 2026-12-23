use super::*;

/// Les décisions de revue d'un run, chacune en commande complète.
pub(crate) fn review_actions(run_reference: &str) -> String {
    use crate::cli::hints::{ReviewStep, review};
    format!(
        "Revue humaine : `{}`, `{}` (motif avec `--reason`), `{}` (avec `--content`, `--latex` ou `--explanation`) ; `{}` adopte ensuite les éléments approuvés.",
        review(run_reference, ReviewStep::Approve),
        review(run_reference, ReviewStep::Reject),
        review(run_reference, ReviewStep::Edit),
        review(run_reference, ReviewStep::Adopt)
    )
}

/// Libellé français du type d'une itération de revue (la valeur technique reste dans le JSON).
fn iteration_kind_label(kind: &str) -> String {
    match kind {
        "topic_suggestions" => "suggestions de thèmes",
        "digest_items" => "éléments de digest",
        "question_versions" => "versions de questions",
        other => other,
    }
    .to_owned()
}

/// Libellé français de l'état d'une itération de revue.
const fn iteration_state_label(state: nemo_app::ReviewIterationState) -> &'static str {
    match state {
        nemo_app::ReviewIterationState::InProgress => "en cours",
        nemo_app::ReviewIterationState::Suspended => "suspendue",
        nemo_app::ReviewIterationState::AwaitingConfirmation => "en attente de confirmation",
        nemo_app::ReviewIterationState::Completed => "terminée",
        nemo_app::ReviewIterationState::Cancelled => "annulée",
    }
}

pub(crate) fn emit_review_iteration_history(
    json: bool,
    iterations: &[nemo_app::ReviewIteration],
) -> Result<()> {
    let mut model = presentation_from_data("Historique des revues", iterations)?;
    if iterations.is_empty() {
        model.add_paragraph("Aucune itération enregistrée.");
        return emit_presentation(json, &model);
    }

    let mut table =
        presentation::PresentationTable::new(["Réf.", "Type", "État", "Décisions", "Titre"])
            .with_status_columns([2]);
    for iteration in iterations {
        table.add_row([
            iteration.id.short_ref(),
            iteration_kind_label(&iteration.kind),
            iteration_state_label(iteration.state).to_owned(),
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

pub(crate) fn emit_review_iteration(
    json: bool,
    iteration: &nemo_app::ReviewIteration,
) -> Result<()> {
    let mut model = presentation_from_data(iteration.title.clone(), iteration)?;
    let mut summary = presentation::KeyValueGroup::with_title("Itération");
    summary
        .add("Référence", iteration.id.short_ref())
        .add("Type", iteration_kind_label(&iteration.kind))
        .add("État", iteration_state_label(iteration.state))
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
            table.add_row([item.title.clone(), selected_option_label(item), item.summary.clone()]);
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
        let details = review_item_details(item);
        for section in details.sections {
            model.sections.push(section);
        }
        if item.selected_option.is_some() {
            let mut selected_group = presentation::KeyValueGroup::new();
            selected_group.add(
                "Dernier choix",
                format!(
                    "{} (conservation disponible dans le panneau)",
                    selected_option_label(item)
                ),
            );
            model.add_key_values(selected_group);
        }
        let mut options =
            presentation::PresentationTable::new(["Clé", "Choix", "Recommandé", "Description"]);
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

/// Contenu d'un élément à relire : la vue dédiée de son type, à défaut le rendu générique.
fn review_item_details(item: &nemo_app::ReviewIterationItem) -> presentation::PresentationModel {
    if item.item_type == "question_version" {
        question_review_details(&item.details)
    } else {
        presentation::presentation_model(&item.details)
    }
}

/// Libellé du choix enregistré sur un élément : le libellé français de l'option, jamais sa clé.
fn selected_option_label(item: &nemo_app::ReviewIterationItem) -> String {
    let Some(key) = item.selected_option.as_deref() else {
        return "sans choix".to_owned();
    };
    item.options
        .iter()
        .find(|option| option.key == key)
        .map_or_else(|| key.to_owned(), |option| option.label.clone())
}

fn emit_review_item_details(item: &nemo_app::ReviewIterationItem) -> Result<()> {
    emit_presentation(false, &review_item_details(item))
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

/// Boucle interactive de revue. Échap laisse la question sans réponse : l'itération reste
/// ouverte telle quelle, et le message le dit avec la commande de reprise au lieu du seul
/// « sélection annulée ».
pub(crate) fn run_review_iteration_interactive(app: &NemoApp) -> Result<()> {
    // En mode ligne, Ctrl+C est un signal : l'avis passe par le hook de sortie.
    let _advice = crate::cli::interactions::advise_on_interrupt(REVIEW_INTERRUPTED);
    match review_iteration_loop(app) {
        Err(error) if crate::cli::interactions::is_cancelled(&error) => {
            crate::nemo_println!("{REVIEW_INTERRUPTED}");
            Ok(())
        }
        // Ctrl+C sur un choix à touches, Ctrl+D sur une saisie : même avis, même code.
        Err(error)
            if crate::cli::shutdown::interruption_exit_code(&error).is_some()
                || crate::cli::interactions::is_input_ended(&error) =>
        {
            let lead = crate::cli::interactions::line_break_after_prompt(&error);
            crate::nemo_eprintln!("{lead}{REVIEW_INTERRUPTED}");
            Err(error)
        }
        other => other,
    }
}

const REVIEW_INTERRUPTED: &str = "Revue interrompue : l'itération reste ouverte, rien n'est perdu. Reprends-la avec `nemo iter` ou suspends-la avec `nemo iter pause`.";

fn review_iteration_loop(app: &NemoApp) -> Result<()> {
    loop {
        let Some(iteration) =
            app.current_review_iteration_use_case(&CurrentReviewIterationInput {})?.data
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
                let actions = [
                    "Confirmer les décisions".to_owned(),
                    "Revoir les choix".to_owned(),
                    "Appliquer une action groupée positive".to_owned(),
                    "Suspendre l'itération".to_owned(),
                    "Annuler l'itération".to_owned(),
                ];
                match prompt_function_key_choice("Récapitulatif de la revue", &actions)? {
                    0 => {
                        let completed =
                            run_with_cli_interaction_events("review.confirm", |context| {
                                app.confirm_review_iteration_with_interaction_use_case(context)
                                    .map(|result| result.data)
                            })?;
                        if let Some(completed) = completed {
                            crate::nemo_println!(
                                "Revue confirmée : {}.",
                                crate::cli::handlers::count_noun(
                                    completed.items.len() as u64,
                                    "élément traité",
                                    "éléments traités"
                                )
                            );
                            return Ok(());
                        }
                        crate::nemo_println!(
                            "Confirmation annulée ; l'itération reste en attente."
                        );
                    }
                    1 => {
                        let _iteration = app
                            .reopen_review_iteration_use_case(&ReopenReviewIterationInput {
                                item_reference: None,
                            })?
                            .data;
                    }
                    2 => {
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
                                "aucune action positive commune ; utilise `nemo iter all <option>`"
                            );
                        };
                        let _iteration = app
                            .choose_all_review_items_use_case(&ChooseAllReviewItemsInput {
                                option_key: bulk_key.to_owned(),
                            })?
                            .data;
                    }
                    3 => {
                        let paused = app.suspend_review_iteration_use_case()?.data;
                        crate::nemo_println!(
                            "Itération suspendue : {}. Reprise avec `nemo iter resume`.",
                            paused.id.short_ref()
                        );
                        return Ok(());
                    }
                    4 => {
                        let cancelled = app.cancel_review_iteration_use_case()?.data;
                        crate::nemo_println!("Itération annulée : {}.", cancelled.id.short_ref());
                        return Ok(());
                    }
                    _ => anyhow::bail!("action de revue inconnue"),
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
                emit_review_item_details(item)?;
                if item.selected_option.is_some() {
                    crate::nemo_println!(
                        "Dernier choix : {} · le panneau propose de le conserver avec une touche dédiée.",
                        selected_option_label(item)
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
                let mut choices = item
                    .options
                    .iter()
                    .map(|option| {
                        format!(
                            "{} — {}{}{}",
                            option.key,
                            option.label,
                            if option.recommended { " · recommandé" } else { "" },
                            option
                                .description
                                .as_deref()
                                .map(|description| format!(" — {description}"))
                                .unwrap_or_default(),
                        )
                    })
                    .collect::<Vec<_>>();
                let keep_previous_index = item.selected_option.as_ref().map(|selected| {
                    let index = choices.len();
                    choices.push(format!("Conserver le choix précédent ({selected})"));
                    index
                });
                let pause_index = choices.len();
                choices.push("Suspendre l'itération".to_owned());
                let selected_index = prompt_function_key_choice(
                    &format!("{} · choisis une action", item.title),
                    &choices,
                )?;
                if selected_index == pause_index {
                    let paused = app.suspend_review_iteration_use_case()?.data;
                    crate::nemo_println!(
                        "Itération suspendue : {}. Reprise avec `nemo iter resume`.",
                        paused.id.short_ref()
                    );
                    return Ok(());
                }
                let reuse_previous = keep_previous_index == Some(selected_index);
                let selected = if reuse_previous {
                    item.selected_option.clone().ok_or_else(|| {
                        anyhow::anyhow!("aucun choix précédent ; sélectionne une option")
                    })?
                } else {
                    item.options
                        .get(selected_index)
                        .map(|option| option.key.clone())
                        .ok_or_else(|| anyhow::anyhow!("option de revue indisponible"))?
                };
                let payload = if reuse_previous {
                    item.selection_payload.clone()
                } else {
                    match selected.as_str() {
                        "respond" => {
                            let response =
                                prompt_required("Ton avis / ta réponse > ", "la réponse")?;
                            Some(serde_json::json!({"text": response}))
                        }
                        "correct" => {
                            let mut fields = serde_json::Map::new();
                            // Au moins un champ : sans cela la question revient en entier.
                            while fields.is_empty() {
                                for (key, prompt) in [
                                    ("content", "Contenu corrigé (vide pour conserver) > "),
                                    ("latex", "LaTeX corrigé (vide pour conserver) > "),
                                    (
                                        "explanation",
                                        "Explication corrigée (vide pour conserver) > ",
                                    ),
                                ] {
                                    let typed = prompt_line(prompt)?;
                                    if !typed.trim().is_empty() {
                                        fields.insert(
                                            key.to_owned(),
                                            serde_json::Value::String(typed),
                                        );
                                    }
                                }
                                if fields.is_empty() {
                                    crate::nemo_eprintln!(
                                        "Aucun champ corrigé : remplis-en au moins un, ou Échap pour arrêter."
                                    );
                                }
                            }
                            Some(serde_json::Value::Object(fields))
                        }
                        "reject" if iteration.kind == "digest_items" => {
                            let reason = prompt_required("Motif du rejet > ", "le motif de rejet")?;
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

/// Question dont la réponse ne peut pas rester vide : la question revient avec la raison.
fn prompt_required(prompt: &str, subject: &str) -> Result<String> {
    crate::cli::interactions::prompt_text(prompt, |typed| {
        if typed.trim().is_empty() {
            Err(format!("{subject} ne peut pas être vide"))
        } else {
            Ok(typed.to_owned())
        }
    })
}

#[cfg(test)]
mod label_tests {
    use super::*;

    #[test]
    fn iteration_header_labels_are_french() {
        for state in [
            nemo_app::ReviewIterationState::InProgress,
            nemo_app::ReviewIterationState::Suspended,
            nemo_app::ReviewIterationState::AwaitingConfirmation,
            nemo_app::ReviewIterationState::Completed,
            nemo_app::ReviewIterationState::Cancelled,
        ] {
            let label = iteration_state_label(state);
            assert!(!label.contains('_'), "{label}");
            assert_ne!(label, state.as_str());
        }
        for kind in ["topic_suggestions", "digest_items", "question_versions"] {
            let label = iteration_kind_label(kind);
            assert!(!label.contains('_'), "{label}");
        }
    }
}
