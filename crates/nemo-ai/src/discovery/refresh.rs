//! Rafraîchissement des profils : ce qu'une liste et des tests permettent de mettre
//! à jour, sans jamais remplacer une valeur choisie à la main.
//!
//! Un réglage n'est mis à jour que s'il est vide, ou s'il vaut encore la valeur
//! qu'un rafraîchissement précédent y a écrite ([`ProviderDiscoveredValues`]). Les
//! modèles proposés ne le sont que sur des critères publiés par le fournisseur :
//! fenêtre, sortie maximale, date de publication, gratuité, cycle de vie.

use serde::Serialize;

use super::{
    DiscoveredModel, Evidence, ModelListing, ObservedRateLimits, ProbeOutcome, ProbeReport,
};
use crate::{
    AiCapability, ProviderConfigError, ProviderDiscoveredValues, ProviderKind, ProviderProfile,
};

/// Suggestions gardées au plus pour un profil.
const MAX_SUGGESTIONS_PER_PROFILE: usize = 3;

/// Réglage qu'un rafraîchissement peut mettre à jour.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RefreshField {
    MaxContextTokens,
    MaxSupportedOutputTokens,
    MaxRequestsPerMinute,
    MaxTokensPerMinute,
    MaxRequestsPerDay,
}

impl RefreshField {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::MaxContextTokens => "max_context_tokens",
            Self::MaxSupportedOutputTokens => "max_supported_output_tokens",
            Self::MaxRequestsPerMinute => "rpm",
            Self::MaxTokensPerMinute => "tpm",
            Self::MaxRequestsPerDay => "rpd",
        }
    }

    fn current(self, profile: &ProviderProfile) -> Option<u64> {
        match self {
            Self::MaxContextTokens => profile.max_context_tokens.map(u64::from),
            Self::MaxSupportedOutputTokens => profile.max_supported_output_tokens.map(u64::from),
            Self::MaxRequestsPerMinute => profile.runtime.max_requests_per_minute.map(u64::from),
            Self::MaxTokensPerMinute => profile.runtime.max_tokens_per_minute,
            Self::MaxRequestsPerDay => profile.runtime.max_requests_per_day.map(u64::from),
        }
    }

    fn recorded(self, values: &ProviderDiscoveredValues) -> Option<u64> {
        match self {
            Self::MaxContextTokens => values.max_context_tokens.map(u64::from),
            Self::MaxSupportedOutputTokens => values.max_supported_output_tokens.map(u64::from),
            Self::MaxRequestsPerMinute => values.max_requests_per_minute.map(u64::from),
            Self::MaxTokensPerMinute => values.max_tokens_per_minute,
            Self::MaxRequestsPerDay => values.max_requests_per_day.map(u64::from),
        }
    }

    fn write(self, profile: &mut ProviderProfile, value: u64) -> Result<(), ProviderConfigError> {
        let narrow = || {
            u32::try_from(value).map_err(|_| {
                ProviderConfigError::Invalid(format!("{} : valeur trop grande", self.as_str()))
            })
        };
        let values = &mut profile.discovered;
        match self {
            Self::MaxContextTokens => {
                profile.max_context_tokens = Some(narrow()?);
                values.max_context_tokens = profile.max_context_tokens;
            }
            Self::MaxSupportedOutputTokens => {
                profile.max_supported_output_tokens = Some(narrow()?);
                values.max_supported_output_tokens = profile.max_supported_output_tokens;
            }
            Self::MaxRequestsPerMinute => {
                profile.runtime.max_requests_per_minute = Some(narrow()?);
                values.max_requests_per_minute = profile.runtime.max_requests_per_minute;
            }
            Self::MaxTokensPerMinute => {
                profile.runtime.max_tokens_per_minute = Some(value);
                values.max_tokens_per_minute = Some(value);
            }
            Self::MaxRequestsPerDay => {
                profile.runtime.max_requests_per_day = Some(narrow()?);
                values.max_requests_per_day = profile.runtime.max_requests_per_day;
            }
        }
        Ok(())
    }

    /// Une valeur saisie à la main n'appartient plus au rafraîchissement : le
    /// suivant ne la remplacera pas, même si elle égale ce qu'il avait écrit.
    pub fn forget(self, profile: &mut ProviderProfile) {
        let values = &mut profile.discovered;
        match self {
            Self::MaxContextTokens => values.max_context_tokens = None,
            Self::MaxSupportedOutputTokens => values.max_supported_output_tokens = None,
            Self::MaxRequestsPerMinute => values.max_requests_per_minute = None,
            Self::MaxTokensPerMinute => values.max_tokens_per_minute = None,
            Self::MaxRequestsPerDay => values.max_requests_per_day = None,
        }
        values.drop_date_when_empty();
    }

    /// Origine de la valeur actuelle du profil.
    #[must_use]
    pub fn origin(self, profile: &ProviderProfile) -> ValueOrigin {
        match (self.current(profile), self.recorded(&profile.discovered)) {
            (None, _) => ValueOrigin::Unset,
            (Some(current), Some(recorded)) if current == recorded => ValueOrigin::Discovered,
            (Some(_), _) => ValueOrigin::Manual,
        }
    }
}

