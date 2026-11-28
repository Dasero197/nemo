use crate::presentation::*;

#[test]
fn presentation_models_round_trip_through_json() -> Result<(), Box<dyn std::error::Error>> {
    let mut model = PresentationModel::with_title("Tableau de bord")
        .with_badge(PresentationBadge::success("Actif"));

    let mut kv = KeyValueGroup::with_title("Informations générales");
    kv.add("Cours", "Algèbre Linéaire");
    kv.add_pair(
        KeyValuePair::new("Statut", "En cours")
            .with_badge(PresentationBadge::warning("En attente")),
    );
    model.add_key_values(kv);

    let mut table =
        PresentationTable::new(vec!["ID", "Titre", "État"]).with_status_columns(vec![2]);
    table.add_row(vec!["1", "Séance 1", "completed"]);
    table.add_row(vec!["2", "Séance 2", "pending"]);
    model.add_table(table);

    let list = PresentationList::bullet(vec!["Point A", "Point B"]);
    model.add_list(list);

    let mut tree = PresentationTree::new();
    let mut root = TreeNode::new("Notion Principale").with_badge(PresentationBadge::info("Racine"));
    root.add_child(TreeNode::new("Sous-notion 1"));
    tree.add_root(root);
    model.add_tree(tree);

    // Test JsonRenderer
    let json_renderer = JsonRenderer::new(true);
    let rendered_json = json_renderer.render(&model)?;
    assert!(rendered_json.contains("Tableau de bord"));
    assert!(rendered_json.contains("Algèbre Linéaire"));

    let decoded: PresentationModel = serde_json::from_str(&rendered_json)?;
    assert_eq!(decoded, model);

    // Test PrettyRenderer
    let pretty_renderer = PrettyRenderer::new(false);
    let rendered_pretty =
        pretty_renderer.render(&model).map_err(|e| std::io::Error::other(format!("{e:?}")))?;
    assert!(rendered_pretty.contains("Tableau de bord"));
    assert!(rendered_pretty.contains("[Actif]"));
    assert!(rendered_pretty.contains("Informations générales"));
    assert!(rendered_pretty.contains("Cours"));
    assert!(rendered_pretty.contains("Algèbre Linéaire"));
    assert!(rendered_pretty.contains("Séance 1"));
    assert!(rendered_pretty.contains("• Point A"));
    assert!(rendered_pretty.contains("Notion Principale"));
    assert!(rendered_pretty.contains("Sous-notion 1"));
    Ok(())
}

#[test]
fn presentation_panel_structure() {
    let mut panel =
        PresentationPanel::new("Panneau de contrôle").with_badge(PresentationBadge::info("v1.0"));
    panel.add_section(PresentationSection::Heading("Sous-système A".to_owned()));
    assert_eq!(panel.title, "Panneau de contrôle");
    assert_eq!(panel.sections.len(), 1);
}

#[test]
fn json_renderer_exposes_the_shared_model_data_without_leaking_it_into_pretty_output()
-> Result<(), Box<dyn std::error::Error>> {
    let payload = serde_json::json!({
        "id": "00000000-0000-7000-8000-000000000001",
        "ref": "00000000",
        "status": "ready",
        "metadata": {"source": "cli"}
    });
    let mut model = PresentationModel::new().with_data(payload.clone());
    model.add_paragraph("Résultat présenté");

    let json = JsonRenderer::new(false).render(&model)?;
    let decoded: serde_json::Value = serde_json::from_str(&json)?;
    assert_eq!(decoded["data"], payload);
    assert!(decoded.get("sections").is_some());

    let pretty = PrettyRenderer::new(false)
        .render(&model)
        .map_err(|error| std::io::Error::other(format!("{error:?}")))?;
    assert_eq!(pretty.trim(), "Résultat présenté");
    assert!(!pretty.contains("00000000-0000-7000-8000-000000000001"));
    Ok(())
}

#[test]
fn pretty_renderer_wraps_cells_and_keeps_status_semantics() -> Result<(), Box<dyn std::error::Error>>
{
    let mut model = PresentationModel::new();
    let mut table = PresentationTable::new(["Nom", "État"]).with_status_columns([1]);
    table.add_row(["Une ressource dont le nom est particulièrement long", "completed"]);
    model.add_table(table);

    let rendered = PrettyRenderer::new(false)
        .with_max_cell_chars(12)
        .render(&model)
        .map_err(|error| std::io::Error::other(format!("{error:?}")))?;
    assert!(rendered.contains("completed"));
    assert!(rendered.contains("ressource"));
    assert!(rendered.lines().count() > 5);
    Ok(())
}

