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
    let chain =
        registry.get(&id).map(|profile| profile.fallback_profiles.clone()).unwrap_or_default();
    let sentence = if chain.is_empty() {
        format!("Chaîne de secours de `{id}` : aucun profil de secours.")
    } else {
        let names = chain.iter().map(|name| format!("`{name}`")).collect::<Vec<_>>().join(", ");
        format!("Chaîne de secours de `{id}` : {names}.")
    };
    emit_saved(
        json,
        "Chaîne de secours enregistrée",
        vec![sentence],
        &serde_json::json!({
            "status": "fallbacks_saved",
            "profile": id,
            "fallback_profiles": chain,
            "registry": registry,
        }),
    )?;
    Ok(())
}
