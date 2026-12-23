//! Contrôles `doctor` des dépendances et du modèle ou moteur ASR par défaut.

use super::*;
use nemo_fs::ReadablePath;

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
                    "{} Les contrôles suivants portent sur les valeurs livrées avec Nemo.",
                    crate::cli::support::error_text(&error)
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
    let set = asr_set_doctor_checks(&defaults);
    if let Some(set) = record_failure(&mut checks, "asr_transcribe_set", set) {
        checks.extend(set);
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
            checks.push(failed_check(name, crate::cli::support::error_text(&error)));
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
            voice_enhancement_check(&status, is_default)
        })
        .collect())
}

/// Contrôle d'un débruiteur : erreur s'il est le défaut et inutilisable,
/// avertissement s'il est facultatif et abîmé ou inutilisable, rien s'il est
/// facultatif et absent.
fn voice_enhancement_check(
    status: &nemo_app::voice_enhancement::VoiceEnhancementStatus,
    is_default: bool,
) -> Option<nemo_app::DoctorCheck> {
    use nemo_app::voice_enhancement::VoiceEnhancementResourceState::{
        Damaged, Installed, Missing, Unusable,
    };
    let detail = status.detail.clone();
    let (check, detail) = match (status.state, is_default) {
        (Installed, true) => {
            (nemo_app::CheckStatus::Ok, format!("débruiteur par défaut ; {detail}"))
        }
        (Installed, false) => (nemo_app::CheckStatus::Ok, detail),
        (Missing, false) => return None,
        (Missing | Damaged | Unusable, true) => (
            nemo_app::CheckStatus::Error,
            format!(
                "débruiteur par défaut de `nemo config audio`, inutilisable : {detail} ; chaque normalisation échouera, ou choisis `nemo config audio voice-enhancement set none`"
            ),
        ),
        (Damaged | Unusable, false) => (nemo_app::CheckStatus::Warning, detail),
    };
    Some(nemo_app::DoctorCheck {
        name: format!("voice_enhancement_{}", status.method),
        status: check,
        detail,
    })
}

/// Profil technique par défaut, puis artefacts qu'il exige pour le moteur par
/// défaut, lus dans le même graphe que le préflight. Comme toute commande ASR,
/// l'ouverture du magasin met à niveau les anciens sets ; le diagnostic, lui,
/// n'écrit rien.
///
/// Un set illisible ou incompatible et un artefact exigé mais altéré, ou absent
/// alors que le modèle est installé, sont des erreurs : chaque transcription
/// échouerait. Un artefact absent avant toute installation ASR reste un
/// avertissement, comme le modèle lui-même.
fn asr_set_doctor_checks(defaults: &DefaultsRegistry) -> Result<Vec<nemo_app::DoctorCheck>> {
    let preferences =
        AsrPreferences::from_layers(&nemo_config::defaults().user_defaults, &defaults.values)
            .context("résolution des préférences ASR pour le diagnostic")?;
    let (store, set_upgrades) = super::configuration::opened_transcribe_sets(false)?;
    let root = nemo_asr::models_root()?;
    let model_installed = artifact_for(preferences.default_engine, preferences.default_model)
        .is_some_and(|descriptor| descriptor.validate_local_structure(&root).is_ok());
    let mut checks = set_diagnosis(
        store.load(&preferences.default_transcribe_set),
        &preferences,
        model_installed,
        &root,
    );
    checks.extend(set_upgrade_check(
        &super::configuration::set_upgrade_notices(&store, &set_upgrades),
        &set_upgrades,
    ));
    Ok(checks)
}

/// Ce que l'ouverture du magasin a fait des anciens sets : un avertissement si
/// un set est resté tel quel, une information si un set a été aligné. Rien
/// quand il n'y avait rien à faire.
fn set_upgrade_check(
    notices: &[String],
    report: &nemo_asr::LegacySetUpgradeReport,
) -> Option<nemo_app::DoctorCheck> {
    if report.is_empty() {
        return None;
    }
    Some(nemo_app::DoctorCheck {
        name: "asr_transcribe_sets".to_owned(),
        status: if report.skipped.is_empty() {
            nemo_app::CheckStatus::Ok
        } else {
            nemo_app::CheckStatus::Warning
        },
        detail: notices.join(" "),
    })
}

