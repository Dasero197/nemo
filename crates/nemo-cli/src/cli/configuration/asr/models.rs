//! Modèles des moteurs locaux : catalogue, téléchargement, vérification et
//! suppression (`nemo deps asr-models`), et choix du modèle par défaut
//! (`nemo config asr local set-model`).
use super::*;
use nemo_fs::ReadablePath;

pub(super) fn artifact_path(
    descriptor: nemo_asr::ModelArtifactDescriptor,
    cache_root: &Path,
) -> PathBuf {
    match descriptor.resolve_path(cache_root) {
        nemo_core::ResolvedModelArtifact::File { path, .. }
        | nemo_core::ResolvedModelArtifact::Directory { path, .. } => path,
    }
}

pub(super) fn artifact_is_structurally_installed(
    descriptor: nemo_asr::ModelArtifactDescriptor,
    cache_root: &Path,
) -> bool {
    descriptor.validate_local_structure(cache_root).is_ok()
}

/// Le dossier du modèle existe, mais sa structure est incomplète (fichiers
/// manquants, vides ou tronqués) : ni installé ni absent.
pub(super) fn is_incomplete(
    descriptor: nemo_asr::ModelArtifactDescriptor,
    cache_root: &Path,
) -> bool {
    !artifact_is_structurally_installed(descriptor, cache_root)
        && model_artifact_exists(cache_root, &artifact_path(descriptor, cache_root))
            .unwrap_or(false)
}

/// Phrase de réparation d'un modèle qui n'est pas prêt : un dossier incomplet
/// se retire avant de se télécharger de nouveau (le téléchargement refuse un
/// dossier existant), un modèle absent se télécharge. Une seule règle pour
/// `deps list`, `config asr local` et `doctor`.
pub(crate) fn model_repair_advice(model: &str, engine: Option<&str>, incomplete: bool) -> String {
    let download = crate::cli::hints::asr_model_download(model, engine, false);
    if incomplete {
        format!(
            "retire-le avec `{}`, puis télécharge-le de nouveau avec `{download}`",
            crate::cli::hints::asr_model_remove(model, engine)
        )
    } else {
        format!("télécharge-le avec `{download}`")
    }
}

/// Refuse d'afficher un état quand le dossier des modèles est un lien
/// symbolique : les commandes qui écrivent le refusent, un état « installé »
/// serait trompeur.
fn ensure_real_models_root(cache_root: &Path) -> Result<()> {
    match nemo_asr::models_root_refusal(cache_root) {
        Some(refusal) => bail!("{refusal}"),
        None => Ok(()),
    }
}

