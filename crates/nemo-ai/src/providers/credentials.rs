//! Résolution et gestion sécurisée des identifiants de fournisseurs.

use std::env;

use serde::Serialize;

use super::{ProviderConfigError, ProviderConnection, ProviderProfile, profile::valid_provider_id};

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

/// Résout les identifiants depuis le coffre système, puis depuis l'environnement.
#[derive(Debug, Clone, Copy, Default)]
pub struct KeyringCredentialResolver;

impl CredentialResolver for KeyringCredentialResolver {
    fn resolve(&self, profile: &ProviderProfile) -> Result<Option<String>, ProviderConfigError> {
        let keyring_result = read_keyring_account(&profile_keyring_account(profile)?);
        match keyring_result {
            Ok(Some(value)) if !value.trim().is_empty() => Ok(Some(value)),
            keyring_result => {
                let environment = optional_environment_credential(profile)?;
                resolve_credential_sources(profile, keyring_result, environment)
            }
        }
    }
}

/// Entrée de trousseau d'un profil : celle de sa connexion, sinon la sienne.
pub(super) fn profile_keyring_account(
    profile: &ProviderProfile,
) -> Result<String, ProviderConfigError> {
    match profile.connection.as_deref() {
        Some(connection) => connection_account(connection),
        None => provider_account(&profile.id),
    }
}

fn provider_account(profile_id: &str) -> Result<String, ProviderConfigError> {
    if !valid_provider_id(profile_id) {
        return Err(ProviderConfigError::Invalid("id fournisseur invalide".to_owned()));
    }
    Ok(format!("provider:{profile_id}"))
}

fn connection_account(connection_id: &str) -> Result<String, ProviderConfigError> {
    if !valid_provider_id(connection_id) {
        return Err(ProviderConfigError::Invalid("id de connexion invalide".to_owned()));
    }
    Ok(format!("connection:{connection_id}"))
}

fn read_keyring_account(account: &str) -> Result<Option<String>, String> {
    let entry = keyring_entry(account).map_err(|error| error.to_string())?;
    match entry.get_password() {
        Ok(value) if !value.trim().is_empty() => Ok(Some(value)),
        Ok(_) | Err(keyring::Error::NoEntry) => Ok(None),
        Err(error) => Err(error.to_string()),
    }
}

pub(super) fn credential_inspection_from_sources(
    keyring: Result<Option<String>, String>,
    environment_available: bool,
    environment_variable: Option<String>,
) -> ProviderCredentialInspection {
    match keyring {
        Ok(Some(value)) if !value.trim().is_empty() => ProviderCredentialInspection {
            connection: None,
            source: CredentialSource::SystemKeyring,
            keyring: CredentialKeyringStatus::Present,
            environment_variable,
            keyring_error: None,
        },
        Ok(_) => ProviderCredentialInspection {
            connection: None,
            source: if environment_available {
                CredentialSource::Environment
            } else {
                CredentialSource::None
            },
            keyring: CredentialKeyringStatus::Missing,
            environment_variable,
            keyring_error: None,
        },
        Err(error) => ProviderCredentialInspection {
            connection: None,
            source: if environment_available {
                CredentialSource::Environment
            } else {
                CredentialSource::None
            },
            keyring: CredentialKeyringStatus::Unavailable,
            environment_variable,
            keyring_error: Some(error),
        },
    }
}

/// Inspecte les sources d'identifiants sans retourner ni sérialiser la clé API.
#[must_use]
pub fn inspect_provider_credential(profile: &ProviderProfile) -> ProviderCredentialInspection {
    let keyring = profile_keyring_account(profile)
        .map_err(|error| error.to_string())
        .and_then(|account| read_keyring_account(&account));
    let mut inspection = inspect_sources(keyring, profile.credential_env.clone());
    inspection.connection = profile.connection.clone();
    inspection
}

