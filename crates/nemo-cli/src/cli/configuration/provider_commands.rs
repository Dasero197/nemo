use super::*;

pub(crate) fn run_provider_config(
    command: ProviderConfigCommand,
    json: bool,
    no_interactive: bool,
    yes: bool,
) -> Result<()> {
    let store = provider_config_store()?;
    let mut registry = load_provider_registry(&store)?;
    match command {
        ProviderConfigCommand::Inspect { provider } => {
            inspect_provider(&registry, json, &provider)?;
        }
        ProviderConfigCommand::List => {
            list_providers(&registry, json)?;
        }
        ProviderConfigCommand::Add {
            id,
            kind,
            model,
            connection,
            base_url,
            allow_insecure_http,
            api_key_env,
            timeout_seconds,
            max_context_tokens,
            max_supported_output_tokens,
            temperature,
            capabilities,
            default,
        } => {
            let requested_kind = kind
                .as_deref()
                .map(crate::cli::commands::values::parse_provider_kind)
                .transpose()?;
            let capabilities = capabilities
                .iter()
                .map(|value| parse_capability(value))
                .collect::<Result<Vec<_>>>()?;
            let existing = registry.get(&id).cloned();
            let target_options_given =
                base_url.is_some() || api_key_env.is_some() || allow_insecure_http;
            let connection = resolve_profile_connection(
                &registry,
                existing.as_ref(),
                connection.as_deref(),
                requested_kind,
                target_options_given,
            )?;
            let kind = match (requested_kind, &connection) {
                (_, Some(connection)) => connection.kind,
                (Some(kind), None) => kind,
                (None, None) => bail!("--kind est obligatoire sans --connection"),
            };
            // Une option omise garde la valeur du profil existant de même protocole :
            // mettre à jour le modèle ne doit pas renvoyer la clé vers l'URL par défaut.
            let same_kind = existing.as_ref().filter(|existing| existing.kind == kind);
            let base_url = base_url.or_else(|| same_kind.and_then(|e| e.base_url.clone()));
            let api_key_env =
                api_key_env.or_else(|| same_kind.and_then(|e| e.credential_env.clone()));
            let allow_insecure_http =
                allow_insecure_http || same_kind.is_some_and(|e| e.allow_insecure_http);
            let timeout_seconds = timeout_seconds
                .or_else(|| same_kind.map(|e| e.timeout_seconds))
                .unwrap_or(nemo_config::defaults().llm.generation.timeout_seconds);
            let temperature = temperature
                .or_else(|| same_kind.map(|e| e.temperature))
                .unwrap_or(nemo_config::defaults().llm.generation.temperature);
            if connection.is_none() && kind == ProviderKind::OpenAiCompatible && base_url.is_none()
            {
                bail!(
                    "--base-url est obligatoire pour un service compatible OpenAI ; sans elle la clé partirait vers api.openai.com"
                );
            }
            // Une clé enregistrée pour un autre protocole ou un autre endpoint ne
            // doit jamais partir vers la nouvelle cible.
            let configured_endpoint = connection.as_ref().map_or_else(
                || base_url.as_deref().unwrap_or_else(|| kind.default_base_url()),
                ProviderConnection::effective_base_url,
            );
            let configured_endpoint = configured_endpoint.trim_end_matches('/').to_owned();
            let target_changed = existing.as_ref().is_some_and(|existing| {
                existing.kind != kind || existing.effective_base_url() != configured_endpoint
            });
            let mut profile = ProviderProfile::new(id, kind, model);
            if let Some(existing) = existing {
                // Une mise à jour des champs exposés par `add` ne doit pas effacer
                // les réglages de fallback/retry, qui ont leurs propres commandes.
                // En revanche, les capacités sont invalidées dès que le modèle,
                // le protocole ou l'endpoint change : elles ne sont pas transférables.
                let same_model_target = existing.kind == kind
                    && existing.model == profile.model
                    && existing.effective_base_url() == configured_endpoint.as_str();
                profile.retry_policy = existing.retry_policy;
                profile.fallback_profiles = existing.fallback_profiles;
                if same_model_target {
                    profile.capabilities = existing.capabilities;
                    profile.max_context_tokens = existing.max_context_tokens;
                    profile.max_input_tokens = existing.max_input_tokens;
                    profile.max_supported_output_tokens = existing.max_supported_output_tokens;
                    profile.model_contract = existing.model_contract;
                }
                profile.token_budget_ratios = existing.token_budget_ratios;
                profile.runtime = existing.runtime;
            }
            match &connection {
                Some(connection) => connection.apply_to(&mut profile),
                None => {
                    profile.base_url = base_url;
                    profile.allow_insecure_http = allow_insecure_http;
                    profile.credential_env = api_key_env;
                }
            }
            profile.timeout_seconds = timeout_seconds;
            // Les anciennes limites absolues sont ignorées : le Digest calcule
            // ses budgets depuis les capacités et ratios du profil.
            profile.legacy_max_output_tokens = None;
            profile.max_context_tokens = max_context_tokens.or(profile.max_context_tokens);
            profile.max_supported_output_tokens =
                max_supported_output_tokens.or(profile.max_supported_output_tokens);
            profile.temperature = temperature;
            if !capabilities.is_empty() {
                let mut unique = Vec::with_capacity(capabilities.len());
                for capability in capabilities {
                    if !unique.contains(&capability) {
                        unique.push(capability);
                    }
                }
                profile.capabilities = unique;
            }
            let profile_id = profile.id.clone();
            let declared = profile.capabilities.clone();
            registry.upsert(profile)?;
            // Seule la clé propre d'un profil suit sa cible ; celle d'une connexion
            // appartient à la connexion et ne bouge jamais ici.
            let credential_removed = target_changed
                && connection.is_none()
                && nemo_ai::delete_provider_credential(&profile_id).unwrap_or(false);
            if default {
                for capability in declared {
                    registry.set_default_for(capability, &profile_id)?;
                }
            }
            save_provider_registry(&store, &registry)?;
            emit(
                json,
                &serde_json::json!({
                    "status": "saved",
                    "credential_removed": credential_removed,
                    "credential_note": credential_removed.then_some("le protocole ou l'endpoint a changé : l'identifiant enregistré a été retiré du trousseau ; enregistre celui de la nouvelle cible avec `nemo config providers set-credential`"),
                    "config": store.path().display().to_string(),
                    "registry": registry,
                }),
            )?;
        }
        ProviderConfigCommand::Remove { id } => {
            remove_provider(&mut registry, &store, json, id)?;
        }
        ProviderConfigCommand::Models { target, capability, search } => {
            list_provider_models(&registry, json, no_interactive, &target, capability, search)?;
        }
        ProviderConfigCommand::Test { id, target, models, capabilities } => {
            test_provider_models(
                &registry,
                json,
                no_interactive,
                id,
                &target,
                models,
                capabilities,
                yes,
            )?;
        }
        ProviderConfigCommand::Refresh { connection, kind, profiles, no_probe, remove_missing } => {
            refresh_providers(
                &mut registry,
                &store,
                json,
                no_interactive,
                yes,
                RefreshOptions { connection, kind, profiles, no_probe, remove_missing },
            )?;
        }
        ProviderConfigCommand::Connections { command } => {
            run_provider_connections(&mut registry, &store, json, no_interactive, command)?;
        }
        ProviderConfigCommand::Defaults { command } => {
            run_provider_defaults(&mut registry, &store, json, command)?;
        }
        ProviderConfigCommand::SetCapabilities { id, capabilities } => {
            set_provider_capabilities(&mut registry, &store, json, id, capabilities)?;
        }
        ProviderConfigCommand::SetFallbacks { id, fallback_profiles } => {
            set_provider_fallbacks(&mut registry, &store, json, id, fallback_profiles)?;
        }
        ProviderConfigCommand::SetContextLimit { id, tokens, clear } => {
            set_provider_context_limit(&mut registry, &store, json, id, tokens, clear)?;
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
            set_provider_request_accounting(
                &mut registry,
                &store,
                json,
                id,
                fixed_overhead_tokens,
                per_message_overhead_tokens,
                per_tool_overhead_tokens,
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
            let mut policy =
                if reset { nemo_ai::RetryPolicy::default() } else { profile.retry_policy };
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
            set_provider_credential(&registry, json, no_interactive, id)?;
        }
        ProviderConfigCommand::CredentialStatus { id } => {
            show_provider_credential_status(&registry, json, id)?;
        }
        ProviderConfigCommand::RemoveCredential { id } => {
            remove_provider_credential(&registry, json, id)?;
        }
        ProviderConfigCommand::RemoveAllCredentials => {
            remove_all_provider_credentials(&registry, json)?;
        }
    }
    Ok(())
}

/// Connexion à appliquer à un profil ajouté ou mis à jour : celle demandée, sinon
/// celle qu'il utilise déjà, tant qu'aucune option ne la contredit.
fn resolve_profile_connection(
    registry: &ProviderRegistry,
    existing: Option<&ProviderProfile>,
    requested: Option<&str>,
    requested_kind: Option<ProviderKind>,
    target_options_given: bool,
) -> Result<Option<ProviderConnection>> {
    if let Some(id) = requested {
        let connection =
            registry.connection(id).cloned().with_context(|| connection_not_found(id))?;
        if let Some(kind) = requested_kind.filter(|kind| *kind != connection.kind) {
            bail!(
                "--kind {} contredit la connexion `{id}` ({}) ; retire --kind ou choisis une autre connexion",
                kind.as_str(),
                connection.kind.as_str()
            );
        }
        return Ok(Some(connection));
    }
    let Some(existing) = existing else { return Ok(None) };
    let Some(current) = existing.connection.as_deref() else { return Ok(None) };
    let kind_changes = requested_kind.is_some_and(|kind| kind != existing.kind);
    if target_options_given || kind_changes {
        // La commande proposée garde les réglages de la connexion : seule l'adresse change.
        let connection = registry.connection(current);
        let readdress = crate::cli::hints::connection_add(crate::cli::hints::ConnectionSpec {
            id: current,
            kind: connection.map_or(existing.kind, |connection| connection.kind).as_str(),
            address: crate::cli::hints::ConnectionAddress::Placeholder,
            allow_insecure_http: connection
                .is_some_and(|connection| connection.allow_insecure_http),
            api_key_env: connection.and_then(|connection| connection.credential_env.as_deref()),
        });
        bail!(
            "le profil `{}` utilise la connexion `{current}` : change son adresse avec `{readdress}`, ou détache-le d'abord avec `{}`",
            existing.id,
            crate::cli::hints::connection_detach(&existing.id)
        );
    }
    Ok(registry.connection(current).cloned())
}
