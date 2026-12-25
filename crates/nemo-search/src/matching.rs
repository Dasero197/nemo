//! Correspondance d'une requête avec des candidats pondérés, puis classement.

use serde::Serialize;

use crate::SearchError;
use crate::normalize::tokens;

/// Nombre maximal de termes significatifs dans une requête.
const MAX_TERMS: usize = 16;
/// Nombre maximal de caractères d'un terme.
const MAX_TERM_CHARS: usize = 64;

/// Mots vides ignorés quand la requête contient aussi des termes significatifs.
const STOPWORDS: &[&str] = &[
    "a", "au", "aux", "d", "de", "des", "du", "en", "et", "l", "la", "le", "les", "pour", "sur",
    "un", "une",
];

/// Requête analysée : termes normalisés, sans accents ni mots vides.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchQuery {
    terms: Vec<String>,
}

impl SearchQuery {
    /// Analyse une requête libre.
    ///
    /// # Errors
    ///
    /// Renvoie [`SearchError::EmptyQuery`] si la requête ne contient aucun mot, et
    /// [`SearchError::TooManyTerms`] au-delà de seize termes distincts, et
    /// [`SearchError::TermTooLong`] si un terme dépasse 64 caractères.
    pub fn parse(raw: &str) -> Result<Self, SearchError> {
        let all = tokens(raw);
        if all.is_empty() {
            return Err(SearchError::EmptyQuery);
        }
        let significant: Vec<String> =
            all.iter().filter(|term| !STOPWORDS.contains(&term.as_str())).cloned().collect();
        let mut terms = if significant.is_empty() { all } else { significant };
        // Un terme répété ne change pas la recherche : seuls les termes distincts comptent,
        // même s'ils ne se suivent pas.
        let mut seen = std::collections::HashSet::new();
        terms.retain(|term| seen.insert(term.clone()));
        if terms.iter().any(|term| term.chars().count() > MAX_TERM_CHARS) {
            return Err(SearchError::TermTooLong { max: MAX_TERM_CHARS });
        }
        if terms.len() > MAX_TERMS {
            return Err(SearchError::TooManyTerms { max: MAX_TERMS });
        }
        Ok(Self { terms })
    }

    /// Termes retenus, dans l'ordre de la requête.
    #[must_use]
    pub fn terms(&self) -> &[String] {
        &self.terms
    }
}

/// Importance d'un champ dans le score.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FieldWeight {
    /// Nom, titre ou slug de l'élément lui-même.
    Primary,
    /// Attribut de l'élément : date, extension, type.
    Secondary,
    /// Élément parent : année, cours ou séance de rattachement.
    Context,
}

impl FieldWeight {
    const fn factor(self) -> u32 {
        match self {
            Self::Primary => 5,
            Self::Secondary => 3,
            Self::Context => 2,
        }
    }
}

/// Champ textuel d'un candidat.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Field {
    text: String,
    weight: FieldWeight,
}

impl Field {
    /// Champ de poids quelconque.
    #[must_use]
    pub fn new(text: impl Into<String>, weight: FieldWeight) -> Self {
        Self { text: text.into(), weight }
    }

    /// Nom, titre ou slug de l'élément.
    #[must_use]
    pub fn primary(text: impl Into<String>) -> Self {
        Self::new(text, FieldWeight::Primary)
    }

    /// Attribut de l'élément.
    #[must_use]
    pub fn secondary(text: impl Into<String>) -> Self {
        Self::new(text, FieldWeight::Secondary)
    }

    /// Parent de l'élément.
    #[must_use]
    pub fn context(text: impl Into<String>) -> Self {
        Self::new(text, FieldWeight::Context)
    }
}

/// Proximité d'un candidat avec ce que l'utilisateur fait en ce moment.
///
/// L'ordre de déclaration est l'ordre de présentation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Proximity {
    /// Dans le contexte de travail actif.
    Context,
    /// Lié à une sélection récente.
    Recent,
    /// Sans lien connu avec l'activité courante.
    Other,
}

/// Élément candidat fourni par l'appelant.
#[derive(Debug, Clone)]
pub struct Candidate<T> {
    /// Charge utile renvoyée telle quelle si le candidat correspond.
    pub payload: T,
    /// Champs interrogés.
    pub fields: Vec<Field>,
    /// Proximité avec le contexte de travail.
    pub proximity: Proximity,
    /// Récence (horodatage, plus grand = plus récent) pour départager les égalités.
    pub recency: i64,
}

