//! Migration de la configuration historique : champs retirés et jetons de sortie hérités.
use super::*;

/// Retire les champs de compatibilité du TOML avant de désérialiser le profil.
/// Ils sont réinjectés dans le modèle mémoire, mais ne sont pas réécrits dans
/// la nouvelle configuration puisque le moteur ne les utilise plus.
/// Réglages de profil retirés car aucun calcul ne les lisait, avec la table qui les
/// contenait. Ils sont effacés avant l'analyse typée, qui refuse les champs inconnus.
pub(super) const RETIRED_PROFILE_FIELDS: [(&[&str], &str); 4] = [
    (&["model_contract", "request_accounting"], "multimodal_accounting"),
    (&["model_contract", "output_estimation"], "map_overlap_percent"),
    (&["token_budget_ratios"], "map_overlap_divisor"),
    (&["token_budget_ratios"], "output_escalation_multiplier"),
];

/// Efface des profils les réglages retirés ; renvoie `true` si le fichier en contenait.
pub(super) fn strip_retired_profile_fields(registry: &mut toml::Value) -> bool {
    let Some(profiles) = registry
        .as_table_mut()
        .and_then(|table| table.get_mut("providers"))
        .and_then(toml::Value::as_array_mut)
    else {
        return false;
    };
    let mut removed = false;
    for profile in profiles.iter_mut().filter_map(toml::Value::as_table_mut) {
        for (path, key) in RETIRED_PROFILE_FIELDS {
            let mut table = Some(&mut *profile);
            for (depth, segment) in path.iter().enumerate() {
                let name = match (depth, *segment) {
                    (0, "token_budget_ratios")
                        if !table
                            .as_ref()
                            .is_some_and(|t| t.contains_key("token_budget_ratios")) =>
                    {
                        "digest_budget_ratios"
                    }
                    (_, other) => other,
                };
                table = table
                    .and_then(|current| current.get_mut(name))
                    .and_then(toml::Value::as_table_mut);
            }
            if let Some(table) = table {
                removed |= table.remove(key).is_some();
            }
        }
    }
    removed
}

pub(super) fn extract_legacy_output_tokens(
    registry: &mut toml::Value,
) -> Result<Vec<Option<u32>>, ProviderConfigError> {
    let Some(profiles) = registry
        .as_table_mut()
        .and_then(|table| table.get_mut("providers"))
        .and_then(toml::Value::as_array_mut)
    else {
        return Ok(Vec::new());
    };

    profiles
        .iter_mut()
        .enumerate()
        .map(|(index, value)| {
            let Some(profile) = value.as_table_mut() else {
                return Err(ProviderConfigError::Invalid(format!(
                    "profil fournisseur historique {index} invalide"
                )));
            };
            let old_value = profile.remove("max_output_tokens");
            let named_value = profile.remove("legacy_max_output_tokens");
            let value = match (old_value, named_value) {
                (Some(_), Some(_)) => {
                    return Err(ProviderConfigError::Invalid(format!(
                        "profil fournisseur historique {index} déclare deux plafonds de sortie incompatibles"
                    )));
                }
                (Some(value), None) | (None, Some(value)) => Some(value),
                (None, None) => None,
            };
            value
                .map(|value| {
                    let integer = value.as_integer().ok_or_else(|| {
                        ProviderConfigError::Invalid(format!(
                            "max_output_tokens du profil historique {index} doit être un entier"
                        ))
                    })?;
                    u32::try_from(integer).map_err(|_| {
                        ProviderConfigError::Invalid(format!(
                            "max_output_tokens du profil historique {index} doit être compris entre 0 et {}",
                            u32::MAX
                        ))
                    })
                })
                .transpose()
        })
        .collect()
}

pub(super) fn restore_legacy_output_tokens(
    registry: &mut ProviderRegistry,
    values: Vec<Option<u32>>,
) -> Result<(), ProviderConfigError> {
    if values.is_empty() {
        return Ok(());
    }
    if values.len() != registry.providers.len() {
        return Err(ProviderConfigError::Invalid(
            "nombre de profils incohérent pendant la migration des plafonds historiques".to_owned(),
        ));
    }
    for (profile, legacy_max_output_tokens) in registry.providers.iter_mut().zip(values) {
        profile.legacy_max_output_tokens = legacy_max_output_tokens;
    }
    Ok(())
}
