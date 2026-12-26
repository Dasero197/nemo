//! Lecture, validation et écriture atomique de `defaults.toml`.
use super::*;
use nemo_fs::ReadablePath;

/// Lit et valide `defaults.toml` avec le chargeur de `nemo-config`. En cas
/// d'échec, le message nomme le fichier et la commande qui le répare.
pub(crate) fn load_defaults(path: &Path) -> Result<DefaultsRegistry> {
    prepare_defaults(path)?;
    Ok(nemo_config::load_user_defaults(path)?)
}

/// Erreur de `defaults.toml` portée par `error`, s'il s'agit de cela : ce message
/// est déjà complet et ne doit apparaître qu'une fois.
pub(crate) fn user_defaults_file_error(
    error: &anyhow::Error,
) -> Option<&nemo_config::UserDefaultsFileError> {
    error.chain().find_map(|cause| cause.downcast_ref::<nemo_config::UserDefaultsFileError>())
}

/// Lit `defaults.toml` sans le valider : `defaults reset <clé>` doit pouvoir réparer un
/// fichier qui ne passe plus la validation (clé inconnue, valeur hors bornes).
pub(super) fn read_defaults_unvalidated(path: &Path) -> Result<DefaultsRegistry> {
    prepare_defaults(path)?;
    Ok(nemo_config::read_user_defaults(path)?)
}

/// La syntaxe est vérifiée avant la migration ASR, qui relit le fichier à sa façon :
/// une simple faute de frappe reçoit ainsi le message du chargeur.
fn prepare_defaults(path: &Path) -> Result<()> {
    nemo_config::check_user_defaults_syntax(path)?;
    if let Some(config_directory) = path.parent() {
        nemo_asr::migrate_legacy_configuration(config_directory, path)
            .with_context(|| format!("migration ASR du fichier {}", path.readable()))?;
    }
    Ok(())
}

/// Copie `defaults.toml` avant un reset complet, sans jamais écraser une copie
/// existante ; `None` si le fichier n'existe pas.
pub(super) fn backup_defaults(path: &Path) -> Result<Option<PathBuf>> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error).with_context(|| format!("lecture de {}", path.readable())),
    };
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        bail!(
            "les defaults doivent être un fichier régulier, pas un lien symbolique : {}",
            path.readable()
        );
    }
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .context("nom du fichier de defaults absent")?;
    let stamp = Utc::now().format("%Y%m%dT%H%M%SZ");
    for attempt in 0..100_u32 {
        let candidate = path.with_file_name(if attempt == 0 {
            format!("{name}.{stamp}.bak")
        } else {
            format!("{name}.{stamp}-{attempt}.bak")
        });
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut backup = match options.open(&candidate) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => {
                return Err(error)
                    .with_context(|| format!("création de la copie {}", candidate.readable()));
            }
        };
        let mut source =
            fs::File::open(path).with_context(|| format!("lecture de {}", path.readable()))?;
        io::copy(&mut source, &mut backup).and_then(|_| backup.sync_all()).with_context(|| {
            format!("copie de {} vers {}", path.readable(), candidate.readable())
        })?;
        return Ok(Some(candidate));
    }
    bail!("trop de copies de {} existent déjà pour ce même instant", path.readable())
}

pub(crate) fn save_defaults(path: &Path, defaults: &DefaultsRegistry) -> Result<()> {
    defaults.validate().context("validation des defaults")?;
    let parent = path.parent().context("répertoire parent des defaults absent")?;
    nemo_fs::create_dir_all_private(parent).with_context(|| {
        format!("création du répertoire de configuration {}", parent.readable())
    })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(parent, fs::Permissions::from_mode(0o700)).with_context(|| {
            format!("protection du répertoire de configuration {}", parent.readable())
        })?;
    }
    if let Ok(metadata) = fs::symlink_metadata(path)
        && (metadata.file_type().is_symlink() || !metadata.is_file())
    {
        bail!(
            "refus d'écraser des defaults non réguliers ou un lien symbolique : {}",
            path.readable()
        );
    }
    let serialized = toml::to_string_pretty(defaults).context("sérialisation des defaults")?;
    if serialized.len() as u64 > MAX_PROVIDER_CONFIG_BYTES {
        bail!("le fichier defaults dépasse {MAX_PROVIDER_CONFIG_BYTES} octets");
    }
    nemo_fs::write_atomic(path, serialized.as_bytes(), nemo_fs::Mode::Private)
        .with_context(|| format!("publication des defaults {}", path.readable()))
}

