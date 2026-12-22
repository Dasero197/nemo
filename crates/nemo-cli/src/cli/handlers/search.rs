//! Commande `nemo search` : recherche, rendu par type et sélection du contexte.

use std::io::IsTerminal;

use nemo_app::{SearchKind, SearchProximity, SearchResultItem, SearchResults, SearchSelection};

use super::*;

/// Exécute une recherche, l'affiche, puis applique `--use` s'il est demandé.
pub(crate) fn run_search(
    app: &NemoApp,
    args: SearchArgs,
    json: bool,
    no_interactive: bool,
) -> Result<()> {
    let input = nemo_app::SearchInput {
        query: args.terms.join(" "),
        kinds: args.kinds.into_iter().map(SearchKind::from).collect(),
        page: args.page,
        limit: args.limit,
    };
    let results = app.search_use_case(&input)?.data;
    let results_data = presentation_data_value(&results)?;
    // En JSON, stdout ne reçoit qu'un document : avec --use, les résultats et la sélection
    // sont émis ensemble à la fin.
    if !json || args.use_result.is_none() {
        emit_presentation(json, &search_model(&results).with_data(results_data.clone()))?;
    }

    let Some(requested) = args.use_result else {
        return Ok(());
    };
    let item = if let Some(requested) = requested {
        results.items.iter().find(|item| item.rank == requested).ok_or_else(|| {
            anyhow::anyhow!(
                "le résultat n°{requested} n'est pas sur cette page ; relance avec la page qui le contient"
            )
        })?
    } else {
        if json || no_interactive || !std::io::stdin().is_terminal() {
            anyhow::bail!(
                "--use sans numéro demande un terminal interactif ; indique le numéro du résultat, par exemple --use 3"
            );
        }
        choose_result(&results)?
    };
    let selected = select_result(app, item)?;
    if json {
        let data = serde_json::json!({ "results": results_data, "selected": selected });
        return emit_presentation(true, &search_model(&results).with_data(data));
    }
    let mut confirmation = nemo_core::PresentationModel::with_title("Contexte de travail");
    confirmation.add_paragraph(format!(
        "{} « {} » ({}) est maintenant le contexte de travail.",
        capitalized(selection_label(item)),
        selection_name(item),
        short(&selection_id(item))
    ));
    emit_presentation(false, &confirmation.with_data(selected))
}

/// Ce qui devient réellement le contexte : l'élément, ou la séance ou le cours d'un document.
fn selection_label(item: &SearchResultItem) -> &'static str {
    match item.kind {
        SearchKind::Year => "l'année",
        SearchKind::Course => "le cours",
        SearchKind::Session => "la séance",
        _ if item.context.session_id.is_some() => "la séance",
        _ => "le cours",
    }
}

fn selection_name(item: &SearchResultItem) -> String {
    match item.kind {
        SearchKind::Year | SearchKind::Course | SearchKind::Session => item.name.clone(),
        _ if item.context.session_id.is_some() => {
            item.context.sessions.first().cloned().unwrap_or_default()
        }
        _ => item.context.course.clone().unwrap_or_default(),
    }
}

fn selection_id(item: &SearchResultItem) -> String {
    match item.selection() {
        Some(SearchSelection::Year(id) | SearchSelection::Reference(id)) => id,
        None => item.id.clone(),
    }
}

fn capitalized(text: &str) -> String {
    let mut characters = text.chars();
    characters
        .next()
        .map(|first| first.to_uppercase().chain(characters).collect())
        .unwrap_or_default()
}

fn choose_result(results: &SearchResults) -> Result<&SearchResultItem> {
    let selectable: Vec<&SearchResultItem> =
        results.items.iter().filter(|item| item.selection().is_some()).collect();
    if selectable.is_empty() {
        anyhow::bail!("aucun résultat de cette page ne peut devenir le contexte de travail");
    }
    let options: Vec<String> = selectable
        .iter()
        .map(|item| {
            let path = item.context.path();
            if path.is_empty() {
                format!("{} — {} {}", item.rank, kind_label(item.kind), item.name)
            } else {
                format!("{} — {} {} ({path})", item.rank, kind_label(item.kind), item.name)
            }
        })
        .collect();
    let index = prompt_function_key_choice("Résultat à utiliser comme contexte", &options)?;
    selectable.get(index).copied().context("résultat sélectionné indisponible")
}

