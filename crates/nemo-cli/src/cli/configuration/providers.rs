use super::*;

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
                    // Persist relative paths with portable separators. Windows paths use
                    // backslashes natively, but TOML configuration should remain stable
                    // and readable when moved between supported platforms.
                    *tokenizer_file = relative_path.to_string_lossy().replace('\\', "/");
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
            let endpoint = profile.effective_base_url();
            let transport = if endpoint.starts_with("https://") {
                "HTTPS".to_owned()
            } else if endpoint.starts_with("http://") && profile.allow_insecure_http {
                "HTTP non chiffré (dérogation active)".to_owned()
            } else if endpoint.starts_with("http://") {
                "HTTP loopback".to_owned()
            } else {
                "inconnu".to_owned()
            };
            vec![
                profile.id.clone(),
                endpoint.to_owned(),
                transport,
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
        &["Profil", "Endpoint", "Transport", "Source d'identifiant"],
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
