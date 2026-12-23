//! Artefacts auxiliaires des moteurs locaux (aujourd'hui `silero-vad`, le VAD de
//! whisper.cpp) dans `nemo deps asr-models` : liste, fiche, installation,
//! vérification et retrait, et retrait avec le dernier modèle du moteur.
use super::*;
use nemo_asr::{AuxiliaryArtifact, AuxiliaryState, inspect_auxiliary};
use nemo_fs::ReadablePath;

/// Artefact nommé par `nemo deps asr-models` : un modèle logique, ou un artefact
/// auxiliaire du catalogue.
#[derive(Debug, Clone, Copy)]
pub(crate) enum AsrArtifact {
    Model(AsrModelId),
    Auxiliary(AuxiliaryArtifact),
}

/// Modèle logique ou artefact auxiliaire (`silero-vad`).
pub(crate) fn parse_asr_artifact(value: &str) -> Result<AsrArtifact> {
    if let Some(artifact) = nemo_asr::auxiliary_artifact(value) {
        return Ok(AsrArtifact::Auxiliary(artifact));
    }
    AsrModelId::from_str(value).map(AsrArtifact::Model).map_err(|_| {
        anyhow::anyhow!(
            "artefact ASR invalide `{value}` ; modèles admis : {}, ou {}",
            logical_models().iter().map(ToString::to_string).collect::<Vec<_>>().join(", "),
            nemo_asr::AUXILIARY_ARTIFACTS
                .iter()
                .map(|artifact| format!("{} ({})", artifact.id, artifact.description))
                .collect::<Vec<_>>()
                .join(", ")
        )
    })
}

/// Le moteur d'un artefact auxiliaire est fixé par le catalogue : `--engine`
/// n'est admis que s'il le confirme.
fn check_engine(artifact: &AuxiliaryArtifact, explicit: Option<&str>) -> Result<()> {
    if let Some(value) = explicit {
        let engine = parse_asr_engine(value)?;
        if engine != artifact.engine {
            bail!(
                "`{}` sert uniquement {} ; retire --engine {engine} ou précise --engine {}",
                artifact.id,
                artifact.engine,
                artifact.engine
            );
        }
    }
    Ok(())
}

/// Sets dont la configuration exige l'artefact pour son moteur. Un set illisible
/// est ignoré ici ; `nemo doctor` le signale.
fn sets_requiring(artifact: &AuxiliaryArtifact) -> Result<Vec<String>> {
    let store = transcribe_set_store()?;
    let summaries = store.list().context("lecture des profils techniques")?;
    Ok(summaries
        .into_iter()
        .filter(|summary| {
            store
                .load(&summary.id)
                .is_ok_and(|set| set.required_auxiliaries(artifact.engine).contains(artifact))
        })
        .map(|summary| summary.id)
        .collect())
}

/// Artefacts auxiliaires qu'exige le set par défaut pour ce moteur.
fn default_set_auxiliaries(engine: AsrEngineId) -> Result<Vec<AuxiliaryArtifact>> {
    let preferences = resolved_preferences(&defaults_registry()?)?;
    Ok(transcribe_set_store()?
        .load(&preferences.default_transcribe_set)
        .map(|set| set.required_auxiliaries(engine))
        .unwrap_or_default())
}

fn state_text(state: &AuxiliaryState) -> &'static str {
    match state {
        AuxiliaryState::Verified { .. } => "installé",
        AuxiliaryState::Missing => "absent",
        AuxiliaryState::Altered { .. } => "altéré",
    }
}

fn problem(state: &AuxiliaryState) -> Option<&str> {
    match state {
        AuxiliaryState::Altered { problem } => Some(problem),
        AuxiliaryState::Verified { .. } | AuxiliaryState::Missing => None,
    }
}

/// Télécharger un artefact auxiliaire altéré le répare.
fn repair_advice(artifact: &AuxiliaryArtifact) -> String {
    format!("répare-le avec `{}`", crate::cli::hints::asr_model_download(artifact.id, None, false))
}

