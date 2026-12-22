//! `nemo config audio` : profil de normalisation et débruitage vocal appliqués
//! quand `audio normalize` ou `transcribe` ne les précisent pas.
//!
//! Les valeurs vivent dans `defaults.toml` (clés `audio.*`), comme les
//! préférences ASR ; `nemo config defaults set` les refuse et renvoie ici. Les
//! ressources des débruiteurs s'installent avec `nemo deps voice-enhancement`.

use super::asr::views;
use super::*;
use nemo_app::voice_enhancement::{
    VoiceEnhancementResourceState, VoiceEnhancementStatus, voice_enhancement_status,
};
use nemo_core::{
    AUDIO_DEEP_FILTER_ATTENUATION_KEY, AUDIO_DEEP_FILTER_POST_FILTER_KEY, AUDIO_PROFILE_KEY,
    AUDIO_RNNOISE_MIX_PERCENT_KEY, AUDIO_RNNOISE_MODEL_KEY, AUDIO_VOICE_ENHANCEMENT_KEY,
    AudioPreferences, VoiceEnhancementMethod, audio_profile_name, voice_enhancement_name,
};

/// Préférences audio effectives : valeurs de l'utilisateur, sinon celles livrées.
pub(crate) fn audio_preferences() -> Result<AudioPreferences> {
    resolved_audio_preferences(&load_defaults(&defaults_config_path()?)?)
}

pub(crate) fn resolved_audio_preferences(defaults: &DefaultsRegistry) -> Result<AudioPreferences> {
    AudioPreferences::from_layers(&nemo_config::defaults().user_defaults, &defaults.values)
        .context("résolution des préférences audio")
}

pub(crate) fn run_audio_config(command: AudioConfigCommand, json: bool) -> Result<()> {
    match command {
        AudioConfigCommand::Show => {
            let preferences = audio_preferences()?;
            let statuses = voice_enhancement_status().context("état des débruiteurs vocaux")?;
            let data = serde_json::json!({
                "profile": audio_profile_name(preferences.profile),
                "voice_enhancement": voice_enhancement_state(&preferences, &statuses),
            });
            let mut model = presentation_from_data("Configuration audio", &data)?;
            let mut profile = nemo_core::presentation::KeyValueGroup::new();
            profile.add("Profil de normalisation", audio_profile_name(preferences.profile));
            model.add_key_values(profile);
            model.add_key_values(voice_enhancement_group(&preferences, &statuses));
            emit_presentation(json, &model)
        }
        AudioConfigCommand::SetProfile { profile } => {
            let name = audio_profile_name(profile.into());
            save_audio_values(&[(AUDIO_PROFILE_KEY, name.to_owned())], None, json)
        }
        AudioConfigCommand::VoiceEnhancement { command } => {
            run_voice_enhancement_config(command, json)
        }
    }
}

fn run_voice_enhancement_config(command: VoiceEnhancementConfigCommand, json: bool) -> Result<()> {
    match command {
        VoiceEnhancementConfigCommand::Show => {
            let preferences = audio_preferences()?;
            let statuses = voice_enhancement_status().context("état des débruiteurs vocaux")?;
            let data = voice_enhancement_state(&preferences, &statuses);
            let mut model = presentation_from_data("Débruitage vocal", &data)?;
            model.add_key_values(voice_enhancement_group(&preferences, &statuses));
            emit_presentation(json, &model)
        }
        VoiceEnhancementConfigCommand::Set { method } => {
            let method: Option<VoiceEnhancementMethod> = method.into();
            let warning = apply_voice_enhancement(method)?;
            emit_audio_update(
                &[(AUDIO_VOICE_ENHANCEMENT_KEY, voice_enhancement_name(method).to_owned())],
                warning,
                json,
            )
        }
        VoiceEnhancementConfigCommand::Rnnoise { model, mix_percent } => {
            let mut values = Vec::new();
            if let Some(model) = model {
                let model: nemo_core::RnnoiseModel = model.into();
                values.push((AUDIO_RNNOISE_MODEL_KEY, model.as_str().to_owned()));
            }
            if let Some(percent) = mix_percent {
                values.push((AUDIO_RNNOISE_MIX_PERCENT_KEY, percent.to_string()));
            }
            if values.is_empty() {
                let settings = audio_preferences()?.rnnoise;
                return emit_presentation(
                    json,
                    &views::rnnoise(&serde_json::json!({
                        "model": settings.model.as_str(),
                        "mix_percent": settings.mix_percent,
                    })),
                );
            }
            save_audio_values(&values, None, json)
        }
        VoiceEnhancementConfigCommand::DeepFilter { attenuation_limit_db, post_filter } => {
            let mut values = Vec::new();
            if let Some(limit) = attenuation_limit_db {
                values.push((AUDIO_DEEP_FILTER_ATTENUATION_KEY, limit.to_string()));
            }
            if let Some(post_filter) = post_filter {
                values.push((AUDIO_DEEP_FILTER_POST_FILTER_KEY, post_filter.to_string()));
            }
            if values.is_empty() {
                let settings = audio_preferences()?.deep_filter;
                return emit_presentation(
                    json,
                    &views::deep_filter(&serde_json::json!({
                        "attenuation_limit_db": settings.attenuation_limit_db,
                        "post_filter": settings.post_filter,
                    })),
                );
            }
            save_audio_values(&values, None, json)
        }
    }
}

