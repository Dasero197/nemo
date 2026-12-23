use super::*;
use nemo_fs::ReadablePath;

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

/// Cache aux outils lancés par Nemo chaque variable d'identifiant que le
/// registre désigne, même si aucun appel IA ne l'a encore lue.
pub(crate) fn register_credential_variables(registry: &ProviderRegistry) {
    for variable in registry.credential_variable_names() {
        nemo_shutdown::process::register_secret_env(&variable);
    }
}

/// Lit la configuration IA de l'utilisateur et en déclare les variables
/// d'identifiant. Une configuration illisible n'arrête rien ici : la commande
/// qui en a besoin la relit et dit pourquoi.
pub(crate) fn register_user_credential_variables() {
    if let Ok(store) = provider_config_store()
        && let Ok(config) = store.load()
    {
        register_credential_variables(&config.providers);
    }
}

pub(crate) fn load_provider_registry(store: &AiConfigStore) -> Result<ProviderRegistry> {
    let registry =
        store.load().context("lecture de la configuration des fournisseurs IA")?.providers;
    register_credential_variables(&registry);
    Ok(registry)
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
                "`{}` vise maintenant {} sur {} : valeurs de l'ancienne cible remises à zéro ({}) ; `{}` relit ce que publie le fournisseur{}.",
                report.profile,
                report.target.model,
                report.target.base_url,
                reset.join(", "),
                crate::cli::hints::provider_refresh(&report.profile),
                if report.reset.contains(&nemo_ai::ModelBoundValue::Pricing) {
                    format!(
                        ", mais pas le tarif, que `{}` redéclare",
                        crate::cli::hints::provider_set_pricing_choose(&report.profile)
                    )
                } else {
                    String::new()
                }
            )
        })
        .collect()
}

/// Variable de clé et autorisation HTTP d'une cible (profil ou connexion).
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub(crate) struct Transport {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) credential_env: Option<String>,
    pub(crate) allow_insecure_http: bool,
}

impl Transport {
    pub(crate) fn of_profile(profile: &ProviderProfile) -> Self {
        Self {
            credential_env: profile.credential_env.clone(),
            allow_insecure_http: profile.allow_insecure_http,
        }
    }

    pub(crate) const fn is_empty(&self) -> bool {
        self.credential_env.is_none() && !self.allow_insecure_http
    }
}

/// Ce qu'une commande dit de la variable de clé et de l'autorisation HTTP.
///
/// Une option omise garde la valeur actuelle tant que le type et l'adresse
/// effective ne changent pas. Une variable ou une confiance accordée à un
/// service ne suit jamais vers une autre adresse : il faut la redonner.
#[derive(Debug, Clone, Default)]
pub(crate) struct TransportOptions {
    pub(crate) api_key_env: Option<String>,
    pub(crate) no_api_key_env: bool,
    pub(crate) allow_insecure_http: bool,
    pub(crate) https_only: bool,
}

impl TransportOptions {
    pub(crate) const fn given(&self) -> bool {
        self.api_key_env.is_some()
            || self.no_api_key_env
            || self.allow_insecure_http
            || self.https_only
    }

    /// Réglages de `target`, et ceux de l'ancienne cible laissés derrière
    /// faute d'avoir été redonnés.
    pub(crate) fn resolve(
        &self,
        previous: Option<(&nemo_ai::KeyTarget, &Transport)>,
        target: &nemo_ai::KeyTarget,
    ) -> (Transport, Transport) {
        let kept = previous.filter(|(previous, _)| *previous == target).map(|(_, kept)| kept);
        let credential_env = if self.no_api_key_env {
            None
        } else {
            self.api_key_env.clone().or_else(|| kept.and_then(|kept| kept.credential_env.clone()))
        };
        let allow_insecure_http = !self.https_only
            && (self.allow_insecure_http || kept.is_some_and(|kept| kept.allow_insecure_http));
        let dropped = match previous {
            Some((previous_target, previous)) if previous_target != target => Transport {
                credential_env: previous
                    .credential_env
                    .clone()
                    .filter(|_| self.api_key_env.is_none() && !self.no_api_key_env),
                allow_insecure_http: previous.allow_insecure_http
                    && !self.allow_insecure_http
                    && !self.https_only,
            },
            _ => Transport::default(),
        };
        (Transport { credential_env, allow_insecure_http }, dropped)
    }
}

/// Annonce, sur stderr, ce que `subject` (« Le profil `x` », « La connexion
/// `x` ») n'emporte pas vers `target`.
pub(crate) fn report_dropped_transport(subject: &str, target: &str, dropped: &Transport) {
    for line in dropped_transport_lines(subject, target, dropped) {
        crate::nemo_eprintln!("{line}");
    }
}

