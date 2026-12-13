//! Types et trait de stratégie : ce que les opérations métier fournissent au moteur.
use super::*;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AiPromptTemplate {
    pub prompt_version: String,
    pub system_prompt: String,
    pub user_prompt: String,
    pub response_schema: Value,
    /// Sous-ensemble sémantique du contenu utilisateur utilisé uniquement pour
    /// prévoir la taille de sortie. Il n'est pas ajouté une seconde fois au prompt.
    /// À défaut, le moteur estime depuis `user_prompt` en entier.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_estimation_input: Option<String>,
    pub temperature: f32,
}

impl AiPromptTemplate {
    pub(super) fn into_request(
        self,
        profile: &ProviderProfile,
        output_tokens: u32,
    ) -> StructuredRequest {
        StructuredRequest {
            model: profile.model.clone(),
            prompt_version: self.prompt_version,
            system_prompt: self.system_prompt,
            user_prompt: self.user_prompt,
            response_schema: self.response_schema,
            temperature: self.temperature,
            max_output_tokens: output_tokens,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AiWorkItem {
    /// Identifiant stable et unique dans l'ensemble des unités d'une opération.
    pub id: String,
    pub payload: Value,
    #[serde(default)]
    pub provenance: Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AiStageResult {
    pub id: String,
    pub value: Value,
}

/// Façon de consolider plusieurs résultats Map en un résultat unique.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AiReduction {
    /// Consolidation par le modèle, éventuellement sur plusieurs niveaux.
    #[default]
    Model,
    /// Consolidation locale déterministe par la stratégie, sans appel IA
    /// (concaténation de lots indépendants, déduplication par clé, etc.).
    Local,
}

/// Nature d'une étape d'exécution générique.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AiStageKind {
    OneShot,
    Map,
    Reduce,
}

impl AiStageKind {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::OneShot => "one_shot",
            Self::Map => "map",
            Self::Reduce => "reduce",
        }
    }
}

/// Entrées métier exactes qui ont produit un résultat d'étape.
#[derive(Debug, Clone, Copy)]
pub enum AiStageInput<'a> {
    OneShot(&'a Value),
    Map(&'a [AiWorkItem]),
    Reduce(&'a [AiStageResult]),
}

/// Contexte transmis à la stratégie pour accepter un résultat d'étape.
/// Il ne contient que des données métier : ni provider, ni budget, ni stockage.
#[derive(Debug, Clone, Copy)]
pub struct AiStageContext<'a> {
    /// Identifiant de l'unité produite (`result`, `map-…`, `reduce-…`).
    pub unit_id: &'a str,
    pub input: AiStageInput<'a>,
}

impl AiStageContext<'_> {
    #[must_use]
    pub const fn kind(&self) -> AiStageKind {
        match self.input {
            AiStageInput::OneShot(_) => AiStageKind::OneShot,
            AiStageInput::Map(_) => AiStageKind::Map,
            AiStageInput::Reduce(_) => AiStageKind::Reduce,
        }
    }
}

/// Contrat d'extension métier du moteur IA.
///
/// Les méthodes construisent les requêtes sémantiques et décrivent les entrées
/// atomiques. Elles ne choisissent pas les budgets, le nombre de lots, le mode
/// One-Shot/Map-Reduce, le provider, les retries ou la persistance. Les méthodes
/// de construction et `map_items` doivent être déterministes pour des entrées et
/// une `semantic_version` identiques : le moteur les consulte pendant la
/// planification puis pour exécuter et empreinter exactement les mêmes contenus.
/// Toute modification de leur sémantique exige une nouvelle `semantic_version`.
pub trait AiOperationStrategy: Send + Sync {
    fn operation_type(&self) -> &'static str;
    fn capability(&self) -> AiCapability;
    /// À incrémenter lorsqu'une règle sémantique change et rend les anciens
    /// résultats intermédiaires incompatibles.
    fn semantic_version(&self) -> &'static str;

    fn build_one_shot(&self, input: &Value) -> Result<AiPromptTemplate, AiError>;
    /// Décrit les unités métier. Si le domaine a besoin d'un contexte chevauchant,
    /// il l'intègre dans le payload/la provenance des unités ; le moteur ne duplique
    /// pas arbitrairement des tokens ou des unités sans en connaître la sémantique.
    fn map_items(&self, input: &Value) -> Result<Vec<AiWorkItem>, AiError>;

    /// Construit le prompt Map complet, contexte sémantique inclus. Le moteur mesure
    /// exactement ce prompt rendu avant de regrouper ou subdiviser les unités.
    fn build_map(&self, items: &[AiWorkItem]) -> Result<AiPromptTemplate, AiError>;
    fn build_reduce(&self, children: &[AiStageResult]) -> Result<AiPromptTemplate, AiError>;
    fn finalize(&self, root: AiStageResult) -> Result<Value, AiError>;

    /// Permet au métier de subdiviser sémantiquement une unité trop volumineuse.
    /// La stratégie ne reçoit aucun budget ni seuil technique ; le moteur mesure
    /// chaque subdivision et continue tant que le prompt dépasse ses limites.
    fn split_oversized_item(&self, _item: &AiWorkItem) -> Result<Option<Vec<AiWorkItem>>, AiError> {
        Ok(None)
    }

    /// Accepte (valide et éventuellement normalise) la réponse JSON d'une étape avant
    /// son checkpoint. Le contexte fournit les entrées exactes de l'unité, par exemple
    /// pour vérifier les preuves citées. La valeur renvoyée est celle qui est
    /// checkpointée puis transmise à Reduce/`finalize` ; un checkpoint réutilisé n'est
    /// pas réaccepté. Les refus métier utilisent [`AiError::InvalidResult`] ou
    /// [`AiError::ModelOutcome`].
    fn accept_stage_result(
        &self,
        _context: &AiStageContext<'_>,
        value: Value,
    ) -> Result<Value, AiError> {
        Ok(value)
    }

    /// Plancher du pourcentage de sortie attendu par rapport à l'entrée, pour
    /// les opérations dont la sortie reprend l'essentiel de l'entrée (nettoyage
    /// ou condensation d'un texte). Le moteur l'applique au contrat du profil
    /// et à l'estimation One-Shot ; la calibration observée peut le relever.
    /// `None` (défaut) : l'estimation du profil s'applique seule.
    fn minimum_output_percent_of_input(&self) -> Option<u8> {
        None
    }

    /// Mode de consolidation des résultats Map. Par défaut, le modèle consolide.
    fn reduction(&self) -> AiReduction {
        AiReduction::Model
    }

    /// Consolidation locale utilisée lorsque [`Self::reduction`] vaut
    /// [`AiReduction::Local`]. Elle reçoit tous les résultats Map dans l'ordre des
    /// unités et ne déclenche aucun appel fournisseur.
    fn reduce_locally(&self, _children: Vec<AiStageResult>) -> Result<Value, AiError> {
        Err(AiError::Strategy(
            "reduce_locally doit être implémentée pour une réduction locale".to_owned(),
        ))
    }

    /// Lorsqu'un groupe Reduce ne contient qu'un seul résultat, le transmettre tel
    /// quel au niveau suivant au lieu de payer un appel. À activer uniquement si
    /// `build_reduce` accepte indifféremment des sorties Map et Reduce.
    fn passthrough_single_reduce_child(&self) -> bool {
        false
    }
}
