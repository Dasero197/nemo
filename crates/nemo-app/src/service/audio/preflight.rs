//! Prévalidation ASR avant toute transformation audio : préférences, moteur, modèle et provenance du run.

use super::model_fingerprint::fingerprint_model_artifact;
use super::*;

pub(super) fn is_supported_asr_engine(engine: &str) -> bool {
    engine.eq_ignore_ascii_case(AsrEngineId::FasterWhisper.as_str())
        || engine.eq_ignore_ascii_case(AsrEngineId::WhisperCpp.as_str())
        || engine.eq_ignore_ascii_case(AsrEngineId::Remote.as_str())
}

/// Set, options et version du moteur, et fichiers auxiliaires vérifiés.
type PreflightEngine = (TranscribeSet, serde_json::Value, String, Vec<nemo_core::AuxiliaryFile>);

/// Provenance du modèle d'un run de transcription.
pub(super) struct RunModel {
    /// Nom d'artefact local, ou nom du modèle distant.
    pub(super) name: String,
    pub(super) id: String,
    pub(super) format: serde_json::Value,
    /// Chemin de l'artefact local ; absent pour un moteur distant.
    pub(super) path: Option<PathBuf>,
    pub(super) sha256: Option<String>,
    pub(super) size_bytes: Option<u64>,
    pub(super) remote: Option<nemo_core::RemoteModelIdentity>,
}

impl RunModel {
    pub(super) fn from_preflight(preflight: &AsrPreflight) -> Result<Self, AppError> {
        let engine = preflight.preferences.default_engine;
        let model_id = preflight.preferences.default_model;
        match &preflight.model {
            AsrModelRequirement::Local { path, sha256, size_bytes } => {
                let descriptor = artifact_for(engine, model_id).ok_or_else(|| {
                    CoreError::Conflict(format!(
                        "aucun artefact n'est catalogué pour {engine} / {model_id}"
                    ))
                })?;
                // Un modèle faster-whisper est un répertoire multi-fichiers, alors que
                // whisper.cpp consomme un fichier GGML. Le fingerprint est canonique et
                // refuse les liens symboliques, fichiers spéciaux et arbres démesurés.
                let name = path
                    .file_name()
                    .map(|value| value.to_string_lossy().into_owned())
                    .filter(|value| !value.trim().is_empty())
                    .ok_or_else(|| {
                        CoreError::Conflict(
                            "le fichier du modèle n'a pas de nom lisible ; vérifie-le avec `nemo doctor` ou réinstalle-le avec `nemo deps asr-models download`"
                                .to_owned(),
                        )
                    })?;
                Ok(Self {
                    name,
                    id: model_id.as_str().to_owned(),
                    format: serde_json::to_value(descriptor.format).map_err(|error| {
                        CoreError::Persistence(format!("format du modèle : {error}"))
                    })?,
                    path: Some(path.clone()),
                    sha256: Some(sha256.clone()),
                    size_bytes: Some(*size_bytes),
                    remote: None,
                })
            }
            AsrModelRequirement::Remote { identity } => Ok(Self {
                name: identity.model.clone(),
                id: identity.model.clone(),
                format: serde_json::Value::String("remote".to_owned()),
                path: None,
                sha256: None,
                size_bytes: None,
                remote: Some(identity.clone()),
            }),
        }
    }
}

/// Compare le snapshot ASR aux préférences de l'instance en autorisant uniquement
/// l'ID de modèle remplacé pour une commande `transcribe --model <id>`.
fn preflight_preferences_match(
    app_preferences: &AsrPreferences,
    preflight_preferences: &AsrPreferences,
) -> bool {
    let mut expected = app_preferences.clone();
    expected.default_model = preflight_preferences.default_model;
    expected == *preflight_preferences
}

