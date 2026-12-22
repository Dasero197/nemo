//! Commandes de profil fournisseur : suppression, capacités déclarées et défaut par capacité.
use super::*;

use crate::cli::hints;

/// Toutes les capacités, dans l'ordre d'affichage.
pub(crate) const ALL_CAPABILITIES: [AiCapability; 4] = [
    AiCapability::TextGeneration,
    AiCapability::Decision,
    AiCapability::Transcription,
    AiCapability::Embeddings,
];

/// Supprime un profil ; les défauts de capacité qui le désignaient sont retirés.
pub(crate) fn remove_provider(
    registry: &mut ProviderRegistry,
    store: &AiConfigStore,
    json: bool,
    id: String,
    with_credential: bool,
) -> Result<()> {
    let remote_was_served = crate::cli::configuration::remote_is_served();
    let (retired, mut cleanup) = update_provider_registry_reporting(store, registry, |registry| {
        Ok(registry.retire_profile(&id)?)
    })?;
    let cleared = retired.cleared_defaults;
    let pruned_fallbacks = retired.pruned_fallbacks;
    if !pruned_fallbacks.is_empty() {
        crate::nemo_eprintln!(
            "`{id}` est retiré de la chaîne de secours de : {}.",
            pruned_fallbacks.join(", ")
        );
    }
    // Le profil est déjà retiré : un trousseau qui refuse est signalé, sans
    // faire croire que le retrait a échoué.
    let (credential_removed, keyring_error) = if with_credential {
        let slot = format!("provider:{id}");
        cleanup.left.retain(|key| key.slot != slot);
        match store.delete_profile_credential(&id) {
            Ok(removed) => (removed, None),
            Err(error) => (false, Some(error.to_string())),
        }
    } else {
        (false, None)
    };
    report_credential_cleanup(&cleanup);
    if let Some(error) = keyring_error.as_deref() {
        crate::nemo_eprintln!(
            "Avertissement : la clé du profil `{id}` n'a pas été retirée du trousseau ({error}) ; `{}` la retire.",
            hints::profile_remove_credential(&id)
        );
    }
    let mut sentences = vec![format!("Le profil `{id}` est supprimé.")];
    if !cleared.is_empty() {
        let names = cleared.iter().map(|capability| capability.as_str()).collect::<Vec<_>>();
        sentences.push(format!(
            "Il n'est plus le profil par défaut de : {}. Choisis-en un autre avec `{}`.",
            names.join(", "),
            hints::provider_defaults_set(names[0], None)
        ));
    }
    if credential_removed {
        sentences.push("Sa clé est retirée du trousseau.".to_owned());
    }
    sentences.extend(crate::cli::configuration::remote_unresolved_note(remote_was_served));
    emit_saved(
        json,
        "Profil supprimé",
        sentences,
        &serde_json::json!({
            "status": "removed",
            "id": id,
            "cleared_defaults": cleared,
            "pruned_fallbacks": pruned_fallbacks,
            "credential_removed": credential_removed,
            "keyring_error": keyring_error,
            "credential_cleanup": cleanup,
            "registry": registry,
        }),
    )?;
    Ok(())
}

/// Remplace les capacités déclarées d'un profil. Une capacité retirée alors que le
/// profil en est le défaut est refusée : il faut d'abord choisir un autre défaut.
pub(crate) fn set_provider_capabilities(
    registry: &mut ProviderRegistry,
    store: &AiConfigStore,
    json: bool,
    id: String,
    capabilities: Vec<String>,
) -> Result<()> {
    let mut declared = Vec::with_capacity(capabilities.len());
    for value in &capabilities {
        let capability = parse_capability(value)?;
        if !declared.contains(&capability) {
            declared.push(capability);
        }
    }
    let remote_was_served = crate::cli::configuration::remote_is_served();
    update_provider_registry(store, registry, |registry| {
        let mut profile = registry
            .get(&id)
            .cloned()
            .with_context(|| format!("profil fournisseur `{id}` introuvable"))?;
        if let Some(lost) =
            registry.default_capabilities_of(&id).into_iter().find(|cap| !declared.contains(cap))
        {
            bail!(
                "`{id}` est le profil par défaut de `{lost}` : choisis d'abord un autre défaut avec `{}` ou retire-le avec `{}`",
                hints::provider_defaults_set(lost.as_str(), None),
                hints::provider_defaults_clear(lost.as_str())
            );
        }
        profile.capabilities = declared;
        registry.upsert(profile)?;
        Ok(())
    })?;
    let profile = registry.get(&id).context("profil fournisseur disparu")?;
    let names =
        profile.capabilities.iter().map(|capability| capability.as_str()).collect::<Vec<_>>();
    let mut sentences = vec![if names.is_empty() {
        format!("Le profil `{id}` ne déclare plus aucune capacité.")
    } else {
        format!("Le profil `{id}` déclare : {}.", names.join(", "))
    }];
    sentences.extend(crate::cli::configuration::remote_unresolved_note(remote_was_served));
    emit_saved(
        json,
        "Capacités enregistrées",
        sentences,
        &serde_json::json!({"status":"updated", "id":id, "capabilities":profile.capabilities}),
    )
}

