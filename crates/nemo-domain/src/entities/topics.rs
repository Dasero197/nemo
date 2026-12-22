use super::*;

/// État de revue d'un topic canonique.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TopicReviewState {
    Pending,
    Approved,
    NeedsReview,
}

impl TopicReviewState {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Approved => "approved",
            Self::NeedsReview => "needs_review",
        }
    }
}

impl fmt::Display for TopicReviewState {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl FromStr for TopicReviewState {
    type Err = DomainError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "pending" => Ok(Self::Pending),
            "approved" => Ok(Self::Approved),
            "needs_review" => Ok(Self::NeedsReview),
            _ => Err(DomainError::invalid_field("topic.review_state", value)),
        }
    }
}

/// Notion canonique appartenant à un cours.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Topic {
    pub id: crate::TopicId,
    pub course_id: CourseId,
    pub name: String,
    pub slug: String,
    pub parent_id: Option<crate::TopicId>,
    pub aliases: Vec<String>,
    pub description: Option<String>,
    pub review_state: TopicReviewState,
}

impl Topic {
    /// Crée un topic manuel approuvé dans un cours.
    pub fn new(
        course_id: CourseId,
        name: impl Into<String>,
        slug: impl Into<String>,
        parent_id: Option<crate::TopicId>,
        aliases: Vec<String>,
        description: Option<String>,
    ) -> Result<Self, DomainError> {
        let name = non_empty("topic.name", name.into(), 120)?;
        let slug = validate_topic_slug(slug.into())?;
        let (aliases, _) =
            bounded_aliases(checked_aliases(aliases)?, &name, AliasOverflow::Refuse)?;
        let description = description
            .map(|value| non_empty_multiline("topic.description", value, 2_000))
            .transpose()?;
        Ok(Self {
            id: crate::TopicId::new(),
            course_id,
            name,
            slug,
            parent_id,
            aliases,
            description,
            review_state: TopicReviewState::Approved,
        })
    }

    /// Renomme le label canonique en conservant l'ancien nom comme alias ; rend les
    /// alias que le plafond a fait tomber, du plus ancien au plus récent.
    pub fn rename(
        &mut self,
        name: impl Into<String>,
        slug: impl Into<String>,
    ) -> Result<Vec<String>, DomainError> {
        let name = non_empty("topic.name", name.into(), 120)?;
        let slug = validate_topic_slug(slug.into())?;
        let mut aliases = cleaned_stored_terms(&self.aliases);
        if !nemo_search::same_term(&self.name, &name) {
            aliases.push(self.name.clone());
        }
        if !nemo_search::same_term(&self.slug, &slug) {
            aliases.push(self.slug.clone());
        }
        // Chaque renommage ajoute l'ancien nom : au-delà du plafond, les alias les plus
        // anciens cèdent la place au lieu de rendre tout renommage impossible.
        let (aliases, dropped) =
            bounded_aliases(cleaned_stored_terms(&aliases), &name, AliasOverflow::DropOldest)?;
        self.aliases = aliases;
        self.name = name;
        self.slug = slug;
        Ok(dropped)
    }

    /// Décrit le premier terme (nom, slug ou alias) de cette notion qui égale, casse,
    /// aux accents et aux ligatures près, un terme d'`other`, en disant de quels champs il s'agit.
    #[must_use]
    pub fn term_collision(&self, other: &Self) -> Option<String> {
        fn terms(topic: &Topic) -> Vec<(&'static str, &str)> {
            std::iter::once(("le nom", topic.name.as_str()))
                .chain(std::iter::once(("le slug", topic.slug.as_str())))
                .chain(topic.aliases.iter().map(|alias| ("l'alias", alias.as_str())))
                .collect()
        }
        // Les noms et les alias se comparent sans casse ni accents ; un slug, déjà simplifié,
        // se compare tel quel (deux noms qui se simplifient pareil gardent des slugs distincts).
        let others = terms(other)
            .into_iter()
            .map(|(kind, term)| (kind, term.to_lowercase(), nemo_search::normalize(term)))
            .collect::<Vec<_>>();
        terms(self).into_iter().find_map(|(kind, term)| {
            others
                .iter()
                .find(|(other_kind, lowered, folded)| {
                    if kind == "le slug" || *other_kind == "le slug" {
                        term.to_lowercase() == *lowered
                    } else {
                        nemo_search::normalize(term) == *folded
                    }
                })
                .map(|(existing_kind, _, _)| {
                    format!(
                        "{kind} `{term}` de la notion entre en collision avec {existing_kind} \
                         de la notion `{}`",
                        other.name
                    )
                })
        })
    }

