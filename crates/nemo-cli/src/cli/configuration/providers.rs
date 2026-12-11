use super::*;

/// Store de la configuration IA d'un répertoire de configuration Nemo.
///
/// La configuration vit dans `ai/providers.toml` et appartient à `nemo-ai` ;
/// l'ancien `providers.toml` n'est lu qu'une fois pour la migration, sans être modifié.
pub(crate) fn provider_config_store_in(config_directory: &Path) -> AiConfigStore {
    AiConfigStore::new(config_directory.join("ai").join("providers.toml"))
        .with_legacy_path(config_directory.join("providers.toml"))
}

pub(crate) fn load_provider_registry(store: &AiConfigStore) -> Result<ProviderRegistry> {
    Ok(store.load().context("lecture de la configuration des fournisseurs IA")?.providers)
}

pub(crate) fn save_provider_registry(
    store: &AiConfigStore,
    registry: &ProviderRegistry,
) -> Result<()> {
    let config =
        AiConfig { schema_version: AiConfig::CURRENT_SCHEMA_VERSION, providers: registry.clone() };
    store.save(&config).context("enregistrement de la configuration des fournisseurs IA")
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
            let budgets = profile.token_budgets();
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
