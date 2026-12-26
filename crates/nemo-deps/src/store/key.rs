//! Clé de ressource et validation des noms de version.

use super::*;

/// Clé d'une ressource dans le stockage : segments `[a-z0-9][a-z0-9._-]*`
/// séparés par `/` (au plus quatre), sans nom réservé par Windows (`con`, `aux`,
/// `com1`…) ni point final.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct ResourceKey(String);

impl ResourceKey {
    pub fn new(value: &str) -> Result<Self> {
        let valid_segment = |segment: &str| {
            let mut bytes = segment.bytes();
            bytes.next().is_some_and(|first| first.is_ascii_lowercase() || first.is_ascii_digit())
                && bytes.all(|byte| {
                    byte.is_ascii_lowercase()
                        || byte.is_ascii_digit()
                        || matches!(byte, b'.' | b'_' | b'-')
                })
        };
        let segments = value.split('/').collect::<Vec<_>>();
        if segments.is_empty()
            || segments.len() > 4
            || !segments.iter().all(|segment| {
                valid_segment(segment)
                    && !crate::archive::windows_unsafe_name(std::ffi::OsStr::new(segment))
            })
        {
            return Err(DepsError::new(
                ErrorKind::InvalidCatalog,
                format!("clé de ressource invalide : {value}"),
            ));
        }
        Ok(Self(value.to_owned()))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Clé issue d'un identifiant du catalogue compilé (déjà conforme).
    pub(crate) fn from_catalog(value: &'static str) -> Self {
        Self(value.to_owned())
    }
}

impl TryFrom<String> for ResourceKey {
    type Error = DepsError;

    fn try_from(value: String) -> Result<Self> {
        Self::new(&value)
    }
}

impl From<ResourceKey> for String {
    fn from(key: ResourceKey) -> Self {
        key.0
    }
}

impl std::fmt::Display for ResourceKey {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

/// Valide un nom de version utilisable comme dossier.
pub fn validate_version(version: &str) -> Result<()> {
    let valid = !version.is_empty()
        && version.len() <= 128
        && version.bytes().next().is_some_and(|first| first.is_ascii_alphanumeric())
        && version
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-' | b'+'));
    if valid {
        Ok(())
    } else {
        Err(DepsError::new(ErrorKind::InvalidCatalog, format!("version invalide : {version}")))
    }
}