/// `nemo deps asr-models` : téléchargement, vérification et retrait des modèles
/// des moteurs locaux. Le choix du modèle par défaut reste dans
/// `nemo config asr local set-model`.
pub(crate) fn run_asr_model_command(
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
            ensure_real_models_root(&cache_root)?;
            let mut models = Vec::new();
            // Hors de la sortie JSON, dont le contrat ne change pas : seul l'affichage
            // distingue un dossier incomplet d'un modèle absent.
            let mut incomplete = Vec::new();
            for model in logical_models() {
                let descriptor = descriptor_for(engine, model)?;
                incomplete.push(is_incomplete(descriptor, &cache_root));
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
            let mut table = nemo_core::PresentationTable::new(["Modèle", "Statut", "Format"]);
            for (entry, incomplete) in models.iter().zip(incomplete) {
                let text = |key: &str| {
                    entry.get(key).and_then(serde_json::Value::as_str).unwrap_or("—").to_owned()
                };
                let flag =
                    |key: &str| entry.get(key).and_then(serde_json::Value::as_bool) == Some(true);
                let status = match (flag("installed"), incomplete, flag("default")) {
                    (true, _, true) => "installé (par défaut)",
                    (true, _, false) => "installé",
                    (false, true, true) => "incomplet (par défaut)",
                    (false, true, false) => "incomplet",
                    (false, false, true) => "absent (par défaut)",
                    (false, false, false) => "absent",
                };
                table.add_row([
                    text("model"),
                    status.to_owned(),
                    super::views::format_name(&text("format")),
                ]);
            }
            let (auxiliaries, auxiliary_table) =
                super::auxiliary::auxiliary_listing(engine, &cache_root)?;
            let data = serde_json::json!({
                "engine":engine,
                "models":models,
                "auxiliary_artifacts":auxiliaries,
            });
            let mut model = presentation_from_data(format!("Modèles ASR de {engine}"), &data)?;
            model.add_table(table);
            if let Some(auxiliary_table) = auxiliary_table {
                model.add_heading("Artefacts partagés par les modèles");
                model.add_table(auxiliary_table);
            }
            model.add_paragraph(
                "Télécharge un modèle avec `nemo deps asr-models download <modèle>` ; choisis celui par défaut avec `nemo config asr local set-model <modèle>`.",
            );
            emit_presentation(json, &model)
        }
        AsrModelCommand::Show { model, engine } => {
            let model = match parse_asr_artifact(&model)? {
                AsrArtifact::Auxiliary(artifact) => {
                    return super::auxiliary::show(artifact, engine.as_deref(), json);
                }
                AsrArtifact::Model(model) => model,
            };
            let defaults = defaults_registry()?;
            let preferences = resolved_preferences(&defaults)?;
            let engine = selected_engine(engine.as_deref(), &defaults)?;
            let descriptor = descriptor_for(engine, model)?;
            let cache_root = asr_cache_root()?;
            ensure_real_models_root(&cache_root)?;
            let path = artifact_path(descriptor, &cache_root);
            let installed = artifact_is_structurally_installed(descriptor, &cache_root);
            // Ce que Nemo sait de l'intégrité, sans réseau : `verify` reste le
            // contrôle complet.
            let incomplete = is_incomplete(descriptor, &cache_root);
            let integrity = match nemo_asr::inspect_installed_model(descriptor, &cache_root)? {
                nemo_asr::InstalledModelState::Verified { .. } => "verified",
                nemo_asr::InstalledModelState::Altered { .. } => "altered",
                nemo_asr::InstalledModelState::Unverified => "unverified",
                nemo_asr::InstalledModelState::Missing { .. } if incomplete => "incomplete",
                nemo_asr::InstalledModelState::Missing { .. } => "missing",
            };
            // Un dossier présent mais incomplet ne se répare qu'en le retirant.
            let repair = incomplete.then(|| {
                let (name, engine_name) = (model.to_string(), engine.to_string());
                format!(
                    "`{}` puis `{}`",
                    crate::cli::hints::asr_model_remove(&name, Some(&engine_name)),
                    crate::cli::hints::asr_model_download(&name, Some(&engine_name), false)
                )
            });
            emit_presentation(
                json,
                &views::model_show(&serde_json::json!({
                    "descriptor":descriptor,
                    "path":path,
                    "installed":installed,
                    "is_default":engine == preferences.default_engine && model == preferences.default_model,
                    "integrity":integrity,
                    "repair":repair,
                })),
            )
        }
        AsrModelCommand::Download { model, engine } => {
            let model = match parse_asr_artifact(&model)? {
                AsrArtifact::Auxiliary(artifact) => {
                    return super::auxiliary::download(artifact, engine.as_deref(), json);
                }
                AsrArtifact::Model(model) => model,
            };
            let defaults = defaults_registry()?;
            let engine = selected_engine(engine.as_deref(), &defaults)?;
            let descriptor = descriptor_for(engine, model)?;
            descriptor.require_download_ready().with_context(|| {
                format!(
                    "téléchargement refusé pour {engine} / {model} : aucune révision Hugging Face immuable et qualifiée"
                )
            })?;
            let cache_root = asr_cache_root()?;
            let mut progress_tick = 0_usize;
            let stderr_is_terminal = super::super::support::stderr_is_tty();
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
            // whisper.cpp lit Silero VAD dans un fichier à part, installé avec ses
            // modèles ; faster-whisper l'embarque dans son runtime.
            let mut auxiliaries = Vec::new();
            for artifact in
                nemo_asr::AUXILIARY_ARTIFACTS.iter().filter(|artifact| artifact.engine == engine)
            {
                match super::auxiliary::install_with_progress(artifact, &cache_root, json) {
                    Ok(report) => auxiliaries.push(report),
                    Err(error) => {
                        // Le modèle, lui, est installé et vérifié : un consommateur
                        // JSON reçoit son état avant l'échec du fichier annexe.
                        if json {
                            emit_presentation(
                                json,
                                &views::model_download(&download_record(
                                    &report,
                                    None,
                                    Some((artifact.id, &crate::cli::support::error_text(&error))),
                                )),
                            )?;
                        }
                        return Err(companion_failure(
                            &model.to_string(),
                            artifact.id,
                            engine.as_str(),
                            &error,
                        ));
                    }
                }
            }
            let vad_model = auxiliaries.first().and_then(|vad| serde_json::to_value(vad).ok());
            emit_presentation(
                json,
                &views::model_download(&download_record(&report, vad_model, None)),
            )
        }
        AsrModelCommand::Verify { model, engine } => {
            let model = match parse_asr_artifact(&model)? {
                AsrArtifact::Auxiliary(artifact) => {
                    return super::auxiliary::verify(artifact, engine.as_deref(), json);
                }
                AsrArtifact::Model(model) => model,
            };
            let defaults = defaults_registry()?;
            let preferences = resolved_preferences(&defaults)?;
            let explicit_engine = engine.clone();
            let engine = selected_engine(engine.as_deref(), &defaults)?;
            let descriptor = descriptor_for(engine, model)?;
            let cache_root = asr_cache_root()?;
            if !model_artifact_exists(&cache_root, &artifact_path(descriptor, &cache_root))? {
                anyhow::bail!(
                    "le modèle {engine} / {model} n'est pas installé ; télécharge-le avec `{}`",
                    crate::cli::hints::asr_model_download(
                        &model.to_string(),
                        explicit_engine.as_deref(),
                        false
                    )
                );
            }
            let report = nemo_asr::verify_model(descriptor, &cache_root).with_context(|| {
                format!("vérification d'intégrité du modèle {engine} / {model}")
            })?;
            // Le modèle seul ne suffit pas : le set par défaut peut exiger un
            // artefact partagé du moteur.
            let (auxiliaries, warning) = super::auxiliary::verify_required(engine, &cache_root)?;
            emit_presentation(
                json,
                &views::model_verify(&serde_json::json!({
                    "status":"integrity_valid",
                    "engine":engine,
                    "model":model,
                    "path":report.path,
                    "is_default":engine == preferences.default_engine && model == preferences.default_model,
                    "integrity_verified":report.integrity_verified,
                    // Vrai quand ce contrôle a enregistré un modèle que Nemo ne
                    // connaissait pas encore (copie manuelle, ancien cache).
                    "recorded":report.status == "recorded",
                    "manifest_sha256":report.manifest_sha256,
                    "repository":report.repository,
                    "revision":report.revision,
                    "size_bytes":report.total_size_bytes,
                    "files":report.files,
                    "auxiliary_artifacts":auxiliaries,
                    "warning":warning,
                })),
            )
        }
        AsrModelCommand::Remove { model, engine } => {
            let model = match parse_asr_artifact(&model)? {
                AsrArtifact::Auxiliary(artifact) => {
                    return super::auxiliary::remove(
                        artifact,
                        engine.as_deref(),
                        json,
                        no_interactive,
                        yes,
                    );
                }
                AsrArtifact::Model(model) => model,
            };
            let defaults = defaults_registry()?;
            let preferences = resolved_preferences(&defaults)?;
            let engine = selected_engine(engine.as_deref(), &defaults)?;
            let descriptor = descriptor_for(engine, model)?;
            let cache_root = asr_cache_root()?;
            let path = artifact_path(descriptor, &cache_root);
            let exists = model_artifact_exists(&cache_root, &path)?
                || nemo_asr::model_is_managed(descriptor, &cache_root);
            if !exists {
                return emit_presentation(
                    json,
                    &views::removal(&serde_json::json!({
                        "status":"not_installed","engine":engine,"model":model,"path":path,
                    })),
                );
            }
            let is_default = engine == preferences.preferred_local_engine()
                && model == preferences.default_model;
            // Le dernier modèle d'un moteur emmène les artefacts qu'il partageait.
            let companions = super::auxiliary::companions_of_last_model(engine, model, &cache_root);
            if !confirm_model_removal(&path, is_default, &companions, json, no_interactive, yes)? {
                return emit_presentation(
                    json,
                    &crate::cli::dependency_commands::removal_cancelled(
                        "Suppression du modèle ASR",
                    )?,
                );
            }
            // Les verrous exclusifs échouent immédiatement si une transcription
            // utilise encore ce modèle ou un artefact emmené.
            let _model_lock = AsrModelLock::try_lock_exclusive(&cache_root, engine, model)?;
            let _companion_locks = companions
                .iter()
                .map(|artifact| AsrModelLock::try_lock_exclusive_auxiliary(&cache_root, artifact))
                .collect::<nemo_core::CoreResult<Vec<_>>>()?;
            // Un modèle publié dans le magasin est retiré avec son reçu ; un
            // modèle antérieur au magasin est supprimé fichier par fichier.
            let removed = nemo_asr::remove_model(descriptor, &cache_root)?
                || remove_model_artifact_safely(&cache_root, &path)?;
            let mut companions_removed = Vec::new();
            for artifact in &companions {
                if nemo_asr::remove_auxiliary(&cache_root, artifact)? {
                    companions_removed.push(artifact.id);
                }
            }
            emit_presentation(
                json,
                &views::removal(&serde_json::json!({
                    "status":if removed {"removed"} else {"not_installed"},
                    "engine":engine,
                    "model":model,
                    "was_default":is_default,
                    "path":path,
                    "companions_removed":companions_removed,
                    "warning":if is_default {Some("le modèle par défaut a été retiré ; sélectionne un autre modèle ou restaure son artefact avant une transcription")} else {None},
                })),
            )
        }
    }
}

