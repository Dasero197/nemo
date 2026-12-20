//! Magasin atomique du fichier de configuration : lecture, migration et écriture.
use super::{
    fs_guard::{config_parent, ensure_directory_chain, read_optional_regular_file, temporary_path},
    migration::{
        extract_legacy_output_tokens, restore_legacy_output_tokens, strip_retired_profile_fields,
    },
    *,
};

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

    pub(super) fn parse_current_config(&self, raw: &str) -> Result<AiConfig, ProviderConfigError> {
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
        // Le fichier porte la version minimale qui décrit son contenu : un registre
        // sans connexion reste lisible par un Nemo antérieur aux connexions.
        portable.providers.schema_version = portable.providers.required_schema_version();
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
pub(super) fn resolve_tokenizer_paths(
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
pub(super) fn relativize_tokenizer_paths(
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