    /// Ajoute un alias sans créer de doublon logique.
    pub fn add_alias(&mut self, alias: impl Into<String>) -> Result<(), DomainError> {
        let alias = non_empty("topic.alias", alias.into(), 120)?;
        if nemo_search::same_term(&self.name, &alias)
            || self.aliases.iter().any(|value| nemo_search::same_term(value, &alias))
        {
            return Ok(());
        }
        let mut aliases = cleaned_stored_terms(&self.aliases);
        aliases.push(alias);
        self.aliases = bounded_aliases(aliases, &self.name, AliasOverflow::Refuse)?.0;
        Ok(())
    }

    /// Retire un alias (comparaison sans casse ni accents) ; renvoie `false` s'il n'existe pas.
    pub fn remove_alias(&mut self, alias: &str) -> bool {
        let before = self.aliases.len();
        self.aliases.retain(|value| !nemo_search::same_term(value, alias));
        self.aliases.len() != before
    }

    /// Préserve les références et la description d'un topic absorbé sans dépasser les
    /// bornes ; rend les alias que le plafond a fait tomber, du plus ancien au plus récent.
    pub fn absorb_aliases_from(&mut self, source: &Self) -> Result<Vec<String>, DomainError> {
        // Termes déjà enregistrés : nettoyés plutôt que refusés, la fusion étant justement
        // le moyen d'assainir une notion créée avec un alias aujourd'hui invalide. Le nom
        // et le slug de la notion absorbée passent en dernier : ce sont les plus utiles
        // à garder si le plafond oblige à laisser tomber les alias les plus anciens.
        let mut aliases = cleaned_stored_terms(&self.aliases);
        aliases.extend(cleaned_stored_terms(&source.aliases));
        aliases.extend(cleaned_stored_terms(&[source.name.clone(), source.slug.clone()]));
        let (aliases, dropped) = bounded_aliases(aliases, &self.name, AliasOverflow::DropOldest)?;
        let description = match (&self.description, &source.description) {
            (None, Some(source_description)) => Some(source_description.clone()),
            (Some(target_description), Some(source_description))
                if target_description != source_description =>
            {
                Some(non_empty_stored_multiline(
                    "topic.description",
                    format!("{target_description}\n\n{source_description}"),
                    2_000,
                )?)
            }
            (Some(target_description), _) => Some(target_description.clone()),
            (None, None) => None,
        };
        self.aliases = aliases;
        self.description = description;
        Ok(dropped)
    }
}

/// Type d'une relation orientée entre deux topics d'un même cours.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TopicRelationKind {
    RelatedTo,
    PrerequisiteOf,
    PartOf,
    ContrastsWith,
}

impl TopicRelationKind {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::RelatedTo => "related_to",
            Self::PrerequisiteOf => "prerequisite_of",
            Self::PartOf => "part_of",
            Self::ContrastsWith => "contrasts_with",
        }
    }
}

impl fmt::Display for TopicRelationKind {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl FromStr for TopicRelationKind {
    type Err = DomainError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "related_to" => Ok(Self::RelatedTo),
            "prerequisite_of" => Ok(Self::PrerequisiteOf),
            "part_of" => Ok(Self::PartOf),
            "contrasts_with" => Ok(Self::ContrastsWith),
            _ => Err(DomainError::invalid_field(
                "topic_relation.kind",
                format!(
                    "`{value}` est inconnu ; valeurs possibles : related_to, prerequisite_of, \
                     part_of, contrasts_with"
                ),
            )),
        }
    }
}

/// Provenance d'une relation entre notions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TopicRelationOrigin {
    Manual,
    Assistant,
}

impl TopicRelationOrigin {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Manual => "manual",
            Self::Assistant => "assistant",
        }
    }
}

impl fmt::Display for TopicRelationOrigin {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl FromStr for TopicRelationOrigin {
    type Err = DomainError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "manual" => Ok(Self::Manual),
            "assistant" => Ok(Self::Assistant),
            _ => Err(DomainError::invalid_field("topic_relation.origin", value)),
        }
    }
}

/// Relation persistée entre deux topics.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TopicRelation {
    pub id: crate::TopicRelationId,
    pub source_topic_id: crate::TopicId,
    pub target_topic_id: crate::TopicId,
    pub relation_kind: TopicRelationKind,
    pub origin: TopicRelationOrigin,
    pub confidence: Option<f64>,
    pub approved_at: Option<DateTime<Utc>>,
}