fn row(artifact: &AuxiliaryArtifact, cache_root: &Path, required: bool) -> serde_json::Value {
    let state = inspect_auxiliary(cache_root, artifact);
    serde_json::json!({
        "id": artifact.id,
        "engine": artifact.engine,
        "purpose": artifact.purpose,
        "description": artifact.description,
        "state": state.label(),
        "installed": state != AuxiliaryState::Missing,
        "problem": problem(&state),
        "required_by_default_set": required,
        "path": artifact.path(cache_root),
    })
}

/// Lignes des artefacts auxiliaires d'un moteur pour `nemo deps asr-models list`,
/// avec le tableau qui les présente.
pub(super) fn auxiliary_listing(
    engine: AsrEngineId,
    cache_root: &Path,
) -> Result<(Vec<serde_json::Value>, Option<nemo_core::PresentationTable>)> {
    let required = default_set_auxiliaries(engine)?;
    let mut rows = Vec::new();
    let mut table = nemo_core::PresentationTable::new(["Artefact", "Statut", "Rôle"]);
    for artifact in
        nemo_asr::AUXILIARY_ARTIFACTS.iter().filter(|artifact| artifact.engine == engine)
    {
        let is_required = required.contains(artifact);
        let entry = row(artifact, cache_root, is_required);
        let state = inspect_auxiliary(cache_root, artifact);
        let status = format!(
            "{}{}",
            state_text(&state),
            if is_required { " (requis par le set par défaut)" } else { "" }
        );
        table.add_row([artifact.id.to_owned(), status, artifact.description.to_owned()]);
        rows.push(entry);
    }
    let table = (!rows.is_empty()).then_some(table);
    Ok((rows, table))
}

/// Artefacts auxiliaires pour `nemo deps list` : ceux d'un moteur dont un modèle
/// est installé ou qui est le moteur local préféré, et ceux déjà présents.
pub(crate) fn asr_auxiliaries_overview() -> Result<Vec<serde_json::Value>> {
    let preferences = resolved_preferences(&defaults_registry()?)?;
    let cache_root = asr_cache_root()?;
    let mut rows = Vec::new();
    for artifact in &nemo_asr::AUXILIARY_ARTIFACTS {
        let engine_in_use = artifact.engine == preferences.preferred_local_engine()
            || logical_models().into_iter().any(|model| {
                artifact_for(artifact.engine, model).is_some_and(|descriptor| {
                    artifact_is_structurally_installed(descriptor, &cache_root)
                })
            });
        let state = inspect_auxiliary(&cache_root, artifact);
        if engine_in_use || state != AuxiliaryState::Missing {
            rows.push(serde_json::json!({
                "id": artifact.id,
                "engine": artifact.engine,
                "state": state.label(),
                "installed": state != AuxiliaryState::Missing,
            }));
        }
    }
    Ok(rows)
}

/// `nemo deps asr-models show silero-vad`.
pub(super) fn show(artifact: AuxiliaryArtifact, engine: Option<&str>, json: bool) -> Result<()> {
    check_engine(&artifact, engine)?;
    let cache_root = asr_cache_root()?;
    let state = inspect_auxiliary(&cache_root, &artifact);
    emit_presentation(
        json,
        &views::auxiliary_show(&serde_json::json!({
            "artifact": artifact,
            "path": artifact.path(&cache_root),
            "installed": state != AuxiliaryState::Missing,
            "integrity": state.label(),
            "problem": problem(&state),
            "required_by": sets_requiring(&artifact)?,
        })),
    )
}

/// `nemo deps asr-models download silero-vad`.
pub(super) fn download(
    artifact: AuxiliaryArtifact,
    engine: Option<&str>,
    json: bool,
) -> Result<()> {
    check_engine(&artifact, engine)?;
    let cache_root = asr_cache_root()?;
    let report = install_with_progress(&artifact, &cache_root, json)?;
    emit_presentation(
        json,
        &views::auxiliary_download(&serde_json::json!({
            "status": report.status,
            "id": report.id,
            "engine": artifact.engine,
            "repository": report.repository,
            "revision": report.revision,
            "path": report.path,
            "size_bytes": report.size_bytes,
            "sha256": report.sha256,
        })),
    )
}

