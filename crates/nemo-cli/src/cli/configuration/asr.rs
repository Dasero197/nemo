//! Commandes d'administration ASR centralisées sous `nemo config asr`.
//!
//! Les préférences globales restent dans `defaults.toml`, les profils techniques
//! dans `transcribe-sets/` et les modèles dans le magasin de ressources
//! (`resources/asr-models`). Un modèle n'est téléchargé que depuis sa révision
//! épinglée, et chaque fichier est vérifié avant publication.

use super::*;
use nemo_asr::{AsrModelLock, TranscribeSetStore, artifact_for, logical_models};
use nemo_core::{AsrEngineId, AsrModelId, AsrPreferences};
use std::{
    fs,
    io::{self, IsTerminal},
    path::{Component, Path, PathBuf},
    str::FromStr,
};

pub(crate) fn run_asr_config(
    command: AsrConfigCommand,
    json: bool,
    no_interactive: bool,
    yes: bool,
) -> Result<()> {
    match command {
        AsrConfigCommand::Show => show_asr_configuration(json),
        AsrConfigCommand::Engine { command } => run_asr_engine_command(command, json),
        AsrConfigCommand::Model { command } => {
            run_asr_model_command(command, json, no_interactive, yes)
        }
        AsrConfigCommand::TranscribeSet { command } => run_transcribe_set_command(command, json),
    }
}

fn defaults_registry() -> Result<DefaultsRegistry> {
    load_defaults(&defaults_config_path()?)
}

fn resolved_preferences(defaults: &DefaultsRegistry) -> Result<AsrPreferences> {
    AsrPreferences::from_layers(&nemo_config::defaults().user_defaults, &defaults.values)
        .context("résolution des préférences ASR effectives")
}

fn transcribe_set_store() -> Result<TranscribeSetStore> {
    Ok(TranscribeSetStore::new(nemo_config::user_config_directory()?.join("transcribe-sets")))
}

fn asr_cache_root() -> Result<PathBuf> {
    match nemo_asr::migrate_legacy_models() {
        Ok(nemo_asr::LegacyModels::Moved { from, to }) => crate::nemo_eprintln!(
            "Modèles ASR déplacés de {} vers {}.",
            from.display(),
            to.display()
        ),
        Ok(_) => {}
        Err(error) => crate::nemo_eprintln!("Avertissement : {error}"),
    }
    Ok(nemo_asr::models_root()?)
}

fn parse_engine(value: &str) -> Result<AsrEngineId> {
    AsrEngineId::from_str(value).with_context(|| {
        format!("moteur ASR invalide `{value}` ; valeurs admises : faster-whisper, whisper.cpp")
    })
}

fn selected_engine(explicit: Option<&str>, defaults: &DefaultsRegistry) -> Result<AsrEngineId> {
    match explicit {
        Some(value) => parse_engine(value),
        None => Ok(resolved_preferences(defaults)?.default_engine),
    }
}

fn parse_model(value: &str) -> Result<AsrModelId> {
    AsrModelId::from_str(value).with_context(|| {
        format!(
            "modèle ASR invalide `{value}` ; modèles admis : {}",
            logical_models().iter().map(ToString::to_string).collect::<Vec<_>>().join(", ")
        )
    })
}

fn descriptor_for(
    engine: AsrEngineId,
    model: AsrModelId,
) -> Result<nemo_asr::ModelArtifactDescriptor> {
    artifact_for(engine, model)
        .with_context(|| format!("aucun artefact catalogué pour {engine} / {model}"))
}

fn artifact_path(descriptor: nemo_asr::ModelArtifactDescriptor, cache_root: &Path) -> PathBuf {
    match descriptor.resolve_path(cache_root) {
        nemo_core::ResolvedModelArtifact::File { path, .. }
        | nemo_core::ResolvedModelArtifact::Directory { path, .. } => path,
    }
}

fn artifact_is_structurally_installed(
    descriptor: nemo_asr::ModelArtifactDescriptor,
    cache_root: &Path,
) -> bool {
    descriptor.validate_local_structure(cache_root).is_ok()
}

