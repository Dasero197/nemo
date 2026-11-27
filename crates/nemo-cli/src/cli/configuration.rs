use super::*;

pub(crate) const MAX_PROVIDER_CONFIG_BYTES: u64 = 1024 * 1024;

pub(crate) fn user_config_directory() -> Result<PathBuf> {
    let directories = directories::ProjectDirs::from("org", "Nemo", "Nemo")
        .context("impossible de déterminer le répertoire de configuration utilisateur")?;
    Ok(directories.config_dir().to_path_buf())
}

pub(crate) fn provider_config_path() -> Result<PathBuf> {
    Ok(user_config_directory()?.join("providers.toml"))
}

pub(crate) fn defaults_config_path() -> Result<PathBuf> {
    Ok(user_config_directory()?.join("defaults.toml"))
}

pub(crate) fn load_defaults(path: &Path) -> Result<DefaultsRegistry> {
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
    let defaults: DefaultsRegistry =
        toml::from_str(&raw).with_context(|| format!("analyse des defaults {}", path.display()))?;
    defaults.validate().context("validation des defaults")?;
    Ok(defaults)
}

pub(crate) fn effective_default_value(defaults: &DefaultsRegistry, key: &str) -> Result<String> {
    if let Some(value) = defaults.values.get(key) {
        return Ok(value.clone());
    }
    nemo_config::defaults()
        .user_defaults
        .get(key)
        .cloned()
        .with_context(|| format!("aucune valeur par défaut Nemo livrée pour `{key}`"))
}

pub(crate) fn resolve_digest_detail_level(
    explicit: Option<&str>,
    defaults: &DefaultsRegistry,
) -> Result<DigestDetailLevel> {
    let value = match explicit {
        Some(value) => value.to_owned(),
        None => effective_default_value(defaults, "digest.detail_level")?,
    };
    DigestDetailLevel::parse(&value)
        .with_context(|| format!("niveau de détail digest invalide : `{value}`"))
}

