//! Résolution des valeurs effectives : option explicite, default configuré, puis valeur livrée.
use super::*;

pub(crate) fn effective_default_value(defaults: &DefaultsRegistry, key: &str) -> Result<String> {
    if let Some(value) = defaults.values.get(key) {
        return Ok(value.clone());
    }
    nemo_config::defaults()
        .user_defaults
        .get(key)
        .cloned()
        .with_context(|| format!("aucune valeur par défaut Nemo livrée pour `{key}`"))
}

pub(crate) fn resolve_digest_detail_level(
    explicit: Option<&str>,
    defaults: &DefaultsRegistry,
) -> Result<DigestDetailLevel> {
    let value = match explicit {
        Some(value) => value.to_owned(),
        None => effective_default_value(defaults, "digest.detail_level")?,
    };
    DigestDetailLevel::parse(&value)
        .with_context(|| format!("niveau de détail digest invalide : `{value}`"))
}

/// Activation de l'enrichissement pédagogique : option explicite, sinon
/// default `digest.enrichment`, sinon désactivé (defaults installés antérieurs).
pub(crate) fn resolve_digest_enrichment(
    explicit: Option<bool>,
    defaults: &DefaultsRegistry,
) -> Result<bool> {
    if let Some(enabled) = explicit {
        return Ok(enabled);
    }
    let value = defaults
        .values
        .get("digest.enrichment")
        .or_else(|| nemo_config::defaults().user_defaults.get("digest.enrichment"))
        .map_or("false", String::as_str);
    match value {
        "true" => Ok(true),
        "false" => Ok(false),
        other => bail!("digest.enrichment invalide : `{other}` (attendu true ou false)"),
    }
}

pub(crate) fn resolve_quiz_settings(
    args: &QuizArgs,
    defaults: &DefaultsRegistry,
) -> Result<(usize, u32)> {
    let count = match args.count {
        Some(count) => count,
        None => effective_default_value(defaults, "quiz.count")?
            .parse::<usize>()
            .context("quiz.count invalide")?,
    };
    let repeat_after_days = match args.repeat_after_days {
        Some(days) => days,
        None => effective_default_value(defaults, "quiz.repeat_after_days")?
            .parse::<u32>()
            .context("quiz.repeat_after_days invalide")?,
    };
    Ok((count, repeat_after_days))
}

/// Route `text_generation` du Digest : `--provider`, sinon le profil par défaut
/// de la capacité. `digest.temperature` et
/// `digest.timeout_seconds` s'appliquent à toutes les routes, sans jamais
/// remplacer le modèle propre d'un fallback.
pub(crate) fn resolve_digest_ai_route(
    defaults: &DefaultsRegistry,
    explicit_provider: Option<&str>,
    explicit_model: Option<&str>,
    no_fallback: bool,
) -> Result<AiStructuredRoute> {
    let route = resolve_ai_route(
        &provider_config_store()?,
        &AiRouteChoice {
            capability: AiCapability::TextGeneration,
            explicit_provider,
            explicit_model,
            every_route: digest_route_overrides(defaults)?,
            no_fallback,
        },
    )?;
    if let Some(model) = defaults.values.get("digest.model")
        && model != &route.profile.model
    {
        bail!(
            "digest.model est obsolète : le modèle doit être défini dans le profil provider `{}` avec ses propres capacités ; supprime ce default avec `nemo config defaults reset digest.model`",
            route.profile.id,
        );
    }
    Ok(route)
}

pub(crate) fn digest_route_overrides(defaults: &DefaultsRegistry) -> Result<AiRouteOverrides> {
    Ok(AiRouteOverrides {
        temperature: defaults
            .values
            .get("digest.temperature")
            .map(|value| {
                nemo_config::parse_decimal(value).map(|number| number as f32).with_context(|| {
                    format!("digest.temperature invalide dans les defaults : `{value}`")
                })
            })
            .transpose()?,
        timeout_seconds: defaults
            .values
            .get("digest.timeout_seconds")
            .map(|value| value.parse::<u64>())
            .transpose()
            .context("digest.timeout_seconds invalide dans les defaults")?,
    })
}

pub(crate) fn resolve_boolean_option(
    explicit_yes: bool,
    explicit_no: bool,
    configured: Option<&str>,
    fallback: bool,
) -> Result<bool> {
    if explicit_yes && explicit_no {
        bail!("--ocr et --no-ocr sont mutuellement exclusifs");
    }
    if explicit_yes {
        return Ok(true);
    }
    if explicit_no {
        return Ok(false);
    }
    match configured {
        Some("true") => Ok(true),
        Some("false") => Ok(false),
        Some(_) => bail!("valeur boolean invalide dans les defaults"),
        None => Ok(fallback),
    }
}

