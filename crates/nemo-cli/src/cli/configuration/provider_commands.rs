use super::*;

pub(crate) fn run_provider_config(command: ProviderConfigCommand, json: bool) -> Result<()> {
    let store = provider_config_store()?;
    let defaults_path = defaults_config_path()?;
    let mut registry = load_provider_registry(&store)?;
    let mut defaults = load_defaults(&defaults_path)?;
    match command {
        ProviderConfigCommand::Inspect { provider } => {
            let profile =
                registry.providers.iter().find(|profile| profile.id == provider).ok_or_else(
                    || anyhow::anyhow!("profil fournisseur `{provider}` introuvable"),
                )?;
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
                let mut model =
                    provider_summary_presentation(std::slice::from_ref(profile), Some(&profile.id));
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
            allow_insecure_http,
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
                profile.token_budget_ratios = existing.token_budget_ratios;
                profile.runtime = existing.runtime;
            }
            profile.base_url = base_url;
            profile.allow_insecure_http = allow_insecure_http;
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
            save_provider_registry(&store, &registry)?;
            if default {
                save_defaults(&defaults_path, &defaults)?;
            }
            emit(
                json,
                &serde_json::json!({
                    "status": "saved",
                    "config": store.path().display().to_string(),
                    "registry": registry,
                    "defaults": defaults.values,
                }),
            )?;
        }
        ProviderConfigCommand::Remove { id } => {
            registry.remove(&id)?;
            defaults.remove_value("digest.provider", &id);
            save_provider_registry(&store, &registry)?;
            save_defaults(&defaults_path, &defaults)?;
            emit(
                json,
                &serde_json::json!({"status":"removed", "id":id, "registry":registry, "defaults":defaults.values}),
            )?;
        }
        ProviderConfigCommand::Use { id } => {
            registry.set_default(&id)?;
            defaults.set("digest.provider", &id)?;
            save_provider_registry(&store, &registry)?;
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
            save_provider_registry(&store, &registry)?;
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
        ProviderConfigCommand::SetContextLimit { id, tokens, clear } => {
            let tokens = if clear { None } else { tokens };
            let profile = registry
                .providers
                .iter_mut()
                .find(|profile| profile.id == id)
                .with_context(|| format!("profil fournisseur `{id}` introuvable"))?;
            profile.max_context_tokens = tokens;
            registry
                .validate()
                .context("validation de la limite de contexte et des chaînes fallback")?;
            save_provider_registry(&store, &registry)?;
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
            save_provider_registry(&store, &registry)?;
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
                    "token_budgets": updated.token_budgets().ok(),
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
            save_provider_registry(&store, &registry)?;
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
        } => {
            if fixed_overhead_tokens.is_none()
                && per_message_overhead_tokens.is_none()
                && per_tool_overhead_tokens.is_none()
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
            profile.validate().context("validation de la comptabilisation des requêtes")?;
            registry.validate().context("validation du registre fournisseurs")?;
            save_provider_registry(&store, &registry)?;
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
        ProviderConfigCommand::SetBudgetRatios {
            id,
            context_overhead_divisor,
            single_shot_input_context_divisor,
            single_shot_output_capacity_divisor,
            single_shot_output_compression_divisor,
            map_input_context_divisor,
            map_output_capacity_divisor,
            reduce_input_context_divisor,
            reduce_output_capacity_divisor,
            reduce_fan_in_multiplier,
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
                map_output_capacity_divisor,
                reduce_input_context_divisor,
                reduce_output_capacity_divisor,
                reduce_fan_in_multiplier,
                reduce_fan_in_divisor,
                output_escalation_multiplier,
                tokens_per_byte_numerator,
                tokens_per_byte_denominator,
            ];
            if changes.into_iter().all(|value| value.is_none()) {
                bail!("indique au moins un ratio de budget à modifier");
            }
            let profile = registry
                .providers
                .iter_mut()
                .find(|profile| profile.id == id)
                .with_context(|| format!("profil fournisseur `{id}` introuvable"))?;
            let ratios = &mut profile.token_budget_ratios;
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
            if let Some(value) = map_output_capacity_divisor {
                ratios.map_output_capacity_divisor = value;
            }
            if let Some(value) = reduce_input_context_divisor {
                ratios.reduce_input_context_divisor = value;
            }
            if let Some(value) = reduce_output_capacity_divisor {
                ratios.reduce_output_capacity_divisor = value;
            }
            if let Some(value) = reduce_fan_in_multiplier {
                ratios.reduce_fan_in_multiplier = value;
            }
            if let Some(value) = reduce_fan_in_divisor {
                ratios.reduce_fan_in_divisor = value;
            }
            if let Some(value) = tokens_per_byte_numerator {
                ratios.tokens_per_byte_numerator = value;
            }
            if let Some(value) = tokens_per_byte_denominator {
                ratios.tokens_per_byte_denominator = value;
            }
            ratios.validate().context("validation des ratios de budget")?;
            if let Some(value) = output_escalation_multiplier {
                profile.model_contract.output_estimation.output_escalation_multiplier = value;
            }
            profile.validate().context("validation du contrat du modèle")?;
            registry.validate().context("validation du registre fournisseurs")?;
            save_provider_registry(&store, &registry)?;
            let updated = registry.get(&id).context("profil mis à jour introuvable")?;
            emit(
                json,
                &serde_json::json!({
                    "status": "budget_ratios_saved",
                    "profile": id,
                    "token_budget_ratios": updated.token_budget_ratios,
                    "token_budgets": updated.token_budgets().ok(),
                    "registry": registry,
                }),
            )?;
        }
        ProviderConfigCommand::SetRuntime {
            id,
            rpm,
            tpm,
            rpd,
            daily_reset_timezone,
            daily_reset_time,
            concurrency,
            cooldown_base_seconds,
            cooldown_max_seconds,
            clear_rpm,
            clear_tpm,
            clear_rpd,
            clear_daily_reset,
        } => {
            if rpm.is_none()
                && tpm.is_none()
                && rpd.is_none()
                && !clear_rpd
                && daily_reset_timezone.is_none()
                && daily_reset_time.is_none()
                && !clear_daily_reset
                && concurrency.is_none()
                && cooldown_base_seconds.is_none()
                && cooldown_max_seconds.is_none()
                && !clear_rpm
                && !clear_tpm
            {
                bail!("indique au moins une limite runtime à modifier");
            }
            if (clear_rpm && rpm.is_some())
                || (clear_tpm && tpm.is_some())
                || (clear_rpd && rpd.is_some())
                || (clear_daily_reset
                    && (daily_reset_timezone.is_some() || daily_reset_time.is_some()))
            {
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
            if clear_rpd {
                runtime.max_requests_per_day = None;
            }
            if let Some(value) = rpd {
                runtime.max_requests_per_day = Some(value);
            }
            if clear_daily_reset {
                runtime.daily_reset_timezone = None;
                runtime.daily_reset_time = None;
            }
            if let Some(value) = daily_reset_timezone {
                runtime.daily_reset_timezone = Some(value.trim().to_owned());
            }
            if let Some(value) = daily_reset_time {
                runtime.daily_reset_time = Some(value.trim().to_owned());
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
            save_provider_registry(&store, &registry)?;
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
        ProviderConfigCommand::SetRetry {
            id,
            max_attempts,
            base_delay_ms,
            max_delay_ms,
            max_retry_after_seconds,
            jitter_percent,
            reset,
        } => {
            if !reset
                && max_attempts.is_none()
                && base_delay_ms.is_none()
                && max_delay_ms.is_none()
                && max_retry_after_seconds.is_none()
                && jitter_percent.is_none()
            {
                bail!("indique au moins un paramètre de nouvelle tentative à modifier");
            }
            let profile = registry
                .providers
                .iter_mut()
                .find(|profile| profile.id == id)
                .with_context(|| format!("profil fournisseur `{id}` introuvable"))?;
            let mut policy = if reset {
                nemo_ai::RetryPolicy::default()
            } else {
                profile.retry_policy
            };
            if let Some(value) = max_attempts {
                policy.max_attempts = value;
            }
            if let Some(value) = base_delay_ms {
                policy.base_delay_ms = value;
            }
            if let Some(value) = max_delay_ms {
                policy.max_delay_ms = value;
            }
            if let Some(value) = max_retry_after_seconds {
                policy.max_retry_after_seconds = value;
            }
            if let Some(value) = jitter_percent {
                policy.jitter_percent = value;
            }
            policy
                .validate()
                .map_err(anyhow::Error::msg)
                .context("validation de la politique de nouvelle tentative")?;
            profile.retry_policy = policy;
            registry.validate().context("validation du registre fournisseurs")?;
            save_provider_registry(&store, &registry)?;
            emit(
                json,
                &serde_json::json!({
                    "status": "retry_policy_saved",
                    "profile": id,
                    "retry_policy": policy,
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
                    nemo_ai::CredentialKeyringStatus::Present => {
                        crate::nemo_println!("Trousseau : entrée trouvée et relue")
                    }
                    nemo_ai::CredentialKeyringStatus::Missing => {
                        crate::nemo_println!(
                            "Trousseau : backend accessible, aucune entrée pour ce profil"
                        )
                    }
                    nemo_ai::CredentialKeyringStatus::Unavailable => {
                        crate::nemo_println!("Trousseau : indisponible")
                    }
                }
                match inspection.source {
                    nemo_ai::CredentialSource::SystemKeyring => {
                        crate::nemo_println!("Source effective : trousseau système")
                    }
                    nemo_ai::CredentialSource::Environment => crate::nemo_println!(
                        "Source effective : variable d'environnement {}",
                        inspection.environment_variable.as_deref().unwrap_or("(non précisée)")
                    ),
                    nemo_ai::CredentialSource::None => {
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
        ProviderConfigCommand::RemoveAllCredentials => {
            let mut removed = 0_usize;
            let mut failed_profiles = Vec::new();
            for profile in &registry.providers {
                match delete_provider_credential(&profile.id) {
                    Ok(true) => removed += 1,
                    Ok(false) => {}
                    Err(_) => failed_profiles.push(profile.id.clone()),
                }
            }
            if !failed_profiles.is_empty() {
                bail!(
                    "impossible de supprimer les identifiants du trousseau pour : {}",
                    failed_profiles.join(", ")
                );
            }
            emit(
                json,
                &serde_json::json!({
                    "status": "credentials_removed",
                    "profiles_checked": registry.providers.len(),
                    "credentials_removed": removed,
                }),
            )?;
        }
    }
    Ok(())
}