fn show_asr_configuration(json: bool) -> Result<()> {
    let defaults = defaults_registry()?;
    let preferences = resolved_preferences(&defaults)?;
    let descriptor = descriptor_for(preferences.default_engine, preferences.default_model)?;
    let cache_root = asr_cache_root()?;
    let model_path = artifact_path(descriptor, &cache_root);
    let installed = artifact_is_structurally_installed(descriptor, &cache_root);
    let set_store = transcribe_set_store()?;
    let set_state = match set_store.load(&preferences.default_transcribe_set) {
        Ok(set) => match set.validate_for_engine(preferences.default_engine) {
            Ok(()) => serde_json::json!({
                "status":"valid",
                "id":set.id,
                "name":set.name,
                "threads":set.common.execution.threads,
            }),
            Err(error) => {
                serde_json::json!({"status":"incompatible","id":set.id,"error":error.to_string()})
            }
        },
        Err(error) => {
            serde_json::json!({"status":"invalid_or_missing","id":preferences.default_transcribe_set,"error":error.to_string()})
        }
    };
    let legacy_model_reference = defaults.values.get("asr.legacy_model_reference").cloned();
    emit(
        json,
        &serde_json::json!({
            "status":"ok",
            "preferences":preferences,
            "active_model":{
                "engine":descriptor.engine,
                "model":descriptor.model,
                "format":descriptor.format,
                "path":model_path,
                "installed":installed,
                "qualification":descriptor.qualification,
            },
            "active_transcribe_set":set_state,
            "legacy_model_reference":legacy_model_reference,
            "migration_guidance":legacy_model_reference.as_ref().map(|_| "ancienne référence inactive : choisis un ID du catalogue avec `nemo config asr model set-default`"),
            "configuration_file":defaults_config_path()?,
            "transcribe_sets_directory":set_store.root(),
            "model_cache_directory":cache_root,
        }),
    )
}

fn run_asr_engine_command(command: AsrEngineCommand, json: bool) -> Result<()> {
    match command {
        AsrEngineCommand::Show => {
            let defaults = defaults_registry()?;
            let preferences = resolved_preferences(&defaults)?;
            let set_status = match transcribe_set_store()?.load(&preferences.default_transcribe_set)
            {
                Ok(set) => match set.validate_for_engine(preferences.default_engine) {
                    Ok(()) => serde_json::json!({"status":"compatible","id":set.id}),
                    Err(error) => {
                        serde_json::json!({"status":"incompatible","id":set.id,"error":error.to_string()})
                    }
                },
                Err(error) => {
                    serde_json::json!({"status":"missing_or_invalid","id":preferences.default_transcribe_set,"error":error.to_string()})
                }
            };
            emit(
                json,
                &serde_json::json!({
                    "engine":preferences.default_engine,
                    "model":preferences.default_model,
                    "transcribe_set":set_status,
                }),
            )
        }
        AsrEngineCommand::Set { engine } => {
            let engine = parse_engine(&engine)?;
            let path = defaults_config_path()?;
            let mut defaults = load_defaults(&path)?;
            let mut candidate = defaults.clone();
            candidate.values.insert("asr.default_engine".to_owned(), engine.to_string());
            let preferences = resolved_preferences(&candidate)?;
            let set = transcribe_set_store()?
                .load(&preferences.default_transcribe_set)
                .with_context(|| {
                    format!("chargement du Transcribe Set `{}`", preferences.default_transcribe_set)
                })?;
            set.validate_for_engine(engine).with_context(|| {
                format!(
                    "impossible de sélectionner {engine} : le Transcribe Set `{}` ne contient pas ses options",
                    set.id
                )
            })?;
            // La configuration n'est remplacée qu'après validation complète de la nouvelle combinaison.
            defaults.values.insert("asr.default_engine".to_owned(), engine.to_string());
            save_defaults(&path, &defaults)?;
            emit(
                json,
                &serde_json::json!({
                    "status":"updated",
                    "default_engine":engine,
                    "default_model":preferences.default_model,
                    "default_transcribe_set":preferences.default_transcribe_set,
                    "note":"le moteur sera utilisé à la prochaine ouverture d'une instance NemoApp",
                }),
            )
        }
    }
}