/// Origine d'une valeur de profil.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ValueOrigin {
    Unset,
    /// Écrite par un rafraîchissement et inchangée depuis.
    Discovered,
    /// Choisie à la main (ou par un autre outil) : jamais remplacée.
    Manual,
}

/// D'où vient une valeur proposée.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ValueSource {
    /// Liste des modèles du fournisseur.
    Listing,
    /// En-têtes de quota d'une réponse à un test.
    ResponseHeaders,
    /// Quota cité par un refus 429 pendant un test.
    QuotaRefusal,
}

/// Mise à jour proposée d'un réglage vide ou écrit par un rafraîchissement.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FieldUpdate {
    pub field: RefreshField,
    pub current: Option<u64>,
    pub proposed: u64,
    pub source: ValueSource,
}

/// Réglage choisi à la main dont la valeur diffère de celle que publie le fournisseur.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ManualValue {
    pub field: RefreshField,
    pub current: u64,
    pub published: u64,
    pub source: ValueSource,
}

/// État du modèle d'un profil dans la liste du fournisseur.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelStatus {
    Listed,
    /// Le fournisseur annonce son arrêt.
    Deprecated,
    Retired,
    /// Absent de la liste visible avec cette clé.
    Missing,
    /// Liste indisponible : rien n'est conclu.
    Unknown,
}

/// Bilan d'un profil.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProfileRefresh {
    pub profile: String,
    pub model: String,
    pub status: ModelStatus,
    pub probes: Vec<ProbeReport>,
    pub updates: Vec<FieldUpdate>,
    pub manual: Vec<ManualValue>,
    /// Le modèle a disparu : absent ou retiré de la liste, et aucun test ne le contredit.
    pub missing: bool,
    /// La disparition est confirmée : la liste déclare le modèle retiré, ou un
    /// test d'une capacité déclarée le dit introuvable. Sinon, seule son absence
    /// de la liste la suggère : il peut être caché à cette clé ou renommé.
    pub missing_confirmed: bool,
}