/// Installation avec la progression de la CLI ; partagée avec le téléchargement
/// d'un modèle, qui installe les artefacts de son moteur.
pub(super) fn install_with_progress(
    artifact: &AuxiliaryArtifact,
    cache_root: &Path,
    json: bool,
) -> Result<nemo_asr::AuxiliaryReport> {
    let stderr_is_terminal = super::super::support::stderr_is_tty();
    let mut progress_tick = 0_usize;
    let result = nemo_asr::install_auxiliary_with_progress(cache_root, artifact, &mut |event| {
        super::super::support::render_progress_event(
            event,
            &mut progress_tick,
            json,
            stderr_is_terminal,
        );
    });
    if result.is_err() {
        super::super::support::finish_progress_line(stderr_is_terminal, json);
    }
    result.with_context(|| format!("téléchargement et vérification de {}", artifact.id))
}

/// `nemo deps asr-models verify silero-vad` : contrôle complet hors ligne
/// contre la taille et le SHA-256 épinglés dans Nemo.
pub(super) fn verify(artifact: AuxiliaryArtifact, engine: Option<&str>, json: bool) -> Result<()> {
    check_engine(&artifact, engine)?;
    let cache_root = asr_cache_root()?;
    match inspect_auxiliary(&cache_root, &artifact) {
        AuxiliaryState::Verified { path } => emit_presentation(
            json,
            &views::auxiliary_verify(&serde_json::json!({
                "status": "integrity_valid",
                "id": artifact.id,
                "engine": artifact.engine,
                "path": path,
                "integrity_verified": true,
                "revision": artifact.revision,
                "sha256": artifact.sha256,
                "size_bytes": artifact.size_bytes,
            })),
        ),
        AuxiliaryState::Missing => bail!(
            "{} n'est pas installé ; installe-le avec `{}`",
            artifact.id,
            crate::cli::hints::asr_model_download(artifact.id, None, false)
        ),
        AuxiliaryState::Altered { problem } => {
            bail!("{} altéré ({problem}) ; {}", artifact.id, repair_advice(&artifact))
        }
    }
}

/// Avertissement donné quand un artefact exigé par des sets disparaît.
fn removal_warning(artifact: &AuxiliaryArtifact) -> String {
    format!(
        "les transcriptions {} dont le set active le VAD échoueront jusqu'à `{}`",
        artifact.engine,
        crate::cli::hints::asr_model_download(artifact.id, None, false)
    )
}

/// `nemo deps asr-models remove silero-vad`.
pub(super) fn remove(
    artifact: AuxiliaryArtifact,
    engine: Option<&str>,
    json: bool,
    no_interactive: bool,
    yes: bool,
) -> Result<()> {
    check_engine(&artifact, engine)?;
    let cache_root = asr_cache_root()?;
    let directory = artifact.directory(&cache_root);
    if inspect_auxiliary(&cache_root, &artifact) == AuxiliaryState::Missing {
        return emit_presentation(
            json,
            &views::removal(&serde_json::json!({
                "status": "not_installed", "id": artifact.id, "engine": artifact.engine,
                "path": directory,
            })),
        );
    }
    let required_by = sets_requiring(&artifact)?;
    let warning = (!required_by.is_empty()).then(|| removal_warning(&artifact));
    if !yes {
        if !can_ask(json, no_interactive) {
            bail!(
                "suppression de {} confirmée uniquement avec un terminal interactif ou --yes ; relance avec --yes : {}",
                artifact.id,
                directory.readable()
            );
        }
        let consequence =
            warning.as_ref().map(|warning| format!(" Attention : {warning}.")).unwrap_or_default();
        if !prompt_yes_no(&format!(
            "Supprimer définitivement {} ({}) ?{consequence}",
            artifact.id,
            directory.readable()
        ))? {
            return emit_presentation(
                json,
                &crate::cli::dependency_commands::removal_cancelled(
                    "Suppression de l'artefact ASR",
                )?,
            );
        }
    }
    // Échoue tout de suite si une transcription s'en sert encore.
    let _lock = AsrModelLock::try_lock_exclusive_auxiliary(&cache_root, &artifact)?;
    let removed = nemo_asr::remove_auxiliary(&cache_root, &artifact)?;
    emit_presentation(
        json,
        &views::removal(&serde_json::json!({
            "status": if removed {"removed"} else {"not_installed"},
            "id": artifact.id,
            "engine": artifact.engine,
            "path": directory,
            "required_by": required_by,
            "warning": warning,
        })),
    )
}

