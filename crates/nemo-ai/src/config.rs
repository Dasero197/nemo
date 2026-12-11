//! Lecture et écriture de la configuration propre aux providers IA.
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{ProviderConfigError, ProviderRegistry};

const MAX_AI_CONFIG_BYTES: u64 = 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AiConfig {
    pub schema_version: u32,
    #[serde(default)]
    pub providers: ProviderRegistry,
}

impl Default for AiConfig {
    fn default() -> Self {
        Self {
            schema_version: Self::CURRENT_SCHEMA_VERSION,
            providers: ProviderRegistry::default(),
        }
    }
}

impl AiConfig {
    pub const CURRENT_SCHEMA_VERSION: u32 = 1;

    pub fn validate(&self) -> Result<(), ProviderConfigError> {
        if self.schema_version != Self::CURRENT_SCHEMA_VERSION {
            return Err(ProviderConfigError::Invalid(format!(
                "version de configuration IA {} non prise en charge",
                self.schema_version
            )));
        }
        self.providers.validate()
    }
}

/// Store atomique d'un fichier TOML de configuration des providers.
pub struct AiConfigStore {
    path: PathBuf,
    legacy_path: Option<PathBuf>,
}

impl AiConfigStore {
    #[must_use]
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into(), legacy_path: None }
    }

    /// Ajoute une source historique à migrer uniquement lorsque le nouveau fichier
    /// n'existe pas encore. Le fichier historique n'est jamais modifié ni supprimé.
    #[must_use]
    pub fn with_legacy_path(mut self, path: impl Into<PathBuf>) -> Self {
        self.legacy_path = Some(path.into());
        self
    }

    /// Fichier de configuration courant (jamais l'emplacement historique).
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Chemin standard dans le répertoire de configuration Nemo de l'utilisateur.
    pub fn user_default() -> Result<Self, ProviderConfigError> {
        let root = nemo_config::user_config_directory()
            .map_err(|error| ProviderConfigError::Invalid(error.to_string()))?;
        Ok(Self::new(root.join("ai").join("providers.toml"))
            .with_legacy_path(root.join("providers.toml")))
    }

    pub fn load(&self) -> Result<AiConfig, ProviderConfigError> {
        if let Some(raw) = read_optional_regular_file(&self.path, "configuration IA")? {
            return self.parse_current_config(&raw);
        }

        // Ne migrer l'ancien emplacement qu'en l'absence du nouvel emplacement.
        // Une configuration cible présente mais invalide doit produire une erreur,
        // jamais déclencher une restauration silencieuse de l'ancien registre.
        if let Some(legacy_path) = &self.legacy_path {
            if legacy_path != &self.path {
                if let Some(raw) =
                    read_optional_regular_file(legacy_path, "configuration fournisseur historique")?
                {
                    // Extraire explicitement les champs historiques avant la
                    // désérialisation : `legacy_max_output_tokens` est volontairement
                    // exclu de la sérialisation du schéma courant.
                    let mut value: toml::Value = toml::from_str(&raw).map_err(|error| {
                        ProviderConfigError::Invalid(format!(
                            "configuration fournisseur historique illisible : {error}"
                        ))
                    })?;
                    strip_retired_profile_fields(&mut value);
                    let legacy_output_tokens = extract_legacy_output_tokens(&mut value)?;
                    let mut providers: ProviderRegistry = value.try_into().map_err(|error| {
                        ProviderConfigError::Invalid(format!(
                            "configuration fournisseur historique invalide : {error}"
                        ))
                    })?;
                    restore_legacy_output_tokens(&mut providers, legacy_output_tokens)?;
                    // Les chemins relatifs historiques partent du répertoire de
                    // l'ancien fichier, pas du nouvel emplacement.
                    resolve_tokenizer_paths(&mut providers, config_parent(legacy_path))?;
                    providers.migrate_legacy_schema()?;
                    let config =
                        AiConfig { schema_version: AiConfig::CURRENT_SCHEMA_VERSION, providers };
                    config.validate()?;
                    // La source reste intacte : en cas d'interruption, la prochaine
                    // ouverture peut répéter la migration sans perte de données.
                    self.save(&config)?;
                    return Ok(config);
                }
            }
        }

        Ok(AiConfig::default())
    }

    fn parse_current_config(&self, raw: &str) -> Result<AiConfig, ProviderConfigError> {
        let mut value: toml::Value = toml::from_str(raw).map_err(|error| {
            ProviderConfigError::Invalid(format!("configuration IA illisible : {error}"))
        })?;
        let (legacy_output_tokens, retired_fields_removed) =
            match value.as_table_mut().and_then(|table| table.get_mut("providers")) {
                Some(registry) => {
                    let removed = strip_retired_profile_fields(registry);
                    (extract_legacy_output_tokens(registry)?, removed)
                }
                None => (Vec::new(), false),
            };
        let mut config: AiConfig = value.try_into().map_err(|error| {
            ProviderConfigError::Invalid(format!("configuration IA invalide : {error}"))
        })?;
        restore_legacy_output_tokens(&mut config.providers, legacy_output_tokens)?;
        resolve_tokenizer_paths(&mut config.providers, config_parent(&self.path))?;
        let provider_schema_version = config.providers.schema_version;
        config.providers.migrate_legacy_schema()?;
        config.validate()?;
        if config.providers.schema_version != provider_schema_version || retired_fields_removed {
            // La migration en mémoire doit devenir durable : sinon chaque ouverture
            // relit et remigre le même registre historique.
            self.save(&config)?;
        }
        Ok(config)
    }

    pub fn save(&self, config: &AiConfig) -> Result<(), ProviderConfigError> {
        config.validate()?;
        let parent = config_parent(&self.path);
        ensure_directory_chain(parent, "répertoire de configuration IA")?;

        match fs::symlink_metadata(&self.path) {
            Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_file() => {
                return Err(ProviderConfigError::Invalid(
                    "refus d'écraser un chemin de configuration IA non régulier".to_owned(),
                ));
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(ProviderConfigError::Invalid(format!(
                    "inspection du fichier de configuration IA : {error}"
                )));
            }
        }

        let mut portable = config.clone();
        relativize_tokenizer_paths(&mut portable.providers, parent)?;
        let serialized = toml::to_string_pretty(&portable).map_err(|error| {
            ProviderConfigError::Invalid(format!("sérialisation de la configuration IA : {error}"))
        })?;
        if serialized.len() as u64 > MAX_AI_CONFIG_BYTES {
            return Err(ProviderConfigError::Invalid(format!(
                "configuration IA supérieure à la limite de {MAX_AI_CONFIG_BYTES} octets"
            )));
        }

        let temporary = temporary_path(&self.path);
        let mut owns_temporary = false;
        let write_result = (|| -> Result<(), ProviderConfigError> {
            let mut options = OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            let mut file = options.open(&temporary).map_err(|error| {
                ProviderConfigError::Invalid(format!(
                    "création temporaire de la configuration IA : {error}"
                ))
            })?;
            owns_temporary = true;
            file.write_all(serialized.as_bytes()).map_err(|error| {
                ProviderConfigError::Invalid(format!("écriture de la configuration IA : {error}"))
            })?;
            file.sync_all().map_err(|error| {
                ProviderConfigError::Invalid(format!(
                    "synchronisation de la configuration IA : {error}"
                ))
            })?;
            fs::rename(&temporary, &self.path).map_err(|error| {
                ProviderConfigError::Invalid(format!(
                    "publication de la configuration IA : {error}"
                ))
            })?;

            // Le fichier temporaire est synchronisé avant publication. Tenter aussi
            // de synchroniser le répertoire sur Unix pour renforcer la durabilité de
            // l'entrée publiée ; certains systèmes de fichiers ne le prennent pas
            // en charge, donc l'échec de cette synchronisation reste best-effort.
            #[cfg(unix)]
            if let Ok(directory) = File::open(parent) {
                let _sync_directory = directory.sync_all();
            }
            Ok(())
        })();
        if write_result.is_err() && owns_temporary {
            let _remove_temporary = fs::remove_file(&temporary);
        }
        write_result
    }
}