/// Modèles des moteurs locaux pour la vue d'ensemble de `nemo deps list` : ceux
/// installés, et le modèle par défaut du moteur local préféré même absent.
pub(crate) fn asr_models_overview() -> Result<Vec<serde_json::Value>> {
    let preferences = resolved_preferences(&defaults_registry()?)?;
    let cache_root = asr_cache_root()?;
    let mut models = Vec::new();
    for engine in [AsrEngineId::FasterWhisper, AsrEngineId::WhisperCpp] {
        for model in logical_models() {
            let descriptor = descriptor_for(engine, model)?;
            let installed = artifact_is_structurally_installed(descriptor, &cache_root);
            let incomplete = is_incomplete(descriptor, &cache_root);
            let default = engine == preferences.preferred_local_engine()
                && model == preferences.default_model;
            if installed || incomplete || default {
                let mut entry = serde_json::json!({
                    "engine": engine,
                    "model": model,
                    "installed": installed,
                    "default": default,
                });
                // Seul un dossier incomplet ajoute une clé : le contrat JSON d'un
                // modèle installé ou absent ne change pas.
                if incomplete && let Some(object) = entry.as_object_mut() {
                    object.insert("incomplete".to_owned(), serde_json::Value::Bool(true));
                }
                models.push(entry);
            }
        }
    }
    Ok(models)
}