/// Artefacts à retirer avec `model` : ceux de son moteur encore présents,
/// quand aucun autre modèle de ce moteur ne reste installé.
pub(super) fn companions_of_last_model(
    engine: AsrEngineId,
    model: AsrModelId,
    cache_root: &Path,
) -> Vec<AuxiliaryArtifact> {
    let other_model_installed = logical_models().into_iter().any(|other| {
        other != model
            && artifact_for(engine, other).is_some_and(|descriptor| {
                artifact_is_structurally_installed(descriptor, cache_root)
            })
    });
    if other_model_installed {
        return Vec::new();
    }
    nemo_asr::AUXILIARY_ARTIFACTS
        .iter()
        .copied()
        .filter(|artifact| {
            artifact.engine == engine
                && inspect_auxiliary(cache_root, artifact) != AuxiliaryState::Missing
        })
        .collect()
}

/// Phrase ajoutée à la question de retrait d'un modèle qui emmène ses
/// artefacts auxiliaires.
pub(super) fn companions_sentence(companions: &[AuxiliaryArtifact]) -> String {
    if companions.is_empty() {
        return String::new();
    }
    let ids = companions.iter().map(|artifact| artifact.id).collect::<Vec<_>>().join(", ");
    format!(" {ids} sera retiré aussi : plus aucun modèle de ce moteur ne s'en servira.")
}

/// Avertissement non bloquant quand `set` exige pour `engine` un artefact absent
/// ou altéré : la commande aboutit, mais la prochaine transcription échouerait.
pub(crate) fn required_auxiliaries_warning(
    set: &nemo_asr::TranscribeSet,
    engine: AsrEngineId,
) -> Result<Option<String>> {
    if set.required_auxiliaries(engine).is_empty() {
        return Ok(None);
    }
    Ok(auxiliaries_warning_in(set, engine, &nemo_asr::models_root()?))
}

fn auxiliaries_warning_in(
    set: &nemo_asr::TranscribeSet,
    engine: AsrEngineId,
    root: &Path,
) -> Option<String> {
    let problems = set
        .required_auxiliaries(engine)
        .iter()
        .filter_map(|artifact| {
            let state = match inspect_auxiliary(root, artifact) {
                AuxiliaryState::Verified { .. } => return None,
                AuxiliaryState::Missing => "absent",
                AuxiliaryState::Altered { .. } => "altéré",
            };
            Some(format!(
                "{} ({}) est {state} : les transcriptions {engine} avec le set `{}` échoueront tant que `{}` ne l'aura pas installé ou réparé",
                artifact.id,
                artifact.description,
                set.id,
                crate::cli::hints::asr_model_download(artifact.id, None, false)
            ))
        })
        .collect::<Vec<_>>();
    (!problems.is_empty()).then(|| problems.join(" ; "))
}

/// Contrôle des artefacts qu'exige le set par défaut, après la vérification
/// d'un modèle : un artefact altéré fait échouer la commande, un absent donne un
/// avertissement.
pub(super) fn verify_required(
    engine: AsrEngineId,
    cache_root: &Path,
) -> Result<(Vec<serde_json::Value>, Option<String>)> {
    let mut checked = Vec::new();
    let mut missing = Vec::new();
    for artifact in default_set_auxiliaries(engine)? {
        let state = inspect_auxiliary(cache_root, &artifact);
        if let AuxiliaryState::Altered { problem } = &state {
            bail!("{} altéré ({problem}) ; {}", artifact.id, repair_advice(&artifact));
        }
        if state == AuxiliaryState::Missing {
            missing.push(artifact);
        }
        checked.push(serde_json::json!({"id": artifact.id, "state": state.label()}));
    }
    let warning = missing.first().map(|artifact| {
        format!(
            "{} est absent alors que le set par défaut l'exige ; installe-le avec `{}`",
            artifact.id,
            crate::cli::hints::asr_model_download(artifact.id, None, false)
        )
    });
    Ok((checked, warning))
}

