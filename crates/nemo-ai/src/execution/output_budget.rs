//! Budget de sortie : apprentissage, escalade et détection des troncatures.
use super::*;

/// Apprentissage du budget de sortie au fil d'une opération.
///
/// Un modèle qui « réfléchit » (Gemini thinking, raisonnement OpenAI) consomme
/// son budget de sortie avec ses jetons de raisonnement : la réservation
/// initiale, estimée sur la seule réponse visible, est alors tronquée et doublée
/// à chaque unité. Dès qu'une unité d'une classe d'étape (`map`, `reduce`,
/// `one_shot`) a réussi, les suivantes démarrent avec ce qu'elle a réellement
/// consommé (réponse + raisonnement, marge de 25 %), sans dépasser le plafond
/// d'escalade. Le budget ne baisse jamais pendant l'opération.
#[derive(Default)]
pub(super) struct OutputLearning {
    pub(super) by_class: Mutex<std::collections::BTreeMap<&'static str, u32>>,
}

impl OutputLearning {
    pub(super) fn class(stage: &str) -> &'static str {
        if stage.starts_with("reduce") {
            "reduce"
        } else if stage == "map" {
            "map"
        } else {
            "one_shot"
        }
    }

    /// Budget de départ : le plus grand entre la demande et l'appris, plafonné.
    pub(super) fn starting_budget(&self, stage: &str, requested: u32, cap: u32) -> u32 {
        let learned = self
            .by_class
            .lock()
            .map(|map| map.get(Self::class(stage)).copied().unwrap_or(0))
            .unwrap_or(0);
        requested.max(learned.min(cap))
    }

    /// Reprise : repart de la consommation des unités déjà validées de la même
    /// version, pour ne pas retronquer la première unité rejouée.
    pub(super) fn seed(
        &self,
        checkpoints: &[crate::checkpoints::AiCheckpoint],
        semantic_version: &str,
    ) {
        for checkpoint in checkpoints {
            if checkpoint.semantic_version == semantic_version {
                self.record(&checkpoint.stage, u32::MAX, checkpoint.usage.as_ref());
            }
        }
    }

    /// Enregistre la consommation d'une réponse complète obtenue avec `reservation`.
    pub(super) fn record(&self, stage: &str, reservation: u32, usage: Option<&crate::TokenUsage>) {
        let Some(usage) = usage else { return };
        let Some(output) = usage.output_tokens else { return };
        // Les adaptateurs incluent déjà le raisonnement dans la sortie.
        let needed = output;
        let with_margin = u32::try_from(needed.saturating_mul(125) / 100).unwrap_or(u32::MAX);
        let learned = with_margin.min(reservation.max(1));
        if let Ok(mut map) = self.by_class.lock() {
            let entry = map.entry(Self::class(stage)).or_insert(0);
            *entry = (*entry).max(learned);
        }
    }
}

pub(super) fn output_retry_cap_for_request(
    profile: &ProviderProfile,
    request: &StructuredRequest,
    stage_output_cap: u32,
) -> Result<u32, AiError> {
    let (safe, accounting, usable) =
        BudgetEngine::safe_structured_request(profile, request).map_err(AiError::Configuration)?;
    if !safe {
        return Err(AiError::Configuration(
            "la requête initiale dépasse les capacités sûres du profil IA".to_owned(),
        ));
    }

    let mut cap = stage_output_cap.min(usable.safe_output_tokens);
    if profile.model_contract.context_accounting == crate::ProviderContextAccounting::SharedWindow {
        let context = profile.max_context_tokens.ok_or_else(|| {
            AiError::Configuration("max_context_tokens requis pour un contexte partagé".to_owned())
        })?;
        let usable_context = (u64::from(context)
            .saturating_mul(u64::from(profile.model_contract.context_utilization_percent))
            / 100)
            .saturating_sub(u64::from(profile.model_contract.context_safety_reserve_tokens));
        let remaining_context = usable_context.saturating_sub(accounting.upper_bound_total_tokens);
        cap = cap.min(u32::try_from(remaining_context).unwrap_or(u32::MAX));
    }

    if cap < request.max_output_tokens {
        return Err(AiError::Configuration(
            "le plafond de retry calculé est inférieur au budget initial de sortie".to_owned(),
        ));
    }
    Ok(cap)
}

pub(super) fn is_output_finish_reason(reason: &str) -> bool {
    matches!(
        reason.trim().to_ascii_lowercase().as_str(),
        "max_tokens" | "maxtokens" | "max_output_tokens" | "length"
    )
}

pub(super) fn is_output_truncation(error: &LlmError) -> bool {
    let LlmError::InvalidResponse(message) = error else {
        return false;
    };
    let message = message.to_lowercase();
    if message.contains("réponse tronquée par le fournisseur") {
        return true;
    }
    let Some((_, reason_text)) = message.split_once("finish reason") else {
        return false;
    };
    let reason = reason_text
        .trim_start_matches(|character: char| {
            !character.is_ascii_alphanumeric() && character != '_'
        })
        .split(|character: char| !character.is_ascii_alphanumeric() && character != '_')
        .next()
        .unwrap_or_default();
    is_output_finish_reason(reason)
}

pub(super) fn escalate_output_budget(current: u32, cap: u32, multiplier: u32) -> Option<u32> {
    if current >= cap || multiplier <= 1 {
        return None;
    }
    let next = current.saturating_mul(multiplier).min(cap);
    (next > current).then_some(next)
}
