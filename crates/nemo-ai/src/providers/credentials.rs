//! Résolution et gestion sécurisée des identifiants de fournisseurs.

use std::env;

use serde::Serialize;

use super::secret_store::{SecretStore, SecretStoreError, SecretStoreFailure};
use super::{ProviderConfigError, ProviderProfile, profile::valid_provider_id};
use crate::KeyTarget;

pub trait CredentialResolver: Send + Sync {
    fn resolve(&self, profile: &ProviderProfile) -> Result<Option<String>, ProviderConfigError>;
}

/// Origine utilisée pour un identifiant, sans jamais exposer sa valeur.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CredentialSource {
    SystemKeyring,
    Environment,
    None,
}

/// État observé du backend Secret Service / keyring.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CredentialKeyringStatus {
    Present,
    Missing,
    Unavailable,
    /// La clé enregistrée vaut pour une autre cible : elle n'est pas lue.
    BoundElsewhere,
}

/// Diagnostic de disponibilité qui ne contient jamais le secret.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProviderCredentialInspection {
    /// Connexion partagée dont la clé est lue, quand le profil en utilise une.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub connection: Option<String>,
    pub source: CredentialSource,
    pub keyring: CredentialKeyringStatus,
    pub environment_variable: Option<String>,
    pub keyring_error: Option<String>,
    /// Nature de l'échec du trousseau, quand il a échoué.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub keyring_failure: Option<SecretStoreFailure>,
    /// Adresse pour laquelle la clé enregistrée a été saisie, quand ce n'est
    /// pas celle que vise son propriétaire.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bound_url: Option<String>,
}

impl ProviderCredentialInspection {
    #[must_use]
    pub const fn is_available(&self) -> bool {
        !matches!(self.source, CredentialSource::None)
    }
}

/// Résolveur de repli par variable d'environnement (aucune clé en argument CLI ou TOML).
#[derive(Debug, Clone, Copy, Default)]
pub struct EnvironmentCredentialResolver;

impl CredentialResolver for EnvironmentCredentialResolver {
    fn resolve(&self, profile: &ProviderProfile) -> Result<Option<String>, ProviderConfigError> {
        let Some(variable) = profile.credential_env.as_deref() else {
            return Ok(None);
        };
        match env::var(variable) {
            Ok(value) if !value.trim().is_empty() => Ok(Some(value)),
            Ok(_) => Err(ProviderConfigError::MissingCredential(variable.to_owned())),
            Err(env::VarError::NotPresent) => {
                Err(ProviderConfigError::MissingCredential(variable.to_owned()))
            }
            Err(env::VarError::NotUnicode(_)) => Err(ProviderConfigError::Invalid(format!(
                "la variable d'identifiant `{variable}` n'est pas une chaîne UTF-8"
            ))),
        }
    }
}

/// Ce que le trousseau a rendu pour une entrée.
pub(crate) enum KeyringRead {
    Value(String),
    Missing,
    /// Liée à une autre cible : le trousseau n'a pas été lu.
    Refused(KeyTarget),
    Failed(SecretStoreError),
}

impl KeyringRead {
    pub(crate) fn from_store(result: Result<Option<String>, SecretStoreError>) -> Self {
        match result {
            Ok(Some(value)) => Self::Value(value),
            Ok(None) => Self::Missing,
            Err(error) => Self::Failed(error),
        }
    }
}

/// Entrée de trousseau d'un profil : celle de sa connexion, sinon la sienne.
pub(crate) fn profile_keyring_account(
    profile: &ProviderProfile,
) -> Result<String, ProviderConfigError> {
    match profile.connection.as_deref() {
        Some(connection) => connection_account(connection),
        None => provider_account(&profile.id),
    }
}

/// Propriétaire de l'entrée que lit un profil : sa connexion, sinon lui-même.
pub(crate) fn profile_key_owner(profile: &ProviderProfile) -> &str {
    profile.connection.as_deref().unwrap_or(&profile.id)
}

pub(crate) fn provider_account(profile_id: &str) -> Result<String, ProviderConfigError> {
    if !valid_provider_id(profile_id) {
        return Err(ProviderConfigError::Invalid("id fournisseur invalide".to_owned()));
    }
    Ok(crate::config::provider_slot(profile_id))
}

pub(crate) fn connection_account(connection_id: &str) -> Result<String, ProviderConfigError> {
    if !valid_provider_id(connection_id) {
        return Err(ProviderConfigError::Invalid("id de connexion invalide".to_owned()));
    }
    Ok(crate::config::connection_slot(connection_id))
}

pub(crate) fn read_account(
    store: &dyn SecretStore,
    account: &str,
) -> Result<Option<String>, SecretStoreError> {
    match store.get(account) {
        Ok(Some(value)) if !value.trim().is_empty() => Ok(Some(value)),
        Ok(_) => Ok(None),
        Err(error) => Err(error),
    }
}

/// Compte invalide : le coffre n'est même pas interrogé.
pub(crate) fn invalid_account(error: &ProviderConfigError) -> SecretStoreError {
    SecretStoreError::new(SecretStoreFailure::Invalid, error.to_string())
}