/// Les fichiers tokenizer relatifs sont relatifs au fichier de configuration
/// qui les déclare, jamais au répertoire courant du processus.
fn resolve_tokenizer_paths(
    registry: &mut ProviderRegistry,
    base: &Path,
) -> Result<(), ProviderConfigError> {
    let mut base_directory: Option<PathBuf> = None;
    for profile in &mut registry.providers {
        let Some(tokenizer_file) = profile.model_contract.tokenizer.tokenizer_file.as_mut() else {
            continue;
        };
        if Path::new(tokenizer_file.as_str()).is_absolute() {
            continue;
        }
        let directory = match &base_directory {
            Some(directory) => directory.clone(),
            None => {
                let resolved = fs::canonicalize(base).map_err(|error| {
                    ProviderConfigError::Invalid(format!(
                        "résolution du répertoire de configuration IA : {error}"
                    ))
                })?;
                base_directory = Some(resolved.clone());
                resolved
            }
        };
        *tokenizer_file = directory.join(tokenizer_file.as_str()).to_string_lossy().into_owned();
    }
    Ok(())
}

/// À l'écriture, un tokenizer situé sous le répertoire de configuration reste
/// relatif (séparateurs `/`) pour que la configuration puisse être déplacée.
fn relativize_tokenizer_paths(
    registry: &mut ProviderRegistry,
    base: &Path,
) -> Result<(), ProviderConfigError> {
    let base_directory = fs::canonicalize(base).map_err(|error| {
        ProviderConfigError::Invalid(format!(
            "résolution du répertoire de configuration IA : {error}"
        ))
    })?;
    for profile in &mut registry.providers {
        let Some(tokenizer_file) = profile.model_contract.tokenizer.tokenizer_file.as_mut() else {
            continue;
        };
        if let Ok(relative) = Path::new(tokenizer_file.as_str()).strip_prefix(&base_directory) {
            *tokenizer_file = relative.to_string_lossy().replace('\\', "/");
        }
    }
    Ok(())
}