pub(crate) fn dropped_transport_lines(
    subject: &str,
    target: &str,
    dropped: &Transport,
) -> Vec<String> {
    let mut lines = Vec::new();
    if let Some(variable) = &dropped.credential_env {
        lines.push(format!(
            "{subject} vise maintenant {target} : la variable `{variable}`, nommée pour l'ancienne adresse, n'est plus lue ; redonne `--api-key-env {variable}` si elle vaut aussi pour la nouvelle."
        ));
    }
    if dropped.allow_insecure_http {
        lines.push(format!(
            "{subject} vise maintenant {target} : l'autorisation HTTP non chiffré accordée à l'ancienne adresse ne la suit pas."
        ));
    }
    lines
}

/// Ce que `profile_id` perd de son transport propre en prenant celui de la
/// connexion `connection_id` : sa variable de clé et son autorisation HTTP.
pub(crate) fn attach_dropped_lines(
    profile_id: &str,
    connection_id: &str,
    before: &Transport,
    after: &Transport,
) -> Vec<String> {
    let mut lines = Vec::new();
    if let Some(variable) = before
        .credential_env
        .as_ref()
        .filter(|variable| after.credential_env.as_ref() != Some(variable))
    {
        lines.push(format!(
            "Le profil `{profile_id}` suit maintenant la connexion `{connection_id}` : sa variable `{variable}` n'est plus lue, la connexion ne la nomme pas ; ajoute `--api-key-env {variable}` à la connexion avec `nemo config providers connections add`."
        ));
    }
    if before.allow_insecure_http && !after.allow_insecure_http {
        lines.push(format!(
            "Le profil `{profile_id}` suit maintenant la connexion `{connection_id}` : l'autorisation HTTP non chiffré du profil ne la suit pas, la connexion ne l'accorde pas ; ajoute `--allow-insecure-http` à la connexion avec `nemo config providers connections add`."
        ));
    }
    lines
}

/// [`update_provider_registry`] qui rend le sort des clés sans l'annoncer. La
/// copie prise avant un retrait est annoncée ici, pour toutes les commandes.
pub(crate) fn update_provider_registry_reporting<T>(
    store: &AiConfigStore,
    snapshot: &mut ProviderRegistry,
    change: impl FnOnce(&mut ProviderRegistry) -> Result<T>,
) -> Result<(T, nemo_ai::CredentialCleanup)> {
    let ((saved, value), report) = store.update(|config| {
        let value = change(&mut config.providers)?;
        Ok::<_, anyhow::Error>((config.providers.clone(), value))
    })?;
    register_credential_variables(&saved);
    *snapshot = saved;
    for line in backup_lines(report.backup.as_ref()) {
        crate::nemo_eprintln!("{line}");
    }
    if let Some(error) = &report.bindings_error {
        crate::nemo_eprintln!(
            "La modification est enregistrée, mais le registre des clés n'a pas pu être mis à jour : {error}. `{}` dit quelles clés restent à retirer.",
            crate::cli::hints::doctor()
        );
    }
    Ok((value, report.credentials))
}

/// Où se trouve la copie du registre prise avant un retrait.
fn backup_lines(backup: Option<&nemo_ai::RegistryBackup>) -> Vec<String> {
    let Some(backup) = backup else {
        return Vec::new();
    };
    let mut lines = vec![format!("Copie du registre avant retrait : {}", backup.path.readable())];
    if let Some(error) = &backup.prune_error {
        lines.push(format!(
            "Les copies les plus anciennes du registre n'ont pas pu être supprimées : {error}"
        ));
    }
    lines
}

mod connections;
mod credentials;
mod doctor;
mod limits;
mod models;
mod pricing;
mod profile;
mod refresh;
mod runtime;
mod summary;
mod transcription;