/// Diagnostic du set par défaut et des artefacts qu'il exige, sans accès à la
/// configuration : le set lu, les préférences et l'état du modèle sont fournis.
fn set_diagnosis(
    set: Result<nemo_asr::TranscribeSet, nemo_asr::TranscribeSetError>,
    preferences: &AsrPreferences,
    model_installed: bool,
    root: &Path,
) -> Vec<nemo_app::DoctorCheck> {
    use crate::cli::hints::{asr_local_transcribe_set_default, asr_model_download};
    use nemo_app::CheckStatus;
    use nemo_asr::AuxiliaryState;
    let engine = preferences.default_engine;
    let id = &preferences.default_transcribe_set;
    let check = |name: String, status, detail| nemo_app::DoctorCheck { name, status, detail };
    let set = match set.and_then(|set| set.validate_for_engine(engine).map(|()| set)) {
        Ok(set) => set,
        Err(error) => {
            return vec![check(
                "asr_transcribe_set".to_owned(),
                CheckStatus::Error,
                format!(
                    "Profil technique par défaut `{id}` illisible ou incompatible avec {engine} : {error} ; chaque transcription échouera ; corrige-le ou reviens au set livré avec `{}`",
                    asr_local_transcribe_set_default(nemo_asr::BUILTIN_STANDARD_ID)
                ),
            )];
        }
    };
    let mut checks = vec![check(
        "asr_transcribe_set".to_owned(),
        CheckStatus::Ok,
        format!("Profil technique par défaut `{id}` lisible et compatible avec {engine}"),
    )];
    for artifact in set.required_auxiliaries(engine) {
        let repair = asr_model_download(artifact.id, None, false);
        let (status, detail) = match nemo_asr::inspect_auxiliary(root, &artifact) {
            AuxiliaryState::Verified { path } => (
                CheckStatus::Ok,
                format!("{} ({}) vérifié : {}", artifact.id, artifact.description, path.readable()),
            ),
            AuxiliaryState::Altered { problem } => (
                CheckStatus::Error,
                format!(
                    "{} ({}) altéré ({problem}) : chaque transcription {engine} échouera ; répare-le avec `{repair}`",
                    artifact.id, artifact.description
                ),
            ),
            AuxiliaryState::Missing if model_installed => (
                CheckStatus::Error,
                format!(
                    "{} ({}) absent alors que le set `{id}` l'exige : chaque transcription {engine} échouera ; installe-le avec `{repair}`",
                    artifact.id, artifact.description
                ),
            ),
            AuxiliaryState::Missing => (
                CheckStatus::Warning,
                format!(
                    "{} ({}) absent, comme le modèle par défaut : `{}` installe les deux",
                    artifact.id,
                    artifact.description,
                    asr_model_download(&preferences.default_model.to_string(), None, false)
                ),
            ),
        };
        checks.push(check(
            format!("asr_auxiliary_{}", artifact.id.replace('-', "_")),
            status,
            detail,
        ));
    }
    checks
}