fn config_parent(path: &Path) -> &Path {
    path.parent().filter(|parent| !parent.as_os_str().is_empty()).unwrap_or_else(|| Path::new("."))
}

/// Vérifie chaque composant du chemin au lieu de ne contrôler que son dernier
/// répertoire : un parent intermédiaire symbolique redirigerait sinon la lecture
/// ou l'écriture hors du répertoire de configuration attendu.
fn ensure_directory_chain(path: &Path, label: &str) -> Result<(), ProviderConfigError> {
    let mut current = PathBuf::new();
    for component in path.components() {
        current.push(component.as_os_str());
        match fs::symlink_metadata(&current) {
            Ok(metadata) => validate_directory_metadata(&metadata, &current, label)?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                match fs::create_dir(&current) {
                    Ok(()) => {}
                    Err(create_error)
                        if create_error.kind() == std::io::ErrorKind::AlreadyExists => {}
                    Err(create_error) => {
                        return Err(ProviderConfigError::Invalid(format!(
                            "création de {label} {} : {create_error}",
                            current.display()
                        )));
                    }
                }
                let metadata = fs::symlink_metadata(&current).map_err(|metadata_error| {
                    ProviderConfigError::Invalid(format!(
                        "inspection de {label} {} : {metadata_error}",
                        current.display()
                    ))
                })?;
                validate_directory_metadata(&metadata, &current, label)?;
            }
            Err(error) => {
                return Err(ProviderConfigError::Invalid(format!(
                    "inspection de {label} {} : {error}",
                    current.display()
                )));
            }
        }
    }
    Ok(())
}