pub(crate) fn resolve_quiz_settings(args: &QuizArgs, defaults: &DefaultsRegistry) -> Result<(usize, u32)> {
    let count = match args.count {
        Some(count) => count,
        None => effective_default_value(defaults, "quiz.count")?
            .parse::<usize>()
            .context("quiz.count invalide")?,
    };
    let repeat_after_days = match args.repeat_after_days {
        Some(days) => days,
        None => effective_default_value(defaults, "quiz.repeat_after_days")?
            .parse::<u32>()
            .context("quiz.repeat_after_days invalide")?,
    };
    Ok((count, repeat_after_days))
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

pub(crate) fn apply_digest_profile_defaults(
    profile: &mut ProviderProfile,
    explicit_model: Option<&str>,
    defaults: &DefaultsRegistry,
) -> Result<()> {
    // Le modèle et ses capacités forment une seule identité de profil. Un
    // override de modèle sans capacités déclarées dans ce même profil ferait
    // calculer les budgets sur le mauvais modèle : on le refuse donc explicitement.
    if let Some(model) = explicit_model {
        if model != profile.model {
            bail!(
                "le modèle `{model}` diffère du modèle `{}` enregistré dans le profil `{}` ; crée ou mets à jour un profil provider dédié avec ses propres capacités et ratios, puis sélectionne-le avec `--provider`",
                profile.model,
                profile.id,
            );
        }
    }
    if let Some(model) = defaults.values.get("digest.model") {
        if model != &profile.model {
            bail!(
                "digest.model est obsolète : le modèle doit être défini dans le profil provider `{}` avec ses propres capacités ; supprime ce default avec `nemo config defaults reset digest.model`",
                profile.id,
            );
        }
    }
    apply_digest_non_model_defaults(profile, defaults)
}

/// Applique les defaults transversaux à chaque route de fallback, sans jamais
/// remplacer le modèle propre à cette route par le modèle du profil principal.
pub(crate) fn apply_digest_non_model_defaults(
    profile: &mut ProviderProfile,
    defaults: &DefaultsRegistry,
) -> Result<()> {
    if let Some(value) = defaults.values.get("digest.temperature") {
        profile.temperature =
            value.parse::<f32>().context("digest.temperature invalide dans les defaults")?;
    }
    if let Some(value) = defaults.values.get("digest.timeout_seconds") {
        profile.timeout_seconds =
            value.parse::<u64>().context("digest.timeout_seconds invalide dans les defaults")?;
    }
    profile.validate().context("profil fournisseur invalide après application des defaults")?;
    Ok(())
}

pub(crate) fn validate_default_value(key: &str, value: &str, registry: &ProviderRegistry) -> Result<()> {
    match key {
        "vault.path" => {
            let path = Path::new(value);
            if !path.is_absolute() {
                bail!("vault.path doit être un chemin absolu");
            }
        }
        "digest.provider" => {
            if registry.get(value).is_none() {
                bail!(
                    "profil fournisseur `{value}` introuvable ; consulte `nemo config providers list`"
                );
            }
        }
        "digest.model" => {
            bail!(
                "digest.model est obsolète : renseigne le modèle directement dans `nemo config providers add` ; chaque modèle doit partager son profil avec ses propres capacités et ratios"
            );
        }
        "digest.detail_level" => {
            if !matches!(value, "concise" | "standard" | "detailed") {
                bail!("digest.detail_level doit valoir concise, standard ou detailed");
            }
        }
        "question_generation.max_questions" => {
            let count = value
                .parse::<usize>()
                .context("question_generation.max_questions doit être un entier")?;
            if !(1..=500).contains(&count) {
                bail!("question_generation.max_questions doit être compris entre 1 et 500");
            }
        }
        "quiz.count" => {
            let count = value.parse::<usize>().context("quiz.count doit être un entier")?;
            if !(1..=100).contains(&count) {
                bail!("quiz.count doit être compris entre 1 et 100");
            }
        }
        "quiz.repeat_after_days" => {
            let days = value
                .parse::<u32>()
                .context("quiz.repeat_after_days doit être un entier")?;
            if days > 365 {
                bail!("quiz.repeat_after_days doit être compris entre 0 et 365");
            }
        }
        "transcription.model" => {
            if value.trim().is_empty() || value.chars().any(char::is_control) {
                bail!("la référence de modèle est invalide");
            }
        }
        "digest.temperature" => {
            let temperature =
                value.parse::<f32>().context("digest.temperature doit être un nombre")?;
            if !temperature.is_finite() || !(0.0..=2.0).contains(&temperature) {
                bail!("digest.temperature doit être comprise entre 0 et 2");
            }
        }
        "digest.max_output_tokens" => {
            bail!(
                "digest.max_output_tokens est obsolète : configure les capacités et ratios avec `nemo config providers set-model-limits` et `set-digest-ratios`"
            );
        }
        "digest.timeout_seconds" => {
            let seconds =
                value.parse::<u64>().context("digest.timeout_seconds doit être un entier")?;
            if !(1..=600).contains(&seconds) {
                bail!("digest.timeout_seconds doit être compris entre 1 et 600");
            }
        }
        "transcription.language" => {
            let normalized = value.trim();
            if normalized != "auto"
                && (normalized.len() < 2
                    || normalized.len() > 16
                    || !normalized.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-'))
            {
                bail!("langue invalide ; utilise auto, fr, en, pt ou un code de langue court");
            }
        }
        "transcription.threads" => {
            let threads =
                value.parse::<usize>().context("transcription.threads doit être un entier")?;
            if !(1..=64).contains(&threads) {
                bail!("transcription.threads doit être compris entre 1 et 64");
            }
        }
        "extract.ocr" => {
            if !matches!(value, "true" | "false") {
                bail!("extract.ocr doit valoir true ou false");
            }
        }
        "extract.ocr_languages" => {
            validate_ocr_languages(value)?;
        }
        _ => bail!("clé de default non prise en charge : {key}"),
    }
    Ok(())
}

pub(crate) fn validate_ocr_languages(value: &str) -> Result<&'static str> {
    match value {
        "fra" => Ok("fra"),
        "eng" => Ok("eng"),
        "fra+eng" => Ok("fra+eng"),
        _ => bail!("langues OCR autorisées : fra, eng, fra+eng"),
    }
}

pub(crate) fn resolve_boolean_option(
    explicit_yes: bool,
    explicit_no: bool,
    configured: Option<&str>,
    fallback: bool,
) -> Result<bool> {
    if explicit_yes && explicit_no {
        bail!("--ocr et --no-ocr sont mutuellement exclusifs");
    }
    if explicit_yes {
        return Ok(true);
    }
    if explicit_no {
        return Ok(false);
    }
    match configured {
        Some("true") => Ok(true),
        Some("false") => Ok(false),
        Some(_) => bail!("valeur boolean invalide dans les defaults"),
        None => Ok(fallback),
    }
}

pub(crate) fn run_defaults_config(command: DefaultsCommand, json: bool) -> Result<()> {
    if matches!(command, DefaultsCommand::List) {
        let registry = load_provider_registry(&provider_config_path()?)?;
        let provider_ids = registry
            .providers
            .iter()
            .map(|profile| profile.id.as_str())
            .collect::<Vec<_>>();
        let fields = serde_json::json!([
            {"key":"vault.path","type":"chemin","accepted":"chemin absolu"},
            {"key":"digest.provider","type":"identifiant","accepted":provider_ids,"constraint":"ID d'un profil configuré"},
            {"key":"digest.detail_level","type":"enum","accepted":["concise","standard","detailed"]},
            {"key":"digest.temperature","type":"nombre","accepted":"nombre fini entre 0 et 2"},
            {"key":"digest.timeout_seconds","type":"entier","accepted":"1 à 600"},
            {"key":"question_generation.max_questions","type":"entier","accepted":"1 à 500"},
            {"key":"quiz.count","type":"entier","accepted":"1 à 100"},
            {"key":"quiz.repeat_after_days","type":"entier","accepted":"0 à 365"},
            {"key":"transcription.model","type":"texte","accepted":"référence non vide sans caractère de contrôle"},
            {"key":"transcription.language","type":"code de langue","accepted":"auto ou code alphanumérique de 2 à 16 caractères avec tirets"},
            {"key":"transcription.threads","type":"entier","accepted":"1 à 64"},
            {"key":"extract.ocr","type":"booléen","accepted":["true","false"]},
            {"key":"extract.ocr_languages","type":"enum","accepted":["fra","eng","fra+eng"]},
            {"key":"digest.model","type":"obsolète","accepted":"non modifiable ; configurer le modèle dans le profil fournisseur"},
            {"key":"digest.max_output_tokens","type":"obsolète","accepted":"non modifiable ; configurer les capacités dans le profil fournisseur"}
        ]);
        if json {
            emit(true, &fields)?;
        } else {
            let rows = fields
                .as_array()
                .context("catalogue des defaults invalide")?
                .iter()
                .map(|field| {
                    let accepted = field
                        .get("accepted")
                        .context("valeur acceptée absente")?;
                    let accepted = match accepted {
                        serde_json::Value::Array(values) => values
                            .iter()
                            .map(|value| {
                                value
                                    .as_str()
                                    .map_or_else(|| value.to_string(), str::to_owned)
                            })
                            .collect::<Vec<_>>()
                            .join(", "),
                        serde_json::Value::String(value) => value.clone(),
                        value => value.to_string(),
                    };
                    let constraint = field
                        .get("constraint")
                        .and_then(serde_json::Value::as_str)
                        .map_or_else(String::new, |value| format!(" ({value})"));
                    let key = field
                        .get("key")
                        .and_then(serde_json::Value::as_str)
                        .context("clé de default absente")?;
                    let value_type = field
                        .get("type")
                        .and_then(serde_json::Value::as_str)
                        .context("type de default absent")?;
                    Ok(vec![
                        key.to_owned(),
                        value_type.to_owned(),
                        format!("{accepted}{constraint}"),
                    ])
                })
                .collect::<Result<Vec<_>>>()?;
            let mut model = nemo_core::PresentationModel::with_title("Defaults configurables");
            let mut table = nemo_core::PresentationTable::new(["Clé", "Type", "Valeur"]);
            for row in rows {
                table.add_row(row);
            }
            model.add_table(table);
            emit_presentation(false, &model)?;
        }
        return Ok(());
    }
    let defaults_path = defaults_config_path()?;
    let providers_path = provider_config_path()?;
    let registry = load_provider_registry(&providers_path)?;
    let mut defaults = load_defaults(&defaults_path)?;
    match command {
        DefaultsCommand::List => bail!("la liste des defaults n'a pas été traitée"),
        DefaultsCommand::Show => {
            let digest_detail_level = effective_default_value(&defaults, "digest.detail_level")?;
            let question_generation_max_questions =
                effective_default_value(&defaults, "question_generation.max_questions")?;
            let quiz_count = effective_default_value(&defaults, "quiz.count")?;
            let quiz_repeat_after_days =
                effective_default_value(&defaults, "quiz.repeat_after_days")?;
            let available =
                registry.providers.iter().map(|profile| profile.id.clone()).collect::<Vec<_>>();
            let effective_provider = if available.is_empty() {
                serde_json::json!({"value": null, "source": "none", "detail": "aucun fournisseur configuré"})
            } else {
                match defaults.resolve(
                    "digest.provider",
                    None,
                    registry.default_provider.as_deref(),
                    &available,
                ) {
                    Ok(resolved) => {
                        serde_json::json!({"value": resolved.value, "source": resolved.source})
                    }
                    Err(error) => {
                        serde_json::json!({"value": null, "source": "ambiguous_or_missing", "detail": error.to_string()})
                    }
                }
            };
            let result = serde_json::json!({
                "config_file": defaults_path.display().to_string(),
                "configured": defaults.values.clone(),
                "effective": {
                    "vault.path": defaults.values.get("vault.path").cloned().unwrap_or_else(|| "non configuré".to_owned()),
                    "digest.provider": effective_provider.clone(),
                    "digest.model": "obsolète (ignoré) — modèle stocké dans le profil fournisseur",
                    "digest.detail_level": digest_detail_level,
                    "digest.temperature": defaults.values.get("digest.temperature").cloned().unwrap_or_else(|| effective_provider.get("value").and_then(serde_json::Value::as_str).and_then(|id| registry.get(id)).map(|profile| profile.temperature.to_string()).unwrap_or_else(|| format!("{} (profil)", nemo_config::defaults().llm.generation.temperature))),
                    "digest.max_output_tokens": "obsolète (ignoré) — budgets calculés depuis le profil fournisseur",
                    "digest.timeout_seconds": defaults.values.get("digest.timeout_seconds").cloned().unwrap_or_else(|| effective_provider.get("value").and_then(serde_json::Value::as_str).and_then(|id| registry.get(id)).map(|profile| profile.timeout_seconds.to_string()).unwrap_or_else(|| format!("{} (profil)", nemo_config::defaults().llm.generation.timeout_seconds))),
                    "question_generation.max_questions": question_generation_max_questions,
                    "quiz.count": quiz_count,
                    "quiz.repeat_after_days": quiz_repeat_after_days,
                    "transcription.model": defaults.values.get("transcription.model").cloned().or_else(|| std::env::var("NEMO_WHISPER_MODEL").ok()).unwrap_or_else(|| "non configuré".to_owned()),
                    "transcription.language": defaults.values.get("transcription.language").cloned().unwrap_or_else(|| nemo_config::defaults().transcription.language.clone()),
                    "transcription.threads": defaults.values.get("transcription.threads").cloned().unwrap_or_else(|| nemo_config::defaults().transcription.threads.to_string()),
                    "extract.ocr": defaults.values.get("extract.ocr").cloned().unwrap_or_else(|| nemo_config::defaults().document_extraction.ocr.to_string()),
                    "extract.ocr_languages": defaults.values.get("extract.ocr_languages").cloned().unwrap_or_else(|| nemo_config::defaults().document_extraction.ocr_languages.clone()),
                },
            });
            if json {
                emit(true, &result)?;
            } else {
                crate::nemo_println!("Defaults configurés (distincts du contexte courant)");
                if defaults.values.is_empty() {
                    crate::nemo_println!("  Aucun default explicite configuré.");
                } else {
                    for (key, value) in &defaults.values {
                        crate::nemo_println!("  {key} = {value}");
                    }
                }
                match effective_provider.get("value").and_then(serde_json::Value::as_str) {
                    Some(value) => crate::nemo_println!(
                        "Fournisseur digest effectif : {value} ({})",
                        effective_provider["source"].as_str().unwrap_or("unknown")
                    ),
                    None => crate::nemo_println!(
                        "Fournisseur digest effectif : non résolu — {}",
                        effective_provider["detail"].as_str().unwrap_or("configure un default")
                    ),
                }
                crate::nemo_println!(
                    "Vault effectif : {}",
                    result["effective"]["vault.path"].as_str().unwrap_or("non configuré")
                );
                crate::nemo_println!(
                    "Digest : modèle {} · température {} · budgets issus du profil provider · timeout {} s",
                    result["effective"]["digest.model"].as_str().unwrap_or("—"),
                    result["effective"]["digest.temperature"].as_str().unwrap_or("—"),
                    result["effective"]["digest.timeout_seconds"].as_str().unwrap_or("—")
                );
                crate::nemo_println!(
                    "Digest : détail {}",
                    result["effective"]["digest.detail_level"].as_str().unwrap_or(
                        nemo_config::defaults()
                            .user_defaults
                            .get("digest.detail_level")
                            .map(String::as_str)
                            .unwrap_or("")
                    )
                );
                crate::nemo_println!(
                    "Enrichissement : au plus {} questions candidates par génération",
                    result["effective"]["question_generation.max_questions"].as_str().unwrap_or(
                        nemo_config::defaults()
                            .user_defaults
                            .get("question_generation.max_questions")
                            .map(String::as_str)
                            .unwrap_or("")
                    )
                );
                crate::nemo_println!(
                    "Quiz : {} questions · répétition après {} jour(s)",
                    result["effective"]["quiz.count"].as_str().unwrap_or(
                        nemo_config::defaults()
                            .user_defaults
                            .get("quiz.count")
                            .map(String::as_str)
                            .unwrap_or("")
                    ),
                    result["effective"]["quiz.repeat_after_days"].as_str().unwrap_or(
                        nemo_config::defaults()
                            .user_defaults
                            .get("quiz.repeat_after_days")
                            .map(String::as_str)
                            .unwrap_or("")
                    )
                );
                crate::nemo_println!(
                    "Transcription : modèle {} · {} threads · langue {}",
                    result["effective"]["transcription.model"].as_str().unwrap_or("—"),
                    result["effective"]["transcription.threads"].as_str().unwrap_or("—"),
                    result["effective"]["transcription.language"]
                        .as_str()
                        .unwrap_or(nemo_config::defaults().transcription.language.as_str())
                );
                crate::nemo_println!(
                    "OCR : {} · langues : {}",
                    result["effective"]["extract.ocr"].as_str().unwrap_or("—"),
                    result["effective"]["extract.ocr_languages"].as_str().unwrap_or(
                        nemo_config::defaults().document_extraction.ocr_languages.as_str()
                    )
                );
            }
        }
        DefaultsCommand::Set { key, value } => {
            validate_default_value(&key, &value, &registry)?;
            defaults.set(&key, &value)?;
            save_defaults(&defaults_path, &defaults)?;
            emit(
                json,
                &serde_json::json!({"status":"saved", "key":key, "value":value, "config":defaults_path.display().to_string()}),
            )?;
        }
        DefaultsCommand::Reset { key } => {
            let reset_provider = key.as_deref().is_none_or(|value| value == "digest.provider");
            defaults.reset(key.as_deref())?;
            if reset_provider {
                let mut registry = registry;
                registry.clear_default();
                save_provider_registry(&providers_path, &registry)?;
            }
            save_defaults(&defaults_path, &defaults)?;
            emit(
                json,
                &serde_json::json!({"status":"reset", "key":key, "remaining":defaults.values}),
            )?;
        }
    }
    Ok(())
}

pub(crate) fn load_provider_registry(path: &Path) -> Result<ProviderRegistry> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(ProviderRegistry::default());
        }
        Err(error) => return Err(error).with_context(|| format!("lecture de {}", path.display())),
    };
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        bail!(
            "le registre fournisseur doit être un fichier régulier, pas un lien symbolique : {}",
            path.display()
        );
    }
    if metadata.len() > MAX_PROVIDER_CONFIG_BYTES {
        bail!("le registre fournisseur dépasse {MAX_PROVIDER_CONFIG_BYTES} octets");
    }
    let raw = fs::read_to_string(path)
        .with_context(|| format!("lecture UTF-8 du registre fournisseur {}", path.display()))?;
    let mut registry: ProviderRegistry = toml::from_str(&raw)
        .with_context(|| format!("analyse du registre fournisseur {}", path.display()))?;
    let config_directory =
        fs::canonicalize(path.parent().context("répertoire du registre fournisseur absent")?)
            .with_context(|| format!("résolution du répertoire de {}", path.display()))?;
    for profile in &mut registry.providers {
        if let Some(tokenizer_file) = profile.model_contract.tokenizer.tokenizer_file.as_mut() {
            let tokenizer_path = Path::new(tokenizer_file);
            if tokenizer_path.is_relative() {
                *tokenizer_file =
                    config_directory.join(tokenizer_path).to_string_lossy().into_owned();
            }
        }
    }
    registry.validate().context("validation du registre fournisseur")?;
    Ok(registry)
}

