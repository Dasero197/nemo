//! Limites et contrat du modèle : contexte déclaré et comptabilisation des requêtes.
use super::*;

/// Fenêtres proposées pour Ollama, croissantes (`ai.ollama.context_window_presets`).
pub(crate) fn ollama_window_presets() -> &'static [u32] {
    &nemo_config::defaults().ai.ollama.context_window_presets
}

/// Plus grande fenêtre proposée : au-delà, la mémoire qu'Ollama réserve se confirme.
pub(crate) fn largest_ollama_preset() -> u32 {
    ollama_window_presets().last().copied().unwrap_or(u32::MAX)
}

/// La fenêtre `tokens` fait réserver à Ollama plus de mémoire que les tailles proposées.
pub(crate) fn needs_window_confirmation(kind: ProviderKind, tokens: u32) -> bool {
    kind == ProviderKind::Ollama && tokens > largest_ollama_preset()
}

/// « 8 192 convient à la plupart des machines ; 32 768 demande nettement plus de
/// mémoire », d'après les tailles proposées.
pub(crate) fn ollama_presets_sentence() -> String {
    ollama_window_presets()
        .iter()
        .enumerate()
        .map(|(index, size)| {
            let size = format_provider_tokens(Some(u64::from(*size)), "?");
            if index == 0 {
                format!("{size} convient à la plupart des machines")
            } else {
                format!("{size} demande nettement plus de mémoire")
            }
        })
        .collect::<Vec<_>>()
        .join(" ; ")
}

/// Ce qu'une grande fenêtre Ollama coûte, avant de la garder.
pub(crate) fn large_window_warning(id: &str, tokens: u32) -> String {
    format!(
        "Ollama réservera la mémoire de {} tokens au chargement du modèle de `{id}` ({}) : si la mémoire manque, le modèle charge lentement ou ne se charge plus",
        format_provider_tokens(Some(u64::from(tokens)), "?"),
        ollama_presets_sentence()
    )
}

/// Modifie la limite de contexte déclarée d'un profil. Une fenêtre Ollama au-delà
/// des tailles proposées se confirme (question, ou `--yes`) ; la confirmation est
/// notée dans le profil et fait taire l'avertissement de `nemo doctor`.
pub(crate) fn set_provider_context_limit(
    registry: &mut ProviderRegistry,
    store: &AiConfigStore,
    interaction: KeyInteraction,
    id: String,
    tokens: Option<u32>,
    clear: bool,
) -> Result<()> {
    let json = interaction.json;
    let tokens = if clear { None } else { tokens };
    let kind = registry.get(&id).map(|profile| profile.kind);
    let large =
        tokens.filter(|tokens| kind.is_some_and(|kind| needs_window_confirmation(kind, *tokens)));
    if let Some(large) = large
        && !interaction.yes
    {
        let warning = large_window_warning(&id, large);
        if !crate::cli::interactions::can_ask(json, interaction.no_interactive) {
            bail!(
                "confirmation requise : {warning} ; relance avec --yes pour garder cette fenêtre"
            );
        }
        if !crate::cli::interactions::prompt_yes_no(&format!("{warning}. Garder cette fenêtre ?"))?
        {
            bail!("fenêtre de `{id}` inchangée");
        }
    }
    let lowered = update_provider_registry(store, registry, |registry| {
        let mut profile = registry
            .get(&id)
            .cloned()
            .with_context(|| format!("profil fournisseur `{id}` introuvable"))?;
        profile.max_context_tokens = tokens;
        // Une sortie ou une entrée au-delà de la nouvelle fenêtre ne tiendrait plus
        // dans le contrat du modèle : elles suivent la fenêtre.
        let mut lowered = Vec::new();
        if let Some(window) = tokens {
            for (value, label) in [
                (&mut profile.max_supported_output_tokens, "capacité de sortie"),
                (&mut profile.max_input_tokens, "entrée maximale"),
            ] {
                if value.is_some_and(|current| current > window) {
                    *value = Some(window);
                    lowered.push(label);
                }
            }
        }
        profile.large_context_confirmed =
            large.filter(|tokens| needs_window_confirmation(profile.kind, *tokens));
        nemo_ai::RefreshField::MaxContextTokens.forget(&mut profile);
        // `upsert` relève la version du registre qu'exige une fenêtre confirmée.
        registry
            .upsert(profile)
            .context("validation de la limite de contexte et des chaînes fallback")?;
        Ok(lowered)
    })?;
    let mut sentences = vec![match tokens {
        Some(window) => format!(
            "Limite de contexte de `{id}` : {} tokens.",
            format_provider_tokens(Some(u64::from(window)), "?")
        ),
        None => format!("Limite de contexte de `{id}` : retirée."),
    }];
    if large.is_some() {
        sentences.push("Fenêtre confirmée : `nemo doctor` ne l'avertira plus.".to_owned());
    }
    if !lowered.is_empty() {
        sentences.push(format!(
            "Une limite ne peut pas dépasser la fenêtre ; valeurs ramenées à cette limite : {}.",
            lowered.join(" ; ")
        ));
    }
    let data = serde_json::json!({
        "status": "context_limit_saved",
        "profile": id,
        "max_context_tokens": tokens,
        "large_context_confirmed": large.is_some(),
        "lowered": lowered,
        "registry": registry,
    });
    emit_presentation(
        json,
        &outcome_model(
            "Limite de contexte enregistrée",
            nemo_core::PresentationBadge::success("ENREGISTRÉ"),
            sentences,
            &data,
        )?,
    )?;
    Ok(())
}