fn run_asr_model_command(
    command: AsrModelCommand,
    json: bool,
    no_interactive: bool,
    yes: bool,
) -> Result<()> {
    match command {
        AsrModelCommand::List { engine } => {
            let defaults = defaults_registry()?;
            let preferences = resolved_preferences(&defaults)?;
            let engine = selected_engine(engine.as_deref(), &defaults)?;
            let cache_root = asr_cache_root()?;
            let mut models = Vec::new();
            for model in logical_models() {
                let descriptor = descriptor_for(engine, model)?;
                let path = artifact_path(descriptor, &cache_root);
                models.push(serde_json::json!({
                    "engine":engine,
                    "model":model,
                    "format":descriptor.format,
                    "quantization":descriptor.quantization,
                    "license":descriptor.license,
                    "repository":descriptor.repository,
                    "repository_url":descriptor.repository_url,
                    "qualification":descriptor.qualification,
                    "installed":artifact_is_structurally_installed(descriptor, &cache_root),
                    "default":engine == preferences.default_engine && model == preferences.default_model,
                    "path":path,
                }));
            }
            emit(json, &serde_json::json!({"engine":engine,"models":models}))
        }
        AsrModelCommand::Show { model, engine } => {
            let defaults = defaults_registry()?;
            let preferences = resolved_preferences(&defaults)?;
            let engine = selected_engine(engine.as_deref(), &defaults)?;
            let model = parse_model(&model)?;
            let descriptor = descriptor_for(engine, model)?;
            let cache_root = asr_cache_root()?;
            let path = artifact_path(descriptor, &cache_root);
            let installed = artifact_is_structurally_installed(descriptor, &cache_root);
            emit(
                json,
                &serde_json::json!({
                    "descriptor":descriptor,
                    "path":path,
                    "installed":installed,
                    "is_default":engine == preferences.default_engine && model == preferences.default_model,
                    "integrity_verification":"not_available_without_qualified_manifest",
                }),
            )
        }
        AsrModelCommand::Download { model, engine } => {
            let defaults = defaults_registry()?;
            let engine = selected_engine(engine.as_deref(), &defaults)?;
            let model = parse_model(&model)?;
            let descriptor = descriptor_for(engine, model)?;
            descriptor.require_download_ready().with_context(|| {
                format!(
                    "téléchargement refusé pour {engine} / {model} : aucune révision Hugging Face immuable et qualifiée"
                )
            })?;
            let cache_root = asr_cache_root()?;
            let mut progress_tick = 0_usize;
            let stderr_is_terminal = io::stderr().is_terminal();
            // Suit le focus pendant le téléchargement : la notification de fin
            // ne part pas si la fenêtre est restée au premier plan.
            let _focus = (stderr_is_terminal && !json).then(nemo_notify::focus::monitor);
            let download_result =
                nemo_asr::download_model_with_progress(descriptor, &cache_root, &mut |event| {
                    super::super::support::render_progress_event(
                        event,
                        &mut progress_tick,
                        json,
                        stderr_is_terminal,
                    );
                });
            if download_result.is_err() {
                super::super::support::finish_progress_line(stderr_is_terminal, json);
            }
            let report = download_result
                .with_context(|| format!("téléchargement et vérification de {engine} / {model}"))?;
            emit(
                json,
                &serde_json::json!({
                    "status":report.status,
                    "engine":report.engine,
                    "model":report.model,
                    "repository":report.repository,
                    "revision":report.revision,
                    "path":report.path,
                    "size_bytes":report.total_size_bytes,
                    "manifest_sha256":report.manifest_sha256,
                    "files":report.files,
                    "integrity_verified":report.integrity_verified,
                }),
            )
        }
        AsrModelCommand::Verify { model, engine } => {
            let defaults = defaults_registry()?;
            let preferences = resolved_preferences(&defaults)?;
            let engine = selected_engine(engine.as_deref(), &defaults)?;
            let model = parse_model(&model)?;
            let descriptor = descriptor_for(engine, model)?;
            let cache_root = asr_cache_root()?;
            let report = nemo_asr::verify_model(descriptor, &cache_root).with_context(|| {
                format!("vérification d'intégrité du modèle {engine} / {model}")
            })?;
            emit(
                json,
                &serde_json::json!({
                    "status":"integrity_valid",
                    "engine":engine,
                    "model":model,
                    "path":report.path,
                    "is_default":engine == preferences.default_engine && model == preferences.default_model,
                    "integrity_verified":report.integrity_verified,
                    "manifest_sha256":report.manifest_sha256,
                    "repository":report.repository,
                    "revision":report.revision,
                    "size_bytes":report.total_size_bytes,
                    "files":report.files,
                }),
            )
        }
        AsrModelCommand::Remove { model, engine } => {
            let defaults = defaults_registry()?;
            let preferences = resolved_preferences(&defaults)?;
            let engine = selected_engine(engine.as_deref(), &defaults)?;
            let model = parse_model(&model)?;
            let descriptor = descriptor_for(engine, model)?;
            let cache_root = asr_cache_root()?;
            let path = artifact_path(descriptor, &cache_root);
            let exists = model_artifact_exists(&cache_root, &path)?;
            if !exists {
                return emit(
                    json,
                    &serde_json::json!({
                        "status":"not_installed","engine":engine,"model":model,"path":path,
                    }),
                );
            }
            let is_default =
                engine == preferences.default_engine && model == preferences.default_model;
            confirm_model_removal(&path, is_default, json, no_interactive, yes)?;
            // Le verrou exclusif échoue immédiatement si une transcription utilise encore ce modèle.
            let _model_lock = AsrModelLock::try_lock_exclusive(&cache_root, engine, model)?;
            // Un modèle publié dans le magasin est retiré avec son reçu ; un
            // modèle antérieur au magasin est supprimé fichier par fichier.
            let removed = nemo_asr::remove_model(descriptor, &cache_root)?
                || remove_model_artifact_safely(&cache_root, &path)?;
            emit(
                json,
                &serde_json::json!({
                    "status":if removed {"removed"} else {"not_installed"},
                    "engine":engine,
                    "model":model,
                    "was_default":is_default,
                    "path":path,
                    "warning":if is_default {Some("le modèle par défaut a été retiré ; sélectionne un autre modèle ou restaure son artefact avant une transcription")} else {None},
                }),
            )
        }
        AsrModelCommand::SetDefault { model } => {
            let defaults_path = defaults_config_path()?;
            let mut defaults = load_defaults(&defaults_path)?;
            let preferences = resolved_preferences(&defaults)?;
            let model = parse_model(&model)?;
            let descriptor = descriptor_for(preferences.default_engine, model)?;
            let cache_root = asr_cache_root()?;
            let installed = artifact_is_structurally_installed(descriptor, &cache_root);
            defaults.values.insert("asr.default_model".to_owned(), model.to_string());
            defaults.values.remove("asr.legacy_model_reference");
            let updated = resolved_preferences(&defaults)?;
            save_defaults(&defaults_path, &defaults)?;
            emit(
                json,
                &serde_json::json!({
                    "status":"updated",
                    "default_engine":updated.default_engine,
                    "default_model":updated.default_model,
                    "installed":installed,
                    "warning":if installed {None} else {Some("le modèle n'est pas présent dans le cache ; le préflight de transcription le signalera")},
                }),
            )
        }
    }
}