fn validate_directory_metadata(
    metadata: &fs::Metadata,
    path: &Path,
    label: &str,
) -> Result<(), ProviderConfigError> {
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(ProviderConfigError::Invalid(format!(
            "{label} doit être un répertoire réel non symbolique : {}",
            path.display()
        )));
    }
    Ok(())
}

fn validate_existing_directory_chain(
    path: &Path,
    label: &str,
) -> Result<bool, ProviderConfigError> {
    let mut current = PathBuf::new();
    for component in path.components() {
        current.push(component.as_os_str());
        match fs::symlink_metadata(&current) {
            Ok(metadata) => validate_directory_metadata(&metadata, &current, label)?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(error) => {
                return Err(ProviderConfigError::Invalid(format!(
                    "inspection de {label} {} : {error}",
                    current.display()
                )));
            }
        }
    }
    Ok(true)
}

fn read_optional_regular_file(
    path: &Path,
    label: &str,
) -> Result<Option<String>, ProviderConfigError> {
    let parent = config_parent(path);
    if !validate_existing_directory_chain(parent, "répertoire de configuration")? {
        return Ok(None);
    }

    let metadata_before_open = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(ProviderConfigError::Invalid(format!("inspection de {label} : {error}")));
        }
    };
    if metadata_before_open.file_type().is_symlink() || !metadata_before_open.is_file() {
        return Err(ProviderConfigError::Invalid(format!(
            "{label} doit être un fichier régulier non symbolique"
        )));
    }
    if metadata_before_open.len() > MAX_AI_CONFIG_BYTES {
        return Err(ProviderConfigError::Invalid(format!(
            "{label} dépasse la limite de {MAX_AI_CONFIG_BYTES} octets"
        )));
    }

    // La lecture elle-même est bornée : le contrôle de taille par metadata ne
    // suffit pas si le fichier est agrandi entre l'inspection et sa lecture.
    let file = File::open(path)
        .map_err(|error| ProviderConfigError::Invalid(format!("lecture de {label} : {error}")))?;
    let opened_metadata = file.metadata().map_err(|error| {
        ProviderConfigError::Invalid(format!("inspection de {label} ouvert : {error}"))
    })?;
    if !opened_metadata.is_file() || opened_metadata.len() > MAX_AI_CONFIG_BYTES {
        return Err(ProviderConfigError::Invalid(format!(
            "{label} doit rester un fichier régulier inférieur à {MAX_AI_CONFIG_BYTES} octets"
        )));
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if metadata_before_open.dev() != opened_metadata.dev()
            || metadata_before_open.ino() != opened_metadata.ino()
        {
            return Err(ProviderConfigError::Invalid(format!(
                "{label} a été remplacé pendant son ouverture"
            )));
        }
    }

    let metadata_after_open = fs::symlink_metadata(path).map_err(|error| {
        ProviderConfigError::Invalid(format!("réinspection de {label} : {error}"))
    })?;
    if metadata_after_open.file_type().is_symlink() || !metadata_after_open.is_file() {
        return Err(ProviderConfigError::Invalid(format!(
            "{label} a été remplacé par un chemin non régulier pendant son ouverture"
        )));
    }

    let mut bytes = Vec::with_capacity(opened_metadata.len().min(MAX_AI_CONFIG_BYTES) as usize);
    file.take(MAX_AI_CONFIG_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| ProviderConfigError::Invalid(format!("lecture de {label} : {error}")))?;
    if bytes.len() as u64 > MAX_AI_CONFIG_BYTES {
        return Err(ProviderConfigError::Invalid(format!(
            "{label} dépasse la limite de {MAX_AI_CONFIG_BYTES} octets"
        )));
    }
    String::from_utf8(bytes).map(Some).map_err(|error| {
        ProviderConfigError::Invalid(format!("{label} n'est pas un fichier UTF-8 valide : {error}"))
    })
}

