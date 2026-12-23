//! Tarif déclaré d'un profil : Nemo n'en connaît aucun, le coût de `nemo ai usage` en dépend.
use super::*;

/// Tarif demandé par `nemo config providers set-pricing`.
pub(crate) struct PricingRequest {
    pub(crate) currency: String,
    pub(crate) input_per_million: f64,
    pub(crate) output_per_million: f64,
    /// Nom du barème ; sans lui, le mois courant.
    pub(crate) version: Option<String>,
}

/// Déclare (`Some`) ou retire (`None`) le tarif d'un profil.
pub(crate) fn set_provider_pricing(
    registry: &mut ProviderRegistry,
    store: &AiConfigStore,
    json: bool,
    id: String,
    request: Option<PricingRequest>,
) -> Result<()> {
    let pricing = request.map(|request| nemo_ai::ProviderPricing {
        version: request
            .version
            .map(|version| version.trim().to_owned())
            .unwrap_or_else(|| chrono::Utc::now().format("%Y-%m").to_string()),
        currency: request.currency.trim().to_ascii_uppercase(),
        input_per_million: request.input_per_million,
        output_per_million: request.output_per_million,
    });
    update_provider_registry(store, registry, |registry| {
        let profile = registry
            .providers
            .iter_mut()
            .find(|profile| profile.id == id)
            .with_context(|| format!("profil fournisseur `{id}` introuvable"))?;
        if let Some(pricing) = &pricing {
            // Un tarif demandé en ligne de commande n'a rien écrit : la correction est
            // sur la commande, pas dans le fichier (réservé au chargement d'un fichier
            // modifié à la main, dont le message vient du profil).
            pricing.check().map_err(|reason| {
                anyhow::anyhow!(
                    "le tarif demandé pour le profil `{id}` est invalide : {reason} ; rien n'a été enregistré, redonne la commande avec des valeurs valables : `nemo config providers set-pricing <profil> --currency EUR --input-per-million <prix> --output-per-million <prix>`"
                )
            })?;
        }
        profile.pricing = pricing.clone();
        profile.validate()?;
        registry.validate().context("validation du registre fournisseurs")?;
        Ok(())
    })?;
    let sentence = match &pricing {
        Some(pricing) => format!(
            "Tarif de `{id}` (barème {}) : {} par million de tokens d'entrée, {} par million de tokens de sortie ; `nemo ai usage` calcule maintenant le coût des prochains appels.",
            pricing.version,
            format_money(pricing.input_per_million, &pricing.currency),
            format_money(pricing.output_per_million, &pricing.currency),
        ),
        None => format!(
            "Tarif de `{id}` : retiré ; le coût de ses prochains appels n'est plus calculé."
        ),
    };
    emit_saved(
        json,
        "Tarif enregistré",
        vec![sentence],
        &serde_json::json!({
            "status": "pricing_saved",
            "profile": id,
            "pricing": pricing,
            "registry": registry,
        }),
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_declared_price_is_saved_normalised_and_cleared() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let store = provider_config_store_in(directory.path());
        let mut registry = ProviderRegistry::default();
        let mut profile = nemo_ai::ProviderProfile::new(
            "p".to_owned(),
            nemo_ai::ProviderKind::OpenAi,
            "m".to_owned(),
        );
        profile.capabilities = vec![nemo_ai::AiCapability::TextGeneration];
        update_provider_registry(&store, &mut registry, |registry| {
            registry.upsert(profile)?;
            Ok(())
        })?;
        set_provider_pricing(
            &mut registry,
            &store,
            true,
            "p".to_owned(),
            Some(PricingRequest {
                currency: "eur".to_owned(),
                input_per_million: 0.15,
                output_per_million: 0.6,
                version: Some("2026-12".to_owned()),
            }),
        )?;
        let saved = store.load()?;
        let pricing = saved.providers.get("p").and_then(|profile| profile.pricing.clone());
        assert_eq!(pricing.as_ref().map(|pricing| pricing.currency.as_str()), Some("EUR"));
        assert_eq!(pricing.map(|pricing| pricing.output_per_million), Some(0.6));
        set_provider_pricing(&mut registry, &store, true, "p".to_owned(), None)?;
        assert!(store.load()?.providers.get("p").is_some_and(|profile| profile.pricing.is_none()));
        Ok(())
    }

    #[test]
    fn an_invalid_price_names_the_profile_and_the_command() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let store = provider_config_store_in(directory.path());
        let mut registry = ProviderRegistry::default();
        let mut profile = nemo_ai::ProviderProfile::new(
            "p".to_owned(),
            nemo_ai::ProviderKind::OpenAi,
            "m".to_owned(),
        );
        profile.capabilities = vec![nemo_ai::AiCapability::TextGeneration];
        update_provider_registry(&store, &mut registry, |registry| {
            registry.upsert(profile)?;
            Ok(())
        })?;
        let error = set_provider_pricing(
            &mut registry,
            &store,
            true,
            "p".to_owned(),
            Some(PricingRequest {
                currency: "euro".to_owned(),
                input_per_million: 1.0,
                output_per_million: 1.0,
                version: None,
            }),
        )
        .err()
        .map(|error| format!("{error:#}"))
        .unwrap_or_default();
        assert!(error.contains("profil `p`") && error.contains("`EURO`"), "{error}");
        assert!(error.contains("nemo config providers set-pricing"), "{error}");
        assert!(!error.contains("providers.toml"), "{error}");
        assert!(!error.contains("[providers.providers.pricing]"), "{error}");
        assert_eq!(error.matches("set-pricing").count(), 1, "{error}");
        assert!(store.load()?.providers.get("p").is_some_and(|profile| profile.pricing.is_none()));
        Ok(())
    }

    #[test]
    fn a_file_already_invalid_points_to_the_file_not_to_a_command_that_cannot_run() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let store = provider_config_store_in(directory.path());
        let mut registry = ProviderRegistry::default();
        let mut profile = nemo_ai::ProviderProfile::new(
            "p".to_owned(),
            nemo_ai::ProviderKind::OpenAi,
            "m".to_owned(),
        );
        profile.capabilities = vec![nemo_ai::AiCapability::TextGeneration];
        profile.pricing = Some(nemo_ai::ProviderPricing {
            version: "2026-12".to_owned(),
            currency: "EUR".to_owned(),
            input_per_million: 1.0,
            output_per_million: 1.0,
        });
        update_provider_registry(&store, &mut registry, |registry| {
            registry.upsert(profile)?;
            Ok(())
        })?;
        let path = directory.path().join("ai").join("providers.toml");
        let raw = std::fs::read_to_string(&path)?;
        std::fs::write(&path, raw.replace("currency = \"EUR\"", "currency = \"euro\""))?;
        let error = set_provider_pricing(&mut registry, &store, true, "p".to_owned(), None)
            .err()
            .map(|error| format!("{error:#}"))
            .unwrap_or_default();
        assert!(error.contains("`ai/providers.toml`"), "{error}");
        assert!(error.contains("`[providers.providers.pricing]`"), "{error}");
        assert!(!error.contains("--clear"), "{error}");
        Ok(())
    }
}
