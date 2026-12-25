//! Toute la configuration ASR, centralisée sous `nemo config asr`.
//!
//! - commandes communes à tous les moteurs : `show`, `engine`, `set-language` ;
//! - `local` : faster-whisper et whisper.cpp (modèle par défaut, profils techniques,
//!   délai, exécutable whisper.cpp) ;
//! - `remote` : profil fournisseur de transcription et découpage de l'audio ;
//! - `course-profile` : langue, prompt et lexique d'un cours (dans le vault).
//!
//! Les modèles se téléchargent avec `nemo deps asr-models`, servi par le module
//! `models` d'ici, qui partage la résolution du moteur et du cache.
//!
//! Les préférences globales restent dans `defaults.toml`, les profils techniques
//! dans `transcribe-sets/` et les modèles dans le magasin de ressources
//! (`resources/asr-models`). Le profil du moteur distant est le défaut de la
//! capacité `transcription` du registre `nemo-ai`. Un modèle n'est téléchargé que
//! depuis sa révision épinglée, et chaque fichier est vérifié avant publication.

use super::*;
use nemo_asr::{
    AsrModelLock, LegacySetUpgradeReport, TranscribeSetStore, artifact_for, logical_models,
};
use nemo_core::{AsrEngineId, AsrModelId, AsrPreferences};
use nemo_fs::ReadablePath;
use std::{
    fs, io,
    path::{Component, Path, PathBuf},
    str::FromStr,
};

/// `nemo config asr`, hors `course-profile` qui demande le vault.
pub(crate) fn run_asr_config(command: AsrConfigCommand, json: bool) -> Result<()> {
    match command {
        AsrConfigCommand::Show => show_asr_configuration(json),
        AsrConfigCommand::Engine { command } => run_asr_engine_command(command, json),
        AsrConfigCommand::SetLanguage { language } => {
            save_asr_value("asr.language", language.trim(), json)
        }
        AsrConfigCommand::Local { command } => run_asr_local_command(command, json),
        AsrConfigCommand::Remote { command } => run_asr_remote_command(command, json),
        AsrConfigCommand::CourseProfile { .. } => {
            bail!("commande interne non routée : `config asr course-profile` demande le vault")
        }
    }
}

mod auxiliary;
mod engine;
mod local;
mod models;
mod remote;
mod transcribe_sets;
pub(super) mod views;

pub(crate) use auxiliary::{AsrArtifact, asr_auxiliaries_overview, parse_asr_artifact};
pub(crate) use engine::apply_asr_engine;
use engine::*;
use local::*;
use models::*;
pub(crate) use models::{
    apply_default_model, asr_models_overview, model_repair_advice, run_asr_model_command,
};
pub(crate) use remote::apply_remote_provider;
use remote::*;
use transcribe_sets::*;

/// Enregistre une préférence ASR simple après validation de sa valeur et des
/// préférences effectives qui en résultent ; le fichier n'est remplacé qu'ensuite.
fn save_asr_value(key: &str, value: &str, json: bool) -> Result<()> {
    apply_asr_value(key, value)?;
    let sentence = match key {
        "asr.language" => format!("Langue de transcription : {value}."),
        "asr.timeout_seconds" => format!("Délai maximal d'une transcription locale : {value} s."),
        "asr.whisper_cpp_program" => format!("Programme whisper.cpp : `{value}`."),
        "asr.remote.segment_seconds" => {
            format!("Durée d'un segment de transcription distante : {value} s.")
        }
        other => format!("Réglage `{other}` : {value}."),
    };
    emit_saved(
        json,
        "Réglage de transcription enregistré",
        vec![sentence],
        &serde_json::json!({"status":"updated", "key":key, "value":value}),
    )
}

/// Enregistre une préférence ASR sans rien afficher (`nemo setup` la réutilise).
pub(crate) fn apply_asr_value(key: &str, value: &str) -> Result<()> {
    let path = defaults_config_path()?;
    let mut defaults = load_defaults(&path)?;
    defaults.set(key, value).with_context(|| format!("valeur refusée pour `{key}`"))?;
    let preferences = resolved_preferences(&defaults)?;
    preferences.validate().with_context(|| format!("valeur refusée pour `{key}`"))?;
    save_defaults(&path, &defaults)
}

