//! Chaîne de profils alternatifs d'un fournisseur.
use super::*;

/// Définit la chaîne de profils alternatifs d'un profil.
pub(crate) fn set_provider_fallbacks(
    registry: &mut ProviderRegistry,
    store: &AiConfigStore,
    json: bool,
    id: String,
    fallback_profiles: Vec<String>,
) -> Result<()> {
    update_provider_registry(store, registry, |registry| {
        let profile = registry
            .providers
            .iter_mut()
            .find(|profile| profile.id == id)
            .with_context(|| format!("profil fournisseur `{id}` introuvable"))?;
        profile.fallback_profiles = fallback_profiles;
        registry.validate().context("validation de la chaîne fallback")?;
        Ok(())
    })?;
    emit(
        json,
        &serde_json::json!({
            "status": "fallbacks_saved",
            "profile": id,
            "fallback_profiles": registry.get(&id).map(|profile| profile.fallback_profiles.clone()).unwrap_or_default(),
            "registry": registry,
        }),
    )?;
    Ok(())
}