/// Candidat retenu, avec son score.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ranked<T> {
    /// Charge utile du candidat.
    pub payload: T,
    /// Proximité avec le contexte de travail.
    pub proximity: Proximity,
    /// Score de correspondance ; plus grand = plus pertinent.
    pub score: u32,
}

/// Garde les candidats dont chaque terme correspond à au moins un champ, puis les classe.
///
/// Ordre : proximité (contexte, récent, autre), puis score décroissant, puis récence
/// décroissante. À égalité complète, l'ordre fourni par l'appelant est conservé.
#[must_use]
pub fn rank<T>(query: &SearchQuery, candidates: Vec<Candidate<T>>) -> Vec<Ranked<T>> {
    let mut matched: Vec<(Ranked<T>, i64)> = candidates
        .into_iter()
        .filter_map(|candidate| {
            let fields: Vec<(Vec<String>, u32)> = candidate
                .fields
                .iter()
                .map(|field| (tokens(&field.text), field.weight.factor()))
                .collect();
            let mut score = 0_u32;
            for term in query.terms() {
                let best = fields
                    .iter()
                    .map(|(field_tokens, factor)| term_score(term, field_tokens) * factor)
                    .max()
                    .unwrap_or(0);
                if best == 0 {
                    return None;
                }
                score = score.saturating_add(best);
            }
            Some((
                Ranked { payload: candidate.payload, proximity: candidate.proximity, score },
                candidate.recency,
            ))
        })
        .collect();
    matched.sort_by(|(left, left_recency), (right, right_recency)| {
        left.proximity
            .cmp(&right.proximity)
            .then_with(|| right.score.cmp(&left.score))
            .then_with(|| right_recency.cmp(left_recency))
    });
    matched.into_iter().map(|(ranked, _)| ranked).collect()
}

/// Meilleure correspondance d'un terme avec les mots d'un champ (0 = aucune).
fn term_score(term: &str, field_tokens: &[String]) -> u32 {
    field_tokens.iter().map(|token| token_score(term, token)).max().unwrap_or(0)
}

fn token_score(term: &str, token: &str) -> u32 {
    let term_length = term.chars().count();
    if token == term {
        return 10;
    }
    if term_length >= 2 && token.starts_with(term) {
        return 6;
    }
    if is_year_suffix(term, token) {
        return 6;
    }
    if term_length >= 5 {
        let tolerance = if term_length >= 8 { 2 } else { 1 };
        if typo_distance(term, token, tolerance) <= tolerance {
            return 4;
        }
    }
    if term_length >= 3 && token.contains(term) {
        return 3;
    }
    0
}

/// « 27 » désigne « 2027 ».
fn is_year_suffix(term: &str, token: &str) -> bool {
    term.len() == 2
        && token.len() == 4
        && term.bytes().all(|byte| byte.is_ascii_digit())
        && token.bytes().all(|byte| byte.is_ascii_digit())
        && token.ends_with(term)
}

/// Distance d'édition avec transpositions adjacentes, arrêtée au-delà de `limit`.
fn typo_distance(left: &str, right: &str, limit: usize) -> usize {
    let left: Vec<char> = left.chars().collect();
    let right: Vec<char> = right.chars().collect();
    if left.len().abs_diff(right.len()) > limit {
        return limit + 1;
    }
    let width = right.len() + 1;
    let mut previous_previous: Vec<usize> = vec![0; width];
    let mut previous: Vec<usize> = (0..width).collect();
    let mut current: Vec<usize> = vec![0; width];
    for (row, left_char) in left.iter().enumerate() {
        current[0] = row + 1;
        let mut row_minimum = current[0];
        for (column, right_char) in right.iter().enumerate() {
            let cost = usize::from(left_char != right_char);
            let mut value =
                (previous[column + 1] + 1).min(current[column] + 1).min(previous[column] + cost);
            if row > 0
                && column > 0
                && left.get(row - 1) == Some(right_char)
                && right.get(column - 1) == Some(left_char)
            {
                value = value.min(previous_previous[column - 1] + 1);
            }
            current[column + 1] = value;
            row_minimum = row_minimum.min(value);
        }
        if row_minimum > limit {
            return limit + 1;
        }
        std::mem::swap(&mut previous_previous, &mut previous);
        std::mem::swap(&mut previous, &mut current);
    }
    previous[right.len()]
}

#[cfg(test)]
pub(crate) fn distance_for_tests(left: &str, right: &str, limit: usize) -> usize {
    typo_distance(left, right, limit)
}