/// Diagnostic d'une entrée, sans la valeur de la clé.
pub(crate) fn credential_inspection(
    keyring: KeyringRead,
    environment_variable: Option<String>,
    connection: Option<String>,
) -> ProviderCredentialInspection {
    let environment_available = environment_variable
        .as_deref()
        .is_some_and(|name| env::var(name).is_ok_and(|value| !value.trim().is_empty()));
    let fallback =
        if environment_available { CredentialSource::Environment } else { CredentialSource::None };
    let mut inspection = ProviderCredentialInspection {
        connection,
        source: fallback,
        keyring: CredentialKeyringStatus::Missing,
        environment_variable,
        keyring_error: None,
        keyring_failure: None,
        bound_url: None,
    };
    match keyring {
        KeyringRead::Value(value) if !value.trim().is_empty() => {
            inspection.source = CredentialSource::SystemKeyring;
            inspection.keyring = CredentialKeyringStatus::Present;
        }
        KeyringRead::Value(_) | KeyringRead::Missing => {}
        KeyringRead::Refused(bound) => {
            inspection.keyring = CredentialKeyringStatus::BoundElsewhere;
            inspection.bound_url = Some(bound.base_url);
        }
        KeyringRead::Failed(error) => {
            inspection.keyring = CredentialKeyringStatus::Unavailable;
            inspection.keyring_error = Some(nemo_fs::localize_os_errors(&error.to_string()));
            inspection.keyring_failure = Some(error.failure());
        }
    }
    inspection
}

/// Valeur de la variable d'identifiant `variable`, absente si vide.
pub(crate) fn environment_value(
    variable: Option<&str>,
) -> Result<Option<String>, ProviderConfigError> {
    let Some(variable) = variable else {
        return Ok(None);
    };
    match env::var(variable) {
        Ok(value) if !value.trim().is_empty() => Ok(Some(value)),
        Ok(_) | Err(env::VarError::NotPresent) => Ok(None),
        Err(env::VarError::NotUnicode(_)) => Err(ProviderConfigError::Invalid(format!(
            "la variable d'identifiant `{variable}` n'est pas une chaîne UTF-8"
        ))),
    }
}

/// Clé d'un profil : celle du trousseau, puis sa variable d'environnement. Une
/// clé liée à une autre cible n'est pas lue ; la variable reste un recours.
pub(crate) fn resolve_credential_sources(
    profile: &ProviderProfile,
    keyring: KeyringRead,
    environment: Option<String>,
) -> Result<Option<String>, ProviderConfigError> {
    let needed = profile.kind.requires_api_credential();
    match keyring {
        KeyringRead::Value(value) if !value.trim().is_empty() => Ok(Some(value)),
        KeyringRead::Value(_) | KeyringRead::Missing => match environment {
            Some(value) => Ok(Some(value)),
            None => match profile.credential_env.as_deref() {
                Some(variable) => Err(ProviderConfigError::MissingCredential(variable.to_owned())),
                None if needed => {
                    Err(ProviderConfigError::MissingProviderCredential(profile.id.clone()))
                }
                None => Ok(None),
            },
        },
        KeyringRead::Refused(bound) => match environment {
            Some(value) => Ok(Some(value)),
            None if needed || profile.credential_env.is_some() => {
                Err(ProviderConfigError::CredentialBoundElsewhere {
                    owner: profile_key_owner(profile).to_owned(),
                    bound_url: bound.base_url,
                    live_url: profile.effective_base_url().to_owned(),
                })
            }
            None => Ok(None),
        },
        KeyringRead::Failed(error) => match environment {
            Some(value) => Ok(Some(value)),
            None if needed || profile.credential_env.is_some() => {
                Err(ProviderConfigError::CredentialStore(error))
            }
            None => Ok(None),
        },
    }
}

/// Clé d'une connexion, pour les appels qui précèdent tout profil (liste des
/// modèles d'un compte) : trousseau, puis variable d'environnement.
pub(crate) fn resolve_connection_sources(
    connection: &super::ProviderConnection,
    keyring: KeyringRead,
    environment: Option<String>,
) -> Result<Option<String>, ProviderConfigError> {
    let needed = connection.kind.requires_api_credential();
    match (keyring, environment) {
        (KeyringRead::Value(value), _) if !value.trim().is_empty() => Ok(Some(value)),
        (_, Some(value)) => Ok(Some(value)),
        (KeyringRead::Refused(bound), None) if needed => {
            Err(ProviderConfigError::CredentialBoundElsewhere {
                owner: connection.id.clone(),
                bound_url: bound.base_url,
                live_url: connection.effective_base_url().to_owned(),
            })
        }
        (KeyringRead::Failed(error), None) if needed => {
            Err(ProviderConfigError::CredentialStore(error))
        }
        _ => Ok(None),
    }
}

/// Clé débarrassée des espaces de bord d'un copier-coller, refusée si l'adaptateur
/// HTTP la refuserait à chaque appel.
pub(crate) fn checked_credential(credential: &str) -> Result<&str, ProviderConfigError> {
    let credential = credential.trim();
    if credential.is_empty() {
        return Err(ProviderConfigError::Invalid("l'identifiant ne peut pas être vide".to_owned()));
    }
    if credential.len() > 8_192 || credential.chars().any(char::is_control) {
        return Err(ProviderConfigError::Invalid(
            "l'identifiant est trop long ou contient des caractères de contrôle".to_owned(),
        ));
    }
    Ok(credential)
}

/// Enregistre puis relit l'identifiant pour vérifier que le backend l'a réellement conservé.
pub(crate) fn store_account_credential(
    store: &dyn SecretStore,
    account: &str,
    credential: &str,
) -> Result<(), ProviderConfigError> {
    let credential = checked_credential(credential)?;
    store.set(account, credential).map_err(ProviderConfigError::CredentialStore)?;
    let stored = store.get(account).map_err(|error| {
        ProviderConfigError::CredentialStore(SecretStoreError::new(
            error.failure(),
            format!("clé écrite dans le trousseau mais relecture impossible : {error}"),
        ))
    })?;
    if stored.as_deref() != Some(credential) {
        return Err(ProviderConfigError::CredentialStore(SecretStoreError::new(
            SecretStoreFailure::Other,
            "le trousseau ne rend pas la clé qui vient d'y être écrite",
        )));
    }
    Ok(())
}
