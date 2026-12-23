//! Résumés et inspection des profils fournisseurs : tableaux de présentation, listes et détails.
use super::*;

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

fn capability_list(capabilities: &[AiCapability]) -> String {
    if capabilities.is_empty() {
        return "—".to_owned();
    }
    capabilities.iter().map(|capability| capability.as_str()).collect::<Vec<_>>().join(", ")
}

/// Tableaux des profils. `capability_defaults` est la table « capacité → profil
/// par défaut » du registre : la colonne « Défaut pour » en est tirée.
pub(crate) fn provider_summary_presentation(
    profiles: &[ProviderProfile],
    capability_defaults: &std::collections::BTreeMap<AiCapability, String>,
) -> nemo_core::PresentationModel {
    let role_rows = profiles
        .iter()
        .map(|profile| {
            let default_for = capability_defaults
                .iter()
                .filter(|(_, id)| id.eq_ignore_ascii_case(&profile.id))
                .map(|(capability, _)| *capability)
                .collect::<Vec<_>>();
            vec![
                profile.id.clone(),
                profile.kind.as_str().to_owned(),
                profile.model.clone(),
                capability_list(&profile.capabilities),
                capability_list(&default_for),
            ]
        })
        .collect::<Vec<_>>();
    // Limites, budgets et tokenizer ne servent qu'à la génération JSON (texte,
    // décision) : un profil de transcription seule n'y figure pas, sinon il
    // afficherait une erreur « max_context_tokens requis » qui n'en est pas une.
    let (budgeted, unbudgeted): (Vec<&ProviderProfile>, Vec<&ProviderProfile>) =
        profiles.iter().partition(|profile| profile.uses_generation_budgets());
    let capacity_rows = budgeted
        .iter()
        .copied()
        .map(|profile| {
            vec![
                profile.id.clone(),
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
    let safety_rows = budgeted
        .iter()
        .copied()
        .map(|profile| {
            let usable = BudgetEngine::usable(profile);
            vec![
                profile.id.clone(),
                setting_text(profile.model_contract.context_accounting.name()),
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
                    Err(error) => budget_problem(profile, &error.to_string()),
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
    let digest_rows = budgeted
        .iter()
        .copied()
        .map(|profile| {
            let budgets = profile.token_budgets();
            vec![
                profile.id.clone(),
                match &budgets {
                    Ok(budgets) => format_provider_token_pair(
                        Some(budgets.single_shot_input_tokens),
                        Some(budgets.single_shot_output_tokens),
                    ),
                    Err(error) => budget_problem(profile, &error.to_string()),
                },
                match &budgets {
                    Ok(budgets) => format_provider_token_pair(
                        Some(budgets.map_input_tokens),
                        Some(budgets.map_output_tokens),
                    ),
                    Err(error) => budget_problem(profile, &error.to_string()),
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
    let tokenizer_rows = budgeted
        .iter()
        .copied()
        .map(|profile| {
            let tokenizer = &profile.model_contract.tokenizer;
            vec![
                profile.id.clone(),
                format!(
                    "{} / {} ±{} %",
                    setting_text(tokenizer.backend.name()),
                    setting_text(tokenizer.counting_scope.name()),
                    tokenizer.uncertainty_percent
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
                match (profile.connection.as_deref(), profile.credential_env.as_deref()) {
                    (Some(connection), None) => format!("Connexion {connection} (trousseau)"),
                    (Some(connection), Some(variable)) => {
                        format!("Connexion {connection} (trousseau, puis {variable})")
                    }
                    (None, None) => "Trousseau système".to_owned(),
                    (None, Some(variable)) => format!("Trousseau système, puis {variable}"),
                },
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
        "Profils et capacités",
        &["Profil", "Fournisseur", "Modèle", "Capacités", "Défaut pour"],
        &role_rows,
    );
    if !unbudgeted.is_empty() {
        let names = unbudgeted.iter().map(|profile| profile.id.as_str()).collect::<Vec<_>>();
        model.add_paragraph(format!(
            "Limites, budgets et décompte des jetons : sans objet pour {} (ni génération de texte ni décision).",
            names.join(", ")
        ));
    }
    add_provider_summary_table(
        &mut model,
        "Limites des modèles",
        &["Profil", "Contexte", "Entrée max", "Sortie max"],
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
        "Décompte des jetons et comptabilisation de requête",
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
    if rows.is_empty() {
        return;
    }
    model.add_heading(title);
    let mut table = nemo_core::PresentationTable::new(headers.iter().copied());
    for row in rows {
        table.add_row(row.iter().cloned());
    }
    model.add_table(table);
}

/// Inspecte le contrat de capacités complet d'un profil.
pub(crate) fn inspect_provider(
    registry: &ProviderRegistry,
    json: bool,
    provider: &str,
) -> Result<()> {
    let profile = registry
        .providers
        .iter()
        .find(|profile| profile.id == provider)
        .ok_or_else(|| anyhow::anyhow!("profil fournisseur `{provider}` introuvable"))?;
    profile.validate().context("contrat fournisseur invalide")?;
    // Les limites sont facultatives (un profil de transcription n'en a pas besoin) :
    // leur absence est rapportée au lieu de faire échouer l'inspection.
    let budgets = match BudgetEngine::usable(profile) {
        Ok(budgets) => serde_json::json!(budgets),
        Err(error) => serde_json::json!({ "unavailable": error.to_string() }),
    };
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
            &registry.default_providers,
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
    Ok(())
}

/// Liste les profils sans tester leur connectivité.
pub(crate) fn list_providers(
    store: &AiConfigStore,
    registry: &ProviderRegistry,
    json: bool,
) -> Result<()> {
    if json {
        emit(true, &registry)?;
    } else if registry.providers.is_empty() {
        crate::nemo_println!(
            "Aucun fournisseur configuré. Utilise `nemo config providers add --help`."
        );
    } else {
        let mut model =
            provider_summary_presentation(&registry.providers, &registry.default_providers);
        if let Some(table) = connections_table(registry, &store.credential_resolver()) {
            model.add_heading("Connexions partagées");
            model.add_table(table);
        }
        emit_presentation(false, &model)?;
    }
    Ok(())
}

/// Cellule d'un budget qui n'a pas pu être calculé : des limites non déclarées se
/// disent « non déclaré » avec la commande qui les déclare ; toute autre cause est
/// donnée telle quelle.
fn budget_problem(profile: &ProviderProfile, error: &str) -> String {
    if profile.max_context_tokens.is_none() || profile.max_supported_output_tokens.is_none() {
        format!("non déclaré : {}", profile.declare_limits_advice())
    } else {
        format!("non calculable : {error}")
    }
}

/// Libellé français d'une valeur de réglage écrite avec des tirets (`shared-window`) ; une
/// valeur inconnue reste telle quelle.
fn setting_text(name: &str) -> String {
    crate::presentation::vocabulary::state_text(&name.replace('-', "_"))
}