/// Valeur effective d'un default utilisateur (`notifications.*`, `onboarding.*`…) :
/// default configuré, sinon livré.
pub(super) fn effective_user_default(defaults: &DefaultsRegistry, key: &str) -> String {
    defaults
        .values
        .get(key)
        .or_else(|| nemo_config::defaults().user_defaults.get(key))
        .cloned()
        .unwrap_or_else(|| "non défini".to_owned())
}

/// Seuils de la charge d'un traitement IA volumineux (`workload.*`) : valeurs
/// configurées, sinon livrées. `0` désactive un seuil ; un seuil d'accord non nul
/// ne peut pas être inférieur à son seuil d'avertissement.
pub(crate) fn resolve_workload_thresholds(
    defaults: &DefaultsRegistry,
) -> Result<nemo_app::WorkloadThresholds> {
    let read = |key: &str| -> Result<u64> {
        effective_default_value(defaults, key)?
            .parse::<u64>()
            .with_context(|| format!("{key} invalide : entier attendu"))
    };
    let thresholds = nemo_app::WorkloadThresholds {
        warn_calls: read("workload.warn_calls")?,
        confirm_calls: read("workload.confirm_calls")?,
        warn_amplification: read("workload.warn_amplification")?,
        confirm_amplification: read("workload.confirm_amplification")?,
    };
    for (warn_key, warn, confirm_key, confirm) in [
        (
            "workload.warn_calls",
            thresholds.warn_calls,
            "workload.confirm_calls",
            thresholds.confirm_calls,
        ),
        (
            "workload.warn_amplification",
            thresholds.warn_amplification,
            "workload.confirm_amplification",
            thresholds.confirm_amplification,
        ),
    ] {
        if confirm != 0 && confirm < warn {
            bail!(
                "{confirm_key} ({confirm}) ne peut pas être inférieur à {warn_key} ({warn}) : corrige-le avec `{}`",
                crate::cli::hints::config_defaults_set_workload(confirm_key),
            );
        }
    }
    Ok(thresholds)
}

#[cfg(test)]
mod workload_tests {
    use super::*;

    fn registry(pairs: &[(&str, &str)]) -> Result<DefaultsRegistry> {
        let mut defaults = DefaultsRegistry::default();
        for (key, value) in pairs {
            defaults.set(key, value)?;
        }
        Ok(defaults)
    }

    #[test]
    fn the_shipped_thresholds_match_the_engine_constants() -> Result<()> {
        let thresholds = resolve_workload_thresholds(&DefaultsRegistry::default())?;
        assert_eq!(thresholds, nemo_app::WorkloadThresholds::default());
        Ok(())
    }

    #[test]
    fn a_configured_threshold_replaces_the_shipped_one_and_zero_is_accepted() -> Result<()> {
        let thresholds = resolve_workload_thresholds(&registry(&[
            ("workload.confirm_calls", "0"),
            ("workload.confirm_amplification", "0"),
            ("workload.warn_calls", "10"),
        ])?)?;
        assert_eq!(thresholds.confirm_calls, 0);
        assert_eq!(thresholds.confirm_amplification, 0);
        assert_eq!(thresholds.warn_calls, 10);
        Ok(())
    }

    #[test]
    fn a_confirmation_threshold_below_its_warning_threshold_is_refused_with_the_fix() -> Result<()>
    {
        let error = resolve_workload_thresholds(&registry(&[("workload.confirm_calls", "10")])?)
            .err()
            .ok_or_else(|| anyhow::anyhow!("le seuil incohérent devait être refusé"))?
            .to_string();
        assert!(error.contains("workload.confirm_calls (10)"), "{error}");
        assert!(error.contains("workload.warn_calls (40)"), "{error}");
        assert!(error.contains("`nemo config defaults set workload.confirm_calls N`"), "{error}");
        let error =
            resolve_workload_thresholds(&registry(&[("workload.warn_amplification", "30")])?)
                .err()
                .ok_or_else(|| anyhow::anyhow!("le seuil incohérent devait être refusé"))?
                .to_string();
        assert!(error.contains("workload.confirm_amplification"), "{error}");
        Ok(())
    }
}