/// `nemo config providers defaults` : un défaut par capacité.
pub(crate) fn run_provider_defaults(
    registry: &mut ProviderRegistry,
    store: &AiConfigStore,
    json: bool,
    command: ProviderDefaultsCommand,
) -> Result<()> {
    match command {
        ProviderDefaultsCommand::Show => show_capability_defaults(registry, json),
        ProviderDefaultsCommand::Set { capability, id } => {
            let capability = parse_capability(&capability)?;
            set_capability_default(registry, store, capability, &id)?;
            emit_saved(
                json,
                "Profil par défaut enregistré",
                vec![format!("Le profil `{id}` est le défaut de la capacité `{capability}`.")],
                &serde_json::json!({"status":"selected", "capability":capability, "provider":id}),
            )
        }
        ProviderDefaultsCommand::Clear { capability } => {
            let capability = parse_capability(&capability)?;
            let previous = update_provider_registry(store, registry, |registry| {
                Ok(registry.clear_default_for(capability))
            })?;
            let sentence = match &previous {
                Some(previous) => format!(
                    "La capacité `{capability}` n'a plus de profil par défaut (c'était `{previous}`)."
                ),
                None => format!("La capacité `{capability}` n'avait pas de profil par défaut."),
            };
            emit_saved(
                json,
                "Profil par défaut retiré",
                vec![sentence],
                &serde_json::json!({"status":"cleared", "capability":capability, "previous":previous}),
            )
        }
    }
}

/// Fait d'un profil le défaut d'une capacité et l'enregistre. Partagé avec les
/// raccourcis des modules qui consomment une capacité (`config asr remote`).
pub(crate) fn set_capability_default(
    registry: &mut ProviderRegistry,
    store: &AiConfigStore,
    capability: AiCapability,
    id: &str,
) -> Result<()> {
    update_provider_registry(store, registry, |registry| {
        let profile =
            registry.get(id).with_context(|| format!("profil fournisseur `{id}` introuvable"))?;
        if !profile.supports(capability) {
            // `set-capabilities` remplace la liste : la commande proposée garde celles du profil.
            let declared: Vec<&str> = profile
                .capabilities
                .iter()
                .chain(std::iter::once(&capability))
                .map(|declared| declared.as_str())
                .collect();
            bail!(
                "le profil `{id}` ne déclare pas la capacité `{capability}` ; ajoute-la avec `{}`",
                hints::provider_set_capabilities(id, &declared)
            );
        }
        registry.set_default_for(capability, id)?;
        Ok(())
    })
}

/// Lignes « capacité → défaut » : défaut choisi, sinon profil compatible unique
/// (que Nemo prendrait automatiquement), sinon non résolu.
pub(crate) fn capability_default_rows(registry: &ProviderRegistry) -> Vec<serde_json::Value> {
    ALL_CAPABILITIES
        .iter()
        .map(|capability| {
            let compatible = registry
                .providers
                .iter()
                .filter(|profile| profile.supports(*capability))
                .map(|profile| profile.id.clone())
                .collect::<Vec<_>>();
            let (provider, source) = match registry.resolve_for(*capability, None) {
                Ok(resolved) => (
                    Some(resolved.profile.id.clone()),
                    match resolved.source {
                        nemo_ai::DefaultSource::CapabilityDefault => "configured",
                        _ => "unique_compatible_profile",
                    },
                ),
                Err(_) if compatible.is_empty() => (None, "no_compatible_profile"),
                Err(_) => (None, "ambiguous"),
            };
            serde_json::json!({
                "capability": capability,
                "provider": provider,
                "source": source,
                "compatible_profiles": compatible,
            })
        })
        .collect()
}