/// Établit ce qu'un rafraîchissement changerait dans un profil.
#[must_use]
pub fn plan_profile_refresh(
    profile: &ProviderProfile,
    listing: Option<&ModelListing>,
    probes: &[ProbeReport],
) -> ProfileRefresh {
    let listed = listing.and_then(|listing| listing.get(&profile.model));
    let status = match (listing, listed) {
        (None, _) => ModelStatus::Unknown,
        // Une liste incomplète ne prouve pas l'absence d'un modèle, ni une liste
        // vide : une clé qui ne voit aucun modèle est mal réglée, pas privée de
        // celui-ci.
        (Some(listing), None) if listing.truncated || listing.models.is_empty() => {
            ModelStatus::Unknown
        }
        (Some(_), None) => ModelStatus::Missing,
        (Some(_), Some(model)) if model.is_retired() => ModelStatus::Retired,
        (Some(_), Some(model)) if model.is_deprecated() => ModelStatus::Deprecated,
        (Some(_), Some(_)) => ModelStatus::Listed,
    };
    let probes: Vec<ProbeReport> =
        probes.iter().filter(|report| report.model == profile.model).cloned().collect();
    let gone = matches!(status, ModelStatus::Missing | ModelStatus::Retired);
    // Seuls les tests de ce que le profil fait peuvent confirmer une disparition :
    // le 404 d'une route qu'il n'emprunte jamais ne dit rien de son modèle. Un
    // modèle qui répond, lui, existe, quel que soit le test.
    let declared: Vec<&ProbeReport> =
        probes.iter().filter(|report| profile.supports(report.capability)).collect();
    let not_found = declared.iter().any(|report| report.outcome == ProbeOutcome::NotFound);
    let missing = gone
        && !probes.iter().any(|report| report.outcome.confirms_access())
        && (declared.is_empty() || not_found);

    let mut proposals: Vec<(RefreshField, u64, ValueSource)> = Vec::new();
    if let Some(model) = listed.filter(|_| profile.uses_generation_budgets()) {
        // Un maximum (Ollama, entraînement llama.cpp) n'est pas la fenêtre servie :
        // la reporter ferait réserver par le serveur une mémoire démesurée.
        if let Some(context) = model.context_tokens.filter(|_| !model.context_is_maximum) {
            proposals.push((
                RefreshField::MaxContextTokens,
                u64::from(context),
                ValueSource::Listing,
            ));
        }
        if let Some(output) = model.output_tokens {
            proposals.push((
                RefreshField::MaxSupportedOutputTokens,
                u64::from(output),
                ValueSource::Listing,
            ));
        }
    }
    let mut observed = ObservedRateLimits::default();
    for report in &probes {
        observed.merge(report.rate_limits.clone());
    }
    let source = if profile.kind == ProviderKind::Gemini {
        ValueSource::QuotaRefusal
    } else {
        ValueSource::ResponseHeaders
    };
    // Les limites sans fenêtre documentée (compatibles OpenAI) ne sont jamais reportées.
    for (field, value) in [
        (RefreshField::MaxRequestsPerMinute, observed.requests_per_minute),
        (RefreshField::MaxTokensPerMinute, observed.tokens_per_minute),
        (RefreshField::MaxRequestsPerDay, observed.requests_per_day),
    ] {
        if let Some(value) = value {
            proposals.push((field, value, source));
        }
    }

    let mut updates = Vec::new();
    let mut manual = Vec::new();
    for (field, value, source) in proposals {
        let current = field.current(profile);
        match field.origin(profile) {
            ValueOrigin::Unset | ValueOrigin::Discovered if current != Some(value) => {
                updates.push(FieldUpdate { field, current, proposed: value, source });
            }
            ValueOrigin::Manual => {
                if let Some(current) = current.filter(|current| *current != value) {
                    manual.push(ManualValue { field, current, published: value, source });
                }
            }
            ValueOrigin::Unset | ValueOrigin::Discovered => {}
        }
    }
    ProfileRefresh {
        profile: profile.id.clone(),
        model: profile.model.clone(),
        status,
        probes,
        updates,
        manual,
        missing,
        missing_confirmed: missing && (status == ModelStatus::Retired || not_found),
    }
}

/// Pourquoi des mises à jour préparées n'ont pas été appliquées.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum RefreshApplyError {
    /// Le profil a changé depuis la lecture qui a servi au plan : cible, connexion
    /// ou valeur concernée. Le plan ne vaut plus, rien n'est écrit.
    #[error("le profil a changé depuis sa lecture ({0}) : rien n'a été modifié")]
    Changed(&'static str),
    #[error(transparent)]
    Invalid(#[from] ProviderConfigError),
}

/// Applique des mises à jour préparées sur `seen`, le profil tel qu'il était lu,
/// et note leurs valeurs pour reconnaître plus tard une modification à la main.
/// `profile` est le profil relu au moment d'écrire : s'il vise une autre cible ou
/// une autre connexion, ou si une valeur concernée a bougé, rien ne change. Rien
/// n'est changé non plus si le profil devient invalide.
pub fn apply_refresh(
    profile: &mut ProviderProfile,
    seen: &ProviderProfile,
    updates: &[FieldUpdate],
    refreshed_at: &str,
) -> Result<(), RefreshApplyError> {
    if profile.model_target() != seen.model_target() {
        return Err(RefreshApplyError::Changed("autre modèle ou autre adresse"));
    }
    if profile.connection != seen.connection {
        return Err(RefreshApplyError::Changed("autre connexion"));
    }
    let mut next = profile.clone();
    for update in updates {
        if update.field.current(&next) != update.current
            || update.field.origin(&next) == ValueOrigin::Manual
        {
            return Err(RefreshApplyError::Changed(update.field.as_str()));
        }
        update.field.write(&mut next, update.proposed)?;
    }
    next.discovered.refreshed_at = Some(refreshed_at.to_owned());
    next.validate()?;
    *profile = next;
    Ok(())
}

/// Pourquoi un modèle est proposé, d'après ce que le fournisseur publie.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "reason", rename_all = "snake_case")]
pub enum SuggestionReason {
    /// Le modèle du profil a disparu de la liste.
    CurrentMissing,
    CurrentRetired,
    CurrentDeprecated,
    LargerContext {
        current: u32,
        candidate: u32,
    },
    LargerOutput {
        current: u32,
        candidate: u32,
    },
    /// Publié plus récemment, avec des limites au moins égales.
    Newer,
    /// Gratuit, quand le modèle actuel ne l'est pas.
    Free,
}

/// Modèle de la même liste qui pourrait remplacer celui d'un profil.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ModelSuggestion {
    pub model: String,
    pub replaces: String,
    pub reasons: Vec<SuggestionReason>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context_tokens: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output_tokens: Option<u32>,
}

