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

/// Route `text_generation` du Digest : `--provider`, puis `digest.provider`,
/// puis le provider par défaut de la capacité. `digest.temperature` et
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
            explicit_provider,
            explicit_model,
            preference: defaults.values.get("digest.provider").map(String::as_str),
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
            .map(|value| value.parse::<f32>())
            .transpose()
            .context("digest.temperature invalide dans les defaults")?,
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

/// Valeur effective d'un réglage `notifications.*` : default configuré, sinon livré.
pub(super) fn effective_notification(defaults: &DefaultsRegistry, key: &str) -> String {
    defaults
        .values
        .get(key)
        .or_else(|| nemo_config::defaults().user_defaults.get(key))
        .cloned()
        .unwrap_or_else(|| "non défini".to_owned())
}
