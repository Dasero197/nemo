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
    /// La fenêtre annoncée est le maximum du modèle, pas celle que le serveur sert :
    /// Ollama réserve la fenêtre que Nemo lui demande (`num_ctx`), et llama.cpp en
    /// mode routeur ne publie que la fenêtre d'entraînement. Elle n'est alors jamais
    /// reportée dans un profil : la fenêtre se choisit, car elle fixe la mémoire.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub context_is_maximum: bool,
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
            context_is_maximum: false,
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
    /// La liste a été coupée (trop de pages ou de modèles locaux) : un modèle
    /// absent n'en est pas moins disponible.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub truncated: bool,
}

impl ModelListing {
    #[must_use]
    pub fn new(kind: ProviderKind, models: Vec<DiscoveredModel>) -> Self {
        Self { kind, models, truncated: false }
    }

    /// Modèle désigné par `id`, sous le nom qu'accepte le serveur : Ollama lit un
    /// nom sans étiquette comme `:latest`, et un serveur llama.cpp qui ne sert
    /// qu'un modèle l'utilise quel que soit le nom demandé.
    #[must_use]
    pub fn get(&self, id: &str) -> Option<&DiscoveredModel> {
        if let Some(model) = self.models.iter().find(|model| model.id == id) {
            return Some(model);
        }
        match (self.kind, self.models.as_slice()) {
            (ProviderKind::LlamaCpp, [served]) => Some(served),
            (ProviderKind::Ollama, _) => {
                let tagged = ollama_tagged_name(id);
                self.models.iter().find(|model| ollama_tagged_name(&model.id) == tagged)
            }
            _ => None,
        }
    }
}

/// Nom Ollama complet : sans étiquette après le dernier `/`, Ollama lit `:latest`
/// (un `:` plus tôt appartient à l'hôte d'un registre, `hote:5000/modele`).
fn ollama_tagged_name(id: &str) -> String {
    let name = id.rsplit('/').next().unwrap_or(id);
    if name.contains(':') { id.to_owned() } else { format!("{id}:latest") }
}

pub(super) const ALL_CAPABILITIES: [AiCapability; 4] = [
    AiCapability::TextGeneration,
    AiCapability::Decision,
    AiCapability::Transcription,
    AiCapability::Embeddings,
];