/// Débruiteur par défaut, réglages et état des ressources de chaque débruiteur.
fn voice_enhancement_state(
    preferences: &AudioPreferences,
    statuses: &[VoiceEnhancementStatus],
) -> serde_json::Value {
    let resources = |method: VoiceEnhancementMethod| resources_state(statuses, method);
    serde_json::json!({
        "default": voice_enhancement_name(preferences.voice_enhancement),
        "rnnoise": {
            "model": preferences.rnnoise.model.as_str(),
            "mix_percent": preferences.rnnoise.mix_percent,
            "resources": resources(VoiceEnhancementMethod::Rnnoise),
        },
        "deep_filter": {
            "attenuation_limit_db": preferences.deep_filter.attenuation_limit_db,
            "post_filter": preferences.deep_filter.post_filter,
            "resources": resources(VoiceEnhancementMethod::DeepFilter),
        },
    })
}

fn resources_state(
    statuses: &[VoiceEnhancementStatus],
    method: VoiceEnhancementMethod,
) -> Option<VoiceEnhancementResourceState> {
    statuses.iter().find(|status| status.method == method).map(|status| status.state)
}

/// Vue lisible du débruitage : débruiteur par défaut, puis chaque débruiteur
/// avec ses réglages et l'état de ses ressources.
fn voice_enhancement_group(
    preferences: &AudioPreferences,
    statuses: &[VoiceEnhancementStatus],
) -> nemo_core::presentation::KeyValueGroup {
    let resources = |method| match resources_state(statuses, method) {
        Some(VoiceEnhancementResourceState::Installed) => "ressources installées".to_owned(),
        Some(VoiceEnhancementResourceState::Missing) => {
            if preferences.voice_enhancement == Some(method) {
                format!(
                    "ressources absentes : `{}`",
                    crate::cli::hints::voice_enhancement_install(
                        voice_enhancement_name(Some(method)),
                        false
                    )
                )
            } else {
                "ressources absentes".to_owned()
            }
        }
        Some(VoiceEnhancementResourceState::Damaged) | None => "ressources altérées".to_owned(),
        Some(VoiceEnhancementResourceState::Unusable) => {
            "ressources inutilisables (voir `nemo doctor`)".to_owned()
        }
    };
    let mut group = nemo_core::presentation::KeyValueGroup::with_title("Débruitage vocal");
    group.add(
        "Débruiteur par défaut",
        match preferences.voice_enhancement {
            None => "aucun (none)".to_owned(),
            Some(method) => voice_enhancement_name(Some(method)).to_owned(),
        },
    );
    group.add(
        "RNNoise",
        format!(
            "modèle {}, mélange {} % · {}",
            preferences.rnnoise.model.as_str(),
            preferences.rnnoise.mix_percent,
            resources(VoiceEnhancementMethod::Rnnoise)
        ),
    );
    group.add(
        "DeepFilterNet3",
        format!(
            "atténuation limitée à {} dB{} · {}",
            preferences.deep_filter.attenuation_limit_db,
            if preferences.deep_filter.post_filter {
                ", post-filtre"
            } else {
                ", sans post-filtre"
            },
            resources(VoiceEnhancementMethod::DeepFilter)
        ),
    );
    group
}

/// Avertissement quand les ressources du débruiteur choisi ne sont pas prêtes.
fn missing_resources_warning(method: VoiceEnhancementMethod) -> Result<Option<String>> {
    Ok(voice_enhancement_status_of(method)?
        .filter(|status| status.state != VoiceEnhancementResourceState::Installed)
        .map(|VoiceEnhancementStatus { detail, .. }| {
            format!(
                "ressources du débruiteur non prêtes : {detail} ; les normalisations échoueront d'ici là"
            )
        }))
}

/// État du débruiteur `method`, tel que ce FFmpeg et ce magasin le permettent.
pub(crate) fn voice_enhancement_status_of(
    method: VoiceEnhancementMethod,
) -> Result<Option<VoiceEnhancementStatus>> {
    let statuses = voice_enhancement_status().context("état des débruiteurs vocaux")?;
    Ok(statuses.into_iter().find(|status| status.method == method))
}