/// `nemo config asr local set-model` : modèle logique par défaut.
pub(super) fn set_default_model(model: &str, json: bool) -> Result<()> {
    let state = apply_default_model(model)?;
    let mut sentences =
        vec![format!("Modèle par défaut : {}.", state["default_model"].as_str().unwrap_or("?"))];
    if let Some(warning) = state["warning"].as_str() {
        sentences.push(capitalized_sentence(warning));
    }
    emit_saved(json, "Modèle par défaut enregistré", sentences, &state)
}

/// `nemo config asr local set-model` sans affichage ; retourne l'état résultant.
pub(crate) fn apply_default_model(model: &str) -> Result<serde_json::Value> {
    let defaults_path = defaults_config_path()?;
    let mut defaults = load_defaults(&defaults_path)?;
    let preferences = resolved_preferences(&defaults)?;
    let model = parse_asr_model(model)?;
    // Avec le moteur distant, le modèle choisi prépare le retour au local : il est
    // enregistré sans vérification de cache (`installed` vaut alors null).
    let (installed, incomplete) = if preferences.default_engine.uses_local_model() {
        let descriptor = descriptor_for(preferences.default_engine, model)?;
        let cache_root = asr_cache_root()?;
        (
            Some(artifact_is_structurally_installed(descriptor, &cache_root)),
            is_incomplete(descriptor, &cache_root),
        )
    } else {
        (None, false)
    };
    defaults.values.insert("asr.default_model".to_owned(), model.to_string());
    defaults.values.remove("asr.legacy_model_reference");
    let updated = resolved_preferences(&defaults)?;
    save_defaults(&defaults_path, &defaults)?;
    Ok(serde_json::json!({
        "status":"updated",
        "default_engine":updated.default_engine,
        "default_model":updated.default_model,
        "installed":installed,
        "warning":if installed == Some(false) {
            let state = if incomplete { "le dossier du modèle est incomplet" } else { "le modèle n'est pas installé" };
            Some(format!("{state} ; {}", model_repair_advice(&model.to_string(), None, incomplete)))
        } else {None},
    }))
}