/// Retire les champs de compatibilité du TOML avant de désérialiser le profil.
/// Ils sont réinjectés dans le modèle mémoire, mais ne sont pas réécrits dans
/// la nouvelle configuration puisque le moteur ne les utilise plus.
/// Réglages de profil retirés car aucun calcul ne les lisait, avec la table qui les
/// contenait. Ils sont effacés avant l'analyse typée, qui refuse les champs inconnus.
const RETIRED_PROFILE_FIELDS: [(&[&str], &str); 4] = [
    (&["model_contract", "request_accounting"], "multimodal_accounting"),
    (&["model_contract", "output_estimation"], "map_overlap_percent"),
    (&["token_budget_ratios"], "map_overlap_divisor"),
    (&["token_budget_ratios"], "output_escalation_multiplier"),
];

/// Efface des profils les réglages retirés ; renvoie `true` si le fichier en contenait.
fn strip_retired_profile_fields(registry: &mut toml::Value) -> bool {
    let Some(profiles) = registry
        .as_table_mut()
        .and_then(|table| table.get_mut("providers"))
        .and_then(toml::Value::as_array_mut)
    else {
        return false;
    };
    let mut removed = false;
    for profile in profiles.iter_mut().filter_map(toml::Value::as_table_mut) {
        for (path, key) in RETIRED_PROFILE_FIELDS {
            let mut table = Some(&mut *profile);
            for (depth, segment) in path.iter().enumerate() {
                let name = match (depth, *segment) {
                    (0, "token_budget_ratios")
                        if !table
                            .as_ref()
                            .is_some_and(|t| t.contains_key("token_budget_ratios")) =>
                    {
                        "digest_budget_ratios"
                    }
                    (_, other) => other,
                };
                table = table
                    .and_then(|current| current.get_mut(name))
                    .and_then(toml::Value::as_table_mut);
            }
            if let Some(table) = table {
                removed |= table.remove(key).is_some();
            }
        }
    }
    removed
}

fn extract_legacy_output_tokens(
    registry: &mut toml::Value,
) -> Result<Vec<Option<u32>>, ProviderConfigError> {
    let Some(profiles) = registry
        .as_table_mut()
        .and_then(|table| table.get_mut("providers"))
        .and_then(toml::Value::as_array_mut)
    else {
        return Ok(Vec::new());
    };

    profiles
        .iter_mut()
        .enumerate()
        .map(|(index, value)| {
            let Some(profile) = value.as_table_mut() else {
                return Err(ProviderConfigError::Invalid(format!(
                    "profil fournisseur historique {index} invalide"
                )));
            };
            let old_value = profile.remove("max_output_tokens");
            let named_value = profile.remove("legacy_max_output_tokens");
            let value = match (old_value, named_value) {
                (Some(_), Some(_)) => {
                    return Err(ProviderConfigError::Invalid(format!(
                        "profil fournisseur historique {index} déclare deux plafonds de sortie incompatibles"
                    )));
                }
                (Some(value), None) | (None, Some(value)) => Some(value),
                (None, None) => None,
            };
            value
                .map(|value| {
                    let integer = value.as_integer().ok_or_else(|| {
                        ProviderConfigError::Invalid(format!(
                            "max_output_tokens du profil historique {index} doit être un entier"
                        ))
                    })?;
                    u32::try_from(integer).map_err(|_| {
                        ProviderConfigError::Invalid(format!(
                            "max_output_tokens du profil historique {index} doit être compris entre 0 et {}",
                            u32::MAX
                        ))
                    })
                })
                .transpose()
        })
        .collect()
}

fn restore_legacy_output_tokens(
    registry: &mut ProviderRegistry,
    values: Vec<Option<u32>>,
) -> Result<(), ProviderConfigError> {
    if values.is_empty() {
        return Ok(());
    }
    if values.len() != registry.providers.len() {
        return Err(ProviderConfigError::Invalid(
            "nombre de profils incohérent pendant la migration des plafonds historiques".to_owned(),
        ));
    }
    for (profile, legacy_max_output_tokens) in registry.providers.iter_mut().zip(values) {
        profile.legacy_max_output_tokens = legacy_max_output_tokens;
    }
    Ok(())
}

