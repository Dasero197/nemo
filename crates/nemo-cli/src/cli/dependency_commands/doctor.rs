//! Contrôles `doctor` des dépendances et du modèle ou moteur ASR par défaut.

use super::*;

/// Contrôles `doctor` des dépendances, en lecture seule.
///
/// Ne peut pas échouer : `doctor` sert justement à diagnostiquer une
/// configuration cassée. Chaque source qui échoue devient un contrôle en erreur
/// et les autres contrôles continuent.
pub(crate) fn doctor_checks() -> Vec<nemo_app::DoctorCheck> {
    let mut checks = Vec::new();
    // Préférences lues une seule fois. Illisibles, elles deviennent un contrôle en
    // erreur et les contrôles suivants portent sur les valeurs livrées, ce que le
    // détail annonce.
    let defaults = match defaults_config_path().and_then(|path| load_defaults(&path)) {
        Ok(defaults) => defaults,
        Err(error) => {
            checks.push(failed_check(
                "user_defaults",
                format!(
                    "{error:#} Les contrôles suivants portent sur les valeurs livrées avec Nemo."
                ),
            ));
            DefaultsRegistry::default()
        }
    };
    let engine = record_failure(&mut checks, "asr_engine", configured_asr_engine_in(&defaults));
    match ResourceContext::detect() {
        Ok(context) => {
            if let Some(engine) = engine {
                checks.extend(dependency_doctor_checks(&context, engine));
            }
            checks.extend(nemo_app::external_resources::tesseract_language_check(
                &context,
                &configured_ocr_languages(&defaults),
            ));
        }
        Err(error) => checks.push(nemo_app::DoctorCheck {
            name: "dependency_target".to_owned(),
            status: nemo_app::CheckStatus::Warning,
            detail: format!(
                "{error} ; les dépendances absentes demandent une installation manuelle"
            ),
        }),
    }
    // Les modèles sont diagnostiqués séparément des dépendances système.
    let model = asr_model_doctor_check(&defaults);
    if let Some(model) = record_failure(&mut checks, "asr_default_model", model) {
        checks.push(model);
    }
    let vad = whisper_cpp_vad_doctor_check(&defaults);
    if let Some(Some(vad)) = record_failure(&mut checks, "asr_vad_model", vad) {
        checks.push(vad);
    }
    let voice = voice_enhancement_doctor_checks(&defaults);
    if let Some(voice) = record_failure(&mut checks, "voice_enhancement", voice) {
        checks.extend(voice);
    }
    // Fournisseurs IA : configuration et clés seulement, aucun appel réseau.
    checks.extend(super::configuration::provider_doctor_checks());
    checks
}

fn failed_check(name: &str, detail: String) -> nemo_app::DoctorCheck {
    nemo_app::DoctorCheck { name: name.to_owned(), status: nemo_app::CheckStatus::Error, detail }
}

/// Une source en échec devient un contrôle en erreur nommé `name`, avec sa cause.
fn record_failure<T>(
    checks: &mut Vec<nemo_app::DoctorCheck>,
    name: &str,
    result: Result<T>,
) -> Option<T> {
    match result {
        Ok(value) => Some(value),
        Err(error) => {
            checks.push(failed_check(name, format!("{error:#}")));
            None
        }
    }
}

/// Ressources des débruiteurs vocaux, en lecture seule. Le débruiteur par
/// défaut de `nemo config audio` est toujours diagnostiqué : sans ses
/// ressources, chaque normalisation échoue. Les autres, facultatifs, ne le
/// sont qu'une fois installés.
fn voice_enhancement_doctor_checks(
    defaults: &DefaultsRegistry,
) -> Result<Vec<nemo_app::DoctorCheck>> {
    let default = super::configuration::resolved_audio_preferences(defaults)?.voice_enhancement;
    let statuses = nemo_app::voice_enhancement::voice_enhancement_status()
        .context("état des débruiteurs vocaux")?;
    Ok(statuses
        .into_iter()
        .filter_map(|status| {
            let is_default = default == Some(status.method);
            let (check, detail) = match (status.state, is_default) {
                ("installed", true) => {
                    (nemo_app::CheckStatus::Ok, format!("débruiteur par défaut ; {}", status.detail))
                }
                ("installed", false) => (nemo_app::CheckStatus::Ok, status.detail),
                ("missing", false) => return None,
                (_, true) => (
                    nemo_app::CheckStatus::Error,
                    format!(
                        "débruiteur par défaut de `nemo config audio`, inutilisable : {} ; chaque normalisation échouera, ou choisis `nemo config audio voice-enhancement set none`",
                        status.detail
                    ),
                ),
                (_, false) => (nemo_app::CheckStatus::Warning, status.detail),
            };
            Some(nemo_app::DoctorCheck {
                name: format!("voice_enhancement_{}", status.method),
                status: check,
                detail,
            })
        })
        .collect())
}

