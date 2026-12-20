//! Commande `nemo deps verify` et conseil de réparation d'une ressource altérée.

use super::*;

pub(super) fn verify_dependencies(json: bool) -> Result<()> {
    let context = ResourceContext::detect().context("détection de la plateforme")?;
    let store = context.store();
    let mut reports = Vec::new();
    for installed in store.list().context("lecture du magasin de ressources")? {
        if let Some(report) = store.verify(&installed.key).context("vérification")? {
            reports.push(report);
        }
    }
    let damaged = reports.iter().filter(|report| !report.problems.is_empty()).count();
    if json {
        emit(true, &serde_json::json!({ "resources": &reports }))?;
    } else {
        let mut model =
            PresentationModel::with_title("Vérification des dépendances gérées par Nemo");
        if reports.is_empty() {
            model.add_paragraph("Aucune ressource n'est installée dans le magasin de Nemo.");
        } else {
            let mut table =
                PresentationTable::new(["Ressource", "Version", "Fichiers", "Résultat"]);
            for report in &reports {
                table.add_row([
                    report.key.to_string(),
                    report.version.clone(),
                    report.checked_files.to_string(),
                    if report.problems.is_empty() {
                        "intègre".to_owned()
                    } else {
                        report.problems.join(" ; ")
                    },
                ]);
            }
            model.add_table(table);
        }
        emit_presentation(false, &model)?;
    }
    if damaged > 0 {
        let repairs = reports
            .iter()
            .filter(|report| !report.problems.is_empty())
            .map(|report| repair_hint(report.key.as_str()))
            .collect::<Vec<_>>();
        bail!("{damaged} ressource(s) altérée(s). Pour réparer : {}", repairs.join(" ; "));
    }
    Ok(())
}

/// Commande qui remplace une ressource altérée : la sonde d'un exécutable
/// abîmé peut encore répondre, donc il faut d'abord retirer la version en place.
fn repair_hint(key: &str) -> String {
    if let Some(spec) =
        nemo_deps::RESOURCE_CATALOG.iter().find(|spec| resource_key(spec.id).as_str() == key)
    {
        let id = spec.id.as_str();
        // `deps install --all` installerait aussi toutes les ressources
        // facultatives : le débruiteur a sa propre commande d'installation.
        let install = if spec.id == ResourceId::DeepFilter {
            "nemo audio voice-enhancement install deep-filter"
        } else {
            "nemo deps install --all"
        };
        return format!("`nemo deps remove {id} --yes` puis `{install}`");
    }
    if key == "audio-models/rnnoise" {
        return "`nemo audio voice-enhancement install rnnoise`".to_owned();
    }
    let mut parts = key.split('/');
    if let (Some("asr-models"), Some(engine), Some(model)) =
        (parts.next(), parts.next(), parts.next())
    {
        return format!(
            "`nemo config asr local model remove {model} --engine {engine}` puis `nemo config asr local model download {model} --engine {engine}`"
        );
    }
    format!("supprime {key} du magasin de ressources puis réinstalle-le")
}

#[cfg(test)]
mod tests {
    use super::repair_hint;

    #[test]
    fn repair_hints_name_the_command_that_replaces_the_resource() {
        assert_eq!(
            repair_hint("typst"),
            "`nemo deps remove typst --yes` puis `nemo deps install --all`"
        );
        let model = repair_hint("asr-models/faster-whisper/small");
        assert!(model.contains("nemo config asr local model remove small --engine faster-whisper"));
        assert!(
            model.contains("nemo config asr local model download small --engine faster-whisper")
        );
        assert!(repair_hint("inconnu").contains("magasin de ressources"));
        assert_eq!(
            repair_hint("audio-models/rnnoise"),
            "`nemo audio voice-enhancement install rnnoise`"
        );
        assert_eq!(
            repair_hint("deep_filter"),
            "`nemo deps remove deep_filter --yes` puis \
             `nemo audio voice-enhancement install deep-filter`"
        );
    }
}