#[test]
fn pretty_renderer_colors_table_headers_without_coloring_regular_rows()
-> Result<(), Box<dyn std::error::Error>> {
    let mut model = PresentationModel::new();
    let mut table = PresentationTable::new(["Nom", "État"]).with_status_columns([1]);
    table.add_row(["Ressource A", "active"]);
    model.add_table(table);

    let rendered = PrettyRenderer::new(true)
        .render(&model)
        .map_err(|error| std::io::Error::other(format!("{error:?}")))?;

    assert!(rendered.contains("\x1b[1;36m Nom"));
    assert!(rendered.contains("\x1b[1;36m État"));
    // La première cellule reste neutre ; la colonne de statut conserve sa couleur sémantique.
    assert!(rendered.contains("| Ressource A |\x1b[32m active |\x1b[0m"));
    assert!(!rendered.contains("\x1b[1;36m Ressource A"));
    Ok(())
}

#[test]
fn pretty_renderer_strips_ansi_sequences_from_paragraphs_and_cells()
-> Result<(), Box<dyn std::error::Error>> {
    let mut model = PresentationModel::new();
    model.add_paragraph("Texte \u{1b}[31mrouge\u{1b}[0m sans code ANSI.");
    let mut table = PresentationTable::new(["Valeur"]);
    table.add_row(["\u{1b}]8;;https://example.invalid\u{7}lien\u{1b}]8;;\u{7}"]);
    model.add_table(table);

    let rendered = PrettyRenderer::new(false)
        .render(&model)
        .map_err(|error| std::io::Error::other(format!("{error:?}")))?;
    assert!(rendered.contains("Texte rouge sans code ANSI."));
    assert!(rendered.contains("lien"));
    assert!(!rendered.contains("[31m"));
    assert!(!rendered.contains("[0m"));
    assert!(!rendered.contains("example.invalid"));
    Ok(())
}

#[test]
fn presentation_panels_and_interactions_are_renderable_and_round_trip()
-> Result<(), Box<dyn std::error::Error>> {
    use crate::{InteractionKind, InteractionRequest, OperationAction};

    let request = InteractionRequest {
        id: "review-confirm-1".to_owned(),
        kind: InteractionKind::Choice,
        prompt: "Choisissez la décision à appliquer".to_owned(),
        options: vec!["Approuver".to_owned(), "Reporter".to_owned()],
    };
    assert!(request.accepts_action(&OperationAction::Choose {
        request_id: "review-confirm-1".to_owned(),
        selected: "Approuver".to_owned(),
    }));
    assert!(!request.accepts_action(&OperationAction::Choose {
        request_id: "review-confirm-1".to_owned(),
        selected: "Supprimer".to_owned(),
    }));

    let mut panel = PresentationPanel::new("Contrôle de revue")
        .with_badge(PresentationBadge::info("Action requise"));
    panel.add_section(PresentationSection::Paragraph(
        "Une décision utilisateur est nécessaire avant de continuer.".to_owned(),
    ));
    panel.add_interaction(request.clone());

    let mut model = PresentationModel::with_title("Opération en attente");
    model.add_panel(panel);
    model.add_interaction(InteractionRequest {
        id: "note-1".to_owned(),
        kind: InteractionKind::Text,
        prompt: "Ajouter une note".to_owned(),
        options: Vec::new(),
    });

    let json = JsonRenderer::new(true).render(&model)?;
    let decoded: PresentationModel = serde_json::from_str(&json)?;
    assert_eq!(decoded, model);
    let value: serde_json::Value = serde_json::from_str(&json)?;
    assert_eq!(value["sections"][0]["kind"], "panel");
    assert_eq!(value["sections"][0]["data"]["sections"][1]["kind"], "interaction");

    let pretty = PrettyRenderer::new(false)
        .render(&model)
        .map_err(|error| std::io::Error::other(format!("{error:?}")))?;
    assert!(pretty.contains("Contrôle de revue"));
    assert!(pretty.contains("Choisissez la décision à appliquer"));
    assert!(pretty.contains("1. Approuver"));
    assert!(pretty.contains("2. Reporter"));
    assert!(pretty.contains("Ajouter une note"));
    assert!(pretty.contains("review-confirm-1"));
    Ok(())
}
