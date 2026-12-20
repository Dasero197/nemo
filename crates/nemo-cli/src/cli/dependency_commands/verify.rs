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
    use super::repair_hint;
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
}