pub(crate) fn save_provider_registry(path: &Path, registry: &ProviderRegistry) -> Result<()> {
    registry.validate().context("validation du registre fournisseur")?;
    let parent = path.parent().context("répertoire parent du registre absent")?;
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
                "refus d'écraser un registre non régulier ou un lien symbolique : {}",
                path.display()
            );
        }
    }
    let config_directory = fs::canonicalize(parent)
        .with_context(|| format!("résolution du répertoire {}", parent.display()))?;
    let mut serializable_registry = registry.clone();
    for profile in &mut serializable_registry.providers {
        if let Some(tokenizer_file) = profile.model_contract.tokenizer.tokenizer_file.as_mut() {
            let tokenizer_path = Path::new(tokenizer_file);
            if tokenizer_path.is_absolute() {
                if let Ok(relative_path) = tokenizer_path.strip_prefix(&config_directory) {
                    *tokenizer_file = relative_path.to_string_lossy().into_owned();
                }
            }
        }
    }
    let serialized = toml::to_string_pretty(&serializable_registry)
        .context("sérialisation du registre fournisseur")?;
    if serialized.len() as u64 > MAX_PROVIDER_CONFIG_BYTES {
        bail!("le registre fournisseur dépasse {MAX_PROVIDER_CONFIG_BYTES} octets");
    }
    let nonce = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let temporary = parent.join(format!(".providers-{}-{nonce}.partial", std::process::id()));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let result = (|| -> Result<()> {
        let mut file = options
            .open(&temporary)
            .with_context(|| format!("création du registre temporaire {}", temporary.display()))?;
        file.write_all(serialized.as_bytes())?;
        file.sync_all()?;
        fs::rename(&temporary, path)
            .with_context(|| format!("publication du registre {}", path.display()))?;
        if let Ok(directory) = fs::File::open(parent) {
            let _ = directory.sync_all();
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

pub(crate) fn format_provider_tokens(tokens: Option<u64>, fallback: &str) -> String {
    let Some(tokens) = tokens else {
        return fallback.to_owned();
    };
    let digits = tokens.to_string();
    let mut grouped = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, digit) in digits.chars().rev().enumerate() {
        if index > 0 && index % 3 == 0 {
            grouped.push(' ');
        }
        grouped.push(digit);
    }
    grouped.chars().rev().collect()
}

pub(crate) fn format_provider_token_pair(input: Option<u32>, output: Option<u32>) -> String {
    format!(
        "{} / {}",
        format_provider_tokens(input.map(u64::from), "—"),
        format_provider_tokens(output.map(u64::from), "—")
    )
}

pub(crate) fn provider_summary_presentation(
    profiles: &[ProviderProfile],
    default_provider: Option<&str>,
) -> nemo_core::PresentationModel {
    let capacity_rows = profiles
        .iter()
        .map(|profile| {
            vec![
                profile.id.clone(),
                if default_provider.is_some_and(|id| id.eq_ignore_ascii_case(&profile.id)) {
                    "Oui".to_owned()
                } else {
                    "—".to_owned()
                },
                profile.kind.as_str().to_owned(),
                profile.model.clone(),
                format_provider_tokens(profile.max_context_tokens.map(u64::from), "non déclaré"),
                format_provider_tokens(
                    profile.max_input_tokens.map(u64::from),
                    if profile.max_context_tokens.is_some() {
                        "comme contexte"
                    } else {
                        "non déclaré"
                    },
                ),
                format_provider_tokens(
                    profile.max_supported_output_tokens.map(u64::from),
                    "non déclaré",
                ),
            ]
        })
        .collect::<Vec<_>>();
    let safety_rows = profiles
        .iter()
        .map(|profile| {
            let usable = BudgetEngine::usable(profile);
            vec![
                profile.id.clone(),
                format!("{:?}", profile.model_contract.context_accounting),
                format!(
                    "{} % / {} %",
                    profile.model_contract.context_utilization_percent,
                    profile.model_contract.output_utilization_percent
                ),
                match &usable {
                    Ok(budgets) => format_provider_token_pair(
                        Some(budgets.safe_input_tokens),
                        Some(budgets.safe_output_tokens),
                    ),
                    Err(error) => format!("Erreur: {error}"),
                },
                format!(
                    "{} / {}",
                    format_provider_tokens(
                        Some(u64::from(profile.model_contract.context_safety_reserve_tokens)),
                        "0"
                    ),
                    format_provider_tokens(
                        Some(u64::from(profile.model_contract.output_safety_reserve_tokens)),
                        "0"
                    )
                ),
                format!("{} %", profile.model_contract.max_estimation_error_percent),
            ]
        })
        .collect::<Vec<_>>();
    let digest_rows = profiles
        .iter()
        .map(|profile| {
            let budgets = profile.digest_token_budgets();
            vec![
                profile.id.clone(),
                match &budgets {
                    Ok(budgets) => format_provider_token_pair(
                        Some(budgets.single_shot_input_tokens),
                        Some(budgets.single_shot_output_tokens),
                    ),
                    Err(error) => format!("Erreur: {error}"),
                },
                match &budgets {
                    Ok(budgets) => format_provider_token_pair(
                        Some(budgets.map_input_tokens),
                        Some(budgets.map_output_tokens),
                    ),
                    Err(error) => format!("Erreur: {error}"),
                },
                match &budgets {
                    Ok(budgets) => format_provider_token_pair(
                        Some(budgets.reduce_input_tokens),
                        Some(budgets.reduce_output_tokens),
                    ),
                    Err(_) => "—".to_owned(),
                },
                match &budgets {
                    Ok(budgets) => {
                        format_provider_tokens(Some(u64::from(budgets.map_output_retry_cap)), "—")
                    }
                    Err(_) => "—".to_owned(),
                },
                match &budgets {
                    Ok(budgets) => {
                        if budgets.reduce_max_children == u32::MAX {
                            "illimité".to_owned()
                        } else {
                            budgets.reduce_max_children.to_string()
                        }
                    }
                    Err(_) => "—".to_owned(),
                },
            ]
        })
        .collect::<Vec<_>>();
    let tokenizer_rows = profiles
        .iter()
        .map(|profile| {
            let tokenizer = &profile.model_contract.tokenizer;
            vec![
                profile.id.clone(),
                format!(
                    "{:?} / {:?} ±{} %",
                    tokenizer.backend, tokenizer.counting_scope, tokenizer.uncertainty_percent
                ),
                format!(
                    "{} / {}",
                    tokenizer.encoding.as_deref().unwrap_or("—"),
                    tokenizer.revision.as_deref().unwrap_or("—")
                ),
                tokenizer.sha256.as_deref().unwrap_or("—").to_owned(),
                if tokenizer.allow_estimator_fallback {
                    "Oui".to_owned()
                } else {
                    "Non".to_owned()
                },
                format!(
                    "{} fixe + {} / message + {} / outil",
                    format_provider_tokens(
                        Some(u64::from(
                            profile.model_contract.request_accounting.fixed_overhead_tokens,
                        )),
                        "0",
                    ),
                    format_provider_tokens(
                        Some(u64::from(
                            profile.model_contract.request_accounting.per_message_overhead_tokens,
                        )),
                        "0"
                    ),
                    format_provider_tokens(
                        Some(u64::from(
                            profile.model_contract.request_accounting.per_tool_overhead_tokens,
                        )),
                        "0"
                    )
                ),
            ]
        })
        .collect::<Vec<_>>();
    let endpoint_rows = profiles
        .iter()
        .map(|profile| {
            vec![
                profile.id.clone(),
                profile.effective_base_url().to_owned(),
                profile.credential_env.as_deref().map_or_else(
                    || "Trousseau système".to_owned(),
                    |variable| format!("Trousseau système, puis {variable}"),
                ),
            ]
        })
        .collect::<Vec<_>>();
    let runtime_rows = profiles
        .iter()
        .map(|profile| {
            vec![
                profile.id.clone(),
                profile
                    .runtime
                    .max_requests_per_minute
                    .map_or_else(|| "non configuré".to_owned(), |value| value.to_string()),
                profile.runtime.max_tokens_per_minute.map_or_else(
                    || "non configuré".to_owned(),
                    |value| format_provider_tokens(Some(value), "non configuré"),
                ),
                profile.runtime.max_concurrent_requests.to_string(),
                format!(
                    "{}–{} s",
                    profile.runtime.cooldown_base_seconds, profile.runtime.cooldown_max_seconds
                ),
                if profile.fallback_profiles.is_empty() {
                    "—".to_owned()
                } else {
                    profile.fallback_profiles.join(" → ")
                },
            ]
        })
        .collect::<Vec<_>>();

    let mut model = nemo_core::PresentationModel::with_title("Profils fournisseurs");
    add_provider_summary_table(
        &mut model,
        "Capacités des profils",
        &["Profil", "Défaut", "Fournisseur", "Modèle", "Contexte", "Entrée max", "Sortie max"],
        &capacity_rows,
    );
    add_provider_summary_table(
        &mut model,
        "Budgets sûrs et utilisation",
        &[
            "Profil",
            "Comptabilisation",
            "Util. contexte / sortie",
            "Entrée / sortie sûres",
            "Réserves entrée / sortie",
            "Incertitude max",
        ],
        &safety_rows,
    );
    add_provider_summary_table(
        &mut model,
        "Budgets Digest calculés (entrée / sortie)",
        &["Profil", "One-Shot", "Map", "Reduce", "Retry sortie Map", "Fan-in Reduce"],
        &digest_rows,
    );
    add_provider_summary_table(
        &mut model,
        "Tokenizer et comptabilisation de requête",
        &[
            "Profil",
            "Backend / portée / incertitude",
            "Encodage / révision",
            "SHA-256 vocabulaire",
            "Fallback estimateur",
            "Overhead requête",
        ],
        &tokenizer_rows,
    );
    add_provider_summary_table(
        &mut model,
        "Endpoint et identifiants",
        &["Profil", "Endpoint", "Source d'identifiant"],
        &endpoint_rows,
    );
    add_provider_summary_table(
        &mut model,
        "Quotas runtime et reprises",
        &["Profil", "RPM local", "TPM local", "Concurrence", "Cooldown local", "Fallbacks"],
        &runtime_rows,
    );
    model
}

fn add_provider_summary_table(
    model: &mut nemo_core::PresentationModel,
    title: &str,
    headers: &[&str],
    rows: &[Vec<String>],
) {
    model.add_heading(title);
    let mut table = nemo_core::PresentationTable::new(headers.iter().copied());
    for row in rows {
        table.add_row(row.iter().cloned());
    }
    model.add_table(table);
}

pub(crate) fn run_provider_config(command: ProviderConfigCommand, json: bool) -> Result<()> {
    let path = provider_config_path()?;
    let defaults_path = defaults_config_path()?;
    let mut registry = load_provider_registry(&path)?;
    let mut defaults = load_defaults(&defaults_path)?;
    match command {
        ProviderConfigCommand::Inspect { provider } => {
            let profile = registry
                .providers
                .iter()
                .find(|profile| profile.id.eq_ignore_ascii_case(&provider))
                .ok_or_else(|| anyhow::anyhow!("profil fournisseur `{provider}` introuvable"))?;
            profile.validate().context("contrat fournisseur invalide")?;
            let budgets = BudgetEngine::usable(profile).map_err(|error| anyhow::anyhow!(error))?;
            let report = serde_json::json!({
                "provider_profile": profile,
                "usable_budgets": budgets,
                "model_contract": profile.model_contract,
            });
            if json {
                emit(true, &report)?;
            } else {
                let mut model = provider_summary_presentation(
                    std::slice::from_ref(profile),
                    Some(&profile.id),
                );
                model.add_heading("Configuration détaillée");
                let details = serde_json::json!({
                    "provider_profile": profile,
                    "usable_budgets": budgets,
                });
                let details_model = presentation::presentation_model(&details);
                model.sections.extend(details_model.sections);
                emit_presentation(false, &model)?;
            }
        }
        ProviderConfigCommand::List => {
            if json {
                emit(true, &registry)?;
            } else if registry.providers.is_empty() {
                crate::nemo_println!(
                    "Aucun fournisseur configuré. Utilise `nemo config providers add --help`."
                );
            } else {
                let marked_default = defaults
                    .values
                    .get("digest.provider")
                    .or(registry.default_provider.as_ref())
                    .map(String::as_str)
                    .or_else(|| {
                        registry
                            .providers
                            .first()
                            .filter(|_| registry.providers.len() == 1)
                            .map(|profile| profile.id.as_str())
                    });
                let model = provider_summary_presentation(&registry.providers, marked_default);
                emit_presentation(false, &model)?;
            }
        }
        ProviderConfigCommand::Add {
            id,
            kind,
            model,
            base_url,
            api_key_env,
            timeout_seconds,
            max_context_tokens,
            max_supported_output_tokens,
            temperature,
            default,
        } => {
            let kind = ProviderKind::from_str(&kind).context("type de fournisseur invalide")?;
            let existing = registry.get(&id).cloned();
            let configured_endpoint = base_url
                .as_deref()
                .unwrap_or_else(|| kind.default_base_url())
                .trim_end_matches('/');
            let mut profile = ProviderProfile::new(id, kind, model);
            if let Some(existing) = existing {
                // Une mise à jour des champs exposés par `add` ne doit pas effacer
                // les réglages de fallback/retry, qui ont leurs propres commandes.
                // En revanche, les capacités sont invalidées dès que le modèle,
                // le protocole ou l'endpoint change : elles ne sont pas transférables.
                let same_model_target = existing.kind == kind
                    && existing.model == profile.model
                    && existing.effective_base_url() == configured_endpoint;
                profile.retry_policy = existing.retry_policy;
                profile.fallback_profiles = existing.fallback_profiles;
                if same_model_target {
                    profile.max_context_tokens = existing.max_context_tokens;
                    profile.max_input_tokens = existing.max_input_tokens;
                    profile.max_supported_output_tokens = existing.max_supported_output_tokens;
                    profile.model_contract = existing.model_contract;
                }
                profile.digest_budget_ratios = existing.digest_budget_ratios;
                profile.runtime = existing.runtime;
            }
            profile.base_url = base_url;
            profile.credential_env = api_key_env;
            profile.timeout_seconds = timeout_seconds;
            // Les anciennes limites absolues sont ignorées : le Digest calcule
            // ses budgets depuis les capacités et ratios du profil.
            profile.legacy_max_output_tokens = None;
            profile.max_context_tokens = max_context_tokens.or(profile.max_context_tokens);
            profile.max_supported_output_tokens =
                max_supported_output_tokens.or(profile.max_supported_output_tokens);
            profile.temperature = temperature;
            let profile_id = profile.id.clone();
            registry.upsert(profile)?;
            if default {
                registry.set_default(&profile_id)?;
                defaults.set("digest.provider", &profile_id)?;
            }
            save_provider_registry(&path, &registry)?;
            if default {
                save_defaults(&defaults_path, &defaults)?;
            }
            emit(
                json,
                &serde_json::json!({
                    "status": "saved",
                    "config": path.display().to_string(),
                    "registry": registry,
                    "defaults": defaults.values,
                }),
            )?;
        }
        ProviderConfigCommand::Remove { id } => {
            registry.remove(&id)?;
            defaults.remove_value("digest.provider", &id);
            save_provider_registry(&path, &registry)?;
            save_defaults(&defaults_path, &defaults)?;
            emit(
                json,
                &serde_json::json!({"status":"removed", "id":id, "registry":registry, "defaults":defaults.values}),
            )?;
        }
        ProviderConfigCommand::Use { id } => {
            registry.set_default(&id)?;
            defaults.set("digest.provider", &id)?;
            save_provider_registry(&path, &registry)?;
            save_defaults(&defaults_path, &defaults)?;
            emit(
                json,
                &serde_json::json!({"status":"selected", "default_provider":id, "registry":registry, "defaults":defaults.values}),
            )?;
        }
        ProviderConfigCommand::SetFallbacks { id, fallback_profiles } => {
            let profile = registry
                .providers
                .iter_mut()
                .find(|profile| profile.id == id)
                .with_context(|| format!("profil fournisseur `{id}` introuvable"))?;
            profile.fallback_profiles = fallback_profiles;
            registry.validate().context("validation de la chaîne fallback")?;
            save_provider_registry(&path, &registry)?;
            emit(
                json,
                &serde_json::json!({
                    "status": "fallbacks_saved",
                    "profile": id,
                    "fallback_profiles": registry.get(&id).map(|profile| profile.fallback_profiles.clone()).unwrap_or_default(),
                    "registry": registry,
                }),
            )?;
        }
        ProviderConfigCommand::SetContextLimit { id, tokens } => {
            let profile = registry
                .providers
                .iter_mut()
                .find(|profile| profile.id == id)
                .with_context(|| format!("profil fournisseur `{id}` introuvable"))?;
            profile.max_context_tokens = tokens;
            registry
                .validate()
                .context("validation de la limite de contexte et des chaînes fallback")?;
            save_provider_registry(&path, &registry)?;
            emit(
                json,
                &serde_json::json!({
                    "status": "context_limit_saved",
                    "profile": id,
                    "max_context_tokens": tokens,
                    "registry": registry,
                }),
            )?;
        }
        ProviderConfigCommand::SetModelLimits {
            id,
            max_context_tokens,
            max_input_tokens,
            max_output_capacity_tokens,
            context_accounting,
            context_utilization_percent,
            output_utilization_percent,
            max_estimation_error_percent,
            context_safety_reserve_tokens,
            output_safety_reserve_tokens,
        } => {
            if max_context_tokens.is_none()
                && max_input_tokens.is_none()
                && max_output_capacity_tokens.is_none()
                && context_accounting.is_none()
                && context_utilization_percent.is_none()
                && output_utilization_percent.is_none()
                && max_estimation_error_percent.is_none()
                && context_safety_reserve_tokens.is_none()
                && output_safety_reserve_tokens.is_none()
            {
                bail!("indique au moins une capacité ou politique à modifier");
            }
            let profile = registry
                .providers
                .iter_mut()
                .find(|profile| profile.id == id)
                .with_context(|| format!("profil fournisseur `{id}` introuvable"))?;
            if let Some(context) = max_context_tokens {
                profile.max_context_tokens = Some(context);
            }
            if let Some(input) = max_input_tokens {
                profile.max_input_tokens = Some(input);
            }
            if let Some(output) = max_output_capacity_tokens {
                profile.max_supported_output_tokens = Some(output);
            }
            if let Some(accounting) = context_accounting {
                profile.model_contract.context_accounting =
                    ProviderContextAccounting::from_str(&accounting)
                        .context("mode de comptabilisation du contexte invalide")?;
            }
            if let Some(percent) = context_utilization_percent {
                profile.model_contract.context_utilization_percent = percent;
            }
            if let Some(percent) = output_utilization_percent {
                profile.model_contract.output_utilization_percent = percent;
            }
            if let Some(percent) = max_estimation_error_percent {
                profile.model_contract.max_estimation_error_percent = percent;
            }
            if let Some(tokens) = context_safety_reserve_tokens {
                profile.model_contract.context_safety_reserve_tokens = tokens;
            }
            if let Some(tokens) = output_safety_reserve_tokens {
                profile.model_contract.output_safety_reserve_tokens = tokens;
            }
            // Supprime le plafond absolu historique lors de la migration du profil.
            profile.legacy_max_output_tokens = None;
            profile.validate().context("validation des capacités et du contrat du modèle")?;
            registry.validate().context("validation du registre fournisseurs")?;
            save_provider_registry(&path, &registry)?;
            let updated = registry.get(&id).context("profil mis à jour introuvable")?;
            emit(
                json,
                &serde_json::json!({
                    "status": "model_contract_saved",
                    "profile": id,
                    "max_context_tokens": updated.max_context_tokens,
                    "max_input_tokens": updated.max_input_tokens,
                    "max_supported_output_tokens": updated.max_supported_output_tokens,
                    "model_contract": updated.model_contract,
                    "digest_token_budgets": updated.digest_token_budgets().ok(),
                    "registry": registry,
                }),
            )?;
        }
        ProviderConfigCommand::SetTokenizer {
            id,
            backend,
            encoding,
            tokenizer_file,
            revision,
            sha256,
            counting_scope,
            allow_estimator_fallback,
            uncertainty_percent,
        } => {
            if backend.is_none()
                && encoding.is_none()
                && tokenizer_file.is_none()
                && revision.is_none()
                && sha256.is_none()
                && counting_scope.is_none()
                && allow_estimator_fallback.is_none()
                && uncertainty_percent.is_none()
            {
                bail!("indique au moins un paramètre de tokenizer à modifier");
            }
            let profile = registry
                .providers
                .iter_mut()
                .find(|profile| profile.id == id)
                .with_context(|| format!("profil fournisseur `{id}` introuvable"))?;
            let tokenizer = &mut profile.model_contract.tokenizer;
            if let Some(value) = backend {
                tokenizer.backend = ProviderTokenizerBackend::from_str(&value)
                    .context("backend tokenizer invalide")?;
            }
            if let Some(value) = encoding {
                tokenizer.encoding = Some(value);
            }
            if let Some(value) = tokenizer_file {
                tokenizer.tokenizer_file = Some(value);
            }
            if let Some(value) = revision {
                tokenizer.revision = Some(value);
            }
            if let Some(value) = sha256 {
                tokenizer.sha256 = Some(value);
            }
            if let Some(value) = counting_scope {
                tokenizer.counting_scope = ProviderTokenCountingScope::from_str(&value)
                    .context("portée de comptage invalide")?;
            }
            if let Some(value) = allow_estimator_fallback {
                tokenizer.allow_estimator_fallback = value;
            }
            if let Some(value) = uncertainty_percent {
                tokenizer.uncertainty_percent = value;
            }
            profile.validate().context("validation de la configuration tokenizer")?;
            registry.validate().context("validation du registre fournisseurs")?;
            save_provider_registry(&path, &registry)?;
            let updated = registry.get(&id).context("profil mis à jour introuvable")?;
            emit(
                json,
                &serde_json::json!({
                    "status": "tokenizer_saved",
                    "profile": id,
                    "tokenizer": updated.model_contract.tokenizer,
                    "registry": registry,
                }),
            )?;
        }
        ProviderConfigCommand::SetRequestAccounting {
            id,
            fixed_overhead_tokens,
            per_message_overhead_tokens,
            per_tool_overhead_tokens,
            multimodal_accounting,
        } => {
            if fixed_overhead_tokens.is_none()
                && per_message_overhead_tokens.is_none()
                && per_tool_overhead_tokens.is_none()
                && multimodal_accounting.is_none()
            {
                bail!("indique au moins un paramètre de comptabilisation à modifier");
            }
            let profile = registry
                .providers
                .iter_mut()
                .find(|profile| profile.id == id)
                .with_context(|| format!("profil fournisseur `{id}` introuvable"))?;
            let accounting = &mut profile.model_contract.request_accounting;
            if let Some(value) = fixed_overhead_tokens {
                accounting.fixed_overhead_tokens = value;
            }
            if let Some(value) = per_message_overhead_tokens {
                accounting.per_message_overhead_tokens = value;
            }
            if let Some(value) = per_tool_overhead_tokens {
                accounting.per_tool_overhead_tokens = value;
            }
            if let Some(value) = multimodal_accounting {
                accounting.multimodal_accounting =
                    ProviderMultimodalAccounting::from_str(&value)
                        .context("politique de comptabilisation multimodale invalide")?;
            }
            profile.validate().context("validation de la comptabilisation des requêtes")?;
            registry.validate().context("validation du registre fournisseurs")?;
            save_provider_registry(&path, &registry)?;
            let updated = registry.get(&id).context("profil mis à jour introuvable")?;
            emit(
                json,
                &serde_json::json!({
                    "status": "request_accounting_saved",
                    "profile": id,
                    "request_accounting": updated.model_contract.request_accounting,
                    "registry": registry,
                }),
            )?;
        }
        ProviderConfigCommand::SetDigestRatios {
            id,
            context_overhead_divisor,
            single_shot_input_context_divisor,
            single_shot_output_capacity_divisor,
            single_shot_output_compression_divisor,
            map_input_context_divisor,
            map_overlap_divisor,
            map_output_capacity_divisor,
            reduce_input_context_divisor,
            reduce_output_capacity_divisor,
            reduce_output_group_balance_divisor,
            reduce_fan_in_divisor,
            output_escalation_multiplier,
            tokens_per_byte_numerator,
            tokens_per_byte_denominator,
        } => {
            let changes = [
                context_overhead_divisor,
                single_shot_input_context_divisor,
                single_shot_output_capacity_divisor,
                single_shot_output_compression_divisor,
                map_input_context_divisor,
                map_overlap_divisor,
                map_output_capacity_divisor,
                reduce_input_context_divisor,
                reduce_output_capacity_divisor,
                reduce_output_group_balance_divisor,
                reduce_fan_in_divisor,
                output_escalation_multiplier,
                tokens_per_byte_numerator,
                tokens_per_byte_denominator,
            ];
            if changes.into_iter().all(|value| value.is_none()) {
                bail!("indique au moins un ratio Digest à modifier");
            }
            let profile = registry
                .providers
                .iter_mut()
                .find(|profile| profile.id == id)
                .with_context(|| format!("profil fournisseur `{id}` introuvable"))?;
            let ratios = &mut profile.digest_budget_ratios;
            if let Some(value) = context_overhead_divisor {
                ratios.context_overhead_divisor = value;
            }
            if let Some(value) = single_shot_input_context_divisor {
                ratios.single_shot_input_context_divisor = value;
            }
            if let Some(value) = single_shot_output_capacity_divisor {
                ratios.single_shot_output_capacity_divisor = value;
            }
            if let Some(value) = single_shot_output_compression_divisor {
                ratios.single_shot_output_compression_divisor = value;
            }
            if let Some(value) = map_input_context_divisor {
                ratios.map_input_context_divisor = value;
            }
            if let Some(value) = map_overlap_divisor {
                ratios.map_overlap_divisor = value;
            }
            if let Some(value) = map_output_capacity_divisor {
                ratios.map_output_capacity_divisor = value;
            }
            if let Some(value) = reduce_input_context_divisor {
                ratios.reduce_input_context_divisor = value;
            }
            if let Some(value) = reduce_output_capacity_divisor {
                ratios.reduce_output_capacity_divisor = value;
            }
            if let Some(value) = reduce_output_group_balance_divisor {
                ratios.reduce_output_group_balance_divisor = value;
            }
            if let Some(value) = reduce_fan_in_divisor {
                ratios.reduce_fan_in_divisor = value;
            }
            if let Some(value) = output_escalation_multiplier {
                ratios.output_escalation_multiplier = value;
            }
            if let Some(value) = tokens_per_byte_numerator {
                ratios.tokens_per_byte_numerator = value;
            }
            if let Some(value) = tokens_per_byte_denominator {
                ratios.tokens_per_byte_denominator = value;
            }
            ratios.validate().context("validation des ratios Digest")?;
            registry.validate().context("validation du registre fournisseurs")?;
            save_provider_registry(&path, &registry)?;
            let updated = registry.get(&id).context("profil mis à jour introuvable")?;
            emit(
                json,
                &serde_json::json!({
                    "status": "digest_ratios_saved",
                    "profile": id,
                    "digest_budget_ratios": updated.digest_budget_ratios,
                    "digest_token_budgets": updated.digest_token_budgets().ok(),
                    "registry": registry,
                }),
            )?;
        }
        ProviderConfigCommand::SetRuntime {
            id,
            rpm,
            tpm,
            concurrency,
            cooldown_base_seconds,
            cooldown_max_seconds,
            clear_rpm,
            clear_tpm,
        } => {
            if rpm.is_none()
                && tpm.is_none()
                && concurrency.is_none()
                && cooldown_base_seconds.is_none()
                && cooldown_max_seconds.is_none()
                && !clear_rpm
                && !clear_tpm
            {
                bail!("indique au moins une limite runtime à modifier");
            }
            if (clear_rpm && rpm.is_some()) || (clear_tpm && tpm.is_some()) {
                bail!("une limite ne peut pas être définie et effacée dans la même commande");
            }
            let profile = registry
                .providers
                .iter_mut()
                .find(|profile| profile.id == id)
                .with_context(|| format!("profil fournisseur `{id}` introuvable"))?;
            let mut runtime = profile.runtime.clone();
            if clear_rpm {
                runtime.max_requests_per_minute = None;
            }
            if clear_tpm {
                runtime.max_tokens_per_minute = None;
            }
            if let Some(value) = rpm {
                runtime.max_requests_per_minute = Some(value);
            }
            if let Some(value) = tpm {
                runtime.max_tokens_per_minute = Some(value);
            }
            if let Some(value) = concurrency {
                runtime.max_concurrent_requests = value;
            }
            if let Some(value) = cooldown_base_seconds {
                runtime.cooldown_base_seconds = value;
            }
            if let Some(value) = cooldown_max_seconds {
                runtime.cooldown_max_seconds = value;
            }
            runtime.validate().context("validation des limites runtime")?;
            profile.runtime = runtime.clone();
            registry.validate().context("validation du registre fournisseurs")?;
            save_provider_registry(&path, &registry)?;
            emit(
                json,
                &serde_json::json!({
                    "status": "runtime_saved",
                    "profile": id,
                    "runtime": runtime,
                    "registry": registry,
                }),
            )?;
        }
        ProviderConfigCommand::SetCredential { id } => {
            if registry.get(&id).is_none() {
                bail!(
                    "profil fournisseur `{id}` introuvable ; ajoute-le avec `nemo config providers add`"
                );
            }
            prompt_and_store_provider_credential(&id)?;
            emit(
                json,
                &serde_json::json!({"status":"credential_saved", "profile":id, "storage":"system_keyring"}),
            )?;
        }
        ProviderConfigCommand::CredentialStatus { id } => {
            let profile = registry
                .get(&id)
                .with_context(|| format!("profil fournisseur `{id}` introuvable"))?;
            let inspection = inspect_provider_credential(profile);
            if json {
                emit(true, &inspection)?;
            } else {
                crate::nemo_println!("Profil : {id}");
                match inspection.keyring {
                    nemo_llm::CredentialKeyringStatus::Present => {
                        crate::nemo_println!("Trousseau : entrée trouvée et relue")
                    }
                    nemo_llm::CredentialKeyringStatus::Missing => {
                        crate::nemo_println!("Trousseau : backend accessible, aucune entrée pour ce profil")
                    }
                    nemo_llm::CredentialKeyringStatus::Unavailable => {
                        crate::nemo_println!("Trousseau : indisponible")
                    }
                }
                match inspection.source {
                    nemo_llm::CredentialSource::SystemKeyring => {
                        crate::nemo_println!("Source effective : trousseau système")
                    }
                    nemo_llm::CredentialSource::Environment => crate::nemo_println!(
                        "Source effective : variable d'environnement {}",
                        inspection.environment_variable.as_deref().unwrap_or("(non précisée)")
                    ),
                    nemo_llm::CredentialSource::None => {
                        crate::nemo_println!("Source effective : aucun identifiant disponible")
                    }
                }
                if let Some(error) = inspection.keyring_error.as_deref() {
                    crate::nemo_println!("Diagnostic Secret Service : {error}");
                }
                crate::nemo_println!("Valeur du secret : jamais affichée");
            }
        }
        ProviderConfigCommand::RemoveCredential { id } => {
            let removed = delete_provider_credential(&id)?;
            emit(
                json,
                &serde_json::json!({
                    "status": if removed { "credential_removed" } else { "credential_not_found" },
                    "profile": id,
                }),
            )?;
        }
    }
    Ok(())
}

#[derive(Debug, Clone)]
pub(crate) struct SetupProviderOptions {
    pub(crate) id: String,
    pub(crate) kind: ProviderKind,
    pub(crate) model: String,
    pub(crate) base_url: Option<String>,
    pub(crate) credential_env: Option<String>,
}

const SETUP_PROVIDER_CHOICES: &[(&str, &str, ProviderKind)] = &[
    ("1", "Anthropic / Claude", ProviderKind::Anthropic),
    ("2", "Google / Gemini", ProviderKind::Gemini),
    ("3", "OpenAI", ProviderKind::OpenAi),
    ("4", "API compatible OpenAI", ProviderKind::OpenAiCompatible),
    ("5", "Ollama local", ProviderKind::Ollama),
    ("6", "llama.cpp local", ProviderKind::LlamaCpp),
];

pub(crate) fn run_setup(
    args: SetupArgs,
    no_interactive: bool,
    json: bool,
    default_path: Option<PathBuf>,
) -> Result<()> {
    let config_directory = user_config_directory()?;
    run_setup_with_config_directory(args, no_interactive, json, default_path, &config_directory)
}

pub(crate) fn run_setup_with_config_directory(
    args: SetupArgs,
    no_interactive: bool,
    json: bool,
    default_path: Option<PathBuf>,
    config_directory: &Path,
) -> Result<()> {
    let interactive = !no_interactive && !json && io::stdin().is_terminal();
    let mut selected_path = default_path;
    if interactive {
        let fallback = selected_path.as_ref().map(|path| path.display().to_string());
        let entered = match fallback.as_deref() {
            Some(value) => prompt_line_default("Emplacement du vault Nemo", value)?,
            None => prompt_required_line("Emplacement du vault Nemo")?,
        };
        if !entered.trim().is_empty() {
            selected_path = Some(PathBuf::from(entered));
        }
    }
    let vault_path = selected_path.context(
        "impossible de déterminer le vault ; indique --vault PATH ou un emplacement interactif",
    )?;

    let has_config = vault_config_file_exists(&vault_path)?;
    if interactive {
        crate::nemo_println!("Bienvenue dans la configuration de Nemo.");
        crate::nemo_println!(
            "Le vault est nécessaire. Un fournisseur IA est facultatif : seuls les digests nécessitent un modèle configuré."
        );
    }
    if has_config && args.timezone.is_some() {
        bail!(
            "le fuseau d'un vault existant est conservé ; `setup --timezone` ne modifie que les nouveaux vaults"
        );
    }
    let timezone = if has_config {
        None
    } else if let Some(timezone) = args.timezone.as_deref() {
        validate_setup_timezone(timezone)?;
        Some(timezone.trim().to_owned())
    } else if interactive {
        crate::nemo_println!("\nÉtape 1/3 — Fuseau horaire");
        crate::nemo_println!(
            "Le fuseau sert à afficher les dates et à déterminer le jour local. Il reste propre à ce vault."
        );
        Some(prompt_timezone(nemo_app::default_timezone())?)
    } else {
        Some(nemo_app::default_timezone().to_owned())
    };

    let allow_non_empty_directory = if !has_config
        && interactive
        && directory_has_entries(&vault_path)?
    {
        crate::nemo_println!(
            "\nLe dossier existe déjà et contient des fichiers, mais ce n'est pas encore un vault Nemo."
        );
        prompt_yes_no("Ajouter la structure Nemo sans supprimer les fichiers existants ?")?
    } else {
        false
    };

    // Lire et valider la configuration utilisateur avant toute création de vault :
    // un registre corrompu ou un profil invalide ne doit pas laisser un setup partiel.
    let providers_path = config_directory.join("providers.toml");
    let defaults_path = config_directory.join("defaults.toml");
    let mut registry = load_provider_registry(&providers_path)?;
    let mut defaults = load_defaults(&defaults_path)?;
    let mut credential_stored_in_keyring = false;

    if interactive && !registry.providers.is_empty() {
        crate::nemo_println!("Profils IA déjà configurés (ils seront conservés) :");
        for profile in &registry.providers {
            let marker = if registry.default_provider.as_deref() == Some(profile.id.as_str())
                || defaults.values.get("digest.provider").is_some_and(|value| value == &profile.id)
            {
                " [défaut]"
            } else {
                ""
            };
            crate::nemo_println!("  {} — {} — {}{}", profile.id, profile.kind.as_str(), profile.model, marker);
        }
    }

    // Le wizard et la validation du profil sont exécutés avant l'initialisation du vault.
    let provider_options = if let Some(kind) = args.provider.as_deref() {
        let parsed = ProviderKind::from_str(kind).context("type de fournisseur invalide")?;
        let id = args.provider_id.clone().unwrap_or_else(|| format!("{}-main", parsed.as_str()));
        let model = args.model.clone().context("--model est requis avec --provider")?;
        let credential_env =
            args.api_key_env.clone().or_else(|| default_credential_env(parsed).map(str::to_owned));
        Some(SetupProviderOptions {
            id,
            kind: parsed,
            model,
            base_url: args.base_url.clone(),
            credential_env,
        })
    } else if interactive && !args.skip_provider {
        crate::nemo_println!("\nÉtape 2/3 — Fournisseur IA (facultatif)");
        crate::nemo_println!(
            "La gestion du vault, l'import, la recherche, la transcription locale et les quiz déterministes fonctionnent sans API IA. Un fournisseur est nécessaire pour générer des digests."
        );
        if prompt_yes_no("Configurer un fournisseur IA maintenant ?")? {
            Some(prompt_provider_profile()?)
        } else {
            None
        }
    } else {
        None
    };

    let make_default = if let Some(options) = provider_options.as_ref() {
        args.default_provider
            || (registry.default_provider.is_none()
                && !defaults.values.contains_key("digest.provider"))
            || (interactive
                && prompt_yes_no(&format!(
                    "Définir `{}` comme fournisseur par défaut des digests ?",
                    options.id
                ))?)
    } else {
        false
    };

    if let Some(options) = provider_options.as_ref() {
        let mut validation_registry = registry.clone();
        let mut validation_defaults = defaults.clone();
        configure_setup_provider(
            &mut validation_registry,
            &mut validation_defaults,
            options.clone(),
            make_default,
        )
        .context("prévalidation du fournisseur avant initialisation du vault")?;
    }

    let app = ensure_setup_vault(
        &vault_path,
        timezone.as_deref().unwrap_or(nemo_app::default_timezone()),
        allow_non_empty_directory,
    )?;
    let absolute_vault_path = vault_path
        .canonicalize()
        .with_context(|| format!("résolution du chemin du vault {}", vault_path.display()))?;
    defaults.set("vault.path", &absolute_vault_path.to_string_lossy())?;
    save_defaults(&defaults_path, &defaults)?;

    let mut configured_profile: Option<ProviderProfile> = None;
    if let Some(options) = provider_options {
        let profile =
            configure_setup_provider(&mut registry, &mut defaults, options, make_default)?;
        save_provider_registry(&providers_path, &registry)?;
        if make_default {
            save_defaults(&defaults_path, &defaults)?;
        }
        if setup_should_offer_credential_prompt(interactive, &profile)
            && prompt_yes_no(&format!(
                "Saisir et enregistrer le secret du profil `{}` dans le trousseau maintenant ?",
                profile.id
            ))?
        {
            prompt_and_store_provider_credential(&profile.id)?;
            credential_stored_in_keyring = true;
        }
        configured_profile = Some(profile);
    }

    let doctor = app.doctor_use_case(&DoctorInput { full: false }).data;
    if doctor.has_errors() {
        bail!(
            "la configuration du vault a été créée, mais `doctor` a détecté une erreur bloquante ; exécute `nemo doctor` pour le détail"
        );
    }

    let environment_credential_available = configured_profile
        .as_ref()
        .and_then(|profile| profile.credential_env.as_deref())
        .map(credential_env_available);
    if json {
        emit(
            true,
            &serde_json::json!({
                "status": "configured",
                "vault": app.vault().root().display().to_string(),
                "timezone": app.config().timezone,
                "database": app.vault().database_path().display().to_string(),
                "provider": configured_profile,
                "environment_credential_available": environment_credential_available,
                "credential_stored_in_keyring": credential_stored_in_keyring,
                "default_provider": registry.default_provider,
                "doctor": doctor,
            }),
        )?;
    } else {
        crate::nemo_println!("\nÉtape 3/3 — Vérification");
        crate::nemo_println!("Vault : {}", app.vault().root().display());
        crate::nemo_println!("Fuseau : {}", app.config().timezone);
        crate::nemo_println!("Base SQLite : {}", app.vault().database_path().display());
        if let Some(profile) = configured_profile {
            crate::nemo_println!(
                "Fournisseur : {} · {} · modèle {}",
                profile.id,
                profile.kind.as_str(),
                profile.model
            );
            if credential_stored_in_keyring {
                crate::nemo_println!(
                    "Clé API : identifiant enregistré dans le trousseau système (valeur masquée)"
                );
            } else if profile.kind.requires_api_credential() || profile.credential_env.is_some() {
                if let Some(variable) = profile.credential_env.as_deref() {
                    if std::env::var_os(variable).is_some_and(|value| !value.is_empty()) {
                        crate::nemo_println!(
                            "Clé API : trousseau système prioritaire ; variable {variable} disponible en repli (valeur masquée)"
                        );
                    } else {
                        crate::nemo_println!(
                            "Clé API : trousseau système à configurer avec `nemo config providers set-credential {}` ou variable {variable} en repli.",
                            profile.id
                        );
                    }
                } else {
                    crate::nemo_println!(
                        "Clé API : trousseau système à configurer avec `nemo config providers set-credential {}` (ou ajoute une variable avec --api-key-env).",
                        profile.id
                    );
                }
            } else {
                crate::nemo_println!(
                    "Clé API : facultative pour ce type de profil ; si configurée, le trousseau système est prioritaire."
                );
            }
        } else if registry.providers.is_empty() {
            crate::nemo_println!(
                "Fournisseur IA : non configuré (facultatif ; les fonctions locales restent disponibles)."
            );
        } else {
            crate::nemo_println!(
                "Fournisseur IA : {} profil(s) déjà configuré(s), configuration conservée.",
                registry.providers.len()
            );
        }
        for check in &doctor.checks {
            let marker = match check.status {
                nemo_app::CheckStatus::Ok => "OK",
                nemo_app::CheckStatus::OptionalMissing => "OPTIONNEL",
                nemo_app::CheckStatus::Warning => "ATTENTION",
                nemo_app::CheckStatus::Error => "ERREUR",
            };
            crate::nemo_println!("[{marker}] {}: {}", check.name, check.detail);
        }
        crate::nemo_println!("\nConfiguration terminée. Lance `nemo doctor` pour relancer le diagnostic.");
        crate::nemo_println!(
            "Aide : `nemo --help` · fournisseurs : `nemo config providers list` · configuration : `nemo config show`"
        );
    }
    Ok(())
}

pub(crate) fn validate_setup_timezone(value: &str) -> Result<()> {
    value
        .trim()
        .parse::<chrono_tz::Tz>()
        .map(|_| ())
        .with_context(|| format!("fuseau horaire IANA inconnu : `{}`", value.trim()))
}

pub(crate) fn prompt_timezone(default: &str) -> Result<String> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut input = stdin.lock();
    let mut output = stdout.lock();
    prompt_timezone_from(&mut input, &mut output, default)
}

pub(crate) fn prompt_timezone_from<R: BufRead, W: Write>(
    input: &mut R,
    output: &mut W,
    default: &str,
) -> Result<String> {
    loop {
        let value = prompt_line_default_from(input, output, "Fuseau IANA", default)?;
        match validate_setup_timezone(&value) {
            Ok(()) => return Ok(value.trim().to_owned()),
            Err(error) => super::output::render_paragraph_to(
                output,
                &format!("{error:#}. Réessaie avec un fuseau IANA, par exemple Africa/Porto-Novo."),
                true,
                false,
            )?,
        }
    }
}

pub(crate) fn credential_env_available(name: &str) -> bool {
    std::env::var_os(name).is_some_and(|value| !value.is_empty())
}

pub(crate) fn provider_kind_from_setup_choice(value: &str) -> Option<ProviderKind> {
    SETUP_PROVIDER_CHOICES
        .iter()
        .find(|(number, _, _)| *number == value.trim())
        .map(|(_, _, kind)| *kind)
}

pub(crate) fn vault_config_file_exists(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            bail!("le chemin du vault est un lien symbolique refusé : {}", path.display());
        }
        Ok(metadata) if !metadata.is_dir() => {
            bail!("le chemin du vault n'est pas un dossier : {}", path.display());
        }
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => {
            return Err(error).with_context(|| format!("inspection du vault {}", path.display()));
        }
    }
    let config = path.join("nemo-vault.toml");
    match fs::symlink_metadata(&config) {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_file() => {
            bail!("la configuration du vault doit être un fichier régulier : {}", config.display());
        }
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error).with_context(|| format!("inspection de {}", config.display())),
    }
}

