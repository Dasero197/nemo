//! Commande `nemo deps tools remove`.

use super::*;

/// Supprime les ressources données, ou toutes celles installées par Nemo si la
/// liste est vide (`--all`). Les paquets du système ne sont jamais touchés.
pub(super) fn remove_dependencies(
    ids: &[ResourceId],
    json: bool,
    no_interactive: bool,
    yes: bool,
) -> Result<()> {
    let context = ResourceContext::detect().context("détection de la plateforme")?;
    let store = context.store();
    let all = ids.is_empty();
    let targets = if all { managed_resources(&context) } else { ids.to_vec() };
    if let [id] = targets.as_slice() {
        if std::fs::symlink_metadata(store.root().join(resource_key(*id).as_str())).is_err() {
            bail!(
                "{} n'est pas installé par Nemo ; Nemo ne désinstalle jamais les paquets du système",
                id.display_name()
            );
        }
    }
    if targets.is_empty() {
        if json {
            return emit(true, &serde_json::json!({ "removed": [] }));
        }
        let mut model = PresentationModel::with_title("Suppression des dépendances");
        model.add_paragraph("Aucune dépendance n'est installée par Nemo.");
        return emit_presentation(false, &model);
    }
    let describe = |id: &ResourceId| {
        let version = store
            .current(&resource_key(*id))
            .ok()
            .flatten()
            .map(|installed| format!(" {}", installed.version))
            .unwrap_or_default();
        format!("{}{version}", id.display_name())
    };
    if !yes {
        let names = targets.iter().map(describe).collect::<Vec<_>>().join(", ");
        if !json && !no_interactive && std::io::stdin().is_terminal() {
            let mut model = PresentationModel::with_title("Suppression des dépendances");
            model.add_paragraph(format!(
                "Seront retirés de {} : {names}. Les paquets du système et les modèles ASR ne sont jamais touchés.",
                store.root().display()
            ));
            emit_presentation(false, &model)?;
        }
        if !confirm("Supprimer ?", &format!("supprimer {names}"), json, no_interactive)? {
            crate::nemo_println!("Suppression annulée.");
            return Ok(());
        }
    }
    let mut removed = Vec::new();
    for id in &targets {
        if let Some(removal) = store.remove(&resource_key(*id)).context("suppression")? {
            removed.push(serde_json::json!({
                "resource": id.as_str(),
                "version": removal.version,
                "directory": removal.directory.display().to_string(),
            }));
        }
    }
    if json {
        return emit(true, &serde_json::json!({ "removed": removed }));
    }
    let mut model = PresentationModel::with_title("Dépendances supprimées");
    model.add_paragraph(format!(
        "{} ressource(s) retirée(s) de {}.",
        removed.len(),
        store.root().display()
    ));
    if all {
        model.add_paragraph("Réinstalle-les avec `nemo deps tools install --needed` ou `--all`.");
    }
    emit_presentation(false, &model)
}