fn run_transcribe_set_command(command: TranscribeSetCommand, json: bool) -> Result<()> {
    let store = transcribe_set_store()?;
    match command {
        TranscribeSetCommand::List => {
            let defaults = defaults_registry()?;
            let preferences = resolved_preferences(&defaults)?;
            let sets = store.list()?;
            let rows = sets
                .iter()
                .map(|set| {
                    serde_json::json!({
                        "id":set.id,
                        "name":set.name,
                        "description":set.description,
                        "builtin":set.builtin,
                        "supports_faster_whisper":set.supports_faster_whisper,
                        "supports_whisper_cpp":set.supports_whisper_cpp,
                        "default":set.id == preferences.default_transcribe_set,
                    })
                })
                .collect::<Vec<_>>();
            emit(
                json,
                &serde_json::json!({"default":preferences.default_transcribe_set,"sets":rows}),
            )
        }
        TranscribeSetCommand::Show { id } => {
            let set =
                store.load(&id).with_context(|| format!("chargement du Transcribe Set `{id}`"))?;
            emit(json, &set)
        }
        TranscribeSetCommand::Clone { source, id } => {
            let set = store
                .clone_set(&source, &id)
                .with_context(|| format!("clonage du Transcribe Set `{source}` vers `{id}`"))?;
            emit(json, &serde_json::json!({"status":"created","set":set}))
        }
        TranscribeSetCommand::Validate { id, engine } => {
            let defaults = defaults_registry()?;
            let preferences = resolved_preferences(&defaults)?;
            let set =
                store.load(&id).with_context(|| format!("chargement du Transcribe Set `{id}`"))?;
            set.validate()?;
            let engines = match engine {
                Some(engine) => vec![parse_engine(&engine)?],
                None => vec![preferences.default_engine],
            };
            for engine in &engines {
                set.validate_for_engine(*engine).with_context(|| {
                    format!("validation du Transcribe Set `{id}` pour {engine}")
                })?;
                let _validated_options = set.engine_options(*engine)?;
            }
            emit(
                json,
                &serde_json::json!({
                    "status":"valid",
                    "id":set.id,
                    "engines_validated":engines,
                    "supports_faster_whisper":set.engines.faster_whisper.is_some(),
                    "supports_whisper_cpp":set.engines.whisper_cpp.is_some(),
                }),
            )
        }
        TranscribeSetCommand::SetDefault { id } => {
            let defaults_path = defaults_config_path()?;
            let mut defaults = load_defaults(&defaults_path)?;
            let preferences = resolved_preferences(&defaults)?;
            let set =
                store.load(&id).with_context(|| format!("chargement du Transcribe Set `{id}`"))?;
            set.validate_for_engine(preferences.default_engine).with_context(|| {
                format!(
                    "le set `{id}` n'est pas compatible avec le moteur actif {}",
                    preferences.default_engine
                )
            })?;
            defaults.values.insert("asr.default_transcribe_set".to_owned(), id.clone());
            let updated = resolved_preferences(&defaults)?;
            save_defaults(&defaults_path, &defaults)?;
            emit(
                json,
                &serde_json::json!({
                    "status":"updated",
                    "default_transcribe_set":updated.default_transcribe_set,
                    "engine":updated.default_engine,
                }),
            )
        }
        TranscribeSetCommand::Export { id, output } => {
            store.export_file(&id, &output).with_context(|| {
                format!("export du Transcribe Set `{id}` vers {}", output.display())
            })?;
            emit(json, &serde_json::json!({"status":"exported","id":id,"path":output}))
        }
        TranscribeSetCommand::Import { input } => {
            let set = store
                .import_file(&input)
                .with_context(|| format!("import du Transcribe Set depuis {}", input.display()))?;
            emit(json, &serde_json::json!({"status":"imported","set":set}))
        }
    }
}