pub(crate) fn directory_has_entries(path: &Path) -> Result<bool> {
    match fs::read_dir(path) {
        Ok(mut entries) => Ok(entries.next().transpose()?.is_some()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error).with_context(|| format!("lecture du dossier {}", path.display())),
    }
}

pub(crate) fn ensure_setup_vault(
    path: &Path,
    timezone: &str,
    allow_non_empty_directory: bool,
) -> Result<NemoApp> {
    if path.join(".nemo-restore-in-progress").exists() {
        bail!(
            "ce dossier contient un marqueur de restauration incomplète et ne peut pas être configuré : {}",
            path.display()
        );
    }
    if vault_config_file_exists(path)? {
        return NemoApp::open(path)
            .with_context(|| format!("ouverture du vault existant {}", path.display()));
    }
    if directory_has_entries(path)? && !allow_non_empty_directory {
        bail!(
            "le dossier {} existe et n'est pas vide, mais ne contient pas de vault Nemo ; confirme son initialisation interactive ou choisis un nouveau chemin",
            path.display()
        );
    }
    validate_setup_timezone(timezone)?;
    NemoApp::initialize(path, Some(timezone))
        .with_context(|| format!("initialisation du vault {}", path.display()))
}

pub(crate) fn default_credential_env(kind: ProviderKind) -> Option<&'static str> {
    match kind {
        ProviderKind::Anthropic => Some("ANTHROPIC_API_KEY"),
        ProviderKind::Gemini => Some("GEMINI_API_KEY"),
        ProviderKind::OpenAi => Some("OPENAI_API_KEY"),
        ProviderKind::OpenAiCompatible | ProviderKind::Ollama | ProviderKind::LlamaCpp => None,
    }
}