fn temporary_path(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".{}.{}.partial", std::process::id(), Uuid::now_v7()));
    path.with_file_name(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AiCapability, ProviderKind, ProviderProfile};

    #[test]
    fn migrates_legacy_registry_once_and_preserves_the_source()
    -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let legacy_path = directory.path().join("providers.toml");
        let target_path = directory.path().join("ai").join("providers.toml");
        // Forme historique de nemo-llm : pas de capacités par profil, champ
        // `max_output_tokens` et registre v1 avec `default_provider`.
        let legacy_content = r#"
 schema_version = 1
 default_provider = "legacy-local"

 [[providers]]
 id = "legacy-local"
 kind = "ollama"
 model = "qwen-test"
 max_output_tokens = 4096
 "#;
        fs::write(&legacy_path, legacy_content)?;

        let store = AiConfigStore::new(&target_path).with_legacy_path(&legacy_path);
        let migrated = store.load()?;
        let profile = migrated
            .providers
            .get("legacy-local")
            .ok_or_else(|| std::io::Error::other("profil migré absent"))?;
        assert_eq!(profile.model, "qwen-test");
        assert_eq!(profile.legacy_max_output_tokens, Some(4096));
        assert!(profile.supports(AiCapability::TextGeneration));
        assert_eq!(migrated.providers.schema_version, ProviderRegistry::CURRENT_SCHEMA_VERSION);
        assert_eq!(
            migrated
                .providers
                .default_providers
                .get(&AiCapability::TextGeneration)
                .map(String::as_str),
            Some("legacy-local")
        );
        assert_eq!(fs::read_to_string(&legacy_path)?, legacy_content);
        assert!(target_path.is_file());

        let serialized_target = fs::read_to_string(&target_path)?;
        assert!(!serialized_target.contains("max_output_tokens"));

        let reopened = store.load()?;
        let reopened_profile = reopened
            .providers
            .get("legacy-local")
            .ok_or_else(|| std::io::Error::other("profil migré absent après réouverture"))?;
        assert_eq!(reopened_profile.model, "qwen-test");
        assert!(reopened_profile.supports(AiCapability::TextGeneration));
        // Le champ historique est lisible pendant la migration, mais n'est pas
        // recopié dans le schéma courant : les budgets sont désormais calculés.
        assert_eq!(reopened_profile.legacy_max_output_tokens, None);
        Ok(())
    }

    #[test]
    fn tokenizer_paths_are_relative_to_the_declaring_configuration_file()
    -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let legacy_path = directory.path().join("providers.toml");
        let target_path = directory.path().join("ai").join("providers.toml");
        let sha = "a".repeat(64);
        // Chemin historique relatif au répertoire de l'ancien registre.
        fs::write(
            &legacy_path,
            format!(
                r#"
 schema_version = 2

 [[providers]]
 id = "local"
 kind = "ollama"
 model = "qwen-test"

 [providers.model_contract.tokenizer]
 backend = "hugging_face"
 tokenizer_file = "models/tokenizer.json"
 sha256 = "{sha}"
 "#
            ),
        )?;
        let store = AiConfigStore::new(&target_path).with_legacy_path(&legacy_path);
        let migrated = store.load()?;
        let expected_legacy = fs::canonicalize(directory.path())?.join("models/tokenizer.json");
        let tokenizer_of = |config: &AiConfig| {
            config
                .providers
                .get("local")
                .and_then(|profile| profile.model_contract.tokenizer.tokenizer_file.clone())
        };
        assert_eq!(tokenizer_of(&migrated), Some(expected_legacy.to_string_lossy().into_owned()));
        // Hors du nouveau répertoire : le chemin migré reste absolu et stable.
        assert_eq!(tokenizer_of(&store.load()?), tokenizer_of(&migrated));

        // Sous le répertoire de configuration : persisté en relatif, relu en absolu.
        let mut config = migrated;
        let inside = fs::canonicalize(directory.path().join("ai"))?.join("tok/tokenizer.json");
        if let Some(profile) =
            config.providers.providers.iter_mut().find(|profile| profile.id == "local")
        {
            profile.model_contract.tokenizer.tokenizer_file =
                Some(inside.to_string_lossy().into_owned());
        }
        store.save(&config)?;
        assert!(
            fs::read_to_string(&target_path)?.contains("tokenizer_file = \"tok/tokenizer.json\"")
        );
        assert_eq!(tokenizer_of(&store.load()?), Some(inside.to_string_lossy().into_owned()));
        Ok(())
    }

    #[test]
    fn migrates_an_existing_ai_config_schema_durably() -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let target_path = directory.path().join("ai").join("providers.toml");
        let target_parent = target_path
            .parent()
            .ok_or_else(|| std::io::Error::other("répertoire parent absent"))?;
        fs::create_dir_all(target_parent)?;
        fs::write(
            &target_path,
            "schema_version = 1\n\n[providers]\nschema_version = 2\nproviders = []\n",
        )?;

        let store = AiConfigStore::new(&target_path);
        let migrated = store.load()?;
        assert_eq!(migrated.providers.schema_version, ProviderRegistry::CURRENT_SCHEMA_VERSION);
        let persisted = fs::read_to_string(&target_path)?;
        assert!(
            persisted.contains(&format!(
                "schema_version = {}",
                ProviderRegistry::CURRENT_SCHEMA_VERSION
            ))
        );
        Ok(())
    }

    #[test]
    fn retired_profile_settings_are_dropped_and_the_file_rewritten()
    -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let target_path = directory.path().join("ai").join("providers.toml");
        fs::create_dir_all(directory.path().join("ai"))?;
        fs::write(
            &target_path,
            format!(
                r#"schema_version = 1

[providers]
schema_version = {}

[[providers.providers]]
id = "local"
kind = "ollama"
model = "qwen-test"

[providers.providers.model_contract.request_accounting]
multimodal_accounting = "provider_reported"

[providers.providers.model_contract.output_estimation]
map_overlap_percent = 3

[providers.providers.token_budget_ratios]
map_overlap_divisor = 16
output_escalation_multiplier = 2
reduce_output_group_balance_divisor = 3
"#,
                ProviderRegistry::CURRENT_SCHEMA_VERSION
            ),
        )?;

        let loaded = AiConfigStore::new(&target_path).load()?;
        let profile = loaded.providers.get("local").ok_or("profil absent")?;
        assert_eq!(profile.token_budget_ratios.reduce_fan_in_multiplier, 3);
        let persisted = fs::read_to_string(&target_path)?;
        for retired in [
            "multimodal_accounting",
            "map_overlap_percent",
            "map_overlap_divisor",
            "reduce_output_group_balance_divisor",
        ] {
            assert!(!persisted.contains(retired), "{retired} doit disparaître du fichier");
        }
        assert!(persisted.contains("reduce_fan_in_multiplier = 3"));
        Ok(())
    }

    #[test]
    fn invalid_new_config_does_not_fall_back_to_legacy_registry()
    -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let legacy_path = directory.path().join("providers.toml");
        let target_path = directory.path().join("ai").join("providers.toml");
        let target_parent = target_path.parent().ok_or_else(|| {
            std::io::Error::other("répertoire parent de la configuration cible absent")
        })?;
        fs::create_dir_all(target_parent)?;
        fs::write(&legacy_path, "schema_version = 1\nproviders = []\n")?;
        fs::write(&target_path, "schema_version = 999\n")?;

        let store = AiConfigStore::new(&target_path).with_legacy_path(&legacy_path);
        assert!(store.load().is_err());
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn rejects_symlinked_config_files() -> Result<(), Box<dyn std::error::Error>> {
        use std::os::unix::fs::symlink;

        let directory = tempfile::tempdir()?;
        let target = directory.path().join("target.toml");
        let link = directory.path().join("providers.toml");
        fs::write(&target, "schema_version = 1\n")?;
        symlink(&target, &link)?;

        let store = AiConfigStore::new(&link);
        assert!(store.load().is_err());
        assert!(store.save(&AiConfig::default()).is_err());
        assert_eq!(fs::read_to_string(&target)?, "schema_version = 1\n");
        Ok(())
    }

    #[test]
    fn rejects_invalid_legacy_registry_without_modifying_it()
    -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let legacy_path = directory.path().join("providers.toml");
        let target_path = directory.path().join("ai").join("providers.toml");
        let invalid_legacy = "schema_version = 99\nproviders = []\n";
        fs::write(&legacy_path, invalid_legacy)?;

        let store = AiConfigStore::new(&target_path).with_legacy_path(&legacy_path);
        assert!(store.load().is_err());
        assert_eq!(fs::read_to_string(&legacy_path)?, invalid_legacy);
        assert!(!target_path.exists());
        Ok(())
    }

    #[test]
    fn load_returns_default_without_creating_missing_directories()
    -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let target_path = directory.path().join("missing").join("ai").join("providers.toml");
        let loaded = AiConfigStore::new(&target_path).load()?;
        assert_eq!(loaded, AiConfig::default());
        assert!(!target_path.parent().ok_or("parent absent")?.exists());
        Ok(())
    }

    #[test]
    fn rejects_oversized_configuration_files() -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("providers.toml");
        fs::write(&path, vec![b' '; (MAX_AI_CONFIG_BYTES + 1) as usize])?;
        assert!(AiConfigStore::new(&path).load().is_err());
        Ok(())
    }

    #[test]
    fn save_replaces_existing_file_and_publishes_private_permissions()
    -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("nested").join("ai").join("providers.toml");
        let store = AiConfigStore::new(&path);
        let first = AiConfig::default();
        store.save(&first)?;
        let mut second = AiConfig::default();
        second.providers.upsert(ProviderProfile::new(
            "local-test".to_owned(),
            ProviderKind::Ollama,
            "qwen-test".to_owned(),
        ))?;
        store.save(&second)?;
        let reopened = store.load()?;
        assert_eq!(reopened, second);
        assert!(reopened.providers.get("local-test").is_some());

        let parent = path.parent().ok_or("parent absent")?;
        let entries = fs::read_dir(parent)?.count();
        assert_eq!(entries, 1, "aucun fichier temporaire ne doit rester après publication");

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&path)?.permissions().mode() & 0o777;
            assert_eq!(
                mode & 0o077,
                0,
                "la configuration ne doit pas être lisible par le groupe ou les autres"
            );
        }
        Ok(())
    }

    #[test]
    fn rejects_malformed_and_non_regular_configuration_files()
    -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let malformed = directory.path().join("malformed.toml");
        fs::write(&malformed, "schema_version = [")?;
        assert!(AiConfigStore::new(&malformed).load().is_err());

        let directory_path = directory.path().join("directory.toml");
        fs::create_dir(&directory_path)?;
        assert!(AiConfigStore::new(&directory_path).load().is_err());
        assert!(AiConfigStore::new(&directory_path).save(&AiConfig::default()).is_err());
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn rejects_symlinked_parent_directories_for_load_and_save()
    -> Result<(), Box<dyn std::error::Error>> {
        use std::os::unix::fs::symlink;

        let directory = tempfile::tempdir()?;
        let actual = directory.path().join("actual");
        let linked = directory.path().join("linked");
        fs::create_dir(&actual)?;
        symlink(&actual, &linked)?;

        let load_path = linked.join("providers.toml");
        fs::write(actual.join("providers.toml"), "schema_version = 1")?;
        assert!(AiConfigStore::new(&load_path).load().is_err());

        let save_path = linked.join("ai").join("providers.toml");
        assert!(AiConfigStore::new(&save_path).save(&AiConfig::default()).is_err());
        assert!(!actual.join("ai").exists());
        Ok(())
    }
}