/// Modèle VAD de whisper.cpp, diagnostiqué seulement quand le moteur par défaut
/// est whisper.cpp et que son Transcribe Set active le VAD. Lecture seule.
fn whisper_cpp_vad_doctor_check(
    defaults: &DefaultsRegistry,
) -> Result<Option<nemo_app::DoctorCheck>> {
    let preferences =
        AsrPreferences::from_layers(&nemo_config::defaults().user_defaults, &defaults.values)
            .context("résolution des préférences ASR pour le diagnostic")?;
    if preferences.default_engine != nemo_core::AsrEngineId::WhisperCpp {
        return Ok(None);
    }
    let store = nemo_asr::TranscribeSetStore::new(
        nemo_config::user_config_directory()?.join("transcribe-sets"),
    );
    let requires_vad = store
        .load(&preferences.default_transcribe_set)
        .is_ok_and(|set| set.requires_vad_model(preferences.default_engine));
    if !requires_vad {
        return Ok(None);
    }
    let (status, detail) = match nemo_asr::verify_whisper_cpp_vad_model(&nemo_asr::models_root()?) {
        Ok(path) => (
            nemo_app::CheckStatus::Ok,
            format!("modèle VAD de whisper.cpp vérifié : {}", path.display()),
        ),
        Err(error) => (nemo_app::CheckStatus::Warning, error.to_string()),
    };
    Ok(Some(nemo_app::DoctorCheck { name: "asr_vad_model".to_owned(), status, detail }))
}

/// Langues OCR utilisées par `nemo pdf extract` sans option explicite.
fn configured_ocr_languages(defaults: &DefaultsRegistry) -> String {
    defaults
        .values
        .get("extract.ocr_languages")
        .cloned()
        .unwrap_or_else(|| nemo_config::defaults().document_extraction.ocr_languages.clone())
}

fn asr_model_doctor_check(defaults: &DefaultsRegistry) -> Result<nemo_app::DoctorCheck> {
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
    let (status, detail) = asr_model_diagnosis(
        nemo_asr::inspect_installed_model(descriptor, &cache_root),
        &format!("{} / {}", preferences.default_engine, preferences.default_model),
        &preferences.default_model.to_string(),
        &path,
    );
    Ok(nemo_app::DoctorCheck {
        name: "asr_default_model".to_owned(),
        status,
        detail: format!("{detail}{legacy_note}"),
    })
}

/// Traduit l'état du modèle en diagnostic. Lecture seule et sans réseau : un
/// modèle vérifié (au téléchargement ou par `verify`) et toujours complet est
/// OK. Un problème reste un avertissement : il ne doit ni empêcher d'utiliser
/// les autres fonctions de Nemo ni déclencher un téléchargement.
fn asr_model_diagnosis(
    state: nemo_core::CoreResult<nemo_asr::InstalledModelState>,
    label: &str,
    model: &str,
    path: &Path,
) -> (nemo_app::CheckStatus, String) {
    use crate::cli::hints::{asr_model_download, asr_model_remove, asr_model_verify};
    use nemo_app::CheckStatus;
    use nemo_asr::InstalledModelState;
    match state {
        Ok(InstalledModelState::Verified { manifest_sha256, .. }) => {
            let manifest = manifest_sha256
                .map(|digest| {
                    format!(" (manifeste {})", digest.chars().take(12).collect::<String>())
                })
                .unwrap_or_default();
            (
                CheckStatus::Ok,
                format!("{label} vérifié{manifest}, fichiers présents dans {}", path.display()),
            )
        }
        Ok(InstalledModelState::Unverified) => (
            CheckStatus::Warning,
            format!(
                "{label} présent dans {}, mais jamais vérifié par Nemo (copie manuelle ou ancien cache) ; `{}` le vérifie et l'enregistre",
                path.display(),
                asr_model_verify(model, None)
            ),
        ),
        Ok(InstalledModelState::Altered { problems }) => (
            CheckStatus::Warning,
            format!(
                "{label} modifié depuis sa vérification ({}) ; contrôle-le avec `{}`, ou retire-le (`{}`) puis retélécharge-le",
                problems.join(" ; "),
                asr_model_verify(model, None),
                asr_model_remove(model, None)
            ),
        ),
        Ok(InstalledModelState::Missing { reason }) => (
            CheckStatus::Warning,
            format!(
                "modèle par défaut {label} absent ou invalide : {reason} ; télécharge-le avec `{}`",
                asr_model_download(model, None, false)
            ),
        ),
        Err(error) => (CheckStatus::Warning, format!("état du modèle {label} illisible : {error}")),
    }
}