pub(super) fn validate_asr_preflight(
    app: &NemoApp,
    preflight: &AsrPreflight,
) -> Result<(), AppError> {
    if preflight.preflight_token != app.asr_preflight_token {
        return Err(CoreError::Conflict(
            "le snapshot ASR ne provient pas de la prévalidation de cette instance NemoApp"
                .to_owned(),
        )
        .into());
    }
    if !preflight_preferences_match(app.asr_preferences()?, &preflight.preferences) {
        return Err(CoreError::Conflict(
            "le snapshot ASR ne correspond pas aux préférences chargées par cette instance de Nemo, hors override de modèle ponctuel".to_owned(),
        )
        .into());
    }
    preflight.preferences.validate().map_err(|error| CoreError::Conflict(error.to_string()))?;
    let engine = preflight.preferences.default_engine;
    match &preflight.model {
        AsrModelRequirement::Local { path, sha256, size_bytes } => {
            if !engine.uses_local_model() {
                return Err(CoreError::Conflict(format!(
                    "le moteur {engine} n'utilise pas de modèle local"
                ))
                .into());
            }
            let descriptor =
                artifact_for(engine, preflight.preferences.default_model).ok_or_else(|| {
                    CoreError::Conflict(format!(
                        "aucun artefact n'est catalogué pour {engine} / {}",
                        preflight.preferences.default_model,
                    ))
                })?;
            descriptor.validate_path(path)?;
            if sha256.len() != 64
                || !sha256.bytes().all(|byte| byte.is_ascii_hexdigit())
                || *size_bytes == 0
            {
                return Err(CoreError::Conflict(
                    "l'empreinte du modèle dans le snapshot ASR est absente ou invalide".to_owned(),
                )
                .into());
            }
        }
        AsrModelRequirement::Remote { identity } => {
            // Le profil résolu maintenant doit être celui de la prévalidation.
            let current = app.engine_for(engine)?.remote_model()?;
            if current.as_ref() != Some(identity) {
                return Err(CoreError::Conflict(
                    "le profil du moteur distant a changé depuis la prévalidation".to_owned(),
                )
                .into());
            }
        }
    }
    if preflight.transcribe_set.id != preflight.preferences.default_transcribe_set {
        return Err(CoreError::Conflict(
            "le profil technique du snapshot ne correspond pas au set sélectionné dans les préférences".to_owned(),
        )
        .into());
    }
    preflight
        .transcribe_set
        .validate_for_engine(engine)
        .map_err(|error| CoreError::Conflict(error.to_string()))?;
    let resolved_options = preflight
        .transcribe_set
        .engine_options(engine)
        .map_err(|error| CoreError::Conflict(error.to_string()))?;
    if resolved_options != preflight.engine_options {
        return Err(CoreError::Conflict(
            "les options moteur du snapshot ne correspondent plus au profil technique".to_owned(),
        )
        .into());
    }
    if preflight.engine_version.trim().is_empty()
        || preflight.engine_version.len() > 128
        || preflight.engine_version.chars().any(char::is_control)
    {
        return Err(CoreError::Conflict(
            "la version du moteur ASR prévalidée est absente ou invalide".to_owned(),
        )
        .into());
    }
    Ok(())
}

impl NemoApp {
    /// Prévalide le profil technique, l'artefact du modèle catalogue et le moteur avant toute transformation audio.
    #[tracing::instrument(skip_all, fields(operation = "audio.transcribe.preflight"))]
    pub fn preflight_transcription(
        &self,
        explicit_model_id: Option<&str>,
        progress: &mut ProgressCallback<'_>,
    ) -> Result<AsrPreflight, AppError> {
        if !self.asr()?.preferences.default_engine.uses_local_model() {
            if let Some(value) = explicit_model_id {
                return Err(CoreError::Conflict(format!(
                    "le moteur distant utilise le modèle de son profil fournisseur ; `--model {value}` ne s'applique qu'aux moteurs locaux"
                ))
                .into());
            }
            return self.preflight_remote_transcription(progress);
        }
        let model = match explicit_model_id {
            Some(value) => AsrModelId::from_str(value.trim()).map_err(|error| {
                CoreError::Conflict(format!(
                    "modèle ASR ponctuel invalide `{value}` : {error}. Utilise un ID logique du catalogue (`tiny`, `base`, `small`, `medium` ou `large-v3`), pas un chemin de fichier."
                ))
            })?,
            None => self.asr()?.preferences.default_model,
        };
        let model_path = self.resolve_asr_model_path(model)?;
        self.preflight_transcription_with_resolved_model(model, model_path, progress)
    }

    /// Chemin interne réservé aux workflows applicatifs et tests qui injectent un artefact local.
    /// La CLI publique n'accepte que des IDs logiques du catalogue.
    pub(in crate::service) fn preflight_transcription_with_explicit_path(
        &self,
        path: &Path,
        progress: &mut ProgressCallback<'_>,
    ) -> Result<AsrPreflight, AppError> {
        let model = self.asr()?.preferences.default_model;
        let default_engine = self.asr()?.preferences.default_engine;
        let descriptor = artifact_for(default_engine, model).ok_or_else(|| {
            CoreError::Conflict(format!(
                "aucun artefact n'est catalogué pour {} / {model}",
                default_engine,
            ))
        })?;
        descriptor.validate_path(path).map_err(|error| CoreError::Conflict(error.to_string()))?;
        self.preflight_transcription_with_resolved_model(model, path.to_path_buf(), progress)
    }