/// Préférences ASR effectives : celles de l'utilisateur, sinon celles livrées.
pub(crate) fn asr_preferences() -> Result<AsrPreferences> {
    resolved_preferences(&defaults_registry()?)
}

/// Vrai quand le moteur distant est le moteur par défaut et qu'un profil de
/// transcription le sert ; à lire avant un changement de profils, pour que
/// [`remote_unresolved_note`] ne signale que ce que le changement a cassé.
pub(crate) fn remote_is_served() -> bool {
    let Some(preferences) = defaults_registry().ok().and_then(|d| resolved_preferences(&d).ok())
    else {
        return false;
    };
    preferences.default_engine == AsrEngineId::Remote
        && remote::remote_model_state(&preferences)["status"] == "resolved"
}

/// Phrase à ajouter quand le moteur distant, servi avant le changement
/// (`was_served`, lu par [`remote_is_served`]), ne l'est plus ; `None` sinon, ou
/// si la configuration ASR ne se lit pas (la transcription le dira alors).
pub(crate) fn remote_unresolved_note(was_served: bool) -> Option<String> {
    if !was_served || remote_is_served() {
        return None;
    }
    Some(format!(
        "Le moteur de transcription par défaut est `remote` et aucun profil ne le sert plus : {}, puis choisis-le avec `{}`, ou passe à un moteur local avec `{}`.",
        TranscriptionKinds::current().declare_sentence(),
        hints::asr_remote_set_provider_choose(),
        hints::asr_engine_set_choose()
    ))
}

/// Modèle local installé pour ce moteur.
pub(crate) fn asr_model_installed(engine: AsrEngineId, model: AsrModelId) -> Result<bool> {
    Ok(artifact_is_structurally_installed(descriptor_for(engine, model)?, &asr_cache_root()?))
}

fn defaults_registry() -> Result<DefaultsRegistry> {
    load_defaults(&defaults_config_path()?)
}

fn resolved_preferences(defaults: &DefaultsRegistry) -> Result<AsrPreferences> {
    AsrPreferences::from_layers(&nemo_config::defaults().user_defaults, &defaults.values)
        .context("résolution des préférences ASR effectives")
}

/// Sort du prompt et du lexique de ce profil de cours avec le moteur et le
/// Profil technique par défaut ; `None` si rien n'est à signaler ou si la
/// configuration ASR ne se résout pas (la transcription le dira alors).
pub(crate) fn course_prompt_note(
    profile: &nemo_domain::CourseTranscriptionProfile,
) -> Option<nemo_asr::PromptNote> {
    let preferences = resolved_preferences(&defaults_registry().ok()?).ok()?;
    let engine = preferences.default_engine;
    let set = transcribe_set_store().ok()?.load(&preferences.default_transcribe_set).ok()?;
    let engine_options = set.engine_options(engine).ok()?;
    let options = nemo_core::TranscriptionOptions::default().resolve_for_course(profile).ok()?;
    let prompt = options.effective_prompt();
    let delivery = nemo_asr::prompt_delivery(engine, &engine_options, prompt.as_deref());
    nemo_asr::prompt_delivery_note(engine, &set.id, delivery, &options)
}

/// Magasin des profils techniques ; l'ouvrir met à niveau les anciens sets, sans
/// jamais faire échouer la commande, et l'annonce sur la sortie d'erreur.
fn transcribe_set_store() -> Result<TranscribeSetStore> {
    Ok(opened_transcribe_sets(true)?.0)
}

/// Charge un profil technique. Un set introuvable est rapporté tel quel : son
/// message cite déjà l'identifiant et la commande qui liste les sets, un
/// contexte le répéterait.
fn load_transcribe_set(
    store: &TranscribeSetStore,
    id: &str,
    context: impl FnOnce() -> String,
) -> Result<nemo_asr::TranscribeSet> {
    match store.load(id) {
        Err(error @ nemo_asr::TranscribeSetError::NotFound(_)) => Err(error.into()),
        other => other.with_context(context),
    }
}