pub(crate) fn prompt_provider_profile() -> Result<SetupProviderOptions> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut input = stdin.lock();
    let mut output = stdout.lock();
    prompt_provider_profile_from(&mut input, &mut output)
}

pub(crate) fn prompt_provider_profile_from<R: BufRead, W: Write>(
    input: &mut R,
    output: &mut W,
) -> Result<SetupProviderOptions> {
    super::output::render_paragraph_to(output, "Choisis le fournisseur :", true, false)?;
    for (number, label, _) in SETUP_PROVIDER_CHOICES {
        super::output::render_paragraph_to(
            output,
            &format!("  {number}. {label}"),
            true,
            false,
        )?;
    }
    let kind = loop {
        let choice = prompt_line_from(input, output, "Fournisseur [1-6] > ")?;
        if let Some(kind) = provider_kind_from_setup_choice(&choice) {
            break kind;
        }
        super::output::render_paragraph_to(
            output,
            "Choix invalide ; sélectionne un nombre entre 1 et 6.",
            true,
            false,
        )?;
    };
    let default_id = format!("{}-main", kind.as_str());
    let id = prompt_line_default_from(input, output, "Identifiant local du profil", &default_id)?;
    let model = prompt_required_line_from(
        input,
        output,
        "Nom exact du modèle (voir la documentation du fournisseur)",
    )?;
    let default_base = kind.default_base_url();
    let base = prompt_line_from(
        input,
        output,
        &format!("URL personnalisée (Entrée = {default_base}) > "),
    )?;
    let base_url = (!base.is_empty()).then_some(base);
    let credential_default = default_credential_env(kind).unwrap_or("");
    let credential_prompt = if credential_default.is_empty() {
        "Nom de variable d'environnement contenant la clé API (facultatif, pas la clé elle-même)"
    } else {
        "Nom de variable d'environnement contenant la clé API (pas la clé elle-même)"
    };
    let credential =
        prompt_line_default_from(input, output, credential_prompt, credential_default)?;
    let credential_env = (!credential.is_empty()).then_some(credential);
    Ok(SetupProviderOptions { id, kind, model, base_url, credential_env })
}

