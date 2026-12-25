//! Magasin atomique du fichier de configuration : lecture, migration et écriture.
use super::{
    backup::{back_up, removes_entries},
    bindings::{CredentialBindings, slots_in_use},
    fs_guard::{config_parent, ensure_directory_chain, read_optional_regular_file},
    migration::{
        extract_legacy_output_tokens, restore_legacy_output_tokens, strip_retired_profile_fields,
    },
    *,
};
use nemo_fs::ReadablePath;

/// Attente maximale du verrou du registre : au-delà, une autre commande le tient
/// anormalement longtemps et l'utilisateur est prévenu.
const REGISTRY_LOCK_WAIT: std::time::Duration = std::time::Duration::from_secs(10);

impl AiConfigStore {
    #[must_use]
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            legacy_path: None,
            lock_wait: REGISTRY_LOCK_WAIT,
            secrets: default_secret_store(),
        }
    }

    /// Attente du verrou raccourcie, pour vérifier l'abandon sans attendre.
    #[cfg(test)]
    pub(super) fn with_lock_wait(mut self, wait: std::time::Duration) -> Self {
        self.lock_wait = wait;
        self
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

    /// Lit la configuration sans jamais écrire : un ancien emplacement ou un
    /// ancien schéma est migré en mémoire, et devient durable au premier
    /// [`update`](Self::update). Un diagnostic, une aide ou une commande de lecture
    /// laissent donc le fichier, et l'ancien Nemo qui le lit, intacts.
    pub fn load(&self) -> Result<AiConfig, ProviderConfigError> {
        if let Some(raw) = read_optional_regular_file(&self.path, "configuration IA")? {
            return self.parse_current_config(&raw);
        }

        // Ne migrer l'ancien emplacement qu'en l'absence du nouvel emplacement.
        // Une configuration cible présente mais invalide doit produire une erreur,
        // jamais déclencher une restauration silencieuse de l'ancien registre.
        if let Some(legacy_path) = &self.legacy_path
            && legacy_path != &self.path
            && let Some(raw) =
                read_optional_regular_file(legacy_path, "configuration fournisseur historique")?
        {
            // Extraire explicitement les champs historiques avant la
            // désérialisation : `legacy_max_output_tokens` est volontairement
            // exclu de la sérialisation du schéma courant.
            let mut value: toml::Value = toml::from_str(&raw).map_err(|error| {
                ProviderConfigError::Invalid(format!(
                    "configuration fournisseur historique illisible ({})",
                    nemo_config::describe_toml_error(&raw, &error)
                ))
            })?;
            strip_retired_profile_fields(&mut value);
            let legacy_output_tokens = extract_legacy_output_tokens(&mut value)?;
            let mut providers: ProviderRegistry = value.try_into().map_err(|error| {
                ProviderConfigError::Invalid(format!(
                    "configuration fournisseur historique invalide ({})",
                    nemo_config::describe_toml_error("", &error)
                ))
            })?;
            restore_legacy_output_tokens(&mut providers, legacy_output_tokens)?;
            // Les chemins relatifs historiques partent du répertoire de
            // l'ancien fichier, pas du nouvel emplacement.
            resolve_tokenizer_paths(&mut providers, config_parent(legacy_path))?;
            providers.migrate_legacy_schema()?;
            let config = AiConfig { schema_version: AiConfig::CURRENT_SCHEMA_VERSION, providers };
            config.validate()?;
            return Ok(config);
        }

        Ok(AiConfig::default())
    }

    pub(super) fn parse_current_config(&self, raw: &str) -> Result<AiConfig, ProviderConfigError> {
        let mut value: toml::Value = toml::from_str(raw).map_err(|error| {
            ProviderConfigError::Invalid(format!(
                "configuration IA illisible ({}) ; corrige la ligne indiquée dans {} avec un éditeur de texte (aucune commande de configuration des fournisseurs ne peut la réparer tant qu'elle est illisible), ou renomme ce fichier (par exemple avec le suffixe .bak) pour repartir d'une configuration vide en gardant l'ancienne de côté",
                nemo_config::describe_toml_error(raw, &error),
                self.path.readable()
            ))
        })?;
        let legacy_output_tokens =
            match value.as_table_mut().and_then(|table| table.get_mut("providers")) {
                Some(registry) => {
                    strip_retired_profile_fields(registry);
                    extract_legacy_output_tokens(registry)?
                }
                None => Vec::new(),
            };
        let mut config: AiConfig = value.try_into().map_err(|error| {
            ProviderConfigError::Invalid(format!(
                "configuration IA invalide ({})",
                nemo_config::describe_toml_error("", &error)
            ))
        })?;
        restore_legacy_output_tokens(&mut config.providers, legacy_output_tokens)?;
        resolve_tokenizer_paths(&mut config.providers, config_parent(&self.path))?;
        config.providers.migrate_legacy_schema()?;
        config.validate()?;
        Ok(config)
    }

    /// Modifie la configuration sous verrou exclusif : relit le fichier à jour,
    /// applique `change`, valide et publie le résultat d'un seul renommage. Deux
    /// commandes qui modifient le registre en même temps ne s'écrasent donc pas :
    /// la seconde part de ce que la première a écrit. Les lecteurs ne prennent
    /// pas le verrou, le renommage atomique leur suffit.
    ///
    /// Une modification qui retire un profil ou une connexion copie d'abord le
    /// fichier dans `backups/` ; seules les `ai.registry.backups_kept` copies les
    /// plus récentes sont gardées. Sans copie, rien n'est écrit.
    ///
    /// Les clés suivent : avant d'écrire, chaque entrée du trousseau en usage est
    /// liée à sa cible et celles dont la modification déplace le propriétaire
    /// sont marquées ; après l'écriture, elles sont retirées. Une clé que le
    /// trousseau garde reste marquée, n'est plus lue, et la prochaine
    /// modification réessaie. Si l'écriture finale des liaisons échoue alors que
    /// le registre est publié, la modification reste acquise et l'erreur est
    /// rendue dans le compte rendu. Le compte rendu dit ce qu'il est advenu des clés
    /// marquées par cette modification.
    ///
    /// `change` ne doit ni attendre l'utilisateur ni appeler le réseau : il tient
    /// le verrou. Une erreur de `change` n'écrit rien.
    pub fn update<T, E>(
        &self,
        change: impl FnOnce(&mut AiConfig) -> Result<T, E>,
    ) -> Result<(T, UpdateReport), E>
    where
        E: From<ProviderConfigError>,
    {
        let _lock = self.lock()?;
        let before = self.load()?;
        let mut config = before.clone();
        let value = change(&mut config)?;
        forget_values_of_former_targets(&before.providers, &mut config.providers);
        config.validate()?;
        let backup = if removes_entries(&before.providers, &config.providers) {
            back_up(&self.path, nemo_config::defaults().ai.registry.backups_kept)?
        } else {
            None
        };

        let bindings_path = self.bindings_path();
        let mut bindings = CredentialBindings::load(&bindings_path)?;
        let read = bindings.clone();
        let live = slots_in_use(&config.providers);
        let marked = bindings.prepare(&*self.secrets, &slots_in_use(&before.providers), &live);
        if bindings != read {
            bindings.save(&bindings_path)?;
        }
        if let Err(error) = self.save(&config) {
            // Les liaisons marquées ne doivent pas survivre à un registre qui
            // n'a pas changé : on rétablit au mieux ce qui a été lu.
            if bindings != read {
                let _ = read.save(&bindings_path);
            }
            return Err(error.into());
        }

        let prepared = bindings.clone();
        let mut cleanup = bindings.delete_pending(&*self.secrets, &live, &marked);
        cleanup.left = bindings.vacate(
            &*self.secrets,
            &super::bindings::vacated_slots(&before.providers, &config.providers),
        );
        // Le registre est publié : une erreur ici ne défait rien, elle est rendue
        // dans le compte rendu au lieu de faire passer la modification pour un échec.
        let bindings_error = if bindings == prepared {
            None
        } else {
            bindings.save(&bindings_path).err().map(|error| error.to_string())
        };
        Ok((value, UpdateReport { credentials: cleanup, backup, bindings_error }))
    }

    /// Verrou du registre, dans le dossier du fichier : `.providers.lock`.
    pub(super) fn lock(&self) -> Result<nemo_fs::lock::LockGuard, ProviderConfigError> {
        let parent = config_parent(&self.path);
        ensure_directory_chain(parent, "répertoire de configuration IA")?;
        let stem =
            self.path.file_stem().map_or_else(|| "providers".into(), |stem| stem.to_string_lossy());
        let path = parent.join(format!(".{stem}.lock"));
        nemo_fs::lock::exclusive_waiting(&path, self.lock_wait)
            .map_err(|error| {
                ProviderConfigError::Invalid(format!(
                    "verrou de la configuration IA {} : {error}",
                    path.readable()
                ))
            })?
            .ok_or(ProviderConfigError::Busy)
    }

    pub(super) fn save(&self, config: &AiConfig) -> Result<(), ProviderConfigError> {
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
        // Rien n'a changé : le fichier, sa date et ses lecteurs restent tels quels.
        if read_optional_regular_file(&self.path, "configuration IA")?.as_deref()
            == Some(serialized.as_str())
        {
            return Ok(());
        }

        // Fichier temporaire unique en 0600, synchronisé, publié par renommage ;
        // un lien symbolique posé entre-temps à la place du fichier est refusé.
        nemo_fs::write_atomic(&self.path, serialized.as_bytes(), nemo_fs::Mode::Private).map_err(
            |error| {
                ProviderConfigError::Invalid(format!(
                    "publication de la configuration IA : {error}"
                ))
            },
        )
    }
}

/// Filet de sécurité : les valeurs rafraîchies d'un profil dont la cible a
/// changé décrivent l'ancienne, quel que soit le chemin du changement.
fn forget_values_of_former_targets(before: &ProviderRegistry, after: &mut ProviderRegistry) {
    for profile in &mut after.providers {
        if let Some(previous) = before.get(&profile.id)
            && previous.model_target() != profile.model_target()
        {
            profile.discovered = crate::ProviderDiscoveredValues::default();
        }
    }
}

/// Trousseau du système ; les tests unitaires de la crate ne le touchent jamais.
fn default_secret_store() -> Arc<dyn SecretStore> {
    #[cfg(test)]
    {
        Arc::new(crate::MemorySecretStore::default())
    }
    #[cfg(not(test))]
    {
        Arc::new(crate::KeyringSecretStore)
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