/// Magasin des profils techniques et bilan de sa mise à niveau, ouverts une fois
/// par processus et par répertoire de configuration : la mise à niveau et son
/// annonce n'ont lieu qu'une fois, même quand la commande relit les sets.
/// `announce` est faux pour `nemo doctor`, qui en fait un contrôle.
pub(crate) fn opened_transcribe_sets(
    announce: bool,
) -> Result<(TranscribeSetStore, LegacySetUpgradeReport)> {
    type Opened = (PathBuf, TranscribeSetStore, LegacySetUpgradeReport);
    static OPENED: std::sync::Mutex<Option<Opened>> = std::sync::Mutex::new(None);
    let directory = nemo_config::user_config_directory()?;
    let mut opened = OPENED.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some((known, store, report)) = opened.as_ref()
        && *known == directory
    {
        return Ok((store.clone(), report.clone()));
    }
    let (store, report) = TranscribeSetStore::open(&directory);
    if announce {
        for notice in set_upgrade_notices(&store, &report) {
            crate::nemo_eprintln!("{notice}");
        }
    }
    *opened = Some((directory, store.clone(), report.clone()));
    Ok((store, report))
}

/// Annonces de la mise à niveau. Un set aligné qui exige désormais un artefact
/// absent pour le moteur local en usage (le moteur par défaut, ou le moteur
/// local préféré quand le défaut est distant) le dit aussi : sans lui, la
/// prochaine transcription locale échouerait.
pub(crate) fn set_upgrade_notices(
    store: &TranscribeSetStore,
    report: &LegacySetUpgradeReport,
) -> Vec<String> {
    let engine = defaults_registry()
        .and_then(|defaults| resolved_preferences(&defaults))
        .map(|preferences| {
            if preferences.default_engine.uses_local_model() {
                preferences.default_engine
            } else {
                preferences.local_engine
            }
        })
        .ok();
    let mut notices = report
        .upgraded
        .iter()
        .map(|upgraded| {
            let requirement = engine
                .zip(store.load(&upgraded.id).ok())
                .and_then(|(engine, set)| {
                    auxiliary::required_auxiliaries_warning(&set, engine).ok()
                })
                .flatten();
            match requirement {
                Some(requirement) => format!("{} Attention : {requirement}.", upgraded.notice()),
                None => upgraded.notice(),
            }
        })
        .collect::<Vec<_>>();
    notices.extend(
        report.skipped.iter().map(|skipped| format!("Avertissement : {}", skipped.notice())),
    );
    notices
}

fn asr_cache_root() -> Result<PathBuf> {
    match nemo_asr::migrate_legacy_models() {
        Ok(nemo_asr::LegacyModels::Moved { from, to }) => crate::nemo_eprintln!(
            "Modèles ASR déplacés de {} vers {}.",
            from.readable(),
            to.readable()
        ),
        Ok(_) => {}
        Err(error) => crate::nemo_eprintln!("Avertissement : {error}"),
    }
    Ok(nemo_asr::models_root()?)
}

pub(crate) fn parse_asr_engine(value: &str) -> Result<AsrEngineId> {
    AsrEngineId::from_str(value).with_context(|| {
        format!(
            "moteur ASR invalide `{value}` ; valeurs admises : faster-whisper, whisper.cpp, remote"
        )
    })
}

/// Moteur local visé par une commande `deps asr-models` : `--engine`, sinon le moteur
/// par défaut. Un moteur distant n'a pas de modèle local : l'option devient obligatoire.
fn selected_engine(explicit: Option<&str>, defaults: &DefaultsRegistry) -> Result<AsrEngineId> {
    let engine = match explicit {
        Some(value) => parse_asr_engine(value)?,
        None => resolved_preferences(defaults)?.default_engine,
    };
    if explicit.is_none() && !engine.uses_local_model() {
        anyhow::bail!(
            "le moteur par défaut est `{engine}`, qui n'utilise pas de modèle local ; précise --engine faster-whisper ou --engine whisper.cpp"
        );
    }
    Ok(engine)
}

