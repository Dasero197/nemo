//! Résolution et gestion sécurisée des identifiants de fournisseurs.

use std::env;

use serde::Serialize;

use super::{ProviderConfigError, ProviderProfile, profile::valid_provider_id};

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
        let keyring_result = read_provider_credential_from_keyring(&profile.id);
        match keyring_result {
            Ok(Some(value)) if !value.trim().is_empty() => Ok(Some(value)),
            keyring_result => {
                let environment = optional_environment_credential(profile)?;
                resolve_credential_sources(profile, keyring_result, environment)
            }
        }
    }
}

fn read_provider_credential_from_keyring(profile_id: &str) -> Result<Option<String>, String> {
    let entry = provider_credential_entry(profile_id).map_err(|error| error.to_string())?;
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
            source: CredentialSource::SystemKeyring,
            keyring: CredentialKeyringStatus::Present,
            environment_variable,
            keyring_error: None,
        },
        Ok(_) => ProviderCredentialInspection {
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
    let environment_variable = profile.credential_env.clone();
    let environment_available = environment_variable
        .as_deref()
        .is_some_and(|name| env::var(name).is_ok_and(|value| !value.trim().is_empty()));
    credential_inspection_from_sources(
        read_provider_credential_from_keyring(&profile.id),
        environment_available,
        environment_variable,
    )
}

/// Enregistre puis relit l'identifiant pour vérifier que le backend l'a réellement conservé.
pub fn store_provider_credential(
    profile_id: &str,
    credential: &str,
) -> Result<(), ProviderConfigError> {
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
    let entry = provider_credential_entry(profile_id)?;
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

/// Supprime l'identifiant d'un profil. Retourne `false` si aucun identifiant n'existait.
pub fn delete_provider_credential(profile_id: &str) -> Result<bool, ProviderConfigError> {
    match provider_credential_entry(profile_id)?.delete_credential() {
        Ok(()) => Ok(true),
        Err(keyring::Error::NoEntry) => Ok(false),
        Err(error) => Err(ProviderConfigError::CredentialStore(error.to_string())),
    }
}

const KEYRING_SERVICE: &str = "nemo";

fn provider_credential_entry(profile_id: &str) -> Result<keyring::Entry, ProviderConfigError> {
    if !valid_provider_id(profile_id) {
        return Err(ProviderConfigError::Invalid("id fournisseur invalide".to_owned()));
    }
    keyring::Entry::new(KEYRING_SERVICE, &format!("provider:{profile_id}"))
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
