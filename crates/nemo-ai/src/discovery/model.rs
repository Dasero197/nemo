//! Ce qu'un fournisseur dit de ses modèles, sans rien deviner.

use std::collections::BTreeMap;

use serde::Serialize;

use crate::{AiCapability, ProviderKind};

/// Origine d'une information sur une capacité.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Evidence {
    /// Le fournisseur la déclare.
    Stated,
    /// Le fournisseur la refuse, ou le protocole de Nemo ne la permet pas.
    Denied,
    /// Le fournisseur ne dit rien : seul un sondage peut répondre.
    Unknown,
}

/// Modèle visible avec une clé, et tout ce que le fournisseur en publie.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DiscoveredModel {
    /// Identifiant exact à placer dans un profil.
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    /// Date de publication (secondes Unix) quand le fournisseur la donne.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub created_at: Option<i64>,
    /// Fenêtre de contexte (ou entrée maximale) annoncée.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context_tokens: Option<u32>,
    /// Sortie maximale annoncée.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output_tokens: Option<u32>,
    pub capabilities: BTreeMap<AiCapability, Evidence>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thinking: Option<bool>,
    /// Sortie JSON structurée annoncée par le fournisseur.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub structured_output: Option<bool>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub input_modalities: Vec<String>,
    /// Modèle annoncé gratuit (tarif nul) par le service.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub free: Option<bool>,
    /// Cycle de vie annoncé (`active`, `deprecated`, `retired`…).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lifecycle: Option<String>,
}

impl DiscoveredModel {
    /// Modèle dont rien n'est encore connu, sauf ce que le protocole exclut.
    #[must_use]
    pub fn new(id: impl Into<String>, kind: ProviderKind) -> Self {
        let mut capabilities = BTreeMap::new();
        for capability in ALL_CAPABILITIES {
            capabilities.insert(capability, Evidence::Unknown);
        }
        if !kind.supports_audio_transcription() {
            capabilities.insert(AiCapability::Transcription, Evidence::Denied);
        }
        Self {
            id: id.into(),
            display_name: None,
            created_at: None,
            context_tokens: None,
            output_tokens: None,
            capabilities,
            thinking: None,
            structured_output: None,
            input_modalities: Vec::new(),
            free: None,
            lifecycle: None,
        }
    }

    #[must_use]
    pub fn evidence(&self, capability: AiCapability) -> Evidence {
        self.capabilities.get(&capability).copied().unwrap_or(Evidence::Unknown)
    }

    /// Fixe la génération JSON : `text_generation` et `decision` vont ensemble.
    pub(super) fn set_generation(&mut self, evidence: Evidence) {
        self.capabilities.insert(AiCapability::TextGeneration, evidence);
        self.capabilities.insert(AiCapability::Decision, evidence);
    }

    pub(super) fn set(&mut self, capability: AiCapability, evidence: Evidence) {
        // Le protocole a le dernier mot : une capacité qu'il exclut reste refusée.
        if self.evidence(capability) != Evidence::Denied || evidence == Evidence::Denied {
            self.capabilities.insert(capability, evidence);
        }
    }

    /// Indique si le fournisseur a retiré ce modèle.
    #[must_use]
    pub fn is_retired(&self) -> bool {
        self.lifecycle.as_deref() == Some("retired")
    }

    /// Indique si le fournisseur annonce l'arrêt prochain de ce modèle.
    #[must_use]
    pub fn is_deprecated(&self) -> bool {
        self.lifecycle.as_deref() == Some("deprecated")
    }
}

/// Résultat d'une liste : modèles triés par identifiant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ModelListing {
    pub kind: ProviderKind,
    pub models: Vec<DiscoveredModel>,
}

impl ModelListing {
    #[must_use]
    pub fn get(&self, id: &str) -> Option<&DiscoveredModel> {
        self.models.iter().find(|model| model.id == id)
    }
}

pub(super) const ALL_CAPABILITIES: [AiCapability; 4] = [
    AiCapability::TextGeneration,
    AiCapability::Decision,
    AiCapability::Transcription,
    AiCapability::Embeddings,
];