pub(crate) fn parse_asr_model(value: &str) -> Result<AsrModelId> {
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
    if !engine.uses_local_model() {
        anyhow::bail!(
            "le moteur {engine} n'utilise pas de modèle local ; son modèle est celui du profil de transcription (`nemo config asr remote show`)"
        );
    }
    artifact_for(engine, model)
        .with_context(|| format!("aucun artefact catalogué pour {engine} / {model}"))
}

#[cfg(test)]
mod tests {
    use super::models::{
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
        assert!(confirm_model_removal(path, false, &[], true, false, false).is_err());
        assert!(confirm_model_removal(path, false, &[], false, true, false).is_err());
        assert!(confirm_model_removal(path, false, &[], true, false, true).is_ok());
    }

    #[test]
    fn a_declined_model_removal_returns_false_and_an_accepted_one_true()
    -> Result<(), Box<dyn std::error::Error>> {
        use super::models::confirm_model_removal_with;
        let path = Path::new("/cache/asr/whisper.cpp/small/model.bin");
        let asked = std::cell::Cell::new(false);
        let declined = confirm_model_removal_with(path, true, &[], false, true, |question| {
            asked.set(true);
            assert!(question.contains("modèle par défaut"), "{question}");
            Ok(false)
        })?;
        assert!(!declined && asked.get());
        assert!(confirm_model_removal_with(path, false, &[], false, true, |_| Ok(true))?);
        Ok(())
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
                "local",
                "model",
                "list",
                "--engine",
                "faster-whisper"
            ])
            .is_ok()
        );
        assert!(
            Cli::try_parse_from(["nemo", "config", "asr", "local", "model", "show", "small"])
                .is_ok()
        );
        assert!(
            Cli::try_parse_from(["nemo", "config", "asr", "local", "model", "download", "small"])
                .is_ok()
        );
        assert!(
            Cli::try_parse_from(["nemo", "config", "asr", "local", "model", "verify", "small"])
                .is_ok()
        );
        assert!(
            Cli::try_parse_from([
                "nemo", "config", "asr", "local", "model", "remove", "small", "--yes"
            ])
            .is_ok()
        );
        assert!(
            Cli::try_parse_from([
                "nemo",
                "config",
                "asr",
                "local",
                "model",
                "set-default",
                "small"
            ])
            .is_ok()
        );
        assert!(
            Cli::try_parse_from(["nemo", "config", "asr", "local", "transcribe-set", "list"])
                .is_ok()
        );
        assert!(
            Cli::try_parse_from([
                "nemo",
                "config",
                "asr",
                "local",
                "transcribe-set",
                "show",
                "standard"
            ])
            .is_ok()
        );
        assert!(
            Cli::try_parse_from([
                "nemo",
                "config",
                "asr",
                "local",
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
                "local",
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
                "local",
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
                "local",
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
                "local",
                "transcribe-set",
                "import",
                "profile.toml"
            ])
            .is_ok()
        );

        for args in [
            &["nemo", "config", "asr", "set-language", "fr"][..],
            &["nemo", "config", "asr", "local", "show"],
            &["nemo", "config", "asr", "local", "set-timeout", "3600"],
            &["nemo", "config", "asr", "local", "set-whisper-cpp-program", "whisper-cli"],
            &["nemo", "config", "asr", "remote", "show"],
            &["nemo", "config", "asr", "remote", "set-provider", "gemini-audio"],
            &["nemo", "config", "asr", "remote", "set-segment-seconds", "420"],
        ] {
            assert!(Cli::try_parse_from(args).is_ok(), "{args:?}");
        }
        assert!(Cli::try_parse_from(["nemo", "config", "asr", "model", "list"]).is_err());

        let discovery = crate::cli::discovery::discover_cli_tree(Some("config.asr"));
        assert_eq!(discovery["name"], "asr");
        let names = discovery
            .get("subcommands")
            .and_then(serde_json::Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|item| item["name"].as_str())
            .collect::<Vec<_>>();
        for expected in ["show", "engine", "set-language", "local", "remote"] {
            assert!(names.contains(&expected), "sous-commande `{expected}` absente");
        }
        assert!(!names.contains(&"model"), "`model` appartient à `config asr local`");
    }
}