fn model_artifact_exists(cache_root: &Path, target: &Path) -> Result<bool> {
    if !target.starts_with(cache_root) || target == cache_root {
        bail!(
            "le chemin cible doit être un artefact strictement situé sous le dossier des modèles ASR"
        );
    }
    match fs::symlink_metadata(cache_root) {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_dir() => {
            bail!(
                "le dossier des modèles ASR doit être un répertoire réel, non symbolique : {}",
                cache_root.display()
            );
        }
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => {
            return Err(error).with_context(|| {
                format!("inspection du dossier des modèles ASR {}", cache_root.display())
            });
        }
    }
    let relative = target.strip_prefix(cache_root).context("chemin d'artefact invalide")?;
    let mut current = cache_root.to_path_buf();
    for component in relative.components() {
        if !matches!(component, Component::Normal(_)) {
            bail!("composant de chemin d'artefact non autorisé");
        }
        current.push(component.as_os_str());
        match fs::symlink_metadata(&current) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                bail!(
                    "refus de suivre un lien symbolique dans le dossier des modèles ASR : {}",
                    current.display()
                );
            }
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(error) => {
                return Err(error).with_context(|| format!("inspection de {}", current.display()));
            }
        }
    }
    Ok(true)
}

fn confirm_model_removal(
    path: &Path,
    is_default: bool,
    json: bool,
    no_interactive: bool,
    yes: bool,
) -> Result<()> {
    if yes {
        return Ok(());
    }
    if json || no_interactive || !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        bail!(
            "suppression du modèle confirmée uniquement avec un terminal interactif ou --yes ; vérifie le chemin puis relance avec --yes : {}",
            path.display()
        );
    }
    let default_warning = if is_default {
        " Attention : il s'agit du modèle par défaut et les transcriptions échoueront jusqu'à sa restauration ou son remplacement."
    } else {
        ""
    };
    let answer = prompt_line(&format!(
        "Supprimer définitivement l'artefact ASR {} ?{} [y/N]",
        path.display(),
        default_warning,
    ))?;
    if matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes" | "o" | "oui") {
        Ok(())
    } else {
        bail!("suppression annulée ; aucun fichier n'a été modifié")
    }
}