fn select_result(app: &NemoApp, item: &SearchResultItem) -> Result<serde_json::Value> {
    match item.selection() {
        Some(SearchSelection::Year(id)) => {
            let year = app.use_year_use_case(&UseYearInput { year_reference: id })?.data;
            Ok(serde_json::json!({"status": "year_selected", "year": year}))
        }
        Some(SearchSelection::Reference(id)) => {
            let selected = app.use_reference_use_case(&UseReferenceInput { reference: id })?.data;
            Ok(serde_json::json!({"status": "context_selected", "selected": selected}))
        }
        None => anyhow::bail!(
            "le résultat n°{} n'est rattaché à aucun cours : il ne peut pas devenir le contexte",
            item.rank
        ),
    }
}

const fn kind_label(kind: SearchKind) -> &'static str {
    match kind {
        SearchKind::Year => "année",
        SearchKind::Course => "cours",
        SearchKind::Session => "séance",
        SearchKind::Document => "document",
        SearchKind::Audio => "audio",
        SearchKind::Content => "extrait",
    }
}

const fn block_title(kind: SearchKind) -> &'static str {
    match kind {
        SearchKind::Year => "Années",
        SearchKind::Course => "Cours",
        SearchKind::Session => "Séances",
        SearchKind::Document => "Documents",
        SearchKind::Audio => "Audios",
        SearchKind::Content => "Extraits de contenu",
    }
}

const fn proximity_label(proximity: SearchProximity) -> &'static str {
    match proximity {
        SearchProximity::Context => "contexte",
        SearchProximity::Recent => "récent",
        SearchProximity::Other => "—",
    }
}

fn short(id: &str) -> String {
    short_ref_from_str(id).unwrap_or_else(|| id.to_owned())
}

fn or_dash(value: Option<&str>) -> String {
    value.filter(|value| !value.is_empty()).unwrap_or("—").to_owned()
}

fn source_label(source: Option<&str>) -> &'static str {
    match source {
        Some("material") => "document",
        Some("extraction") => "extraction",
        Some("transcript") => "transcription",
        Some("note") => "notes",
        _ => "—",
    }
}

/// Construit l'affichage : un bloc par type présent dans la page, avec des colonnes adaptées.
pub(crate) fn search_model(results: &SearchResults) -> nemo_core::PresentationModel {
    let mut model =
        nemo_core::PresentationModel::with_title(format!("Recherche « {} »", results.query));
    if results.total == 0 {
        model.add_paragraph("Aucun résultat.");
        model.add_paragraph(
            "Essaie moins de termes, un autre type (--type) ou `nemo index rebuild` si le texte d'un document manque ; le texte d'un fichier qui n'est pas en UTF-8 ou qui dépasse 2 Mio n'est pas indexé.",
        );
        return model;
    }
    for kind in SearchKind::ALL {
        let items: Vec<&SearchResultItem> =
            results.items.iter().filter(|item| item.kind == kind).collect();
        if items.is_empty() {
            continue;
        }
        let total = results.counts.get(&kind).copied().unwrap_or(items.len());
        model.add_heading(format!("{} — {} sur {total}", block_title(kind), items.len()));
        model.add_table(block_table(kind, &items));
    }
    let last = results.items.last().map_or(0, |item| item.rank);
    let first = results.items.first().map_or(0, |item| item.rank);
    model.add_paragraph(format!(
        "Page {}/{} — résultats {first} à {last} sur {}.",
        results.page, results.total_pages, results.total
    ));
    let breakdown: Vec<String> = results
        .counts
        .iter()
        .filter(|(_, count)| **count > 0)
        .map(|(kind, count)| format!("{} {count}", block_title(*kind).to_lowercase()))
        .collect();
    if !breakdown.is_empty() {
        model.add_paragraph(format!("Par type : {}.", breakdown.join(", ")));
    }
    if results.page < results.total_pages {
        model.add_paragraph(format!("Page suivante : `{}`", next_page(results)));
    }
    model.add_paragraph(
        "Réutilise une réf. dans une autre commande, ou fais d'un résultat le contexte avec --use N.",
    );
    model
}