#[cfg(test)]
mod tests {
    use super::{
        AsrArtifact, auxiliaries_warning_in, companions_of_last_model, companions_sentence,
        parse_asr_artifact,
    };
    use nemo_core::{AsrEngineId, AsrModelId, ResolvedModelArtifact};
    use std::{fs, path::Path};

    fn install_fake_model(
        root: &Path,
        model: AsrModelId,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let descriptor =
            nemo_asr::artifact_for(AsrEngineId::WhisperCpp, model).ok_or("catalogue")?;
        let ResolvedModelArtifact::File { path, .. } = descriptor.resolve_path(root) else {
            return Err("fichier GGML attendu".into());
        };
        fs::create_dir_all(path.parent().ok_or("parent")?)?;
        fs::write(path, b"weights")?;
        Ok(())
    }

    #[test]
    fn the_vad_parses_as_an_auxiliary_and_models_stay_models() -> anyhow::Result<()> {
        assert!(matches!(
            parse_asr_artifact("silero-vad")?,
            AsrArtifact::Auxiliary(artifact) if artifact.engine == AsrEngineId::WhisperCpp
        ));
        assert!(matches!(parse_asr_artifact("small")?, AsrArtifact::Model(AsrModelId::Small)));
        let error = parse_asr_artifact("silero").err().map(|error| error.to_string());
        assert!(error.is_some_and(|text| text.contains("silero-vad (")));
        // Un seul message : la liste interne du parseur de modèle n'est pas recopiée.
        let text = parse_asr_artifact("bogus").err().map(|error| format!("{error:#}"));
        assert!(text.is_some_and(
            |text| !text.contains("attendu :") && text.matches("large-v3").count() == 1
        ));
        Ok(())
    }

    /// Le VAD reste tant qu'un autre modèle whisper.cpp s'en sert, et part avec
    /// le dernier.
    #[test]
    fn the_last_whisper_cpp_model_takes_the_vad_with_it() -> Result<(), Box<dyn std::error::Error>>
    {
        let temporary = tempfile::tempdir()?;
        let root = temporary.path().join("asr-models");
        install_fake_model(&root, AsrModelId::Base)?;
        install_fake_model(&root, AsrModelId::Small)?;
        let vad = nemo_asr::SILERO_VAD.path(&root);
        fs::create_dir_all(vad.parent().ok_or("parent")?)?;
        fs::write(&vad, b"vad")?;

        assert!(
            companions_of_last_model(AsrEngineId::WhisperCpp, AsrModelId::Base, &root).is_empty()
        );
        fs::remove_dir_all(root.join("whisper.cpp").join(AsrModelId::Small.as_str()))?;
        let companions = companions_of_last_model(AsrEngineId::WhisperCpp, AsrModelId::Base, &root);
        assert_eq!(companions, vec![nemo_asr::SILERO_VAD]);
        assert!(companions_sentence(&companions).contains("silero-vad sera retiré aussi"));
        assert!(
            companions_of_last_model(AsrEngineId::FasterWhisper, AsrModelId::Base, &root)
                .is_empty()
        );
        Ok(())
    }

    /// Choisir un set qui active le VAD sans l'avoir installé aboutit, mais
    /// prévient que la prochaine transcription échouerait.
    #[test]
    fn a_set_requiring_a_missing_vad_warns_ahead() -> Result<(), Box<dyn std::error::Error>> {
        let temporary = tempfile::tempdir()?;
        let root = temporary.path().join("asr-models");
        fs::create_dir_all(&root)?;
        let standard = nemo_asr::TranscribeSet::builtin_standard()?;
        let warning = auxiliaries_warning_in(&standard, AsrEngineId::WhisperCpp, &root)
            .ok_or("un VAD absent doit être signalé")?;
        assert!(warning.contains("silero-vad"), "{warning}");
        assert!(warning.contains("`nemo deps asr-models download silero-vad`"), "{warning}");
        assert!(auxiliaries_warning_in(&standard, AsrEngineId::FasterWhisper, &root).is_none());
        Ok(())
    }
}