fn show_capability_defaults(registry: &ProviderRegistry, json: bool) -> Result<()> {
    let rows = capability_default_rows(registry);
    if json {
        return emit(true, &serde_json::json!({"defaults": rows}));
    }
    let mut model = nemo_core::PresentationModel::with_title("Profils par défaut par capacité");
    let mut table = nemo_core::PresentationTable::new([
        "Capacité",
        "Profil par défaut",
        "Origine",
        "Profils compatibles",
    ]);
    for row in &rows {
        let compatible = row["compatible_profiles"]
            .as_array()
            .map(|ids| ids.iter().filter_map(|id| id.as_str()).collect::<Vec<_>>().join(", "))
            .filter(|ids| !ids.is_empty())
            .unwrap_or_else(|| "—".to_owned());
        table.add_row(vec![
            row["capability"].as_str().unwrap_or_default().to_owned(),
            row["provider"].as_str().unwrap_or("—").to_owned(),
            match row["source"].as_str() {
                Some("configured") => "choisi",
                Some("unique_compatible_profile") => "seul profil compatible",
                Some("ambiguous") => "à choisir (plusieurs profils)",
                _ => "aucun profil compatible",
            }
            .to_owned(),
            compatible,
        ]);
    }
    model.add_table(table);
    model.add_paragraph(
        "Chaque fonctionnalité utilise le défaut de la capacité qu'elle déclare ; `--provider` le remplace pour une commande. Choisis un défaut avec `nemo config providers defaults set <capacité> <profil>`.".to_owned(),
    );
    emit_presentation(false, &model)
}

/// Lit une capacité fournisseur telle que l'affiche `providers inspect`.
pub(crate) fn parse_capability(value: &str) -> Result<AiCapability> {
    ALL_CAPABILITIES
        .into_iter()
        .find(|capability| {
            capability.as_str() == value.trim().to_ascii_lowercase().replace('-', "_")
        })
        .with_context(|| {
            format!(
                "capacité `{value}` inconnue ; valeurs admises : text_generation, decision, transcription, embeddings"
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Sans --with-credential, la clé d'un profil retiré reste ; avec, elle part.
    #[test]
    fn removing_a_profile_keeps_its_key_unless_asked() -> anyhow::Result<()> {
        let directory = tempfile::tempdir()?;
        let store = provider_config_store_in(directory.path());
        let secrets = test_secret_store(directory.path());
        let mut registry = ProviderRegistry::default();
        update_provider_registry(&store, &mut registry, |registry| {
            for id in ["kept", "dropped"] {
                registry.upsert(ProviderProfile::new(
                    id.to_owned(),
                    ProviderKind::Gemini,
                    "m".to_owned(),
                ))?;
            }
            Ok(())
        })?;
        store.store_profile_credential("kept", "kept-key")?;
        store.store_profile_credential("dropped", "dropped-key")?;

        remove_provider(&mut registry, &store, true, "kept".to_owned(), false)?;
        remove_provider(&mut registry, &store, true, "dropped".to_owned(), true)?;
        assert!(registry.providers.is_empty());
        assert_eq!(secrets.secret("provider:kept").as_deref(), Some("kept-key"));
        assert_eq!(secrets.secret("provider:dropped"), None);
        let orphans = store.ledger_report()?.orphans;
        assert_eq!(
            orphans.iter().map(|key| key.slot.as_str()).collect::<Vec<_>>(),
            ["provider:kept"]
        );
        Ok(())
    }

    /// Un profil de secours d'un autre se retire, et sa chaîne est élaguée.
    #[test]
    fn removing_a_fallback_profile_prunes_the_chain_that_lists_it() -> anyhow::Result<()> {
        let directory = tempfile::tempdir()?;
        let store = provider_config_store_in(directory.path());
        let _secrets = test_secret_store(directory.path());
        let mut registry = ProviderRegistry::default();
        update_provider_registry(&store, &mut registry, |registry| {
            for id in ["a1", "a2"] {
                registry.upsert(ProviderProfile::new(
                    id.to_owned(),
                    ProviderKind::Ollama,
                    "m".to_owned(),
                ))?;
            }
            let mut first = registry.get("a1").cloned().context("a1")?;
            first.fallback_profiles = vec!["a2".to_owned()];
            registry.upsert(first)?;
            Ok(())
        })?;
        remove_provider(&mut registry, &store, true, "a2".to_owned(), false)?;
        let remaining = registry.get("a1").context("a1 reste")?;
        assert!(remaining.fallback_profiles.is_empty());
        assert!(registry.get("a2").is_none());
        Ok(())
    }
}
