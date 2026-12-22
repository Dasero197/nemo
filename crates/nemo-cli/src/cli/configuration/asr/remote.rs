//! Commandes `config asr remote` : moteur distant, qui transcrit par un profil
//! fournisseur `nemo-ai`.
//!
//! Le profil n'est pas une préférence ASR : c'est le défaut de la capacité
//! `transcription` du registre `nemo-ai`. `set-provider` en est le raccourci, pour
//! que toute la configuration de la transcription reste sous `nemo config asr`.
use super::*;

/// Profil et modèle que le moteur distant utiliserait, sans appel réseau.
pub(super) fn remote_model_state(preferences: &AsrPreferences) -> serde_json::Value {
    let resolved = nemo_ai::AiEngine::load_user_default().and_then(|engine| {
        // Aucun profil ne déclare la capacité : le fait seul, car la phrase de
        // `guidance` dit déjà quelle commande en déclare un (le message générique
        // du registre proposerait la même chose en moins précis).
        if !engine
            .registry()
            .providers
            .iter()
            .any(|profile| profile.supports(nemo_ai::AiCapability::Transcription))
        {
            return Err(nemo_ai::AiError::Configuration(
                "aucun profil fournisseur ne déclare la capacité `transcription`".to_owned(),
            ));
        }
        let resolved = engine.resolve_profile(nemo_ai::AiCapability::Transcription, None)?;
        let profile = resolved.profile;
        if !profile.kind.supports_audio_transcription() {
            return Err(nemo_ai::AiError::Configuration(
                TranscriptionKinds::current().refusal(&profile.id, profile.kind),
            ));
        }
        Ok(serde_json::json!({
            "status":"resolved",
            "engine":AsrEngineId::Remote,
            "provider_profile":profile.id,
            "provider_kind":profile.kind.as_str(),
            "model":profile.model,
            "segment_seconds":preferences.remote_segment_seconds,
        }))
    });
    resolved.unwrap_or_else(|error| {
        serde_json::json!({
            "status":"unresolved",
            "engine":AsrEngineId::Remote,
            "segment_seconds":preferences.remote_segment_seconds,
            "error":error.to_string(),
            "guidance":format!(
                "{}, puis choisis-le avec `nemo config asr remote set-provider <id>`",
                TranscriptionKinds::current().declare_sentence()
            ),
        })
    })
}

pub(super) fn run_asr_remote_command(command: AsrRemoteCommand, json: bool) -> Result<()> {
    match command {
        AsrRemoteCommand::Show => {
            let defaults = defaults_registry()?;
            let preferences = resolved_preferences(&defaults)?;
            let mut state = remote_model_state(&preferences);
            state["active"] = serde_json::json!(preferences.default_engine == AsrEngineId::Remote);
            emit_presentation(json, &views::remote(&state))
        }
        AsrRemoteCommand::SetProvider { id } => {
            let state = apply_remote_provider(&id)?;
            emit_saved(
                json,
                "Profil de transcription distante enregistré",
                vec![
                    format!("Le profil `{id}` transcrit désormais à distance."),
                    "Il est le profil par défaut de la capacité transcription, visible avec `nemo config providers defaults show`."
                        .to_owned(),
                ],
                &state,
            )
        }
        AsrRemoteCommand::SetSegmentSeconds { seconds } => {
            save_asr_value("asr.remote.segment_seconds", &seconds.to_string(), json)
        }
    }
}

/// `nemo config asr remote set-provider` sans affichage ; retourne l'état résultant.
pub(crate) fn apply_remote_provider(id: &str) -> Result<serde_json::Value> {
    let store = provider_config_store()?;
    let mut registry = load_provider_registry(&store)?;
    let profile =
        registry.get(id).with_context(|| format!("profil fournisseur `{id}` introuvable"))?;
    if !profile.kind.supports_audio_transcription() {
        bail!("{}", TranscriptionKinds::current().refusal(id, profile.kind));
    }
    set_capability_default(&mut registry, &store, AiCapability::Transcription, id)?;
    let preferences = resolved_preferences(&defaults_registry()?)?;
    Ok(serde_json::json!({
        "status":"updated",
        "capability":AiCapability::Transcription,
        "provider":id,
        "remote_model":remote_model_state(&preferences),
        "note":"profil par défaut de la capacité transcription, visible dans `nemo config providers defaults show`",
    }))
}
