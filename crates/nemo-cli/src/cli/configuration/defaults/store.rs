//! Lecture, validation et écriture atomique de `defaults.toml`.
use super::*;

pub(crate) fn load_defaults(path: &Path) -> Result<DefaultsRegistry> {
    let defaults = read_defaults_unvalidated(path)?;
    defaults.validate().with_context(|| {
        format!(
            "validation des defaults {} ; corrige le fichier, retire la clé fautive avec `nemo config defaults reset <clé>` ou repars des valeurs livrées avec `nemo config defaults reset`",
            path.display()
        )
    })?;
    Ok(defaults)
}

/// Lit `defaults.toml` sans le valider : `defaults reset` doit pouvoir réparer un fichier
/// qui ne passe plus la validation (clé inconnue, valeur hors bornes).
pub(super) fn read_defaults_unvalidated(path: &Path) -> Result<DefaultsRegistry> {
    if let Some(config_directory) = path.parent() {
        nemo_asr::migrate_legacy_configuration(config_directory, path)
            .with_context(|| format!("migration ASR du fichier {}", path.display()))?;
    }
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(DefaultsRegistry::default());
        }
        Err(error) => return Err(error).with_context(|| format!("lecture de {}", path.display())),
    };
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        bail!(
            "les defaults doivent être un fichier régulier, pas un lien symbolique : {}",
            path.display()
        );
    }
    if metadata.len() > MAX_PROVIDER_CONFIG_BYTES {
        bail!("le fichier defaults dépasse {MAX_PROVIDER_CONFIG_BYTES} octets");
    }
    let raw = fs::read_to_string(path)
        .with_context(|| format!("lecture UTF-8 des defaults {}", path.display()))?;
    toml::from_str(&raw).with_context(|| {
        format!(
            "analyse des defaults {} ; corrige le fichier ou repars des valeurs livrées avec `nemo config defaults reset`",
            path.display()
        )
    })
}

pub(crate) fn save_defaults(path: &Path, defaults: &DefaultsRegistry) -> Result<()> {
    defaults.validate().context("validation des defaults")?;
    let parent = path.parent().context("répertoire parent des defaults absent")?;
    fs::create_dir_all(parent)
        .with_context(|| format!("création du répertoire de configuration {}", parent.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(parent, fs::Permissions::from_mode(0o700)).with_context(|| {
            format!("protection du répertoire de configuration {}", parent.display())
        })?;
    }
    if let Ok(metadata) = fs::symlink_metadata(path) {
        if metadata.file_type().is_symlink() || !metadata.is_file() {
            bail!(
                "refus d'écraser des defaults non réguliers ou un lien symbolique : {}",
                path.display()
            );
        }
    }
    let serialized = toml::to_string_pretty(defaults).context("sérialisation des defaults")?;
    if serialized.len() as u64 > MAX_PROVIDER_CONFIG_BYTES {
        bail!("le fichier defaults dépasse {MAX_PROVIDER_CONFIG_BYTES} octets");
    }
    let nonce = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let temporary = parent.join(format!(".defaults-{}-{nonce}.partial", std::process::id()));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let result = (|| -> Result<()> {
        let mut file = options.open(&temporary).with_context(|| {
            format!("création des defaults temporaires {}", temporary.display())
        })?;
        file.write_all(serialized.as_bytes())?;
        file.sync_all()?;
        fs::rename(&temporary, path)
            .with_context(|| format!("publication des defaults {}", path.display()))?;
        if let Ok(directory) = fs::File::open(parent) {
            let _ = directory.sync_all();
        }
        Ok(())
    })();
    if result.is_err() {
        let _remove_temporary = fs::remove_file(&temporary);
    }
    result
}

/// Migre une seule fois les anciens choix de profil par fonctionnalité vers les
/// défauts par capacité du registre `nemo-ai`, puis les retire de `defaults.toml`.
///
/// `digest.provider` devient le défaut de `text_generation` et `asr.remote.provider`
/// celui de `transcription`, sauf si la capacité a déjà un défaut. Les choix propres
/// à la compaction disparaissent : elle utilise le défaut de `text_generation`.
/// Renvoie les messages à afficher ; un fichier qui ne valide pas n'est pas touché.
pub(crate) fn migrate_retired_provider_defaults(config_directory: &Path) -> Result<Vec<String>> {
    let defaults_path = config_directory.join("defaults.toml");
    let mut defaults = read_defaults_unvalidated(&defaults_path)?;
    let retired = defaults.take_retired_keys();
    if retired.is_empty() || defaults.validate().is_err() {
        return Ok(Vec::new());
    }
    let store = provider_config_store_in(config_directory);
    let mut registry = load_provider_registry(&store)?;
    let mut notes = Vec::new();
    let mut registry_changed = false;
    for (key, capability) in [
        ("digest.provider", AiCapability::TextGeneration),
        ("asr.remote.provider", AiCapability::Transcription),
    ] {
        let Some(id) = retired.get(key) else { continue };
        match registry.default_for(capability) {
            Some(current) if current.id == *id => {}
            Some(current) => notes.push(format!(
                "`{key}` = `{id}` retiré : la capacité {capability} garde son défaut `{}` (changer : `nemo config providers defaults set {capability} {id}`).",
                current.id
            )),
            None if registry.get(id).is_some_and(|profile| profile.supports(capability)) => {
                registry.set_default_for(capability, id)?;
                registry_changed = true;
                notes.push(format!(
                    "`{key}` migré : `{id}` est désormais le profil par défaut de la capacité {capability}."
                ));
            }
            None => notes.push(format!(
                "`{key}` = `{id}` retiré : ce profil n'existe plus ou ne déclare pas la capacité {capability}."
            )),
        }
    }
    for key in retired.keys().filter(|key| key.starts_with("compaction.")) {
        notes.push(format!(
            "`{key}` retiré : la compaction utilise le profil par défaut de text_generation, ou `--provider`."
        ));
    }
    if registry_changed {
        save_provider_registry(&store, &registry)?;
    }
    save_defaults(&defaults_path, &defaults)?;
    Ok(notes)
}