/// Inspecte la clé d'une connexion partagée sans retourner ni sérialiser la valeur.
#[must_use]
pub fn inspect_connection_credential(
    connection: &ProviderConnection,
) -> ProviderCredentialInspection {
    let keyring = connection_account(&connection.id)
        .map_err(|error| error.to_string())
        .and_then(|account| read_keyring_account(&account));
    let mut inspection = inspect_sources(keyring, connection.credential_env.clone());
    inspection.connection = Some(connection.id.clone());
    inspection
}

fn inspect_sources(
    keyring: Result<Option<String>, String>,
    environment_variable: Option<String>,
) -> ProviderCredentialInspection {
    let environment_available = environment_variable
        .as_deref()
        .is_some_and(|name| env::var(name).is_ok_and(|value| !value.trim().is_empty()));
    credential_inspection_from_sources(keyring, environment_available, environment_variable)
}

/// Résout la clé d'une connexion : trousseau, puis variable d'environnement.
///
/// Sert aux appels qui précèdent tout profil (liste des modèles d'un compte).
pub fn resolve_connection_credential(
    connection: &ProviderConnection,
) -> Result<Option<String>, ProviderConfigError> {
    let keyring = read_keyring_account(&connection_account(&connection.id)?);
    if let Ok(Some(value)) = &keyring {
        if !value.trim().is_empty() {
            return Ok(Some(value.clone()));
        }
    }
    let environment = match connection.credential_env.as_deref() {
        Some(variable) => match env::var(variable) {
            Ok(value) if !value.trim().is_empty() => Some(value),
            Ok(_) | Err(env::VarError::NotPresent) => None,
            Err(env::VarError::NotUnicode(_)) => {
                return Err(ProviderConfigError::Invalid(format!(
                    "la variable d'identifiant `{variable}` n'est pas une chaîne UTF-8"
                )));
            }
        },
        None => None,
    };
    match (keyring, environment) {
        (_, Some(value)) => Ok(Some(value)),
        (Ok(_), None) => Ok(None),
        (Err(error), None) if connection.kind.requires_api_credential() => {
            Err(ProviderConfigError::CredentialStore(error))
        }
        (Err(_), None) => Ok(None),
    }
}

/// Enregistre puis relit l'identifiant propre d'un profil.
pub fn store_provider_credential(
    profile_id: &str,
    credential: &str,
) -> Result<(), ProviderConfigError> {
    store_account_credential(&provider_account(profile_id)?, credential)
}

/// Enregistre puis relit la clé d'une connexion partagée.
pub fn store_connection_credential(
    connection_id: &str,
    credential: &str,
) -> Result<(), ProviderConfigError> {
    store_account_credential(&connection_account(connection_id)?, credential)
}

/// Recopie la clé propre d'un profil dans une connexion, sans l'afficher.
/// Retourne `false` si le profil n'a aucune clé propre dans le trousseau.
pub fn copy_provider_credential_to_connection(
    profile_id: &str,
    connection_id: &str,
) -> Result<bool, ProviderConfigError> {
    copy_account_credential(&provider_account(profile_id)?, &connection_account(connection_id)?)
}

/// Recopie la clé d'une connexion dans l'entrée propre d'un profil, sans l'afficher.
/// Retourne `false` si la connexion n'a aucune clé dans le trousseau.
pub fn copy_connection_credential_to_provider(
    connection_id: &str,
    profile_id: &str,
) -> Result<bool, ProviderConfigError> {
    copy_account_credential(&connection_account(connection_id)?, &provider_account(profile_id)?)
}

/// Indique si un profil possède une clé propre dans le trousseau.
pub fn provider_has_own_credential(profile_id: &str) -> Result<bool, ProviderConfigError> {
    read_keyring_account(&provider_account(profile_id)?)
        .map(|value| value.is_some())
        .map_err(ProviderConfigError::CredentialStore)
}

fn copy_account_credential(source: &str, target: &str) -> Result<bool, ProviderConfigError> {
    match read_keyring_account(source).map_err(ProviderConfigError::CredentialStore)? {
        Some(value) => store_account_credential(target, &value).map(|()| true),
        None => Ok(false),
    }
}