pub(super) fn model_artifact_exists(cache_root: &Path, target: &Path) -> Result<bool> {
    if !target.starts_with(cache_root) || target == cache_root {
        bail!(
            "le chemin cible doit être un artefact strictement situé sous le dossier des modèles ASR"
        );
    }
    match fs::symlink_metadata(cache_root) {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_dir() => {
            bail!("{}", nemo_asr::models_root_refusal_message(cache_root));
        }
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => {
            return Err(error).with_context(|| {
                format!("inspection du dossier des modèles ASR {}", cache_root.readable())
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
                    current.readable()
                );
            }
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(error) => {
                return Err(error).with_context(|| format!("inspection de {}", current.readable()));
            }
        }
    }
    Ok(true)
}

pub(super) fn confirm_model_removal(
    path: &Path,
    is_default: bool,
    companions: &[nemo_asr::AuxiliaryArtifact],
    json: bool,
    no_interactive: bool,
    yes: bool,
) -> Result<bool> {
    confirm_model_removal_with(
        path,
        is_default,
        companions,
        yes,
        can_ask(json, no_interactive),
        prompt_yes_no,
    )
}

/// Cœur de la confirmation, avec l'interactivité et la question injectées.
pub(super) fn confirm_model_removal_with(
    path: &Path,
    is_default: bool,
    companions: &[nemo_asr::AuxiliaryArtifact],
    yes: bool,
    interactive: bool,
    ask: impl FnOnce(&str) -> Result<bool>,
) -> Result<bool> {
    if yes {
        return Ok(true);
    }
    if !interactive {
        bail!(
            "suppression du modèle confirmée uniquement avec un terminal interactif ou --yes ; vérifie le chemin puis relance avec --yes : {}",
            path.readable()
        );
    }
    let default_warning = if is_default {
        " Attention : il s'agit du modèle par défaut et les transcriptions échoueront jusqu'à sa restauration ou son remplacement."
    } else {
        ""
    };
    let question = format!(
        "Supprimer définitivement l'artefact ASR {} ?{}{}",
        path.readable(),
        default_warning,
        super::auxiliary::companions_sentence(companions)
    );
    ask(&question)
}

pub(super) fn remove_model_artifact_safely(cache_root: &Path, target: &Path) -> Result<bool> {
    if !model_artifact_exists(cache_root, target)? {
        return Ok(false);
    }
    let metadata = fs::symlink_metadata(target)
        .with_context(|| format!("inspection de l'artefact {}", target.readable()))?;
    if metadata.file_type().is_symlink() {
        bail!("refus de supprimer un lien symbolique comme artefact ASR : {}", target.readable());
    }
    if metadata.is_dir() {
        fs::remove_dir_all(target).with_context(|| {
            format!("suppression du répertoire de modèle {}", target.readable())
        })?;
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
                    bail!(
                        "reçu ASR non régulier ou symbolique refusé : {}",
                        receipt_path.readable()
                    )
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => false,
                Err(error) => {
                    return Err(error).with_context(|| {
                        format!("inspection du reçu {}", receipt_path.readable())
                    });
                }
            }
        } else {
            false
        };
        fs::remove_file(target)
            .with_context(|| format!("suppression du fichier de modèle {}", target.readable()))?;
        if receipt_exists && let Some(receipt_path) = receipt {
            fs::remove_file(&receipt_path).with_context(|| {
                format!("suppression du reçu de modèle {}", receipt_path.readable())
            })?;
        }
    } else {
        bail!(
            "l'artefact ASR n'est ni un fichier ni un répertoire régulier : {}",
            target.readable()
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
                        format!("nettoyage du répertoire ASR vide {}", directory.readable())
                    })?;
                } else {
                    break;
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(error)
                    .with_context(|| format!("inspection de {}", directory.readable()));
            }
        }
        parent = directory.parent();
    }
    Ok(true)
}

