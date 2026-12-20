//! Coffre des clés d'API : le trousseau du système en production, une mémoire
//! dans les tests.
//!
//! Toute lecture ou écriture d'une clé passe par [`SecretStore`] : les règles
//! des identifiants (relecture après écriture, copie entre profil et connexion)
//! se testent ainsi sans toucher le trousseau réel. Aucune variable
//! d'environnement ne choisit le coffre : rien ne peut détourner une clé hors
//! du trousseau du binaire livré.

use std::fmt;

use serde::Serialize;

/// Pourquoi le coffre n'a pas servi.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SecretStoreFailure {
    /// Aucun coffre ne répond (pas de service de secrets, session sans D-Bus…).
    Unavailable,
    /// Le coffre répond mais refuse l'accès (verrouillé, permission refusée).
    Locked,
    /// Plusieurs entrées correspondent au même compte.
    Ambiguous,
    /// L'entrée existe mais son contenu est illisible.
    Corrupt,
    /// Le coffre refuse le nom du compte ou la valeur.
    Invalid,
    Other,
}

impl SecretStoreFailure {
    /// Le coffre ne sert pas du tout : une variable d'environnement est alors la
    /// seule façon de fournir la clé.
    #[must_use]
    pub const fn is_unreachable(self) -> bool {
        matches!(self, Self::Unavailable | Self::Locked)
    }
}

/// Échec du coffre, sans jamais contenir le secret. Le message est en français
/// et la cause technique, nettoyée, est citée entre parenthèses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SecretStoreError {
    failure: SecretStoreFailure,
    message: String,
}

impl SecretStoreError {
    #[must_use]
    pub fn new(failure: SecretStoreFailure, message: impl Into<String>) -> Self {
        Self { failure, message: message.into() }
    }

    #[must_use]
    pub const fn failure(&self) -> SecretStoreFailure {
        self.failure
    }
}

impl fmt::Display for SecretStoreError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for SecretStoreError {}

/// Les secrets de Nemo, rangés par compte (`provider:<id>`, `connection:<id>`).
pub trait SecretStore: Send + Sync {
    /// Le secret du compte, `None` s'il n'en a pas.
    fn get(&self, account: &str) -> Result<Option<String>, SecretStoreError>;
    /// Remplace le secret du compte.
    fn set(&self, account: &str, secret: &str) -> Result<(), SecretStoreError>;
    /// Retire le secret du compte ; `false` s'il n'en avait pas.
    fn delete(&self, account: &str) -> Result<bool, SecretStoreError>;
    /// Comptes de Nemo présents dans le coffre, s'il sait les énumérer ; `None`
    /// sinon. Ils peuvent venir d'une version sans registre des liaisons.
    fn list_accounts(&self) -> Result<Option<Vec<String>>, SecretStoreError> {
        Ok(None)
    }
}

const KEYRING_SERVICE: &str = "nemo";

/// Le trousseau du système (Secret Service, trousseau macOS, gestionnaire
/// d'identifiants Windows).
#[derive(Debug, Clone, Copy, Default)]
pub struct KeyringSecretStore;

impl KeyringSecretStore {
    fn entry(account: &str) -> Result<keyring::Entry, SecretStoreError> {
        keyring::Entry::new(KEYRING_SERVICE, account)
            .map_err(|error| keyring_failure(account, &error))
    }
}