pub(crate) fn prompt_line_default(prompt: &str, default: &str) -> Result<String> {
    let answer = prompt_line(&format!("{prompt} [{default}] > "))?;
    Ok(if answer.is_empty() { default.to_owned() } else { answer })
}

pub(crate) fn prompt_line_default_from<R: BufRead, W: Write>(
    input: &mut R,
    output: &mut W,
    prompt: &str,
    default: &str,
) -> Result<String> {
    let answer = prompt_line_from(input, output, &format!("{prompt} [{default}] > "))?;
    Ok(if answer.is_empty() { default.to_owned() } else { answer })
}

pub(crate) fn prompt_required_line(prompt: &str) -> Result<String> {
    loop {
        let answer = prompt_line(&format!("{prompt} > "))?;
        if !answer.trim().is_empty() {
            return Ok(answer);
        }
        crate::nemo_eprintln!("Cette valeur est obligatoire.");
    }
}

pub(crate) fn prompt_required_line_from<R: BufRead, W: Write>(
    input: &mut R,
    output: &mut W,
    prompt: &str,
) -> Result<String> {
    loop {
        let answer = prompt_line_from(input, output, &format!("{prompt} > "))?;
        if !answer.trim().is_empty() {
            return Ok(answer);
        }
        super::output::render_paragraph_to(output, "Cette valeur est obligatoire.", true, false)?;
    }
}

