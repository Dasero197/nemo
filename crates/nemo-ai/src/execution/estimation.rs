//! Estimation de la taille de sortie attendue d'une requête.
use super::*;

/// Tentatives récentes au plus utilisées pour calibrer l'estimation de sortie.
pub(super) const OUTPUT_CALIBRATION_SAMPLES: u32 = 200;

/// Sélectionne le texte utilisé pour prévoir la taille de sortie. Une valeur
/// explicite vide n'est pas considérée comme une estimation valide : le moteur
/// retombe alors sur le prompt rendu afin de ne pas sous-estimer silencieusement.
pub(super) fn output_estimation_input(template: &AiPromptTemplate) -> &str {
    template
        .output_estimation_input
        .as_deref()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or(&template.user_prompt)
}

/// Estime la sortie One-Shot à partir du contenu sémantique fourni par la
/// stratégie. Le tokenizer renvoie déjà une borne supérieure tenant compte de
/// l'incertitude de comptage ; le diviseur exprime le taux de compression attendu.
pub(super) fn estimate_output_by_compression(
    profile: &ProviderProfile,
    estimation_input: &str,
    tokenizer: &mut LocalTokenizer,
) -> Result<u64, AiError> {
    let input_tokens = tokenizer
        .count_text(profile, estimation_input)
        .map_err(AiError::Configuration)?
        .upper_bound;
    let divisor = u64::from(profile.token_budget_ratios.single_shot_output_compression_divisor);
    if divisor == 0 {
        return Err(AiError::Configuration(
            "single_shot_output_compression_divisor doit être strictement positif".to_owned(),
        ));
    }
    let expected = div_ceil(input_tokens, divisor);
    let uncertainty_multiplier =
        100_u64.saturating_add(u64::from(profile.model_contract.max_estimation_error_percent));
    Ok(div_ceil(expected.saturating_mul(uncertainty_multiplier), 100))
}

/// Sortie One-Shot attendue : taux de compression du profil, relevé au
/// pourcentage du contrat (déjà porté au plancher) quand la stratégie déclare
/// que sa sortie reprend l'essentiel de l'entrée.
pub(super) fn estimate_one_shot_output(
    profile: &ProviderProfile,
    strategy: &dyn AiOperationStrategy,
    estimation_input: &str,
    tokenizer: &mut LocalTokenizer,
) -> Result<u64, AiError> {
    let compressed = estimate_output_by_compression(profile, estimation_input, tokenizer)?;
    if strategy.minimum_output_percent_of_input().is_none() {
        return Ok(compressed);
    }
    Ok(compressed.max(estimate_output_by_percent(profile, estimation_input, tokenizer)?))
}

/// Estime la sortie Map/Reduce selon le pourcentage de sortie du contrat modèle,
/// en ajoutant la marge d'erreur d'estimation configurée pour ce modèle.
pub(super) fn estimate_output_by_percent(
    profile: &ProviderProfile,
    estimation_input: &str,
    tokenizer: &mut LocalTokenizer,
) -> Result<u64, AiError> {
    let input_tokens = tokenizer
        .count_text(profile, estimation_input)
        .map_err(AiError::Configuration)?
        .upper_bound;
    let estimation = &profile.model_contract.output_estimation;
    let expected = div_ceil(
        input_tokens.saturating_mul(u64::from(estimation.expected_output_percent_of_input)),
        100,
    );
    let uncertainty_multiplier =
        100_u64.saturating_add(u64::from(profile.model_contract.max_estimation_error_percent));
    Ok(div_ceil(expected.saturating_mul(uncertainty_multiplier), 100))
}

pub(super) fn div_ceil(value: u64, divisor: u64) -> u64 {
    if divisor == 0 {
        return u64::MAX;
    }
    let quotient = value / divisor;
    if value.is_multiple_of(divisor) { quotient } else { quotient.saturating_add(1) }
}

impl AiExecutionEngine {
    /// Calibre l'estimation de sortie sur les dernières tentatives de ce type
    /// d'opération pour ce modèle : 95e centile du rapport sortie/entrée observé,
    /// majoré de la marge de regroupement Reduce si une consolidation a déjà été
    /// tronquée, et jamais sous le plancher déclaré par la stratégie. Sans
    /// catalogue d'usage ni mesure ni plancher, aucune calibration.
    pub(super) fn calibrated_output_percent(
        &self,
        profile: &ProviderProfile,
        strategy: &dyn AiOperationStrategy,
    ) -> Result<Option<u8>, AiError> {
        let observed = self.observed_output_percent(profile, strategy)?;
        let floor = strategy.minimum_output_percent_of_input().map(|percent| percent.min(100));
        Ok(match (observed, floor) {
            (Some(observed), Some(floor)) => Some(observed.max(floor)),
            (observed, floor) => observed.or(floor),
        })
    }

    pub(super) fn observed_output_percent(
        &self,
        profile: &ProviderProfile,
        strategy: &dyn AiOperationStrategy,
    ) -> Result<Option<u8>, AiError> {
        let Some(store) = &self.usage_store else { return Ok(None) };
        let samples = store.list(
            &crate::AiUsageQuery {
                operation_type: Some(strategy.operation_type().to_owned()),
                provider_kind: Some(profile.kind.as_str().to_owned()),
                model: Some(profile.model.clone()),
                ..crate::AiUsageQuery::default()
            },
            OUTPUT_CALIBRATION_SAMPLES,
        )?;
        let ratios = samples
            .iter()
            .filter_map(|sample| {
                let input = sample.estimated_input_tokens;
                let output = sample.reported_output_tokens?;
                (input > 0).then(|| output.saturating_mul(100).saturating_add(input - 1) / input)
            })
            .collect::<Vec<_>>();
        let reduce_truncated = samples.iter().any(|sample| {
            sample.stage.as_deref().is_some_and(|stage| stage.starts_with("reduce"))
                && sample.finish_reason.as_deref().is_some_and(is_output_finish_reason)
        });
        Ok(crate::percentile_stats(&ratios).map(|stats| {
            let margin = if reduce_truncated {
                u64::from(profile.model_contract.output_estimation.reduce_group_shrink_percent)
            } else {
                0
            };
            u8::try_from(stats.p95.saturating_add(margin).min(100)).unwrap_or(100)
        }))
    }
}