impl TopicRelation {
    pub fn new(
        source_topic_id: crate::TopicId,
        target_topic_id: crate::TopicId,
        relation_kind: TopicRelationKind,
        origin: TopicRelationOrigin,
        confidence: Option<f64>,
    ) -> Result<Self, DomainError> {
        if source_topic_id == target_topic_id {
            return Err(DomainError::invalid_field(
                "topic_relation",
                "une notion ne peut pas être reliée à elle-même",
            ));
        }
        if confidence.is_some_and(|value| !value.is_finite() || !(0.0..=1.0).contains(&value)) {
            return Err(DomainError::invalid_field(
                "topic_relation.confidence",
                "doit être un nombre fini compris entre 0 et 1",
            ));
        }
        Ok(Self {
            id: crate::TopicRelationId::new(),
            source_topic_id,
            target_topic_id,
            relation_kind,
            origin,
            confidence,
            approved_at: (origin == TopicRelationOrigin::Manual).then(Utc::now),
        })
    }
}

/// État d'une proposition de rattachement d'une notion, soumis à décision humaine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TopicSuggestionState {
    Pending,
    Accepted,
    Rejected,
}

impl TopicSuggestionState {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Accepted => "accepted",
            Self::Rejected => "rejected",
        }
    }
}

impl fmt::Display for TopicSuggestionState {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl FromStr for TopicSuggestionState {
    type Err = DomainError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "pending" => Ok(Self::Pending),
            "accepted" => Ok(Self::Accepted),
            "rejected" => Ok(Self::Rejected),
            _ => Err(DomainError::invalid_field(
                "topic_suggestion.state",
                format!("`{value}` est inconnu ; valeurs possibles : pending, accepted, rejected"),
            )),
        }
    }
}

/// Preuve d'une proposition de topic, reliée à une ressource et à une position réelle.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TopicSuggestionEvidence {
    pub resource_id: String,
    pub session_id: Option<String>,
    pub page_number: Option<u32>,
    pub start_ms: Option<u64>,
    pub end_ms: Option<u64>,
    pub quote_or_excerpt: Option<String>,
}

/// Proposition de rattachement à une notion existante ou de création d'une notion.
/// Elle n'a aucun effet sur la taxonomie avant une acceptation explicite.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TopicSuggestion {
    pub id: crate::TopicSuggestionId,
    pub target_session_id: SessionId,
    pub suggested_topic_id: Option<crate::TopicId>,
    pub suggested_label: Option<String>,
    pub confidence: f64,
    pub evidence: Vec<TopicSuggestionEvidence>,
    pub reason: String,
    pub model_run_id: String,
    pub state: TopicSuggestionState,
    pub created_at: DateTime<Utc>,
}

impl TopicSuggestion {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        target_session_id: SessionId,
        suggested_topic_id: Option<crate::TopicId>,
        suggested_label: Option<String>,
        confidence: f64,
        evidence: Vec<TopicSuggestionEvidence>,
        reason: impl Into<String>,
        model_run_id: impl Into<String>,
    ) -> Result<Self, DomainError> {
        if suggested_topic_id.is_some() == suggested_label.is_some() {
            return Err(DomainError::invalid_field(
                "topic_suggestion.target",
                "un topic existant ou un nouveau label doit être fourni, mais pas les deux",
            ));
        }
        if !confidence.is_finite() || !(0.0..=1.0).contains(&confidence) {
            return Err(DomainError::invalid_field(
                "topic_suggestion.confidence",
                "doit être un nombre fini compris entre 0 et 1",
            ));
        }
        if evidence.is_empty() || evidence.len() > 16 {
            return Err(DomainError::invalid_field(
                "topic_suggestion.evidence",
                "une à seize preuves sont requises",
            ));
        }
        let expected_session_id = target_session_id.to_string();
        for proof in &evidence {
            let invalid_position = match (proof.page_number, proof.start_ms, proof.end_ms) {
                (Some(page), None, None) => page == 0,
                (None, Some(start), Some(end)) => start >= end,
                (None, None, None) => proof.quote_or_excerpt.is_none(),
                _ => true,
            };
            if proof.resource_id.trim().is_empty()
                || proof.resource_id.chars().count() > 128
                || proof.session_id.as_ref().is_some_and(|value| {
                    value.trim().is_empty()
                        || value.chars().count() > 128
                        || value != &expected_session_id
                })
                || proof
                    .quote_or_excerpt
                    .as_ref()
                    .is_some_and(|value| value.trim().is_empty() || value.chars().count() > 4_000)
                || invalid_position
            {
                return Err(DomainError::invalid_field(
                    "topic_suggestion.evidence",
                    "référence de preuve vide ou incohérente",
                ));
            }
        }
        let suggested_label = suggested_label
            .map(|value| non_empty("topic_suggestion.label", value, 120))
            .transpose()?;
        let reason = non_empty_multiline("topic_suggestion.reason", reason.into(), 1_000)?;
        let model_run_id = non_empty("topic_suggestion.model_run_id", model_run_id.into(), 64)?;
        Ok(Self {
            id: crate::TopicSuggestionId::new(),
            target_session_id,
            suggested_topic_id,
            suggested_label,
            confidence,
            evidence,
            reason,
            model_run_id,
            state: TopicSuggestionState::Pending,
            created_at: Utc::now(),
        })
    }
}