/// Enregistrement `download` : l'état du modèle et, selon le cas, son fichier
/// annexe installé ou l'échec de celui-ci (`installed_companion_failed`).
fn download_record(
    report: &nemo_asr::ModelDownloadReport,
    vad_model: Option<serde_json::Value>,
    failed_companion: Option<(&str, &str)>,
) -> serde_json::Value {
    let (status, vad_model) = match failed_companion {
        Some((id, error)) => (
            "installed_companion_failed",
            Some(serde_json::json!({"status":"failed","id":id,"error":error})),
        ),
        None => (report.status, vad_model),
    };
    serde_json::json!({
        "status":status,
        "engine":report.engine,
        "model":report.model,
        "repository":report.repository,
        "revision":report.revision,
        "path":report.path,
        "size_bytes":report.total_size_bytes,
        "manifest_sha256":report.manifest_sha256,
        "files":report.files,
        "integrity_verified":report.integrity_verified,
        "vad_model":vad_model,
    })
}

/// Erreur d'un fichier annexe qui n'a pas pu s'installer alors que le modèle,
/// lui, l'est : dit l'état réel et la commande qui termine le travail.
fn companion_failure(
    model: &str,
    companion: &str,
    engine: &str,
    error: &anyhow::Error,
) -> anyhow::Error {
    anyhow::anyhow!(
        "le modèle {model} est installé et vérifié, mais {companion} n'a pas pu l'être ({}) ; \
         relance `{}`",
        crate::cli::support::error_text(error),
        crate::cli::hints::asr_model_download(companion, Some(engine), false)
    )
}

#[cfg(test)]
mod tests {
    use crate::cli::{Cli, hints};
    use clap::Parser;

    #[test]
    fn a_failed_companion_keeps_the_verified_model_record_for_json() {
        let report = nemo_asr::ModelDownloadReport {
            engine: "whisper.cpp".to_owned(),
            model: "small".to_owned(),
            repository: "r".to_owned(),
            revision: "v".to_owned(),
            path: "/m/small".into(),
            total_size_bytes: 1,
            manifest_sha256: "ab".to_owned(),
            files: vec!["f".to_owned()],
            integrity_verified: true,
            status: "downloaded",
        };
        let record = super::download_record(&report, None, Some(("silero-vad", "réseau coupé")));
        assert_eq!(record["status"], "installed_companion_failed");
        assert_eq!(record["path"], "/m/small");
        assert_eq!(record["integrity_verified"], true);
        assert_eq!(record["vad_model"]["status"], "failed");
        assert_eq!(record["vad_model"]["id"], "silero-vad");
        assert_eq!(record["vad_model"]["error"], "réseau coupé");
        let healthy = super::download_record(&report, None, None);
        assert_eq!(healthy["status"], "downloaded");
        assert!(healthy["vad_model"].is_null());
    }

    #[test]
    fn a_failed_companion_says_the_model_is_installed_and_names_the_fix() {
        let cause = anyhow::anyhow!("réseau coupé");
        let message =
            super::companion_failure("small", "silero-vad", "whisper.cpp", &cause).to_string();
        assert!(message.contains("small est installé et vérifié"), "{message}");
        assert!(message.contains("réseau coupé"), "{message}");
        let command = message.split('`').nth(1).unwrap_or_default();
        assert_eq!(
            command,
            hints::asr_model_download("silero-vad", Some("whisper.cpp"), false).to_string()
        );
        let arguments = command.split_whitespace().collect::<Vec<_>>();
        assert!(Cli::try_parse_from(arguments).is_ok(), "{command}");
    }
}