impl SecretStore for KeyringSecretStore {
    fn get(&self, account: &str) -> Result<Option<String>, SecretStoreError> {
        match Self::entry(account)?.get_password() {
            Ok(value) => Ok(Some(value)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(error) => Err(keyring_failure(account, &error)),
        }
    }

    fn set(&self, account: &str, secret: &str) -> Result<(), SecretStoreError> {
        Self::entry(account)?.set_password(secret).map_err(|error| keyring_failure(account, &error))
    }

    fn delete(&self, account: &str) -> Result<bool, SecretStoreError> {
        match Self::entry(account)?.delete_credential() {
            Ok(()) => Ok(true),
            Err(keyring::Error::NoEntry) => Ok(false),
            Err(error) => Err(keyring_failure(account, &error)),
        }
    }

    /// Secret Service et trousseau macOS cherchent par service. Le gestionnaire
    /// d'identifiants Windows ne cherche que par motif de nom, dont le format
    /// n'est pas vérifié ici : il n'énumère rien.
    #[cfg(not(target_os = "windows"))]
    fn list_accounts(&self) -> Result<Option<Vec<String>>, SecretStoreError> {
        const ALL: &str = "*";
        if let Err(error) = keyring::Entry::store_status() {
            return Err(keyring_failure(ALL, error));
        }
        let spec = std::collections::HashMap::from([("service", KEYRING_SERVICE)]);
        let entries =
            keyring_core::Entry::search(&spec).map_err(|error| keyring_failure(ALL, &error))?;
        let mut accounts: Vec<String> = entries
            .iter()
            .filter_map(keyring_core::Entry::get_specifiers)
            .filter(|(service, _)| service == KEYRING_SERVICE)
            .map(|(_, account)| account)
            .collect();
        accounts.sort();
        accounts.dedup();
        Ok(Some(accounts))
    }
}

/// Traduit une erreur du trousseau. `NoDefaultStore` ne dit que « pas de
/// coffre » : la vraie cause est l'échec de l'initialisation, que
/// `store_status` garde.
fn keyring_failure(account: &str, error: &keyring::Error) -> SecretStoreError {
    if matches!(error, keyring::Error::NoDefaultStore)
        && let Err(status) = keyring::Entry::store_status()
        && !matches!(status, keyring::Error::NoDefaultStore)
    {
        return keyring_failure(account, status);
    }
    use keyring::Error as E;
    let failure = match error {
        E::PlatformFailure(_) | E::NoDefaultStore => SecretStoreFailure::Unavailable,
        E::NoStorageAccess(_) => SecretStoreFailure::Locked,
        E::Ambiguous(_) => SecretStoreFailure::Ambiguous,
        E::BadEncoding(_) | E::BadDataFormat(..) | E::BadStoreFormat(_) => {
            SecretStoreFailure::Corrupt
        }
        E::Invalid(..) | E::TooLong(..) => SecretStoreFailure::Invalid,
        _ => SecretStoreFailure::Other,
    };
    let cause = match error {
        // La liste des entrées en double n'apprend rien et peut être longue.
        E::Ambiguous(items) => format!("{} entrées", items.len()),
        // L'erreur de la plateforme, sans l'en-tête anglais de keyring.
        E::PlatformFailure(platform) | E::NoStorageAccess(platform) => {
            clean_cause(&platform.to_string())
        }
        other => clean_cause(&other.to_string()),
    };
    SecretStoreError::new(failure, failure_message(failure, account, &cause))
}

/// Cause technique affichable : secrets masqués, sans caractère de contrôle,
/// 300 caractères au plus.
fn clean_cause(cause: &str) -> String {
    let redacted = nemo_redact::redact_secrets(cause);
    let mut cleaned: String = redacted
        .chars()
        .map(|character| if character.is_control() { ' ' } else { character })
        .take(300)
        .collect();
    if redacted.chars().count() > 300 {
        cleaned.push('…');
    }
    cleaned.trim().to_owned()
}

fn failure_message(failure: SecretStoreFailure, account: &str, cause: &str) -> String {
    match failure {
        SecretStoreFailure::Unavailable => unavailable_message(cause),
        SecretStoreFailure::Locked => {
            format!(
                "trousseau verrouillé ou accès refusé ({cause}) : déverrouille-le, puis relance"
            )
        }
        SecretStoreFailure::Ambiguous => format!(
            "plusieurs entrées `{KEYRING_SERVICE}`/`{account}` dans le trousseau ({cause}) : supprime les doublons (Seahorse, Trousseaux d'accès, Gestionnaire d'identifiants)"
        ),
        SecretStoreFailure::Corrupt => format!(
            "l'entrée `{account}` du trousseau est illisible ({cause}) : enregistre la clé de nouveau"
        ),
        SecretStoreFailure::Invalid => {
            format!("le trousseau refuse l'entrée `{account}` ({cause})")
        }
        SecretStoreFailure::Other => format!("erreur du trousseau ({cause})"),
    }
}

#[cfg(target_os = "macos")]
fn unavailable_message(cause: &str) -> String {
    format!("trousseau macOS inaccessible ({cause})")
}

#[cfg(target_os = "windows")]
fn unavailable_message(cause: &str) -> String {
    format!("Gestionnaire d'identifiants Windows inaccessible ({cause})")
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn unavailable_message(cause: &str) -> String {
    format!(
        "trousseau système inaccessible : aucun service de secrets (GNOME Keyring, KWallet) ne répond sur la session D-Bus ({cause}) ; c'est courant en SSH, sous WSL, dans un conteneur ou sur un serveur"
    )
}

/// Coffre en mémoire pour les tests. Un compte peut être déclaré en panne :
/// toute opération sur lui échoue, comme un trousseau absent ou verrouillé.
#[cfg(any(test, feature = "test-support"))]
#[derive(Debug, Default)]
pub struct MemorySecretStore {
    secrets: std::sync::Mutex<std::collections::BTreeMap<String, String>>,
    failing: std::sync::Mutex<std::collections::BTreeMap<String, SecretStoreFailure>>,
}

#[cfg(any(test, feature = "test-support"))]
impl MemorySecretStore {
    /// Fait échouer toute opération sur `account`, comme sans service de secrets.
    pub fn fail_on(&self, account: &str) {
        self.fail_on_with(account, SecretStoreFailure::Unavailable);
    }

    /// Fait échouer toute opération sur `account` avec `failure`.
    pub fn fail_on_with(&self, account: &str, failure: SecretStoreFailure) {
        lock(&self.failing).insert(account.to_owned(), failure);
    }

    /// Remet `account` en service après [`fail_on`](Self::fail_on).
    pub fn heal(&self, account: &str) {
        lock(&self.failing).remove(account);
    }

    /// Le secret enregistré, pour les vérifications des tests.
    #[must_use]
    pub fn secret(&self, account: &str) -> Option<String> {
        lock(&self.secrets).get(account).cloned()
    }

    /// Les comptes qui ont un secret.
    #[must_use]
    pub fn accounts(&self) -> Vec<String> {
        lock(&self.secrets).keys().cloned().collect()
    }

    fn check(&self, account: &str) -> Result<(), SecretStoreError> {
        if let Some(failure) = lock(&self.failing).get(account) {
            return Err(SecretStoreError::new(
                *failure,
                format!("coffre de test en panne pour `{account}`"),
            ));
        }
        Ok(())
    }
}

#[cfg(any(test, feature = "test-support"))]
fn lock<T>(mutex: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[cfg(any(test, feature = "test-support"))]
impl SecretStore for MemorySecretStore {
    fn get(&self, account: &str) -> Result<Option<String>, SecretStoreError> {
        self.check(account)?;
        Ok(self.secret(account))
    }

    fn set(&self, account: &str, secret: &str) -> Result<(), SecretStoreError> {
        self.check(account)?;
        lock(&self.secrets).insert(account.to_owned(), secret.to_owned());
        Ok(())
    }

    fn delete(&self, account: &str) -> Result<bool, SecretStoreError> {
        self.check(account)?;
        Ok(lock(&self.secrets).remove(account).is_some())
    }

    fn list_accounts(&self) -> Result<Option<Vec<String>>, SecretStoreError> {
        Ok(Some(self.accounts()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn platform(cause: &str) -> keyring::Error {
        keyring::Error::PlatformFailure(cause.to_owned().into())
    }

    #[test]
    fn keyring_errors_become_typed_french_failures() {
        let cases = [
            (platform("bus fermé"), SecretStoreFailure::Unavailable, "bus fermé"),
            (
                keyring::Error::NoStorageAccess("accès refusé".to_owned().into()),
                SecretStoreFailure::Locked,
                "déverrouille-le",
            ),
            (keyring::Error::Ambiguous(Vec::new()), SecretStoreFailure::Ambiguous, "`provider:x`"),
            (keyring::Error::BadEncoding(vec![0xff]), SecretStoreFailure::Corrupt, "illisible"),
            (
                keyring::Error::Invalid("user".to_owned(), "trop long".to_owned()),
                SecretStoreFailure::Invalid,
                "refuse l'entrée",
            ),
            (
                keyring::Error::NotSupportedByStore("search".to_owned()),
                SecretStoreFailure::Other,
                "erreur du trousseau",
            ),
        ];
        for (error, failure, excerpt) in cases {
            let translated = keyring_failure("provider:x", &error);
            assert_eq!(translated.failure(), failure, "{error}");
            assert!(translated.to_string().contains(excerpt), "{translated}");
        }
        assert!(SecretStoreFailure::Unavailable.is_unreachable());
        assert!(SecretStoreFailure::Locked.is_unreachable());
        assert!(!SecretStoreFailure::Corrupt.is_unreachable());
    }

    #[test]
    fn the_cause_is_masked_bounded_and_on_one_line() {
        let translated = keyring_failure(
            "provider:x",
            &platform("échec api_key=sk-secret-1234567890\n\u{1b}[31m"),
        );
        let message = translated.to_string();
        assert!(!message.contains("sk-secret-1234567890"), "{message}");
        assert!(!message.chars().any(char::is_control), "{message}");

        let long = keyring_failure("provider:x", &platform(&"x".repeat(1_000))).to_string();
        assert!(long.contains(&format!("{}…", "x".repeat(300))), "{long}");
        assert!(!long.contains(&"x".repeat(301)));
    }
}