/// Propose, pour chaque profil, des modèles meilleurs sur des critères publiés ;
/// sans critère publié, rien n'est proposé. `configured` liste les modèles déjà
/// utilisés par d'autres profils du même compte, jamais proposés.
#[must_use]
pub fn suggest_models(
    listing: &ModelListing,
    profiles: &[&ProviderProfile],
    configured: &[&str],
) -> Vec<ModelSuggestion> {
    let configured: Vec<&str> = profiles
        .iter()
        .map(|profile| profile.model.as_str())
        .chain(configured.iter().copied())
        .collect();
    let mut suggestions = Vec::new();
    for profile in profiles {
        let capability = if profile.uses_generation_budgets() {
            AiCapability::TextGeneration
        } else if profile.supports(AiCapability::Embeddings) {
            AiCapability::Embeddings
        } else {
            continue;
        };
        let current = listing.get(&profile.model);
        let baseline_context =
            current.and_then(|model| model.context_tokens).or(profile.max_context_tokens);
        let baseline_output =
            current.and_then(|model| model.output_tokens).or(profile.max_supported_output_tokens);
        let mut found: Vec<ModelSuggestion> = listing
            .models
            .iter()
            .filter(|candidate| {
                candidate.evidence(capability) == Evidence::Stated
                    && !configured.contains(&candidate.id.as_str())
                    && !candidate.is_retired()
                    && !candidate.is_deprecated()
            })
            .filter_map(|candidate| {
                let reasons =
                    suggestion_reasons(current, candidate, baseline_context, baseline_output)?;
                Some(ModelSuggestion {
                    model: candidate.id.clone(),
                    replaces: profile.id.clone(),
                    reasons,
                    context_tokens: candidate.context_tokens,
                    output_tokens: candidate.output_tokens,
                })
            })
            .collect();
        found.sort_by(|left, right| {
            (right.context_tokens, right.output_tokens, &left.model).cmp(&(
                left.context_tokens,
                left.output_tokens,
                &right.model,
            ))
        });
        found.truncate(MAX_SUGGESTIONS_PER_PROFILE);
        suggestions.extend(found);
    }
    suggestions
}

fn suggestion_reasons(
    current: Option<&DiscoveredModel>,
    candidate: &DiscoveredModel,
    baseline_context: Option<u32>,
    baseline_output: Option<u32>,
) -> Option<Vec<SuggestionReason>> {
    // Une limite publiée plus petite que l'actuelle exclut le candidat ; une
    // limite inconnue d'un côté ne permet aucune comparaison.
    let smaller = |baseline: Option<u32>, value: Option<u32>| matches!((baseline, value), (Some(baseline), Some(value)) if value < baseline);
    if smaller(baseline_context, candidate.context_tokens)
        || smaller(baseline_output, candidate.output_tokens)
    {
        return None;
    }
    if current.is_some_and(|model| model.free == Some(true)) && candidate.free != Some(true) {
        return None;
    }
    let mut reasons = Vec::new();
    match current {
        None => reasons.push(SuggestionReason::CurrentMissing),
        Some(model) if model.is_retired() => reasons.push(SuggestionReason::CurrentRetired),
        Some(model) if model.is_deprecated() => reasons.push(SuggestionReason::CurrentDeprecated),
        Some(_) => {}
    }
    if let (Some(current), Some(value)) = (baseline_context, candidate.context_tokens)
        && value > current
    {
        reasons.push(SuggestionReason::LargerContext { current, candidate: value });
    }
    if let (Some(current), Some(value)) = (baseline_output, candidate.output_tokens)
        && value > current
    {
        reasons.push(SuggestionReason::LargerOutput { current, candidate: value });
    }
    let comparable_limits = candidate.context_tokens.is_some() || baseline_context.is_none();
    if comparable_limits
        && let (Some(current), Some(created)) =
            (current.and_then(|model| model.created_at), candidate.created_at)
        && created > current
    {
        reasons.push(SuggestionReason::Newer);
    }
    if candidate.free == Some(true) && current.is_some_and(|model| model.free == Some(false)) {
        reasons.push(SuggestionReason::Free);
    }
    (!reasons.is_empty()).then_some(reasons)
}
