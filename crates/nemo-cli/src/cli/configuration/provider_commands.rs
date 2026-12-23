use super::*;
use nemo_fs::ReadablePath;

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
            list_providers(&store, &registry, json)?;
        }
        ProviderConfigCommand::Add {
            id,
            kind,
            model,
            connection,
            base_url,
            allow_insecure_http,
            https_only,
            api_key_env,
            no_api_key_env,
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
            let transport =
                TransportOptions { api_key_env, no_api_key_env, allow_insecure_http, https_only };
            let ((profile_id, target_change, dropped), cleanup) =
                update_provider_registry_reporting(&store, &mut registry, |registry| {
                    let existing = registry.get(&id).cloned();
                    let target_options_given = base_url.is_some() || transport.given();
                    let connection = resolve_profile_connection(
                        registry,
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
                    // Une adresse omise garde celle du profil existant de même protocole :
                    // mettre à jour le modèle ne doit pas renvoyer la clé vers l'URL par défaut.
                    let same_kind = existing.as_ref().filter(|existing| existing.kind == kind);
                    let base_url = base_url.or_else(|| same_kind.and_then(|e| e.base_url.clone()));
                    if connection.is_none()
                        && kind == ProviderKind::OpenAiCompatible
                        && base_url.is_none()
                    {
                        bail!(
                            "--base-url est obligatoire pour un service compatible OpenAI ; sans elle la clé partirait vers api.openai.com"
                        );
                    }
                    // La mise à jour part du profil existant : retry, secours, ratios,
                    // politique d'exécution, tarification et valeurs rafraîchies
                    // restent. Ce qui décrit le modèle n'est remis à zéro que si le
                    // type, l'adresse ou le modèle change.
                    let previous_transport = existing.as_ref().map(|existing| {
                        (nemo_ai::KeyTarget::of_profile(existing), Transport::of_profile(existing))
                    });
                    let (mut profile, previous) = match existing {
                        Some(existing) => {
                            let previous = existing.model_target();
                            (existing, Some(previous))
                        }
                        None => (ProviderProfile::new(id, kind, model.clone()), None),
                    };
                    profile.kind = kind;
                    profile.model = model;
                    let dropped = match &connection {
                        Some(connection) => {
                            connection.apply_to(&mut profile);
                            Transport::default()
                        }
                        None => {
                            profile.connection = None;
                            profile.base_url = base_url;
                            // Variable de clé et autorisation HTTP omises restent tant
                            // que type et adresse ne changent pas ; nommées pour un
                            // service, elles ne suivent pas vers une autre adresse.
                            let (resolved, dropped) = transport.resolve(
                                previous_transport.as_ref().map(|(target, kept)| (target, kept)),
                                &nemo_ai::KeyTarget::of_profile(&profile),
                            );
                            profile.credential_env = resolved.credential_env;
                            profile.allow_insecure_http = resolved.allow_insecure_http;
                            dropped
                        }
                    };
                    let target_change = previous
                        .as_ref()
                        .and_then(|previous| profile.reset_after_target_change(previous));
                    // Délai et température sont des choix de l'utilisateur : omis, ils
                    // restent ceux du profil, ou les valeurs par défaut d'un nouveau.
                    if let Some(seconds) = timeout_seconds {
                        profile.timeout_seconds = seconds;
                    }
                    // Les anciennes limites absolues sont ignorées : le Digest calcule
                    // ses budgets depuis les capacités et ratios du profil.
                    profile.legacy_max_output_tokens = None;
                    if let Some(tokens) = max_context_tokens {
                        profile.max_context_tokens = Some(tokens);
                        nemo_ai::RefreshField::MaxContextTokens.forget(&mut profile);
                    }
                    if let Some(tokens) = max_supported_output_tokens {
                        profile.max_supported_output_tokens = Some(tokens);
                        nemo_ai::RefreshField::MaxSupportedOutputTokens.forget(&mut profile);
                    }
                    if let Some(temperature) = temperature {
                        profile.temperature = temperature;
                    }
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
                    if default {
                        for capability in declared {
                            registry.set_default_for(capability, &profile_id)?;
                        }
                    }
                    Ok((profile_id, target_change, dropped))
                })
                .map_err(|error| {
                    crate::cli::explain_insecure_http(error, crate::cli::insecure_http_flag_fix)
                })?;
            // Une clé saisie pour un autre protocole ou une autre adresse ne part
            // jamais vers la nouvelle cible : la transaction l'a retirée.
            report_credential_cleanup(&cleanup);
            report_target_changes(target_change.as_slice());
            if let Some(profile) = registry.get(&profile_id) {
                report_dropped_transport(
                    &format!("Le profil `{profile_id}`"),
                    profile.effective_base_url(),
                    &dropped,
                );
            }
            let credential_removed = !cleanup.removed.is_empty();
            let limits_note = registry
                .get(&profile_id)
                .filter(|profile| {
                    profile.uses_generation_budgets()
                        && (profile.max_context_tokens.is_none()
                            || profile.max_supported_output_tokens.is_none())
                })
                .map(|profile| missing_limits_note(profile.kind, &profile_id));
            let data = serde_json::json!({
                "status": "saved",
                "limits_note": limits_note,
                "credential_removed": credential_removed,
                "credential_note": credential_removed.then(|| format!("le protocole ou l'adresse a changé : l'identifiant enregistré a été retiré du trousseau ; enregistre celui de la nouvelle cible avec `{}`", crate::cli::hints::profile_set_credential(&profile_id))),
                "credential_cleanup": cleanup,
                "target_change": target_change,
                "dropped_target_settings": (!dropped.is_empty()).then_some(&dropped),
                "config": store.path().readable(),
                "registry": registry,
            });
            let mut sentences = vec![format!("Profil `{profile_id}` enregistré.")];
            if credential_removed {
                sentences.push(
                    "L'identifiant enregistré a été retiré du trousseau : le protocole ou l'adresse a changé."
                        .to_owned(),
                );
            }
            if !dropped.is_empty() {
                sentences
                    .push("Des réglages propres à l'ancienne cible ont été retirés.".to_owned());
            }
            if let Some(note) = limits_note {
                sentences.push(format!("Étape suivante : {note}."));
            }
            emit_presentation(
                json,
                &outcome_model(
                    "Profil enregistré",
                    nemo_core::PresentationBadge::success("ENREGISTRÉ"),
                    sentences,
                    &data,
                )?,
            )?;
        }
        ProviderConfigCommand::Remove { id, with_credential } => {
            remove_provider(&mut registry, &store, json, id, with_credential)?;
        }
        ProviderConfigCommand::Models { target, capability, search } => {
            let resolver = store.credential_resolver();
            list_provider_models(
                &resolver,
                &registry,
                json,
                no_interactive,
                &target,
                capability,
                search,
            )?;
        }
        ProviderConfigCommand::Test { id, target, models, capabilities } => {
            test_provider_models(
                &store.credential_resolver(),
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
            let interaction = KeyInteraction { json, no_interactive, yes };
            run_provider_connections(&mut registry, &store, interaction, command)?;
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
            let interaction = KeyInteraction { json, no_interactive, yes };
            set_provider_context_limit(&mut registry, &store, interaction, id, tokens, clear)?;
        }
        ProviderConfigCommand::SetPricing {
            id,
            currency,
            input_per_million,
            output_per_million,
            pricing_version,
            clear,
        } => {
            let pricing = if clear {
                None
            } else {
                Some(PricingRequest {
                    currency: currency.unwrap_or_default(),
                    input_per_million: input_per_million.unwrap_or_default(),
                    output_per_million: output_per_million.unwrap_or_default(),
                    version: pricing_version,
                })
            };
            set_provider_pricing(&mut registry, &store, json, id, pricing)?;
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
            update_provider_registry(&store, &mut registry, |registry| {
                let profile = registry
                    .providers
                    .iter_mut()
                    .find(|profile| profile.id == id)
                    .with_context(|| format!("profil fournisseur `{id}` introuvable"))?;
                if let Some(context) = max_context_tokens {
                    profile.max_context_tokens = Some(context);
                    nemo_ai::RefreshField::MaxContextTokens.forget(profile);
                }
                if let Some(input) = max_input_tokens {
                    profile.max_input_tokens = Some(input);
                }
                if let Some(output) = max_output_capacity_tokens {
                    profile.max_supported_output_tokens = Some(output);
                    nemo_ai::RefreshField::MaxSupportedOutputTokens.forget(profile);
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
                Ok(())
            })?;
            let updated = registry.get(&id).context("profil mis à jour introuvable")?;
            let tokens =
                |value: Option<u32>| format_provider_tokens(value.map(u64::from), "non déclarée");
            let sentences = vec![
                format!(
                    "Contrat du modèle de `{id}` : fenêtre {} jetons, entrée maximale {}, capacité de sortie {}.",
                    tokens(updated.max_context_tokens),
                    tokens(updated.max_input_tokens),
                    tokens(updated.max_supported_output_tokens),
                ),
                format!(
                    "Comptabilisation du contexte : {} ; réserve de sécurité de {} jetons en entrée et de {} en sortie.",
                    label_of(&updated.model_contract.context_accounting),
                    format_provider_tokens(
                        Some(u64::from(updated.model_contract.context_safety_reserve_tokens)),
                        "?"
                    ),
                    format_provider_tokens(
                        Some(u64::from(updated.model_contract.output_safety_reserve_tokens)),
                        "?"
                    ),
                ),
            ];
            emit_saved(
                json,
                "Contrat du modèle enregistré",
                sentences,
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
            update_provider_registry(&store, &mut registry, |registry| {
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
                Ok(())
            })?;
            let updated = registry.get(&id).context("profil mis à jour introuvable")?;
            let tokenizer = &updated.model_contract.tokenizer;
            let sentences = vec![
                format!(
                    "Décompte des jetons de `{id}` : {}, portée de comptage {}.",
                    label_of(&tokenizer.backend),
                    label_of(&tokenizer.counting_scope),
                ),
                format!(
                    "Incertitude retenue : {} %.{}",
                    tokenizer.uncertainty_percent,
                    if tokenizer.allow_estimator_fallback {
                        " Une estimation sert de repli si le décompte des jetons est indisponible."
                    } else {
                        " Aucun repli sur une estimation si le décompte des jetons est indisponible."
                    }
                ),
            ];
            emit_saved(
                json,
                "Décompte des jetons enregistré",
                sentences,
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
            update_provider_registry(&store, &mut registry, |registry| {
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
                Ok(())
            })?;
            let updated = registry.get(&id).context("profil mis à jour introuvable")?;
            let ratios = &updated.token_budget_ratios;
            let sentences = vec![format!(
                "Ratios de budget de `{id}` : contexte réservé 1/{}, requête unique 1/{} du contexte en entrée, {} octet(s) pour {} jeton(s).",
                ratios.context_overhead_divisor,
                ratios.single_shot_input_context_divisor,
                ratios.tokens_per_byte_denominator,
                ratios.tokens_per_byte_numerator,
            )];
            emit_saved(
                json,
                "Ratios de budget enregistrés",
                sentences,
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
            let runtime = update_provider_registry(&store, &mut registry, |registry| {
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
                // Un quota saisi ou effacé à la main n'appartient plus au rafraîchissement.
                for (explicit, field) in [
                    (rpm.is_some() || clear_rpm, nemo_ai::RefreshField::MaxRequestsPerMinute),
                    (tpm.is_some() || clear_tpm, nemo_ai::RefreshField::MaxTokensPerMinute),
                    (rpd.is_some() || clear_rpd, nemo_ai::RefreshField::MaxRequestsPerDay),
                ] {
                    if explicit {
                        field.forget(profile);
                    }
                }
                registry.validate().context("validation du registre fournisseurs")?;
                Ok(runtime)
            })?;
            let limit = |value: Option<u64>| match value {
                Some(value) => format_provider_tokens(Some(value), "?"),
                None => "aucune limite".to_owned(),
            };
            let sentences = vec![
                format!(
                    "Limites d'exécution de `{id}` : requêtes par minute, {} ; jetons par minute, {} ; requêtes par jour, {}.",
                    limit(runtime.max_requests_per_minute.map(u64::from)),
                    limit(runtime.max_tokens_per_minute),
                    limit(runtime.max_requests_per_day.map(u64::from)),
                ),
                format!(
                    "{} requête(s) simultanée(s) au plus ; pause de {} s à {} s après un échec.",
                    runtime.max_concurrent_requests,
                    runtime.cooldown_base_seconds,
                    runtime.cooldown_max_seconds,
                ),
            ];
            emit_saved(
                json,
                "Limites d'exécution enregistrées",
                sentences,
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
            let policy = update_provider_registry(&store, &mut registry, |registry| {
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
                Ok(policy)
            })?;
            let sentences = vec![format!(
                "Nouvelles tentatives de `{id}` : {} appel(s) au plus, délai de {} ms à {} ms, attente demandée par le serveur acceptée jusqu'à {} s, variation de {} %.",
                policy.max_attempts,
                policy.base_delay_ms,
                policy.max_delay_ms,
                policy.max_retry_after_seconds,
                policy.jitter_percent,
            )];
            emit_saved(
                json,
                "Nouvelles tentatives enregistrées",
                sentences,
                &serde_json::json!({
                    "status": "retry_policy_saved",
                    "profile": id,
                    "retry_policy": policy,
                    "registry": registry,
                }),
            )?;
        }
        ProviderConfigCommand::SetCredential { id } => {
            set_provider_credential(&store, &registry, json, no_interactive, id)?;
        }
        ProviderConfigCommand::CredentialStatus { id } => {
            show_provider_credential_status(&store, &registry, json, id)?;
        }
        ProviderConfigCommand::RemoveCredential { id } => {
            remove_provider_credential(&store, json, id)?;
        }
        ProviderConfigCommand::RebindCredential { id } => {
            let interaction = KeyInteraction { json, no_interactive, yes };
            rebind_provider_credential(&store, &registry, interaction, id)?;
        }
        ProviderConfigCommand::RemoveAllCredentials { dry_run, list_only } => {
            let interaction = KeyInteraction { json, no_interactive, yes };
            remove_all_provider_credentials(&store, interaction, dry_run, list_only)?;
        }
    }
    Ok(())
}

/// Connexion à appliquer à un profil ajouté ou mis à jour : celle demandée, sinon
/// celle qu'il utilise déjà, tant qu'aucune option ne la contredit.
pub(crate) fn resolve_profile_connection(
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
        // La commande proposée ne change que l'adresse. Variable de clé et
        // autorisation HTTP, accordées à l'ancienne, sont à redonner sciemment.
        let connection = registry.connection(current);
        let readdress = crate::cli::hints::connection_add(crate::cli::hints::ConnectionSpec {
            id: current,
            kind: connection.map_or(existing.kind, |connection| connection.kind).as_str(),
            address: crate::cli::hints::ConnectionAddress::Placeholder,
            allow_insecure_http: false,
            api_key_env: None,
        });
        bail!(
            "le profil `{}` utilise la connexion `{current}` : change son adresse avec `{readdress}`, ou détache-le d'abord avec `{}`",
            existing.id,
            crate::cli::hints::connection_detach(&existing.id)
        );
    }
    Ok(registry.connection(current).cloned())
}

/// Libellé français d'une valeur de réglage ; une valeur que le vocabulaire ne connaît pas
/// reste telle qu'on la saisit dans la commande (sans tiret bas).
fn label_of<T: Serialize>(value: &T) -> String {
    serde_json::to_value(value)
        .ok()
        .and_then(|value| {
            value.as_str().map(|name| {
                crate::presentation::vocabulary::state_label(name)
                    .map_or_else(|| name.replace('_', "-"), str::to_owned)
            })
        })
        .unwrap_or_else(|| "?".to_owned())
}

/// Phrase qui dit comment fournir les limites du modèle qui manquent. `refresh`
/// n'est proposé que si le type de fournisseur les publie : OpenAI ne les
/// annonce pas, et Ollama ou llama.cpp ne donnent qu'une fenêtre maximale,
/// jamais proposée comme limite.
fn missing_limits_note(kind: ProviderKind, profile_id: &str) -> String {
    use crate::cli::hints;
    let declare = hints::provider_set_model_limits(
        profile_id,
        &[(hints::ModelLimit::ContextTokens, None), (hints::ModelLimit::OutputTokens, None)],
    );
    let prefix = "les limites du modèle ne sont pas déclarées, le moteur IA les exige : ";
    if kind.publishes_refreshable_limits() {
        return format!(
            "{prefix}lis-les avec `{}` ou déclare-les avec `{declare}`",
            hints::provider_refresh(profile_id)
        );
    }
    if kind == ProviderKind::Ollama {
        return format!(
            "{prefix}déclare la fenêtre de contexte avec `{}` et les autres limites avec `{declare}`",
            hints::provider_set_context_limit_choose(profile_id)
        );
    }
    format!("{prefix}déclare-les avec `{declare}`")
}

#[cfg(test)]
mod missing_limits_note_tests {
    use super::*;

    #[test]
    fn the_note_only_offers_refresh_where_the_kind_publishes_limits() {
        for kind in [ProviderKind::Gemini, ProviderKind::Anthropic, ProviderKind::OpenAiCompatible]
        {
            let note = missing_limits_note(kind, "p");
            assert!(note.contains("providers refresh --profile p"), "{kind:?}: {note}");
            assert!(note.contains("set-model-limits"), "{kind:?}: {note}");
        }
        for kind in [ProviderKind::OpenAi, ProviderKind::LlamaCpp, ProviderKind::Ollama] {
            let note = missing_limits_note(kind, "p");
            assert!(!note.contains("refresh"), "{kind:?}: {note}");
            assert!(note.contains("set-model-limits"), "{kind:?}: {note}");
        }
        let ollama = missing_limits_note(ProviderKind::Ollama, "p");
        assert!(ollama.contains("set-context-limit p --tokens N"), "{ollama}");
    }
}