    fn preflight_transcription_with_resolved_model(
        &self,
        model: AsrModelId,
        model_path: PathBuf,
        progress: &mut ProgressCallback<'_>,
    ) -> Result<AsrPreflight, AppError> {
        let (transcribe_set, engine_options, engine_version, auxiliary_files) =
            self.preflight_engine(progress)?;
        progress(ExecutionProgress::activity("Calcul de l'empreinte du modèle ASR local"));
        let model_fingerprint = fingerprint_model_artifact(&model_path)?;
        progress(ExecutionProgress::activity(format!(
            "Prévalidation terminée : {} · modèle {} · set {}",
            self.asr()?.preferences.default_engine,
            model,
            transcribe_set.id,
        )));
        let mut effective_preferences = self.asr()?.preferences.clone();
        effective_preferences.default_model = model;
        Ok(AsrPreflight {
            preferences: effective_preferences,
            transcribe_set,
            engine_options,
            model: AsrModelRequirement::Local {
                path: model_path,
                sha256: model_fingerprint.sha256,
                size_bytes: model_fingerprint.size_bytes,
            },
            engine_version,
            auxiliary_files,
            preflight_token: self.asr_preflight_token,
        })
    }

    /// Prévalidation du moteur distant : profil résolu et compatible, sans
    /// appel réseau ni modèle local.
    fn preflight_remote_transcription(
        &self,
        progress: &mut ProgressCallback<'_>,
    ) -> Result<AsrPreflight, AppError> {
        let (transcribe_set, engine_options, engine_version, auxiliary_files) =
            self.preflight_engine(progress)?;
        let engine = self.engine_for(self.asr()?.preferences.default_engine)?;
        let identity = engine.remote_model()?.ok_or_else(|| {
            CoreError::Conflict("le moteur distant n'a pas de profil fournisseur résolu".to_owned())
        })?;
        progress(ExecutionProgress::activity(format!(
            "Prévalidation terminée : {} · profil {} ({} / {}) · set {}",
            self.asr()?.preferences.default_engine,
            identity.profile_id,
            identity.provider_kind,
            identity.model,
            transcribe_set.id,
        )));
        Ok(AsrPreflight {
            preferences: self.asr()?.preferences.clone(),
            transcribe_set,
            engine_options,
            model: AsrModelRequirement::Remote { identity },
            engine_version,
            auxiliary_files,
            preflight_token: self.asr_preflight_token,
        })
    }

    /// Profil technique compatible, options du moteur, version du moteur et
    /// fichiers auxiliaires vérifiés.
    fn preflight_engine(
        &self,
        progress: &mut ProgressCallback<'_>,
    ) -> Result<PreflightEngine, AppError> {
        progress(ExecutionProgress::activity("Validation de la configuration ASR"));
        self.announce_set_upgrades(progress)?;
        let transcribe_set = self.default_transcribe_set()?;
        transcribe_set
            .validate_for_engine(self.asr()?.preferences.default_engine)
            .map_err(|error| CoreError::Conflict(error.to_string()))?;
        let engine_options = transcribe_set
            .engine_options(self.asr()?.preferences.default_engine)
            .map_err(|error| CoreError::Conflict(error.to_string()))?;
        let engine = self.engine_for(self.asr()?.preferences.default_engine)?;
        let engine_version = engine.version_with_progress(progress)?;
        // Exigences propres aux options du moteur (modèle VAD de whisper.cpp) :
        // vérifiées avant toute normalisation audio.
        let auxiliary_files = engine.preflight_engine_options(&engine_options, progress)?;
        Ok((transcribe_set, engine_options, engine_version, auxiliary_files))
    }

    /// Annonce une fois, au premier préflight de l'instance, ce que l'ouverture
    /// du magasin des sets a fait : ancien set mis à niveau, ou laissé tel quel.
    fn announce_set_upgrades(&self, progress: &mut ProgressCallback<'_>) -> Result<(), AppError> {
        let runtime = self.asr()?;
        if runtime.set_upgrades_announced.swap(true, std::sync::atomic::Ordering::SeqCst) {
            return Ok(());
        }
        for upgraded in &runtime.set_upgrades.upgraded {
            progress(ExecutionProgress::warning(upgraded.notice()));
        }
        for skipped in &runtime.set_upgrades.skipped {
            progress(ExecutionProgress::warning(skipped.notice()));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nemo_core::{AsrEngineId, AsrModelId, AsrPreferences};

    #[test]
    fn preflight_preferences_allow_only_a_per_run_model_override() {
        let app_preferences = AsrPreferences {
            default_engine: AsrEngineId::FasterWhisper,
            default_model: AsrModelId::Small,
            default_transcribe_set: "standard".to_owned(),
            language: "auto".to_owned(),
            timeout_seconds: 21_600,
            whisper_cpp_program: "whisper-cli".to_owned(),
            remote_segment_seconds: 600,
            local_engine: AsrEngineId::FasterWhisper,
        };
        let mut preflight_preferences = app_preferences.clone();
        preflight_preferences.default_model = AsrModelId::Medium;
        assert!(preflight_preferences_match(&app_preferences, &preflight_preferences));

        preflight_preferences.language = "fr".to_owned();
        assert!(!preflight_preferences_match(&app_preferences, &preflight_preferences));
        preflight_preferences.language = app_preferences.language.clone();
        preflight_preferences.default_engine = AsrEngineId::WhisperCpp;
        assert!(!preflight_preferences_match(&app_preferences, &preflight_preferences));
    }
}
