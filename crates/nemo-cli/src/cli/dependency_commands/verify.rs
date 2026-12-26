//! Commande `nemo deps verify` et conseil de réparation d'une ressource altérée.

use super::verify_domains::{VerifyDomain, VerifyRow, VerifyState, collect};
use super::*;

/// `nemo deps verify` : tout ce que Nemo a installé, domaine par domaine,
/// sans réseau. Seule une ressource altérée donne un code de sortie non nul.
pub(super) fn verify_dependencies(json: bool) -> Result<()> {
    let context = ResourceContext::detect().context("détection de la plateforme")?;
    let store = context.store();
    let models_root = nemo_asr::models_root().context("dossier des modèles ASR")?;
    let voice = nemo_app::voice_enhancement::check_installed_voice_enhancement(
        &context.inspector(),
        store.root(),
    );
    let collected = collect(store, &models_root, &voice)?;
    let rows = &collected.rows;
    let count = |state: VerifyState| rows.iter().filter(|row| row.state == state).count();
    let (damaged, warnings) = (count(VerifyState::Damaged), count(VerifyState::Warning));
    if json {
        let domain = |wanted: VerifyDomain| {
            rows.iter().filter(|row| row.domain == wanted).collect::<Vec<_>>()
        };
        emit(
            true,
            &serde_json::json!({
                "resources": &collected.reports,
                "domains": {
                    "tools": domain(VerifyDomain::Tools),
                    "asr_models": domain(VerifyDomain::AsrModels),
                    "voice_enhancement": domain(VerifyDomain::VoiceEnhancement),
                },
                "summary": {
                    "intact": count(VerifyState::Intact),
                    "warnings": warnings,
                    "damaged": damaged,
                },
            }),
        )?;
    } else {
        emit_presentation(false, &verify_presentation(rows, warnings))?;
    }
    if damaged > 0 {
        let mut repairs = Vec::new();
        for repair in rows
            .iter()
            .filter(|row| row.state == VerifyState::Damaged)
            .filter_map(|row| row.repair.as_deref())
        {
            if !repairs.contains(&repair) {
                repairs.push(repair);
            }
        }
        bail!("{damaged} ressource(s) altérée(s). Pour réparer : {}", repairs.join(" ; "));
    }
    Ok(())
}

fn verify_presentation(rows: &[VerifyRow], warnings: usize) -> PresentationModel {
    let mut model = PresentationModel::with_title("Vérification des dépendances gérées par Nemo");
    if rows.is_empty() {
        model.add_paragraph("Aucune ressource n'est installée dans le magasin de Nemo.");
        return model;
    }
    for domain in VerifyDomain::ALL {
        model.add_heading(domain.heading());
        let in_domain = rows.iter().filter(|row| row.domain == domain).collect::<Vec<_>>();
        if in_domain.is_empty() {
            model.add_paragraph(domain.none_installed());
            continue;
        }
        let mut table = PresentationTable::new(["Ressource", "Version", "Fichiers", "Résultat"]);
        for row in in_domain {
            table.add_row([
                row.key.clone(),
                row.version.clone().unwrap_or_else(|| "-".to_owned()),
                match row.checked_files {
                    0 => "-".to_owned(),
                    count => count.to_string(),
                },
                match row.state {
                    VerifyState::Intact => "intègre".to_owned(),
                    VerifyState::Warning => format!("avertissement : {}", row.problems.join(" ; ")),
                    VerifyState::Damaged => format!("altéré : {}", row.problems.join(" ; ")),
                },
            ]);
        }
        model.add_table(table);
    }
    if warnings > 0 {
        model.add_paragraph(
            "Un modèle jamais vérifié se contrôle en ligne avec \
             `nemo deps asr-models verify <modèle>`.",
        );
    }
    model
}

/// Commande qui remplace une ressource altérée : la sonde d'un exécutable
/// abîmé peut encore répondre, donc il faut d'abord retirer la version en place.
pub(super) fn repair_hint(key: &str) -> String {
    use crate::cli::hints;
    if let Some(spec) =
        nemo_deps::RESOURCE_CATALOG.iter().find(|spec| resource_key(spec.id).as_str() == key)
    {
        // Le débruiteur a son domaine et ses commandes.
        if let Some(method) = nemo_app::voice_enhancement::voice_enhancement_of_resource(spec.id) {
            let name = voice_enhancement_name(Some(method));
            return format!(
                "`{}` puis `{}`",
                hints::voice_enhancement_remove(name, true),
                hints::voice_enhancement_install(name, false)
            );
        }
        // Seul l'outil abîmé est réinstallé : `--all` ajouterait tous les
        // outils facultatifs.
        return format!(
            "`{}` puis `{}`",
            hints::tool_remove(spec.id.as_str(), true),
            hints::tools_install(&[spec.id.as_str()], false)
        );
    }
    // L'installation remplace des modèles RNNoise altérés.
    if key == "audio-models/rnnoise" {
        let name = voice_enhancement_name(Some(nemo_core::VoiceEnhancementMethod::Rnnoise));
        return format!("`{}`", hints::voice_enhancement_install(name, false));
    }
    // Les clés ASR se lisent dans le catalogue, jamais en découpant la clé : un
    // nom inconnu n'invente pas de commande.
    if let Some(entry) = key.strip_prefix(&format!("{}/", nemo_asr::resources::MODELS_DIRECTORY)) {
        // Un artefact auxiliaire appartient à Nemo : le télécharger le répare.
        if let Some(artifact) = nemo_asr::AUXILIARY_ARTIFACTS
            .iter()
            .find(|artifact| format!("{}/{}", artifact.engine.as_str(), artifact.id) == entry)
        {
            return format!("`{}`", hints::asr_model_download(artifact.id, None, false));
        }
        // Un modèle n'est jamais remplacé en place : il se retire d'abord.
        if let Some(descriptor) = nemo_asr::MODEL_ARTIFACTS.iter().find(|descriptor| {
            format!("{}/{}", descriptor.engine.as_str(), descriptor.model.as_str()) == entry
        }) {
            let (model, engine) = (descriptor.model.as_str(), descriptor.engine.as_str());
            return format!(
                "`{}` puis `{}`",
                hints::asr_model_remove(model, Some(engine)),
                hints::asr_model_download(model, Some(engine), false)
            );
        }
    }
    format!("supprime {key} du magasin de ressources puis réinstalle-le")
}