/// Reprend une seule fois, dans `audio.profile`, le profil audio que l'utilisateur
/// avait choisi dans un ancien `defaults.json` (clés retirées
/// `audio.normalization.enhancement` et `cli.audio_enhancement`).
pub(crate) fn migrate_retired_audio_profile(config_directory: &Path) -> Result<Vec<String>> {
    migrate_retired_audio_profile_from(
        config_directory,
        &nemo_config::defaults().retired_audio_profile,
    )
}

/// Fichier du dossier de configuration qui marque la reprise faite ou écartée :
/// l'ancienne clé reste dans le `defaults.json` installé, et sans ce marqueur un
/// `defaults reset` la ferait reprendre à nouveau.
const AUDIO_PROFILE_MIGRATED_MARKER: &str = "audio-profile-migrated";

/// `audio.profile` présent dans `defaults.toml` écarte la reprise : un
/// choix plus récent n'est jamais remplacé. Le marqueur
/// `audio-profile-migrated` consigne la reprise ou cet abandon, pour qu'elle
/// n'ait lieu qu'une fois même après `defaults reset`. Si les deux anciennes clés
/// divergent, celle de la transcription l'emporte et la note nomme l'autre. Un
/// fichier qui ne valide pas n'est pas touché.
pub(crate) fn migrate_retired_audio_profile_from(
    config_directory: &Path,
    retired: &nemo_config::RetiredAudioProfile,
) -> Result<Vec<String>> {
    use nemo_config::RetiredAudioProfile as Retired;
    let candidates = [
        (Retired::TRANSCRIPTION_KEY, retired.transcription.as_deref()),
        (Retired::NORMALIZE_KEY, retired.normalize.as_deref()),
    ];
    let mut chosen = candidates.iter().filter_map(|(key, value)| Some((*key, (*value)?)));
    let Some((key, raw)) = chosen.next() else {
        return Ok(Vec::new());
    };
    let marker = config_directory.join(AUDIO_PROFILE_MIGRATED_MARKER);
    if marker.exists() {
        return Ok(Vec::new());
    }
    let mark_done = || {
        nemo_fs::write_atomic(&marker, b"", nemo_fs::Mode::Private)
            .with_context(|| format!("écriture de {}", marker.readable()))
    };
    let defaults_path = config_directory.join("defaults.toml");
    let mut defaults = read_defaults_unvalidated(&defaults_path)?;
    if defaults.validate().is_err() {
        return Ok(Vec::new());
    }
    if defaults.values.contains_key(nemo_core::AUDIO_PROFILE_KEY) {
        mark_done()?;
        return Ok(Vec::new());
    }
    // Les alias de `AudioEnhancementPreset` sont le vocabulaire de 0.5.2.
    let Ok(profile) = serde_json::from_value::<nemo_core::AudioEnhancementPreset>(
        serde_json::Value::String(raw.to_owned()),
    ) else {
        return Ok(vec![format!(
            "Ancien réglage audio `{key}` = `{raw}` inconnu, ignoré : retire-le de defaults.json, puis choisis un profil avec `nemo config audio set-profile`."
        )]);
    };
    let name = nemo_core::audio_profile_name(profile);
    defaults.values.insert(nemo_core::AUDIO_PROFILE_KEY.to_owned(), name.to_owned());
    save_defaults(&defaults_path, &defaults)?;
    mark_done()?;
    let ignored = match chosen.next() {
        Some((other, value)) if value != raw => format!(" ; `{other}` valait `{value}`, ignoré"),
        _ => String::new(),
    };
    Ok(vec![format!(
        "Ancien réglage audio repris : audio.profile = {name} (depuis `{key}`{ignored}). Modifie-le avec `nemo config audio set-profile`."
    )])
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
    let notes = update_provider_registry(&store, &mut registry, |registry| {
        let mut notes = Vec::new();
        for (key, capability) in [
            ("digest.provider", AiCapability::TextGeneration),
            ("asr.remote.provider", AiCapability::Transcription),
        ] {
            let Some(id) = retired.get(key) else { continue };
            match registry.default_for(capability) {
            Some(current) if current.id == *id => {}
            Some(current) => notes.push(format!(
                "`{key}` = `{id}` retiré : la capacité {capability} garde son défaut `{}` (changer : `{}`).",
                current.id,
                crate::cli::hints::provider_defaults_set(capability.as_str(), Some(id))
            )),
            None if registry.get(id).is_some_and(|profile| profile.supports(capability)) => {
                registry.set_default_for(capability, id)?;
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
        Ok(notes)
    })?;
    save_defaults(&defaults_path, &defaults)?;
    Ok(notes)
}