/// La même recherche à la page suivante, types et taille de page compris. Une
/// liste à virgules est un tableau pour PowerShell : le catalogue la cite.
fn next_page(results: &SearchResults) -> crate::cli::hints::NemoCommand {
    let kinds = (results.kinds.len() < SearchKind::ALL.len())
        .then(|| results.kinds.iter().map(|kind| kind.as_str()).collect::<Vec<_>>().join(","));
    let limit =
        (results.per_page != nemo_config::defaults().cli.search_limit).then_some(results.per_page);
    crate::cli::hints::search_page(&results.query, results.page + 1, kinds.as_deref(), limit)
}

fn block_table(kind: SearchKind, items: &[&SearchResultItem]) -> nemo_core::PresentationTable {
    use nemo_core::PresentationTable;
    let mut table = match kind {
        SearchKind::Year => PresentationTable::new(["#", "Réf.", "Année", "Période", "Proximité"]),
        SearchKind::Course => {
            PresentationTable::new(["#", "Réf.", "Cours", "Slug", "Année", "État", "Proximité"])
        }
        SearchKind::Session => {
            PresentationTable::new(["#", "Réf.", "Séance", "Date", "Cours", "Proximité"])
        }
        SearchKind::Document | SearchKind::Audio => {
            PresentationTable::new(["#", "Réf.", "Nom", "Ext.", "Rattachement", "Proximité"])
        }
        SearchKind::Content => {
            PresentationTable::new(["#", "Réf.", "Titre", "Origine", "Extrait", "Rattachement"])
        }
    };
    for item in items {
        let rank = item.rank.to_string();
        let reference = short(&item.id);
        let proximity = proximity_label(item.proximity).to_owned();
        let mut detail = or_dash(item.detail.as_deref());
        match kind {
            SearchKind::Course => {
                // La valeur stockée est anglaise : le terminal affiche le libellé de `course list`.
                if let Ok(status) =
                    item.detail.as_deref().unwrap_or_default().parse::<nemo_domain::CourseStatus>()
                {
                    detail = status.label().to_owned();
                }
            }
            SearchKind::Session if item.status.as_deref() == Some("archived") => {
                detail = format!("{detail} (archivée)");
            }
            _ => {}
        }
        let path = or_dash(Some(&item.context.path()));
        match kind {
            SearchKind::Year => {
                table.add_row([rank, reference, item.name.clone(), detail, proximity]);
            }
            SearchKind::Course => {
                table.add_row([
                    rank,
                    reference,
                    item.name.clone(),
                    or_dash(item.slug.as_deref()),
                    or_dash(item.context.year.as_deref()),
                    detail,
                    proximity,
                ]);
            }
            SearchKind::Session => {
                let course = match (&item.context.course, &item.context.year) {
                    (Some(course), Some(year)) => format!("{course} ({year})"),
                    (Some(course), None) => course.clone(),
                    _ => "—".to_owned(),
                };
                table.add_row([rank, reference, item.name.clone(), detail, course, proximity]);
            }
            SearchKind::Document | SearchKind::Audio => {
                table.add_row([rank, reference, item.name.clone(), detail, path, proximity]);
            }
            SearchKind::Content => {
                table.add_row([
                    rank,
                    reference,
                    item.name.clone(),
                    source_label(item.source.as_deref()).to_owned(),
                    detail,
                    path,
                ]);
            }
        }
    }
    table
}