/// Configure les surcoûts en tokens ajoutés par le format de requête.
pub(crate) fn set_provider_request_accounting(
    registry: &mut ProviderRegistry,
    store: &AiConfigStore,
    json: bool,
    id: String,
    fixed_overhead_tokens: Option<u32>,
    per_message_overhead_tokens: Option<u32>,
    per_tool_overhead_tokens: Option<u32>,
) -> Result<()> {
    if fixed_overhead_tokens.is_none()
        && per_message_overhead_tokens.is_none()
        && per_tool_overhead_tokens.is_none()
    {
        bail!("indique au moins un paramètre de comptabilisation à modifier");
    }
    update_provider_registry(store, registry, |registry| {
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
        Ok(())
    })?;
    let updated = registry.get(&id).context("profil mis à jour introuvable")?;
    let accounting = &updated.model_contract.request_accounting;
    let sentences = vec![format!(
        "Surcoûts de requête de `{id}` : {} tokens fixes, {} par message, {} par outil.",
        format_provider_tokens(Some(u64::from(accounting.fixed_overhead_tokens)), "?"),
        format_provider_tokens(Some(u64::from(accounting.per_message_overhead_tokens)), "?"),
        format_provider_tokens(Some(u64::from(accounting.per_tool_overhead_tokens)), "?"),
    )];
    let data = serde_json::json!({
        "status": "request_accounting_saved",
        "profile": id,
        "request_accounting": accounting,
        "registry": registry,
    });
    emit_presentation(
        json,
        &outcome_model(
            "Comptabilisation des requêtes enregistrée",
            nemo_core::PresentationBadge::success("ENREGISTRÉ"),
            sentences,
            &data,
        )?,
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_presets_give_one_wording_everywhere() {
        assert_eq!(
            ollama_presets_sentence(),
            "8 192 convient à la plupart des machines ; 32 768 demande nettement plus de mémoire"
        );
        assert!(!needs_window_confirmation(ProviderKind::Ollama, 32_768));
        assert!(needs_window_confirmation(ProviderKind::Ollama, 32_769));
        assert!(!needs_window_confirmation(ProviderKind::LlamaCpp, 131_072));
    }

    #[test]
    fn a_large_ollama_window_is_kept_only_once_confirmed() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let store = provider_config_store_in(directory.path());
        let mut registry = ProviderRegistry::default();
        update_provider_registry(&store, &mut registry, |registry| {
            registry
                .upsert(ProviderProfile::new(
                    "local".to_owned(),
                    ProviderKind::Ollama,
                    "qwen3:8b".to_owned(),
                ))
                .map_err(anyhow::Error::from)
        })?;
        let scripted = KeyInteraction { json: true, no_interactive: true, yes: false };

        let error = set_provider_context_limit(
            &mut registry,
            &store,
            scripted,
            "local".to_owned(),
            Some(131_072),
            false,
        )
        .err()
        .context("--yes aurait dû être exigé")?;
        assert!(error.to_string().contains("relance avec --yes"), "{error}");
        assert_eq!(
            load_provider_registry(&store)?.get("local").and_then(|p| p.max_context_tokens),
            None
        );

        let confirmed = KeyInteraction { yes: true, ..scripted };
        set_provider_context_limit(
            &mut registry,
            &store,
            confirmed,
            "local".to_owned(),
            Some(131_072),
            false,
        )?;
        let saved = load_provider_registry(&store)?;
        let local = saved.get("local").context("profil")?;
        assert!(local.large_context_is_confirmed());

        // Une fenêtre courante n'a rien à confirmer, et efface l'ancienne réponse.
        set_provider_context_limit(
            &mut registry,
            &store,
            scripted,
            "local".to_owned(),
            Some(8_192),
            false,
        )?;
        let local = load_provider_registry(&store)?.get("local").cloned().context("profil")?;
        assert_eq!((local.max_context_tokens, local.large_context_confirmed), (Some(8_192), None));
        Ok(())
    }

    /// La réduction conseillée par `nemo doctor` doit aboutir quand la sortie
    /// déclarée égale l'ancienne fenêtre.
    #[test]
    fn lowering_the_window_brings_the_output_capacity_with_it() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let store = provider_config_store_in(directory.path());
        let mut registry = ProviderRegistry::default();
        update_provider_registry(&store, &mut registry, |registry| {
            let mut profile =
                ProviderProfile::new("oll".to_owned(), ProviderKind::Ollama, "qwen3:8b".to_owned());
            profile.max_context_tokens = Some(131_072);
            profile.max_supported_output_tokens = Some(131_072);
            profile.large_context_confirmed = Some(131_072);
            registry.upsert(profile).map_err(anyhow::Error::from)
        })?;
        let scripted = KeyInteraction { json: true, no_interactive: true, yes: false };
        set_provider_context_limit(
            &mut registry,
            &store,
            scripted,
            "oll".to_owned(),
            Some(32_768),
            false,
        )?;
        let saved = load_provider_registry(&store)?;
        let oll = saved.get("oll").context("profil")?;
        assert_eq!(oll.max_context_tokens, Some(32_768));
        assert_eq!(oll.max_supported_output_tokens, Some(32_768));
        Ok(())
    }
}
