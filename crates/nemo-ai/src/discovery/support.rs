//! Ce que chaque type de fournisseur publie, et ce que coûte un sondage.

use serde::Serialize;

use crate::{AiCapability, ProviderKind};

/// Fréquence à laquelle une information est publiée par ce type de fournisseur.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Support {
    Always,
    /// Selon le service (compatibles OpenAI) ou la version du serveur.
    Sometimes,
    Never,
}

/// Comment le fournisseur fait connaître ses quotas.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RateLimitReporting {
    /// En-têtes de chaque réponse, par minute (Anthropic, OpenAI).
    HeadersPerMinute,
    /// En-têtes sans fenêtre documentée commune : valeurs à confirmer.
    HeadersUnqualified,
    /// Seulement dans le refus d'un quota épuisé (Gemini).
    QuotaErrors,
    /// Aucun quota (serveur local).
    NotApplicable,
}

/// Coût d'un sondage, à annoncer avant de l'exécuter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProbeCost {
    /// Une requête décomptée du quota journalier du modèle sondé.
    DailyQuota,
    /// Une requête facturée (quelques dizaines de tokens).
    Billed,
    /// Selon le service : gratuit, quota ou facturation.
    ServiceDependent,
    /// Aucun coût, mais chaque sondage charge le modèle en mémoire.
    LocalCompute,
}

/// Fiche de découverte d'un type de fournisseur.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DiscoverySupport {
    pub kind: ProviderKind,
    /// Contexte et sortie maximale publiés dans la liste.
    pub states_limits: Support,
    /// Capacités (texte, embeddings…) publiées dans la liste.
    pub states_capabilities: Support,
    pub rate_limits: RateLimitReporting,
    pub probe_cost: ProbeCost,
    /// Capacités que Nemo sait sonder avec ce protocole.
    pub probeable: Vec<AiCapability>,
    /// Page de création des clés, quand le fournisseur en publie une.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub api_keys_page: Option<String>,
    /// Page des quotas du compte, quand le fournisseur en publie une.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rate_limits_page: Option<String>,
}

impl DiscoverySupport {
    #[must_use]
    pub fn for_kind(kind: ProviderKind) -> Self {
        let pages = &nemo_config::defaults().ai.provider_pages;
        let console = match kind {
            ProviderKind::Gemini => Some(&pages.gemini),
            ProviderKind::Anthropic => Some(&pages.anthropic),
            ProviderKind::OpenAi => Some(&pages.openai),
            ProviderKind::OpenAiCompatible | ProviderKind::Ollama | ProviderKind::LlamaCpp => None,
        };
        let generation = [AiCapability::TextGeneration, AiCapability::Decision];
        let (states_limits, states_capabilities, rate_limits, probe_cost, extra): (
            Support,
            Support,
            RateLimitReporting,
            ProbeCost,
            &[AiCapability],
        ) = match kind {
            ProviderKind::Gemini => (
                Support::Always,
                Support::Always,
                RateLimitReporting::QuotaErrors,
                ProbeCost::DailyQuota,
                &[AiCapability::Embeddings, AiCapability::Transcription],
            ),
            ProviderKind::Anthropic => (
                Support::Always,
                Support::Always,
                RateLimitReporting::HeadersPerMinute,
                ProbeCost::Billed,
                &[],
            ),
            ProviderKind::OpenAi => (
                Support::Never,
                Support::Never,
                RateLimitReporting::HeadersPerMinute,
                ProbeCost::Billed,
                &[AiCapability::Embeddings],
            ),
            ProviderKind::OpenAiCompatible => (
                Support::Sometimes,
                Support::Sometimes,
                RateLimitReporting::HeadersUnqualified,
                ProbeCost::ServiceDependent,
                &[AiCapability::Embeddings],
            ),
            ProviderKind::Ollama => (
                Support::Always,
                Support::Sometimes,
                RateLimitReporting::NotApplicable,
                ProbeCost::LocalCompute,
                &[AiCapability::Embeddings],
            ),
            ProviderKind::LlamaCpp => (
                Support::Always,
                Support::Never,
                RateLimitReporting::NotApplicable,
                ProbeCost::LocalCompute,
                &[AiCapability::Embeddings],
            ),
        };
        let mut probeable = generation.to_vec();
        probeable.extend_from_slice(extra);
        Self {
            kind,
            states_limits,
            states_capabilities,
            rate_limits,
            probe_cost,
            probeable,
            api_keys_page: console.map(|pages| pages.api_keys.clone()),
            rate_limits_page: console.map(|pages| pages.rate_limits.clone()),
        }
    }

    #[must_use]
    pub fn can_probe(&self, capability: AiCapability) -> bool {
        self.probeable.contains(&capability)
    }
}