/// Langues OCR utilisées par `nemo extract` sans option explicite.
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
    if let Some(refusal) = nemo_asr::models_root_refusal(&cache_root) {
        return Ok(nemo_app::DoctorCheck {
            name: "asr_default_model".to_owned(),
            status: nemo_app::CheckStatus::Warning,
            detail: format!("état du modèle par défaut illisible : {refusal}"),
        });
    }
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
            legacy.readable(),
            cache_root.readable()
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
    use crate::cli::hints::{asr_model_remove, asr_model_verify};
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
                format!("{label} vérifié{manifest}, fichiers présents dans {}", path.readable()),
            )
        }
        Ok(InstalledModelState::Unverified) => (
            CheckStatus::Warning,
            format!(
                "{label} présent dans {}, mais jamais vérifié par Nemo (copie manuelle ou ancien cache) ; `{}` le vérifie et l'enregistre",
                path.readable(),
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
        Ok(InstalledModelState::Missing { reason }) => {
            // Un dossier présent mais invalide se retire avant de se retélécharger.
            let incomplete = std::fs::symlink_metadata(path).is_ok();
            (
                CheckStatus::Warning,
                format!(
                    "modèle par défaut {label} absent ou invalide : {reason} ; {}",
                    crate::cli::configuration::model_repair_advice(model, None, incomplete)
                ),
            )
        }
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
    let transcribing = TranscriptionKinds::current();
    let (status, detail) = match resolved {
        Err(error) => (
            nemo_app::CheckStatus::Warning,
            format!(
                "moteur ASR distant sans profil de transcription : {error} ; {}, puis choisis-le avec `nemo config asr remote set-provider <id>`",
                transcribing.declare_sentence()
            ),
        ),
        Ok(profile) if !profile.kind.supports_audio_transcription() => {
            (nemo_app::CheckStatus::Warning, transcribing.refusal(&profile.id, profile.kind))
        }
        Ok(profile) => {
            let inspection = crate::cli::provider_config_store()
                .map(|store| store.credential_resolver().inspect_profile(&profile));
            let inspection = match inspection {
                Ok(inspection) => inspection,
                Err(error) => {
                    return nemo_app::DoctorCheck {
                        name: "asr_remote_profile".to_owned(),
                        status: nemo_app::CheckStatus::Warning,
                        detail: format!(
                            "configuration IA illisible : {}",
                            crate::cli::support::error_text(&error)
                        ),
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

    fn preferences(engine: &str) -> AsrPreferences {
        let overrides = std::collections::BTreeMap::from([(
            "asr.default_engine".to_owned(),
            engine.to_owned(),
        )]);
        AsrPreferences::from_layers(&nemo_config::defaults().user_defaults, &overrides)
            .unwrap_or_else(|error| panic!("préférences de test : {error}"))
    }

    fn enhancement_status(
        state: nemo_app::voice_enhancement::VoiceEnhancementResourceState,
    ) -> nemo_app::voice_enhancement::VoiceEnhancementStatus {
        nemo_app::voice_enhancement::VoiceEnhancementStatus {
            method: nemo_core::VoiceEnhancementMethod::Rnnoise,
            state,
            source: "test".to_owned(),
            directory: std::path::PathBuf::new(),
            detail: "sans arnndn".to_owned(),
            pinned: true,
        }
    }

    #[test]
    fn an_unusable_default_enhancer_is_an_error_and_an_optional_one_a_warning() {
        use nemo_app::voice_enhancement::VoiceEnhancementResourceState::{Missing, Unusable};
        let status = enhancement_status(Unusable);
        let default = voice_enhancement_check(&status, true)
            .unwrap_or_else(|| panic!("le débruiteur par défaut est toujours diagnostiqué"));
        assert_eq!(default.status, CheckStatus::Error);
        assert!(default.detail.contains("sans arnndn"));
        let optional = voice_enhancement_check(&status, false)
            .unwrap_or_else(|| panic!("un débruiteur inutilisable est signalé"));
        assert_eq!(optional.status, CheckStatus::Warning);
        assert!(voice_enhancement_check(&enhancement_status(Missing), false).is_none());
    }

    fn statuses(checks: &[nemo_app::DoctorCheck]) -> Vec<(&str, CheckStatus)> {
        checks.iter().map(|check| (check.name.as_str(), check.status)).collect()
    }

    /// Un set illisible n'est plus passé sous silence : chaque transcription
    /// échouerait.
    #[test]
    fn an_unreadable_default_set_is_an_error() {
        let checks = set_diagnosis(
            nemo_asr::TranscribeSet::parse("pas du toml ["),
            &preferences("whisper.cpp"),
            true,
            Path::new("/modeles"),
        );
        assert_eq!(statuses(&checks), [("asr_transcribe_set", CheckStatus::Error)]);
        assert!(checks[0].detail.contains("chaque transcription échouera"));
        assert!(
            checks[0].detail.contains("nemo config asr local transcribe-set set-default standard")
        );
    }

    /// Le VAD exigé : absent avec un modèle installé ou altéré, c'est une
    /// erreur ; absent avant toute installation, un avertissement.
    #[test]
    fn the_vad_severity_follows_what_is_installed() -> Result<(), Box<dyn std::error::Error>> {
        let temporary = tempfile::tempdir()?;
        let root = temporary.path().join("asr-models");
        std::fs::create_dir_all(&root)?;
        let whisper = preferences("whisper.cpp");
        let standard = || nemo_asr::TranscribeSet::builtin_standard();

        let missing_with_model = set_diagnosis(standard(), &whisper, true, &root);
        assert_eq!(
            statuses(&missing_with_model),
            [
                ("asr_transcribe_set", CheckStatus::Ok),
                ("asr_auxiliary_silero_vad", CheckStatus::Error)
            ]
        );
        assert!(
            missing_with_model[1].detail.contains("`nemo deps asr-models download silero-vad`")
        );

        let nothing_installed = set_diagnosis(standard(), &whisper, false, &root);
        assert_eq!(nothing_installed[1].status, CheckStatus::Warning);

        let path = nemo_asr::SILERO_VAD.path(&root);
        std::fs::create_dir_all(path.parent().ok_or("parent")?)?;
        std::fs::write(&path, b"abime")?;
        let altered = set_diagnosis(standard(), &whisper, false, &root);
        assert_eq!(altered[1].status, CheckStatus::Error);
        assert!(altered[1].detail.contains("altéré"));

        let faster = set_diagnosis(standard(), &preferences("faster-whisper"), true, &root);
        assert_eq!(statuses(&faster), [("asr_transcribe_set", CheckStatus::Ok)]);
        Ok(())
    }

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

    #[test]
    fn an_existing_but_invalid_model_folder_is_removed_before_it_is_downloaded()
    -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let (status, detail) = asr_model_diagnosis(
            Ok(InstalledModelState::Missing { reason: "model.bin vide".to_owned() }),
            "faster-whisper / medium",
            "medium",
            directory.path(),
        );
        assert_eq!(status, CheckStatus::Warning);
        let remove = detail.find("asr-models remove medium").ok_or(detail.clone())?;
        let download = detail.find("asr-models download medium").ok_or(detail.clone())?;
        assert!(remove < download, "{detail}");
        Ok(())
    }
}
