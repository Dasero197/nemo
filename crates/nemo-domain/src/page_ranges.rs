//! Plages de pages d'un document paginé retenues pour une séance.
//!
//! Le fichier reste entier dans le vault (empreinte, déduplication et numéros de
//! page d'origine inchangés) : une plage ne fait que restreindre les pages qu'une
//! séance consomme. Les pages sont numérotées à partir de 1, bornes incluses.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::DomainError;

/// Nombre maximal de plages distinctes, pour garder la saisie et l'affichage lisibles.
const MAX_RANGES: usize = 64;

/// Plage continue de pages, bornes incluses, numérotées à partir de 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct PageRange {
    pub start: u32,
    pub end: u32,
}

impl PageRange {
    /// Indique si la page appartient à la plage.
    #[must_use]
    pub const fn contains(self, page: u32) -> bool {
        self.start <= page && page <= self.end
    }
}

/// Ensemble non vide, trié et sans chevauchement de plages de pages.
///
/// La forme canonique (`1-5,12,20-30`) sert au stockage, à l'affichage et à
/// l'empreinte des paquets : deux saisies équivalentes donnent la même valeur.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageRanges(Vec<PageRange>);

impl PageRanges {
    /// Construit un ensemble normalisé : tri, fusion des plages qui se touchent.
    /// Une saisie compte au plus 64 plages distinctes.
    pub fn new(ranges: impl IntoIterator<Item = PageRange>) -> Result<Self, DomainError> {
        let merged = normalize(ranges)?;
        if merged.len() > MAX_RANGES {
            return Err(invalid(format!("au plus {MAX_RANGES} plages distinctes sont acceptées")));
        }
        Ok(Self(merged))
    }

    /// Plages normalisées, dans l'ordre des pages.
    #[must_use]
    pub fn ranges(&self) -> &[PageRange] {
        &self.0
    }

    /// Indique si la page appartient à l'une des plages.
    #[must_use]
    pub fn contains(&self, page: u32) -> bool {
        self.0.iter().any(|range| range.contains(page))
    }

    /// Dernière page demandée, pour la confronter au nombre de pages du document.
    #[must_use]
    pub fn last_page(&self) -> u32 {
        self.0.last().map_or(0, |range| range.end)
    }

    /// Union de plusieurs ensembles de plages ; `None` si aucun ensemble n'est donné.
    /// La limite de saisie ne s'applique pas : l'union de séances valides reste valide.
    #[must_use]
    pub fn union<'a>(sets: impl IntoIterator<Item = &'a Self>) -> Option<Self> {
        let ranges = sets.into_iter().flat_map(|set| set.0.iter().copied()).collect::<Vec<_>>();
        normalize(ranges).ok().map(Self)
    }

    /// Ensemble décrit par des paires `[début, fin]` (pages d'une extraction), sans
    /// limite de nombre ; `None` si une paire est invalide ou si la liste est vide.
    #[must_use]
    pub fn from_spans(spans: &[[u32; 2]]) -> Option<Self> {
        normalize(spans.iter().map(|[start, end]| PageRange { start: *start, end: *end }))
            .ok()
            .map(Self)
    }

    /// Indique si toutes les pages de `other` appartiennent à cet ensemble.
    #[must_use]
    pub fn covers(&self, other: &Self) -> bool {
        other.0.iter().all(|wanted| {
            self.0.iter().any(|range| range.start <= wanted.start && wanted.end <= range.end)
        })
    }

    /// Nombre total de pages couvertes.
    #[must_use]
    pub fn page_count(&self) -> u64 {
        self.0.iter().map(|range| u64::from(range.end - range.start) + 1).sum()
    }
}

impl fmt::Display for PageRanges {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (index, range) in self.0.iter().enumerate() {
            if index > 0 {
                formatter.write_str(",")?;
            }
            if range.start == range.end {
                write!(formatter, "{}", range.start)?;
            } else {
                write!(formatter, "{}-{}", range.start, range.end)?;
            }
        }
        Ok(())
    }
}

impl FromStr for PageRanges {
    type Err = DomainError;

