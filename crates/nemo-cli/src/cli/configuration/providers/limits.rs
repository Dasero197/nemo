//! Limites et contrat du modèle : contexte déclaré et comptabilisation des requêtes.
use super::*;

/// Modifie la limite de contexte déclarée d'un profil.
pub(crate) fn set_provider_context_limit(
    registry: &mut ProviderRegistry,
    store: &AiConfigStore,
    json: bool,
    id: String,
    tokens: Option<u32>,
    clear: bool,
) -> Result<()> {
    let tokens = if clear { None } else { tokens };
    update_provider_registry(store, registry, |registry| {
        let profile = registry
            .providers
            .iter_mut()
            .find(|profile| profile.id == id)
            .with_context(|| format!("profil fournisseur `{id}` introuvable"))?;
        profile.max_context_tokens = tokens;
        nemo_ai::RefreshField::MaxContextTokens.forget(profile);
        registry
            .validate()
            .context("validation de la limite de contexte et des chaînes fallback")?;
        Ok(())
    })?;
    emit(
        json,
        &serde_json::json!({
            "status": "context_limit_saved",
            "profile": id,
            "max_context_tokens": tokens,
            "registry": registry,
        }),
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
    emit(
        json,
        &serde_json::json!({
            "status": "request_accounting_saved",
            "profile": id,
            "request_accounting": updated.model_contract.request_accounting,
            "registry": registry,
        }),
    )?;
    Ok(())
}