#[cfg(test)]
mod tests {
    use super::super::verify_domains::{VerifyDomain, VerifyRow, VerifyState};
    use super::{repair_hint, verify_presentation};
    use crate::cli::Cli;
    use clap::Parser;

    /// Clés que Nemo peut publier dans le magasin de ressources.
    fn publishable_keys() -> Vec<String> {
        let models = nemo_asr::resources::MODELS_DIRECTORY;
        let mut keys = nemo_deps::RESOURCE_CATALOG
            .iter()
            .map(|spec| super::resource_key(spec.id).as_str().to_owned())
            .collect::<Vec<_>>();
        keys.extend(nemo_asr::MODEL_ARTIFACTS.iter().map(|descriptor| {
            format!("{models}/{}/{}", descriptor.engine.as_str(), descriptor.model.as_str())
        }));
        keys.extend(
            nemo_asr::AUXILIARY_ARTIFACTS
                .iter()
                .map(|artifact| format!("{models}/{}/{}", artifact.engine.as_str(), artifact.id)),
        );
        keys.push("audio-models/rnnoise".to_owned());
        keys
    }

    /// Commandes entre accents graves d'un texte.
    fn quoted_commands(text: &str) -> Vec<String> {
        text.split('`').skip(1).step_by(2).map(str::to_owned).collect()
    }

    fn assert_runnable(text: &str) {
        let commands = quoted_commands(text);
        assert!(!commands.is_empty(), "aucune commande dans : {text}");
        for command in commands {
            let arguments = command.split_whitespace().collect::<Vec<_>>();
            assert!(
                Cli::try_parse_from(&arguments).is_ok(),
                "commande refusée par le parseur : {command} (dans : {text})"
            );
        }
    }

    /// Chaque conseil de réparation est une commande que la CLI accepte telle
    /// quelle.
    #[test]
    fn every_repair_hint_is_a_real_command() {
        for key in publishable_keys() {
            assert_runnable(&repair_hint(&key));
        }
    }

    /// Le message d'un VAD absent ou altéré nomme une commande réelle.
    #[test]
    fn the_vad_error_names_a_real_command() -> Result<(), Box<dyn std::error::Error>> {
        let root = tempfile::tempdir()?;
        let error = nemo_asr::verify_auxiliary(root.path(), &nemo_asr::SILERO_VAD)
            .err()
            .ok_or("un VAD absent doit être refusé")?;
        assert_runnable(&error.to_string());
        Ok(())
    }

    #[test]
    fn repair_hints_name_the_command_that_replaces_the_resource() {
        assert_eq!(
            repair_hint("typst"),
            "`nemo deps tools remove typst --yes` puis `nemo deps tools install typst`"
        );
        let model = repair_hint("asr-models/faster-whisper/small");
        assert!(model.contains("nemo deps asr-models remove small --engine faster-whisper"));
        assert!(model.contains("nemo deps asr-models download small --engine faster-whisper"));
        assert_eq!(
            repair_hint("asr-models/whisper.cpp/silero-vad"),
            "`nemo deps asr-models download silero-vad`"
        );
        assert!(repair_hint("inconnu").contains("magasin de ressources"));
        assert!(!repair_hint("asr-models/whisper.cpp/inconnu").contains("nemo deps"));
        assert_eq!(
            repair_hint("audio-models/rnnoise"),
            "`nemo deps voice-enhancement install rnnoise`"
        );
        assert_eq!(
            repair_hint("deep_filter"),
            "`nemo deps voice-enhancement remove deep-filter --yes` puis \
             `nemo deps voice-enhancement install deep-filter`"
        );
    }

    fn row(key: &str, checked_files: usize) -> VerifyRow {
        VerifyRow {
            domain: VerifyDomain::VoiceEnhancement,
            key: key.to_owned(),
            version: Some("1".to_owned()),
            checked_files,
            state: VerifyState::Intact,
            problems: Vec::new(),
            repair: None,
        }
    }

    #[test]
    fn the_files_column_shows_a_dash_instead_of_zero() -> Result<(), Box<dyn std::error::Error>> {
        let rows = [row("audio-models/rnnoise", 0), row("audio-models/deep-filter", 3)];
        let json = serde_json::to_value(verify_presentation(&rows, 0))?;
        let files = |key: &str| {
            find_row(&json, key)
                .and_then(|cells| cells.get(2).and_then(|c| c.as_str().map(str::to_owned)))
        };
        assert_eq!(files("audio-models/rnnoise").as_deref(), Some("-"));
        assert_eq!(files("audio-models/deep-filter").as_deref(), Some("3"));
        Ok(())
    }

    /// Première ligne de tableau dont la première cellule est `key`.
    fn find_row(value: &serde_json::Value, key: &str) -> Option<Vec<serde_json::Value>> {
        match value {
            serde_json::Value::Array(items) => {
                if items.first().and_then(|first| first.as_str()) == Some(key) {
                    return Some(items.clone());
                }
                items.iter().find_map(|item| find_row(item, key))
            }
            serde_json::Value::Object(map) => map.values().find_map(|item| find_row(item, key)),
            _ => None,
        }
    }
}