/// Diagnostic du moteur ASR distant : profil résolu et identifiant présent,
/// sans appel réseau et sans jamais afficher la clé.
fn asr_remote_doctor_check(preferences: &AsrPreferences) -> nemo_app::DoctorCheck {
    let resolved = nemo_ai::AiEngine::load_user_default().and_then(|engine| {
        let profile =
            engine.resolve_profile(nemo_ai::AiCapability::Transcription, None)?.profile.clone();
        Ok(profile)
    });
    let (status, detail) = match resolved {
        Err(error) => (
            nemo_app::CheckStatus::Warning,
            format!(
                "moteur ASR distant sans profil de transcription : {error} ; déclare un profil Gemini avec `--capability transcription`, puis choisis-le avec `nemo config asr remote set-provider <id>`"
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
            let inspection = crate::cli::provider_config_store()
                .map(|store| store.credential_resolver().inspect_profile(&profile));
            let inspection = match inspection {
                Ok(inspection) => inspection,
                Err(error) => {
                    return nemo_app::DoctorCheck {
                        name: "asr_remote_profile".to_owned(),
                        status: nemo_app::CheckStatus::Warning,
                        detail: format!("configuration IA illisible : {error:#}"),
                    };
                }
            };
            if inspection.keyring == nemo_ai::CredentialKeyringStatus::BoundElsewhere
                && !inspection.is_available()
            {
                (
                    nemo_app::CheckStatus::Warning,
                    format!(
                        "la clé du profil `{}` a été saisie pour {}, pas pour {} : Nemo ne l'envoie pas ; {}",
                        profile.id,
                        inspection.bound_url.as_deref().unwrap_or("une autre adresse"),
                        profile.effective_base_url(),
                        crate::cli::bound_elsewhere_advice(crate::cli::profile_key_commands(
                            &profile
                        ))
                    ),
                )
            } else if !inspection.is_available() && profile.kind.requires_api_credential() {
                let command = crate::cli::hints::credential_command(
                    &profile.id,
                    profile.connection.as_deref(),
                );
                (
                    nemo_app::CheckStatus::Warning,
                    format!(
                        "profil `{}` ({} / {}) sans clé API ; enregistre-la avec `{command}`",
                        profile.id,
                        profile.kind.as_str(),
                        profile.model,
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

#[cfg(test)]
mod tests {
    use super::*;
    use nemo_app::CheckStatus;
    use nemo_asr::InstalledModelState;

    fn diagnose(state: InstalledModelState) -> (CheckStatus, String) {
        asr_model_diagnosis(Ok(state), "faster-whisper / medium", "medium", Path::new("/modeles"))
    }

    #[test]
    fn a_model_verified_by_nemo_is_ok() {
        let (status, detail) = diagnose(InstalledModelState::Verified {
            revision: "08e178d4".to_owned(),
            manifest_sha256: Some("be67c421f9cbc66deb16e8179d8a".to_owned()),
        });
        assert_eq!(status, CheckStatus::Ok);
        assert!(detail.contains("vérifié (manifeste be67c421f9cb)"), "{detail}");
        assert!(!detail.contains("verify"), "un modèle vérifié ne demande rien : {detail}");
    }

    #[test]
    fn unverified_altered_missing_or_unreadable_models_stay_warnings() {
        let cases = [
            (InstalledModelState::Unverified, "asr-models verify medium"),
            (
                InstalledModelState::Altered { problems: vec!["model.bin absent".to_owned()] },
                "model.bin absent",
            ),
            (
                InstalledModelState::Missing { reason: "absent".to_owned() },
                "asr-models download medium",
            ),
        ];
        for (state, expected) in cases {
            let (status, detail) = diagnose(state);
            assert_eq!(status, CheckStatus::Warning);
            assert!(detail.contains(expected), "{detail}");
        }
        let (status, _) = asr_model_diagnosis(
            Err(nemo_core::CoreError::Conflict("reçu illisible".to_owned())),
            "faster-whisper / medium",
            "medium",
            Path::new("/modeles"),
        );
        assert_eq!(status, CheckStatus::Warning);
    }
}