    /// Accepte `3`, `1-5`, `1-5,12,20-30` ; espaces tolérés autour des séparateurs.
    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let mut ranges = Vec::new();
        for part in value.split(',') {
            let part = part.trim();
            if part.is_empty() {
                return Err(invalid(format!(
                    "`{value}` contient une plage vide ; forme attendue : 1-5,12,20-30"
                )));
            }
            let (start, end) = match part.split_once('-') {
                Some((start, end)) => (parse_page(start, value)?, parse_page(end, value)?),
                None => {
                    let page = parse_page(part, value)?;
                    (page, page)
                }
            };
            ranges.push(PageRange { start, end });
        }
        Self::new(ranges)
    }
}

impl Serialize for PageRanges {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for PageRanges {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = String::deserialize(deserializer)?;
        value.parse().map_err(serde::de::Error::custom)
    }
}

/// Portion d'un document demandée pour une séance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind", content = "pages")]
pub enum PageSelection {
    /// Tout le document, y compris pour remplacer une restriction existante.
    All,
    /// Uniquement ces pages.
    Ranges(PageRanges),
}

impl PageSelection {
    /// Plages à stocker ; `None` signifie le document entier.
    #[must_use]
    pub fn ranges(&self) -> Option<&PageRanges> {
        match self {
            Self::All => None,
            Self::Ranges(ranges) => Some(ranges),
        }
    }
}

impl PageSelection {
    /// Combine plusieurs sélections saisies (option répétée) : leurs plages
    /// s'additionnent ; `all` (document entier) ne se combine avec aucune plage.
    /// `None` si rien n'est saisi.
    pub fn combine(values: &[Self]) -> Result<Option<Self>, DomainError> {
        match values {
            [] => Ok(None),
            [Self::All] => Ok(Some(Self::All)),
            _ if values.contains(&Self::All) => {
                Err(invalid("`all` désigne tout le document et ne se combine pas avec des plages"))
            }
            _ => PageRanges::new(
                values
                    .iter()
                    .filter_map(Self::ranges)
                    .flat_map(|ranges| ranges.ranges().iter().copied()),
            )
            .map(|ranges| Some(Self::Ranges(ranges))),
        }
    }
}

impl FromStr for PageSelection {
    type Err = DomainError;

    /// `all` (ou `tout`) sélectionne le document entier ; sinon des plages.
    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let trimmed = value.trim();
        if trimmed.eq_ignore_ascii_case("all") || trimmed.eq_ignore_ascii_case("tout") {
            Ok(Self::All)
        } else {
            trimmed.parse().map(Self::Ranges)
        }
    }
}

fn parse_page(raw: &str, whole: &str) -> Result<u32, DomainError> {
    let raw = raw.trim();
    // `u32::from_str` accepterait `+3` : seuls des chiffres forment un numéro de page.
    let only_digits = !raw.is_empty() && raw.bytes().all(|byte| byte.is_ascii_digit());
    if only_digits {
        // Des chiffres seuls ne peuvent échouer que par dépassement : on le dit.
        return raw.parse::<u32>().map_err(|_| {
            invalid(format!("le numéro de page {raw} est trop grand (maximum {})", u32::MAX))
        });
    }
    Err(invalid(format!(
        "`{whole}` n'est pas une liste de pages valide ; forme attendue : 1-5,12,20-30"
    )))
}

/// Trie et fusionne des plages valides (pages numérotées à partir de 1, bornes
/// dans l'ordre) ; refuse un ensemble vide.
fn normalize(ranges: impl IntoIterator<Item = PageRange>) -> Result<Vec<PageRange>, DomainError> {
    let mut ranges = ranges.into_iter().collect::<Vec<_>>();
    if ranges.is_empty() {
        return Err(invalid("au moins une plage de pages est attendue"));
    }
    for range in &ranges {
        if range.start == 0 {
            return Err(invalid("les pages sont numérotées à partir de 1"));
        }
        if range.start > range.end {
            return Err(invalid(format!(
                "plage {}-{} inversée : la première page doit précéder la dernière",
                range.start, range.end
            )));
        }
    }
    ranges.sort_unstable();
    let mut merged: Vec<PageRange> = Vec::with_capacity(ranges.len());
    for range in ranges {
        match merged.last_mut() {
            Some(last) if range.start <= last.end.saturating_add(1) => {
                last.end = last.end.max(range.end);
            }
            _ => merged.push(range),
        }
    }
    Ok(merged)
}