/// `nemo config audio voice-enhancement set` sans affichage. Le choix est
/// enregistré même sans ressources : la normalisation refusera de partir et
/// nommera la commande d'installation ; l'avertissement le dit.
pub(crate) fn apply_voice_enhancement(
    method: Option<VoiceEnhancementMethod>,
) -> Result<Option<String>> {
    let warning = match method {
        Some(method) => missing_resources_warning(method)?,
        None => None,
    };
    store_audio_values(&[(
        AUDIO_VOICE_ENHANCEMENT_KEY,
        voice_enhancement_name(method).to_owned(),
    )])?;
    Ok(warning)
}

/// Enregistre des préférences audio après validation de chaque valeur et des
/// préférences effectives qui en résultent ; le fichier n'est remplacé qu'ensuite.
fn save_audio_values(values: &[(&str, String)], warning: Option<String>, json: bool) -> Result<()> {
    store_audio_values(values)?;
    emit_audio_update(values, warning, json)
}

fn store_audio_values(values: &[(&str, String)]) -> Result<()> {
    let path = defaults_config_path()?;
    let mut defaults = load_defaults(&path)?;
    for (key, value) in values {
        defaults.set(key, value).with_context(|| format!("valeur refusée pour `{key}`"))?;
    }
    resolved_audio_preferences(&defaults)?;
    save_defaults(&path, &defaults)
}

fn emit_audio_update(values: &[(&str, String)], warning: Option<String>, json: bool) -> Result<()> {
    emit_presentation(json, &audio_update_model(values, warning)?)
}

/// Libellé français d'une clé de préférence audio.
fn audio_key_label(key: &str) -> &str {
    match key {
        AUDIO_PROFILE_KEY => "Profil de normalisation",
        AUDIO_VOICE_ENHANCEMENT_KEY => "Débruitage vocal",
        AUDIO_RNNOISE_MODEL_KEY => "Modèle RNNoise",
        AUDIO_RNNOISE_MIX_PERCENT_KEY => "Part du signal débruité RNNoise (%)",
        AUDIO_DEEP_FILTER_ATTENUATION_KEY => "Atténuation maximale DeepFilterNet3 (dB)",
        AUDIO_DEEP_FILTER_POST_FILTER_KEY => "Post-filtre DeepFilterNet3",
        other => other,
    }
}

fn audio_update_model(
    values: &[(&str, String)],
    warning: Option<String>,
) -> Result<nemo_core::PresentationModel> {
    let updated = values
        .iter()
        .map(|(key, value)| ((*key).to_owned(), serde_json::Value::String(value.clone())))
        .collect::<serde_json::Map<_, _>>();
    let data = serde_json::json!({"status": "updated", "values": updated, "warning": warning});
    let badge = if warning.is_some() {
        nemo_core::PresentationBadge::warning("ENREGISTRÉ")
    } else {
        nemo_core::PresentationBadge::success("ENREGISTRÉ")
    };
    let sentences = values
        .iter()
        .map(|(key, value)| format!("{} : {value}", audio_key_label(key)))
        .chain(warning.map(|warning| format!("Attention : {warning}")));
    outcome_model("Préférences audio", badge, sentences, &data)
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[test]
    fn missing_default_denoiser_resources_advise_a_command_that_parses() -> Result<()> {
        let mut preferences = AudioPreferences::from_layers(
            &nemo_config::defaults().user_defaults,
            &Default::default(),
        )?;
        preferences.voice_enhancement = Some(VoiceEnhancementMethod::DeepFilter);
        let statuses = [VoiceEnhancementStatus {
            method: VoiceEnhancementMethod::DeepFilter,
            state: VoiceEnhancementResourceState::Missing,
            source: String::new(),
            directory: std::path::PathBuf::new(),
            detail: String::new(),
            pinned: false,
        }];
        let group = voice_enhancement_group(&preferences, &statuses);
        let line = group
            .pairs
            .iter()
            .find(|pair| pair.key == "DeepFilterNet3")
            .map(|pair| pair.value.clone())
            .unwrap_or_default();
        let command =
            line.split('`').nth(1).unwrap_or_else(|| panic!("commande attendue dans : {line}"));
        assert_eq!(command, "nemo deps voice-enhancement install deep-filter");
        assert!(crate::cli::Cli::try_parse_from(command.split_whitespace()).is_ok(), "{command}");
        Ok(())
    }

    #[test]
    fn an_audio_update_reads_as_french_sentences() -> Result<()> {
        let model = audio_update_model(
            &[(AUDIO_PROFILE_KEY, "speech".to_owned())],
            Some("ressources absentes".to_owned()),
        )?;
        let text = format!("{:?}", model.sections);
        assert!(text.contains("Profil de normalisation : speech"), "{text}");
        assert!(text.contains("Attention : ressources absentes"), "{text}");
        for leaked in ["values.audio", "updated"] {
            assert!(!text.contains(leaked), "{leaked} dans : {text}");
        }
        let data = model.data().map(ToString::to_string).unwrap_or_default();
        assert!(data.contains("\"status\":\"updated\""), "{data}");
        Ok(())
    }
}