pub(crate) use connections::*;
pub(crate) use credentials::*;
pub(crate) use doctor::provider_doctor_checks;
pub(crate) use limits::*;
pub(crate) use models::*;
pub(crate) use pricing::*;
pub(crate) use profile::*;
pub(crate) use refresh::*;
pub(crate) use runtime::*;
pub(crate) use summary::*;
pub(crate) use transcription::TranscriptionKinds;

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
                "`cloud` vise maintenant gpt-b sur https://api.openai.com/v1 : valeurs de l'ancienne cible remises à zéro (fenêtre de contexte, tarification) ; `nemo config providers refresh --profile cloud --no-probe` relit ce que publie le fournisseur, mais pas le tarif, que `nemo config providers set-pricing cloud --currency <devise> --input-per-million <prix> --output-per-million <prix>` redéclare."
            ]
        );
    }

    #[test]
    fn a_target_change_without_pricing_does_not_mention_set_pricing() {
        let lines = target_change_lines(&[report(vec![nemo_ai::ModelBoundValue::ContextWindow])]);
        assert!(lines.iter().all(|line| !line.contains("set-pricing")), "{lines:?}");
    }

    fn key_target(base_url: &str) -> nemo_ai::KeyTarget {
        nemo_ai::KeyTarget { kind: ProviderKind::OpenAiCompatible, base_url: base_url.to_owned() }
    }

    fn trusted() -> Transport {
        Transport { credential_env: Some("OLD_KEY".to_owned()), allow_insecure_http: true }
    }

    #[test]
    fn omitted_transport_options_keep_the_values_of_an_unchanged_target() {
        let here = key_target("http://llm.home.arpa/v1");
        let (resolved, dropped) =
            TransportOptions::default().resolve(Some((&here, &trusted())), &here);
        assert_eq!(resolved, trusted());
        assert!(dropped.is_empty());
    }

    #[test]
    fn a_new_address_leaves_the_key_variable_and_http_trust_behind() {
        let before = key_target("http://llm.home.arpa/v1");
        let after = key_target("https://other.example/v1");
        let (resolved, dropped) =
            TransportOptions::default().resolve(Some((&before, &trusted())), &after);
        assert_eq!(resolved, Transport::default());
        assert_eq!(dropped, trusted());

        // Redonnées, elles valent pour la nouvelle adresse et rien n'est annoncé.
        let options = TransportOptions {
            api_key_env: Some("OLD_KEY".to_owned()),
            allow_insecure_http: true,
            ..TransportOptions::default()
        };
        let (resolved, dropped) = options.resolve(Some((&before, &trusted())), &after);
        assert_eq!(resolved, trusted());
        assert!(dropped.is_empty());

        // Retirées explicitement, elles ne sont pas non plus annoncées.
        let options = TransportOptions {
            no_api_key_env: true,
            https_only: true,
            ..TransportOptions::default()
        };
        let (resolved, dropped) = options.resolve(Some((&before, &trusted())), &after);
        assert_eq!(resolved, Transport::default());
        assert!(dropped.is_empty());
    }

    #[test]
    fn attaching_announces_the_variable_and_http_trust_the_profile_loses() {
        let own = trusted();
        let bare = Transport::default();
        let lines = attach_dropped_lines("g", "google", &own, &bare);
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert!(lines[0].contains("sa variable `"), "{lines:?}");
        assert!(lines[1].contains("--allow-insecure-http"), "{lines:?}");
        // Rien n'est perdu quand la connexion porte la même variable et la même confiance.
        assert!(attach_dropped_lines("g", "google", &own, &own).is_empty());
        assert!(attach_dropped_lines("g", "google", &bare, &own).is_empty());
    }

    #[test]
    fn https_only_and_no_api_key_env_clear_an_unchanged_target() {
        let here = key_target("https://llm.example/v1");
        let options = TransportOptions {
            no_api_key_env: true,
            https_only: true,
            ..TransportOptions::default()
        };
        assert!(options.given());
        let (resolved, dropped) = options.resolve(Some((&here, &trusted())), &here);
        assert_eq!(resolved, Transport::default());
        assert!(dropped.is_empty());
    }

    #[test]
    fn dropped_transport_names_the_variable_to_give_again() {
        let lines =
            dropped_transport_lines("Le profil `cloud`", "https://other.example/v1", &trusted());
        assert_eq!(
            lines,
            [
                "Le profil `cloud` vise maintenant https://other.example/v1 : la variable `OLD_KEY`, nommée pour l'ancienne adresse, n'est plus lue ; redonne `--api-key-env OLD_KEY` si elle vaut aussi pour la nouvelle.",
                "Le profil `cloud` vise maintenant https://other.example/v1 : l'autorisation HTTP non chiffré accordée à l'ancienne adresse ne la suit pas.",
            ]
        );
        assert!(
            dropped_transport_lines("Le profil `cloud`", "x", &Transport::default()).is_empty()
        );
    }
}

#[cfg(test)]
mod credential_variable_tests {
    use super::*;

    #[test]
    fn loading_the_registry_hides_its_custom_credential_variable_from_child_processes() -> Result<()>
    {
        let directory = tempfile::tempdir()?;
        let store = provider_config_store_in(directory.path());
        let mut registry = ProviderRegistry::default();
        let mut profile = ProviderProfile::new(
            "custom".to_owned(),
            nemo_ai::ProviderKind::Ollama,
            "qwen-test".to_owned(),
        );
        profile.credential_env = Some("NEMO_TEST_CLI_REGISTERED_TOKEN".to_owned());
        registry.upsert(profile)?;
        store.update(|config| {
            config.providers = registry.clone();
            Ok::<_, anyhow::Error>(())
        })?;
        assert!(!nemo_shutdown::process::is_secret_env_name("NEMO_TEST_CLI_REGISTERED_TOKEN"));

        load_provider_registry(&store)?;

        assert!(nemo_shutdown::process::is_secret_env_name("NEMO_TEST_CLI_REGISTERED_TOKEN"));
        Ok(())
    }
}