pub(crate) fn configure_setup_provider(
    registry: &mut ProviderRegistry,
    defaults: &mut DefaultsRegistry,
    options: SetupProviderOptions,
    make_default: bool,
) -> Result<ProviderProfile> {
    let mut profile = ProviderProfile::new(options.id, options.kind, options.model);
    profile.base_url = options.base_url;
    profile.credential_env = options.credential_env;
    profile
        .validate()
        .context("profil fournisseur invalide ; aucune configuration n'a été écrite")?;
    registry.upsert(profile.clone()).context("impossible d'ajouter le profil fournisseur")?;
    if make_default {
        registry
            .set_default(&profile.id)
            .context("impossible de sélectionner le fournisseur par défaut")?;
        defaults
            .set("digest.provider", &profile.id)
            .context("impossible de définir le fournisseur par défaut des digests")?;
    }
    Ok(profile)
}

pub(crate) fn setup_should_offer_credential_prompt(interactive: bool, profile: &ProviderProfile) -> bool {
    interactive
        && (matches!(
            profile.kind,
            ProviderKind::Anthropic
                | ProviderKind::Gemini
                | ProviderKind::OpenAi
                | ProviderKind::OpenAiCompatible
        ) || profile.credential_env.is_some())
}

pub(crate) fn prompt_and_store_provider_credential(profile_id: &str) -> Result<()> {
    let credential = rpassword::prompt_password("Clé API (saisie masquée) : ")
        .context("impossible de lire la clé API de façon masquée")?;
    let confirmation = rpassword::prompt_password("Confirme la clé API : ")
        .context("impossible de confirmer la clé API de façon masquée")?;
    if credential != confirmation {
        bail!("les deux saisies ne correspondent pas ; aucun identifiant n'a été enregistré");
    }
    store_provider_credential(profile_id, &credential).with_context(|| {
        format!(
            "impossible d'enregistrer l'identifiant dans le trousseau ; le profil `{profile_id}` reste configuré, réessaie avec `nemo config providers set-credential {profile_id}`"
        )
    })
}