/// Action humaine à appliquer atomiquement à une suggestion de topic.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TopicSuggestionReviewAction {
    pub suggestion_id: crate::TopicSuggestionId,
    pub action: TopicSuggestionReviewActionKind,
    /// Requis uniquement pour une proposition de nouveau topic.
    pub proposed_topic: Option<Topic>,
}

/// Décision métier d'une revue de suggestions de topics.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TopicSuggestionReviewActionKind {
    Accept,
    Reject,
}

fn validate_topic_slug(value: String) -> Result<String, DomainError> {
    let slug = non_empty("topic.slug", value, 120)?;
    if !slug.bytes().all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        || slug.starts_with('-')
        || slug.ends_with('-')
        || slug.contains("--")
    {
        return Err(DomainError::invalid_field(
            "topic.slug",
            "doit contenir uniquement des minuscules ASCII, chiffres et tirets simples",
        ));
    }
    Ok(slug)
}

/// Plafond du nombre d'alias d'une notion.
const MAX_TOPIC_ALIASES: usize = 32;

/// Que faire quand les alias dépassent le plafond.
#[derive(Clone, Copy)]
enum AliasOverflow {
    /// Saisie directe : refuser, la personne choisit ce qu'elle garde.
    Refuse,
    /// Renommage ou fusion : laisser tomber les alias les plus anciens.
    DropOldest,
}

/// Valide des alias saisis : une ligne, sans caractère de contrôle ni invisible.
fn checked_aliases(values: Vec<String>) -> Result<Vec<String>, DomainError> {
    values.into_iter().map(|value| non_empty("topic.alias", value, 120)).collect()
}

/// Nettoie des termes déjà enregistrés (nom, slug, alias) : caractères invisibles retirés,
/// sauts de ligne et contrôles ramenés à une espace, termes vides écartés. La règle stricte
/// de saisie ne s'applique pas à des données que les versions précédentes acceptaient.
fn cleaned_stored_terms(values: &[String]) -> Vec<String> {
    values
        .iter()
        .filter_map(|value| {
            let cleaned = value
                .chars()
                .filter(|character| !crate::text::is_invisible_format(*character))
                .map(|character| if character.is_control() { ' ' } else { character })
                .collect::<String>();
            let cleaned = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
            let cleaned = cleaned.chars().take(120).collect::<String>().trim().to_owned();
            (!cleaned.is_empty()).then_some(cleaned)
        })
        .collect()
}

/// Écarte le nom canonique et les doublons logiques, puis applique le plafond ; rend
/// les alias gardés et ceux que le plafond a fait tomber (toujours vide en saisie directe).
fn bounded_aliases(
    values: Vec<String>,
    canonical_name: &str,
    overflow: AliasOverflow,
) -> Result<(Vec<String>, Vec<String>), DomainError> {
    let mut aliases: Vec<String> = Vec::with_capacity(values.len().min(MAX_TOPIC_ALIASES));
    let mut dropped = Vec::new();
    for alias in values {
        if nemo_search::same_term(&alias, canonical_name)
            || aliases.iter().any(|existing| nemo_search::same_term(existing, &alias))
        {
            continue;
        }
        aliases.push(alias);
    }
    if aliases.len() > MAX_TOPIC_ALIASES {
        match overflow {
            AliasOverflow::Refuse => {
                return Err(DomainError::invalid_field(
                    "topic.aliases",
                    "32 alias maximum ; retire-en avec `nemo topics alias remove <notion> <alias>`",
                ));
            }
            AliasOverflow::DropOldest => {
                dropped = aliases.drain(..aliases.len() - MAX_TOPIC_ALIASES).collect();
            }
        }
    }
    Ok((aliases, dropped))
}