fn invalid(message: impl Into<String>) -> DomainError {
    DomainError::invalid_field("pages", message)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_normalises_ranges() -> Result<(), DomainError> {
        let ranges: PageRanges = " 12 , 1-5,4-8,9, 20-30".parse()?;
        assert_eq!(ranges.to_string(), "1-9,12,20-30");
        assert!(ranges.contains(1) && ranges.contains(9) && ranges.contains(25));
        assert!(!ranges.contains(10) && !ranges.contains(31));
        assert_eq!(ranges.last_page(), 30);
        assert_eq!(ranges.page_count(), 9 + 1 + 11);
        Ok(())
    }

    #[test]
    fn union_and_coverage() -> Result<(), DomainError> {
        let first: PageRanges = "1-3,10".parse()?;
        let second: PageRanges = "4-5,20-22".parse()?;
        let union = PageRanges::union([&first, &second]).ok_or("union vide").map_err(invalid)?;
        assert_eq!(union.to_string(), "1-5,10,20-22");
        assert!(union.covers(&first) && union.covers(&second));
        assert!(!first.covers(&union));
        assert!(union.covers(&"2-4".parse()?));
        assert!(!union.covers(&"5-6".parse()?));
        assert!(PageRanges::union(std::iter::empty()).is_none());
        Ok(())
    }

    #[test]
    fn a_page_number_beyond_the_limit_is_reported_as_too_large() {
        for value in ["99999999999", "1-99999999999", "99999999999-3"] {
            let message = value.parse::<PageRanges>().err().map(|error| error.to_string());
            let message = message.unwrap_or_default();
            assert!(message.contains("trop grand (maximum 4294967295)"), "{value}: {message}");
        }
        let message = "a-3".parse::<PageRanges>().err().map(|error| error.to_string());
        assert!(message.unwrap_or_default().contains("n'est pas une liste de pages valide"));
    }

    #[test]
    fn rejects_invalid_ranges() {
        for value in ["", "0", "0-3", "5-2", "1,,3", "a-3", "1-", "-4", "1-3-5", "+3", "1-+5"] {
            assert!(value.parse::<PageRanges>().is_err(), "{value}");
        }
    }

    #[test]
    fn selection_accepts_all() -> Result<(), DomainError> {
        assert_eq!("all".parse::<PageSelection>()?, PageSelection::All);
        assert_eq!("TOUT".parse::<PageSelection>()?, PageSelection::All);
        let selection: PageSelection = "3-4".parse()?;
        assert_eq!(selection.ranges().map(ToString::to_string).as_deref(), Some("3-4"));
        Ok(())
    }

    #[test]
    fn serialises_as_canonical_string() -> Result<(), serde_json::Error> {
        let ranges: PageRanges = serde_json::from_str("\"7,1-3\"")?;
        assert_eq!(serde_json::to_string(&ranges)?, "\"1-3,7\"");
        Ok(())
    }

    #[test]
    fn union_of_valid_sessions_is_not_capped() -> Result<(), DomainError> {
        // 40 + 40 plages distinctes : chaque saisie respecte la limite, l'union la dépasse.
        let odd = (0..40).map(|index| format!("{}", index * 4 + 1)).collect::<Vec<_>>().join(",");
        let even = (0..40).map(|index| format!("{}", index * 4 + 3)).collect::<Vec<_>>().join(",");
        let (odd, even): (PageRanges, PageRanges) = (odd.parse()?, even.parse()?);
        let union = PageRanges::union([&odd, &even]).ok_or_else(|| invalid("union vide"))?;
        assert_eq!(union.ranges().len(), 80);
        assert!(union.covers(&odd) && union.covers(&even));
        Ok(())
    }

    #[test]
    fn repeated_selections_combine_but_all_stands_alone() -> Result<(), DomainError> {
        let pages = ["3".parse()?, "7-9".parse()?, "1".parse()?];
        let combined = PageSelection::combine(&pages)?.and_then(|value| value.ranges().cloned());
        assert_eq!(combined.map(|ranges| ranges.to_string()).as_deref(), Some("1,3,7-9"));
        assert_eq!(PageSelection::combine(&[PageSelection::All])?, Some(PageSelection::All));
        assert!(PageSelection::combine(&[PageSelection::All, "2".parse()?]).is_err());
        assert_eq!(PageSelection::combine(&[])?, None);
        Ok(())
    }
}
