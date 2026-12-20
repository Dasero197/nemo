use super::*;

/// Store de la configuration IA d'un répertoire de configuration Nemo.
///
/// La configuration vit dans `ai/providers.toml` et appartient à `nemo-ai` ;
/// l'ancien `providers.toml` n'est lu qu'une fois pour la migration, sans être modifié.
pub(crate) fn provider_config_store_in(config_directory: &Path) -> AiConfigStore {
    with_machine_secrets(
        AiConfigStore::new(config_directory.join("ai").join("providers.toml"))
            .with_legacy_path(config_directory.join("providers.toml")),
        config_directory,
    )
}

/// Le trousseau du système ; jamais celui de la machine dans les tests unitaires,
/// qui partagent un coffre en mémoire par répertoire de configuration.
#[cfg(not(test))]
fn with_machine_secrets(store: AiConfigStore, _config_directory: &Path) -> AiConfigStore {
    store
}

#[cfg(test)]
fn with_machine_secrets(store: AiConfigStore, config_directory: &Path) -> AiConfigStore {
    store.with_secret_store(test_secret_store(config_directory))
}

/// Coffre en mémoire des tests unitaires pour `config_directory`.
#[cfg(test)]
pub(crate) fn test_secret_store(
    config_directory: &Path,
) -> std::sync::Arc<nemo_ai::MemorySecretStore> {
    use std::{
        collections::HashMap,
        sync::{Arc, Mutex, OnceLock, PoisonError},
    };
    type Stores = Mutex<HashMap<PathBuf, Arc<nemo_ai::MemorySecretStore>>>;
    static STORES: OnceLock<Stores> = OnceLock::new();
    let mut stores =
        STORES.get_or_init(Stores::default).lock().unwrap_or_else(PoisonError::into_inner);
    Arc::clone(stores.entry(config_directory.to_path_buf()).or_default())
}

pub(crate) fn load_provider_registry(store: &AiConfigStore) -> Result<ProviderRegistry> {
    Ok(store.load().context("lecture de la configuration des fournisseurs IA")?.providers)
}

/// Modifie le registre des fournisseurs sous verrou. `change` reçoit le registre
/// relu à jour, jamais `snapshot`, la copie lue plus tôt par l'appelant, qu'il
/// ne peut pas toucher pendant ce temps ; `snapshot` devient ensuite le registre
/// enregistré. `change` ne doit ni attendre l'utilisateur ni appeler le réseau ;
/// son erreur n'écrit rien. Les clés que la modification rend sans objet sont
/// retirées du trousseau, et annoncées sur la sortie d'erreur.
pub(crate) fn update_provider_registry<T>(
    store: &AiConfigStore,
    snapshot: &mut ProviderRegistry,
    change: impl FnOnce(&mut ProviderRegistry) -> Result<T>,
) -> Result<T> {
    let (value, cleanup) = update_provider_registry_reporting(store, snapshot, change)?;
    report_credential_cleanup(&cleanup);
    Ok(value)
}

/// Annonce, sur la sortie d'erreur, les profils dont la cible a changé et ce
/// qu'ils ont perdu : ces valeurs décrivaient l'ancien modèle ou l'ancienne adresse.
pub(crate) fn report_target_changes(reports: &[nemo_ai::TargetChangeReport]) {
    for line in target_change_lines(reports) {
        crate::nemo_eprintln!("{line}");
    }
}

pub(crate) fn target_change_lines(reports: &[nemo_ai::TargetChangeReport]) -> Vec<String> {
    reports
        .iter()
        .filter(|report| !report.reset.is_empty())
        .map(|report| {
            let reset: Vec<&str> = report.reset.iter().map(|value| value.label()).collect();
            format!(
                "`{}` vise maintenant {} sur {} : valeurs de l'ancienne cible remises à zéro ({}) ; `{}` relit ce que publie le fournisseur.",
                report.profile,
                report.target.model,
                report.target.base_url,
                reset.join(", "),
                crate::cli::hints::provider_refresh(&report.profile)
            )
        })
        .collect()
}

/// [`update_provider_registry`] qui rend le sort des clés sans l'annoncer.
pub(crate) fn update_provider_registry_reporting<T>(
    store: &AiConfigStore,
    snapshot: &mut ProviderRegistry,
    change: impl FnOnce(&mut ProviderRegistry) -> Result<T>,
) -> Result<(T, nemo_ai::CredentialCleanup)> {
    let ((saved, value), cleanup) = store.update(|config| {
        let value = change(&mut config.providers)?;
        Ok::<_, anyhow::Error>((config.providers.clone(), value))
    })?;
    *snapshot = saved;
    Ok((value, cleanup))
}

mod connections;
mod credentials;
mod doctor;
mod limits;
mod models;
mod profile;
mod refresh;
mod runtime;
mod summary;

pub(crate) use connections::*;
pub(crate) use credentials::*;
pub(crate) use doctor::provider_doctor_checks;
pub(crate) use limits::*;
pub(crate) use models::*;
pub(crate) use profile::*;
pub(crate) use refresh::*;
pub(crate) use runtime::*;
pub(crate) use summary::*;

#[cfg(test)]
mod tests {
    use super::*;

    fn report(reset: Vec<nemo_ai::ModelBoundValue>) -> nemo_ai::TargetChangeReport {
        let target = |model: &str| nemo_ai::ModelTarget {
            kind: ProviderKind::OpenAi,
            base_url: "https://api.openai.com/v1".to_owned(),
            model: model.to_owned(),
        };
        nemo_ai::TargetChangeReport {
            profile: "cloud".to_owned(),
            previous: target("gpt-a"),
            target: target("gpt-b"),
            reset,
        }
    }

    #[test]
    fn a_target_change_names_what_was_reset_and_how_to_read_it_again() {
        let lines = target_change_lines(&[
            report(vec![
                nemo_ai::ModelBoundValue::ContextWindow,
                nemo_ai::ModelBoundValue::Pricing,
            ]),
            report(Vec::new()),
        ]);
        assert_eq!(
            lines,
            [
                "`cloud` vise maintenant gpt-b sur https://api.openai.com/v1 : valeurs de l'ancienne cible remises à zéro (fenêtre de contexte, tarification) ; `nemo config providers refresh --profile cloud --no-probe` relit ce que publie le fournisseur."
            ]
        );
    }
}
