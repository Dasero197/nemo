//! Contrôles `doctor` des dépendances et du modèle ou moteur ASR par défaut.

use super::*;

/// Contrôles `doctor` des dépendances, en lecture seule.
pub(crate) fn doctor_checks() -> Result<Vec<nemo_app::DoctorCheck>> {
    let engine = configured_asr_engine()?;
    let mut checks = match ResourceContext::detect() {
        Ok(context) => {
            let mut checks = dependency_doctor_checks(&context, engine);
            checks.extend(nemo_app::external_resources::tesseract_language_check(
                &context,
                &configured_ocr_languages()?,
            ));
            checks
        }
        Err(error) => vec![nemo_app::DoctorCheck {
            name: "dependency_target".to_owned(),
            status: nemo_app::CheckStatus::Warning,
            detail: format!(
                "{error} ; les dépendances absentes demandent une installation manuelle"
            ),
        }],
    };
    // Les modèles sont diagnostiqués séparément des dépendances système.
    checks.push(asr_model_doctor_check()?);
    Ok(checks)
}

/// Langues OCR utilisées par `nemo pdf extract` sans option explicite.
fn configured_ocr_languages() -> Result<String> {
    let defaults = load_defaults(&defaults_config_path()?)?;
    Ok(defaults
        .values
        .get("extract.ocr_languages")
        .cloned()
        .unwrap_or_else(|| nemo_config::defaults().document_extraction.ocr_languages.clone()))
}

fn asr_model_doctor_check() -> Result<nemo_app::DoctorCheck> {
    let defaults = load_defaults(&defaults_config_path()?)?;
    let preferences =
        AsrPreferences::from_layers(&nemo_config::defaults().user_defaults, &defaults.values)
            .context("résolution des préférences ASR pour le diagnostic")?;
    if !preferences.default_engine.uses_local_model() {
        return Ok(asr_remote_doctor_check(&preferences));
    }
    let descriptor = artifact_for(preferences.default_engine, preferences.default_model)
        .context("artefact du modèle ASR par défaut absent du catalogue")?;
    let cache_root = nemo_asr::models_root()?;
    let path = match descriptor.resolve_path(&cache_root) {
        nemo_core::ResolvedModelArtifact::File { path, .. }
        | nemo_core::ResolvedModelArtifact::Directory { path, .. } => path,
    };
    let mut legacy_note = defaults
        .values
        .get("asr.legacy_model_reference")
        .map(|_| "; une ancienne référence de chemin est conservée mais inactive".to_owned())
        .unwrap_or_default();
    // Diagnostic en lecture seule : l'ancien cache est signalé, jamais déplacé ici.
    if let Some(legacy) = nemo_asr::legacy_models_directory() {
        legacy_note.push_str(&format!(
            "; d'anciens modèles restent dans {} : ils sont déplacés vers {} à la prochaine utilisation de l'ASR si ce dossier n'existe pas encore, sinon déplace ou supprime l'ancien dossier toi-même",
            legacy.display(),
            cache_root.display()
        ));
    }
    let detail = match descriptor.validate_local_structure(&cache_root) {
        Ok(()) => format!(
            "{} / {} présent dans {} ; vérifie son intégrité avec `nemo config asr model verify`{legacy_note}",
            preferences.default_engine,
            preferences.default_model,
            path.display(),
        ),
        Err(error) => format!(
            "modèle par défaut {} / {} absent ou invalide : {error} ; télécharge-le avec `nemo config asr model download {}`{legacy_note}",
            preferences.default_engine, preferences.default_model, preferences.default_model,
        ),
    };
    Ok(nemo_app::DoctorCheck {
        name: "asr_default_model".to_owned(),
        // Le diagnostic de modèle ne doit pas empêcher d'utiliser les autres fonctions
        // de Nemo ni déclencher implicitement un téléchargement.
        status: nemo_app::CheckStatus::Warning,
        detail,
    })
}

/// Diagnostic du moteur ASR distant : profil résolu et identifiant présent,
/// sans appel réseau et sans jamais afficher la clé.
fn asr_remote_doctor_check(preferences: &AsrPreferences) -> nemo_app::DoctorCheck {
    let resolved = nemo_ai::AiEngine::load_user_default().and_then(|engine| {
        let profile = engine
            .resolve_profile(
                nemo_ai::AiCapability::Transcription,
                preferences.remote_provider.as_deref(),
            )?
            .profile
            .clone();
        Ok(profile)
    });
    let (status, detail) = match resolved {
        Err(error) => (
            nemo_app::CheckStatus::Warning,
            format!(
                "moteur ASR distant sans profil de transcription : {error} ; déclare un profil Gemini avec `--capability transcription`"
            ),
        ),
        Ok(profile) if !profile.kind.supports_audio_transcription() => (
            nemo_app::CheckStatus::Warning,
            format!(
                "le profil `{}` ({}) ne transcrit pas d'audio ; seul Gemini est pris en charge",
                profile.id,
                profile.kind.as_str()
            ),
        ),
        Ok(profile) => {
            let inspection = inspect_provider_credential(&profile);
            if !inspection.is_available() && profile.kind.requires_api_credential() {
                (
                    nemo_app::CheckStatus::Warning,
                    format!(
                        "profil `{}` ({} / {}) sans clé API ; enregistre-la avec `nemo config providers set-credential {}`",
                        profile.id,
                        profile.kind.as_str(),
                        profile.model,
                        profile.id
                    ),
                )
            } else {
                (
                    nemo_app::CheckStatus::Ok,
                    format!(
                        "transcription distante via `{}` ({} / {}), morceaux de {} s ; l'audio normalisé est envoyé au fournisseur",
                        profile.id,
                        profile.kind.as_str(),
                        profile.model,
                        preferences.remote_segment_seconds
                    ),
                )
            }
        }
    };
    nemo_app::DoctorCheck { name: "asr_remote_profile".to_owned(), status, detail }
}