/// Enregistre puis relit l'identifiant pour vérifier que le backend l'a réellement conservé.
fn store_account_credential(account: &str, credential: &str) -> Result<(), ProviderConfigError> {
    // Les espaces de bord viennent d'un copier-coller ; les mêmes règles que
    // l'adaptateur HTTP évitent d'enregistrer un secret refusé à chaque appel.
    let credential = credential.trim();
    if credential.is_empty() {
        return Err(ProviderConfigError::Invalid("l'identifiant ne peut pas être vide".to_owned()));
    }
    if credential.len() > 8_192 || credential.chars().any(char::is_control) {
        return Err(ProviderConfigError::Invalid(
            "l'identifiant est trop long ou contient des caractères de contrôle".to_owned(),
        ));
    }
    let entry = keyring_entry(account)?;
    entry
        .set_password(credential)
        .map_err(|error| ProviderConfigError::CredentialStore(error.to_string()))?;
    let stored = entry.get_password().map_err(|error| {
        ProviderConfigError::CredentialStore(format!(
            "écriture effectuée mais relecture impossible : {error}"
        ))
    })?;
    if stored != credential {
        return Err(ProviderConfigError::CredentialStore(
            "la relecture après enregistrement ne correspond pas à la valeur saisie".to_owned(),
        ));
    }
    Ok(())
}

/// Supprime l'identifiant propre d'un profil. Retourne `false` si aucun identifiant
/// n'existait. La clé d'une connexion partagée n'est jamais touchée ici.
pub fn delete_provider_credential(profile_id: &str) -> Result<bool, ProviderConfigError> {
    delete_account_credential(&provider_account(profile_id)?)
}

/// Supprime la clé d'une connexion partagée. Retourne `false` si elle n'existait pas.
pub fn delete_connection_credential(connection_id: &str) -> Result<bool, ProviderConfigError> {
    delete_account_credential(&connection_account(connection_id)?)
}

fn delete_account_credential(account: &str) -> Result<bool, ProviderConfigError> {
    match keyring_entry(account)?.delete_credential() {
        Ok(()) => Ok(true),
        Err(keyring::Error::NoEntry) => Ok(false),
        Err(error) => Err(ProviderConfigError::CredentialStore(error.to_string())),
    }
}

const KEYRING_SERVICE: &str = "nemo";

fn keyring_entry(account: &str) -> Result<keyring::Entry, ProviderConfigError> {
    keyring::Entry::new(KEYRING_SERVICE, account)
        .map_err(|error| ProviderConfigError::CredentialStore(error.to_string()))
}

fn optional_environment_credential(
    profile: &ProviderProfile,
) -> Result<Option<String>, ProviderConfigError> {
    let Some(variable) = profile.credential_env.as_deref() else {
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

pub(super) fn resolve_credential_sources(
    profile: &ProviderProfile,
    keyring: Result<Option<String>, String>,
    environment: Option<String>,
) -> Result<Option<String>, ProviderConfigError> {
    match keyring {
        Ok(Some(value)) if !value.trim().is_empty() => Ok(Some(value)),
        Ok(_) => match environment {
            Some(value) => Ok(Some(value)),
            None => match profile.credential_env.as_deref() {
                Some(variable) => Err(ProviderConfigError::MissingCredential(variable.to_owned())),
                None if profile.kind.requires_api_credential() => {
                    Err(ProviderConfigError::MissingProviderCredential(profile.id.clone()))
                }
                None => Ok(None),
            },
        },
        Err(error) => match environment {
            Some(value) => Ok(Some(value)),
            None if profile.kind.requires_api_credential() => {
                Err(ProviderConfigError::CredentialStore(error))
            }
            None if profile.credential_env.is_some() => {
                Err(ProviderConfigError::CredentialStore(error))
            }
            None => Ok(None),
        },
    }
}