fn remove_model_artifact_safely(cache_root: &Path, target: &Path) -> Result<bool> {
    if !model_artifact_exists(cache_root, target)? {
        return Ok(false);
    }
    let metadata = fs::symlink_metadata(target)
        .with_context(|| format!("inspection de l'artefact {}", target.display()))?;
    if metadata.file_type().is_symlink() {
        bail!("refus de supprimer un lien symbolique comme artefact ASR : {}", target.display());
    }
    if metadata.is_dir() {
        fs::remove_dir_all(target)
            .with_context(|| format!("suppression du répertoire de modèle {}", target.display()))?;
    } else if metadata.is_file() {
        // Le reçu appartient au répertoire de révision GGML. Le valider avant
        // de toucher au poids évite une suppression partielle si le reçu est suspect.
        let receipt = target.parent().map(|parent| parent.join(".nemo-model-manifest.json"));
        let receipt_exists = if let Some(receipt_path) = receipt.as_deref() {
            match fs::symlink_metadata(receipt_path) {
                Ok(receipt_metadata)
                    if receipt_metadata.is_file() && !receipt_metadata.file_type().is_symlink() =>
                {
                    true
                }
                Ok(_) => {
                    bail!("reçu ASR non régulier ou symbolique refusé : {}", receipt_path.display())
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => false,
                Err(error) => {
                    return Err(error)
                        .with_context(|| format!("inspection du reçu {}", receipt_path.display()));
                }
            }
        } else {
            false
        };
        fs::remove_file(target)
            .with_context(|| format!("suppression du fichier de modèle {}", target.display()))?;
        if receipt_exists {
            if let Some(receipt_path) = receipt {
                fs::remove_file(&receipt_path).with_context(|| {
                    format!("suppression du reçu de modèle {}", receipt_path.display())
                })?;
            }
        }
    } else {
        bail!(
            "l'artefact ASR n'est ni un fichier ni un répertoire régulier : {}",
            target.display()
        );
    }

    // Nettoie uniquement les répertoires parents devenus vides, sans jamais retirer la racine.
    let mut parent = target.parent();
    while let Some(directory) = parent {
        if directory == cache_root || !directory.starts_with(cache_root) {
            break;
        }
        match fs::read_dir(directory) {
            Ok(entries) => {
                // Inspecte seulement la première entrée : un répertoire n'est supprimé
                // que si l'itérateur est réellement vide. `take(1)` évite un emprunt
                // mutable dans un garde de pattern, interdit par Rust.
                if entries.take(1).next().is_none() {
                    fs::remove_dir(directory).with_context(|| {
                        format!("nettoyage du répertoire ASR vide {}", directory.display())
                    })?;
                } else {
                    break;
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(error)
                    .with_context(|| format!("inspection de {}", directory.display()));
            }
        }
        parent = directory.parent();
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::{
        artifact_path, confirm_model_removal, model_artifact_exists, remove_model_artifact_safely,
    };
    use crate::cli::commands::Cli;
    use clap::Parser;
    use nemo_asr::artifact_for;
    use nemo_core::{AsrEngineId, AsrModelId};
    use std::{fs, path::Path};

    #[test]
    fn model_removal_cannot_target_the_cache_root() -> Result<(), Box<dyn std::error::Error>> {
        let temp = tempfile::tempdir()?;
        let cache = temp.path().join("cache");
        fs::create_dir_all(&cache)?;
        assert!(model_artifact_exists(&cache, &cache).is_err());
        Ok(())
    }

    #[test]
    fn model_removal_requires_explicit_confirmation_in_noninteractive_modes() {
        let path = Path::new("/cache/asr/whisper.cpp/small/model.bin");
        assert!(confirm_model_removal(path, false, true, false, false).is_err());
        assert!(confirm_model_removal(path, false, false, true, false).is_err());
        assert!(confirm_model_removal(path, false, true, false, true).is_ok());
    }

    #[test]
    fn model_removal_is_confined_to_the_resolved_cache_artifact()
    -> Result<(), Box<dyn std::error::Error>> {
        let temp = tempfile::tempdir()?;
        let cache = temp.path().join("models").join("asr");
        let descriptor = artifact_for(AsrEngineId::FasterWhisper, AsrModelId::Small)
            .ok_or("descriptor absent")?;
        let path = artifact_path(descriptor, &cache);
        fs::create_dir_all(&path)?;
        fs::write(path.join("config.json"), b"{}")?;
        fs::write(path.join("model.bin"), b"weights")?;
        assert!(model_artifact_exists(&cache, &path)?);
        assert!(remove_model_artifact_safely(&cache, &path)?);
        assert!(!path.exists());
        assert!(!cache.join("faster-whisper").join("small").exists());
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn model_removal_refuses_symlinked_artifact_ancestors() -> Result<(), Box<dyn std::error::Error>>
    {
        use std::os::unix::fs::symlink;
        let temp = tempfile::tempdir()?;
        let cache = temp.path().join("cache");
        fs::create_dir_all(&cache)?;
        let outside = temp.path().join("outside");
        fs::create_dir_all(&outside)?;
        let descriptor =
            artifact_for(AsrEngineId::WhisperCpp, AsrModelId::Small).ok_or("descriptor absent")?;
        let path = artifact_path(descriptor, &cache);
        let parent = path.parent().and_then(Path::parent).ok_or("parent absent")?;
        fs::create_dir_all(parent.parent().ok_or("model parent absent")?)?;
        symlink(&outside, parent)?;
        assert!(model_artifact_exists(&cache, &path).is_err());
        Ok(())
    }
    #[test]
    fn nested_asr_commands_are_available_to_clap_and_discovery() {
        assert!(Cli::try_parse_from(["nemo", "config", "asr", "show"]).is_ok());
        assert!(Cli::try_parse_from(["nemo", "config", "asr", "engine", "show"]).is_ok());
        assert!(
            Cli::try_parse_from(["nemo", "config", "asr", "engine", "set", "whisper.cpp"]).is_ok()
        );
        assert!(
            Cli::try_parse_from([
                "nemo",
                "config",
                "asr",
                "model",
                "list",
                "--engine",
                "faster-whisper"
            ])
            .is_ok()
        );
        assert!(Cli::try_parse_from(["nemo", "config", "asr", "model", "show", "small"]).is_ok());
        assert!(
            Cli::try_parse_from(["nemo", "config", "asr", "model", "download", "small"]).is_ok()
        );
        assert!(Cli::try_parse_from(["nemo", "config", "asr", "model", "verify", "small"]).is_ok());
        assert!(
            Cli::try_parse_from(["nemo", "config", "asr", "model", "remove", "small", "--yes"])
                .is_ok()
        );
        assert!(
            Cli::try_parse_from(["nemo", "config", "asr", "model", "set-default", "small"]).is_ok()
        );
        assert!(Cli::try_parse_from(["nemo", "config", "asr", "transcribe-set", "list"]).is_ok());
        assert!(
            Cli::try_parse_from(["nemo", "config", "asr", "transcribe-set", "show", "standard"])
                .is_ok()
        );
        assert!(
            Cli::try_parse_from([
                "nemo",
                "config",
                "asr",
                "transcribe-set",
                "clone",
                "standard",
                "portable"
            ])
            .is_ok()
        );
        assert!(
            Cli::try_parse_from([
                "nemo",
                "config",
                "asr",
                "transcribe-set",
                "validate",
                "standard",
                "--engine",
                "whisper.cpp"
            ])
            .is_ok()
        );
        assert!(
            Cli::try_parse_from([
                "nemo",
                "config",
                "asr",
                "transcribe-set",
                "set-default",
                "standard"
            ])
            .is_ok()
        );
        assert!(
            Cli::try_parse_from([
                "nemo",
                "config",
                "asr",
                "transcribe-set",
                "export",
                "standard",
                "profile.toml"
            ])
            .is_ok()
        );
        assert!(
            Cli::try_parse_from([
                "nemo",
                "config",
                "asr",
                "transcribe-set",
                "import",
                "profile.toml"
            ])
            .is_ok()
        );

        let discovery = crate::cli::discovery::discover_cli_tree(Some("config.asr"));
        assert_eq!(discovery["name"], "asr");
        let names = discovery
            .get("subcommands")
            .and_then(serde_json::Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|item| item["name"].as_str())
            .collect::<Vec<_>>();
        assert!(names.contains(&"show"));
        assert!(names.contains(&"engine"));
        assert!(names.contains(&"model"));
        assert!(names.contains(&"transcribe-set"));
    }
}
