//! Commandes de profil fournisseur : suppression, sélection du défaut et lecture des capacités.
use super::*;

/// Supprime un profil et les valeurs par défaut qui le référencent.
pub(crate) fn remove_provider(
    registry: &mut ProviderRegistry,
    defaults: &mut DefaultsRegistry,
    store: &AiConfigStore,
    defaults_path: &Path,
    json: bool,
    id: String,
) -> Result<()> {
    registry.remove(&id)?;
    for key in [
        "digest.provider",
        "asr.remote.provider",
        "compaction.provider",
        "compaction.nettoyage.provider",
        "compaction.condensation.provider",
    ] {
        defaults.remove_value(key, &id);
    }
    save_provider_registry(store, registry)?;
    save_defaults(defaults_path, defaults)?;
    emit(
        json,
        &serde_json::json!({"status":"removed", "id":id, "registry":registry, "defaults":defaults.values}),
    )?;
    Ok(())
}

/// Sélectionne le fournisseur par défaut d'une capacité.
pub(crate) fn use_provider(
    registry: &mut ProviderRegistry,
    defaults: &mut DefaultsRegistry,
    store: &AiConfigStore,
    defaults_path: &Path,
    json: bool,
    id: String,
    capability: Option<String>,
) -> Result<()> {
    let capability = capability
        .as_deref()
        .map(parse_capability)
        .transpose()?
        .unwrap_or(AiCapability::TextGeneration);
    if capability == AiCapability::TextGeneration {
        registry.set_default(&id)?;
        defaults.set("digest.provider", &id)?;
    } else {
        registry.set_default_for(capability, &id)?;
    }
    save_provider_registry(store, registry)?;
    save_defaults(defaults_path, defaults)?;
    emit(
        json,
        &serde_json::json!({"status":"selected", "default_provider":id, "capability":capability, "registry":registry, "defaults":defaults.values}),
    )?;
    Ok(())
}

/// Lit une capacité fournisseur telle que l'affiche `providers inspect`.
pub(crate) fn parse_capability(value: &str) -> Result<AiCapability> {
    [
        AiCapability::TextGeneration,
        AiCapability::Decision,
        AiCapability::Transcription,
        AiCapability::Embeddings,
    ]
    .into_iter()
    .find(|capability| capability.as_str() == value.trim().to_ascii_lowercase().replace('-', "_"))
    .with_context(|| {
        format!(
            "capacité `{value}` inconnue ; valeurs admises : text_generation, decision, transcription, embeddings"
        )
    })
}