pub(crate) fn default_vault_path() -> Option<PathBuf> {
    directories::ProjectDirs::from("org", "Nemo", "Nemo")
        .map(|directories| directories.data_dir().join("vault"))
}

pub(crate) fn resolve_vault_path(explicit: Option<PathBuf>) -> Result<Option<PathBuf>> {
    if let Some(path) = explicit {
        return Ok(Some(path));
    }
    let defaults_path = defaults_config_path()?;
    let defaults = load_defaults(&defaults_path)?;
    if let Some(path) = defaults.values.get("vault.path") {
        let path = PathBuf::from(path);
        if path.is_absolute() {
            return Ok(Some(path));
        }
        bail!("vault.path doit être un chemin absolu : {}", path.display());
    }
    Ok(default_vault_path())
}

pub(crate) fn pdf_themes_directory() -> Result<PathBuf> {
    let directories = directories::ProjectDirs::from("org", "Nemo", "Nemo")
        .context("impossible de déterminer le répertoire de configuration utilisateur")?;
    Ok(pdf_export::themes_directory(directories.config_dir()))
}

pub(crate) fn run_pdf_theme_command(command: PdfCommand, json_output: bool) -> Result<()> {
    let PdfCommand::Theme { command } = command;
    let directory = pdf_themes_directory()?;
    match command {
        PdfThemeCommand::List => {
            let themes = pdf_export::list_themes(&directory)?;
            if json_output {
                emit(
                    true,
                    &serde_json::json!({
                        "status": "themes_listed",
                        "themes": themes,
                    }),
                )?;
            } else if themes.is_empty() {
                crate::nemo_println!("Aucun thème PDF installé.");
            } else {
                for theme in themes {
                    crate::nemo_println!("{theme}");
                }
            }
        }
        PdfThemeCommand::Init { name } => {
            pdf_export::initialize_theme(&directory, &name)?;
            let path = directory.join(&name);
            if json_output {
                emit(
                    true,
                    &serde_json::json!({
                        "status": "theme_created",
                        "name": name,
                        "path": path,
                    }),
                )?;
            } else {
                crate::nemo_println!("Thème créé : {}", path.display());
            }
        }
        PdfThemeCommand::Validate { name } => {
            pdf_export::validate_theme(&directory, &name)?;
            if json_output {
                emit(
                    true,
                    &serde_json::json!({
                        "status": "theme_validated",
                        "name": name,
                    }),
                )?;
            } else {
                crate::nemo_println!("Thème valide et compilé : {name}");
            }
        }
    }
    Ok(())
}


pub(crate) fn read_pdf_theme_file(path: &Path) -> Result<PdfTheme> {
    let metadata = fs::symlink_metadata(path)
        .with_context(|| format!("lecture des métadonnées du thème PDF {}", path.display()))?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        bail!(
            "le thème PDF doit être un fichier régulier, pas un lien symbolique : {}",
            path.display()
        );
    }
    if metadata.len() > MAX_THEME_TOML_BYTES as u64 {
        bail!("le thème PDF dépasse la limite de {MAX_THEME_TOML_BYTES} octets");
    }
    let source = fs::read_to_string(path)
        .with_context(|| format!("lecture UTF-8 du thème PDF {}", path.display()))?;
    PdfTheme::from_toml(&source)
        .with_context(|| format!("analyse et validation du thème PDF {}", path.display()))
}
