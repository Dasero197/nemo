use crate::presentation::*;

#[test]
fn presentation_models_round_trip_through_json() -> Result<(), Box<dyn std::error::Error>> {
    let mut model = PresentationModel::with_title("Tableau de bord")
        .with_badge(PresentationBadge::success("Actif"));

    let mut kv = KeyValueGroup::with_title("Informations générales");
    kv.add("Cours", "Algèbre Linéaire");
    kv.add_pair(KeyValuePair::new("Statut", "En cours").with_badge(PresentationBadge::warning("En attente")));
    model.add_key_values(kv);

    let mut table = PresentationTable::new(vec!["ID", "Titre", "État"]).with_status_columns(vec![2]);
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
    let rendered_pretty = pretty_renderer.render(&model)
        .map_err(|e| std::io::Error::other(format!("{e:?}")))?;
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
    let mut panel = PresentationPanel::new("Panneau de contrôle")
        .with_badge(PresentationBadge::info("v1.0"));
    panel.add_section(PresentationSection::Heading("Sous-système A".to_owned()));
    assert_eq!(panel.title, "Panneau de contrôle");
    assert_eq!(panel.sections.len(), 1);
}
