use std::collections::{BTreeSet, HashSet};

use serde::{Deserialize, Serialize};

use crate::{
    ALL_CATEGORIES, DetailLevel, ElementCatalog, ElementCategory, ExportError,
    MAX_FILTER_CATEGORIES, PdfProfile,
};

/// Options de sélection indépendantes du moteur de rendu.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SelectionOptions {
    pub profile: PdfProfile,
    pub include: Option<Vec<ElementCategory>>,
    pub exclude: Option<Vec<ElementCategory>>,
    pub detail_level: DetailLevel,
}

impl Default for SelectionOptions {
    fn default() -> Self {
        Self {
            profile: PdfProfile::default_profile(),
            include: None,
            exclude: None,
            detail_level: match nemo_config::defaults().cli.pdf_detail_level.as_str() {
                "standard" => DetailLevel::Standard,
                "detailed" => DetailLevel::Detailed,
                "compact" => DetailLevel::Compact,
                // Valeur déjà refusée par la validation des defaults : repli sans panique.
                _ => DetailLevel::Standard,
            },
        }
    }
}

impl SelectionOptions {
    /// Construit les options depuis les chaînes CLI séparées par des virgules.
    pub fn parse(
        profile: PdfProfile,
        include: Option<&str>,
        exclude: Option<&str>,
        detail_level: DetailLevel,
    ) -> Result<Self, ExportError> {
        if include.is_some() && exclude.is_some() {
            return Err(ExportError::MutuallyExclusiveFilters);
        }
        Ok(Self {
            profile,
            include: include.map(parse_category_list).transpose()?,
            exclude: exclude.map(parse_category_list).transpose()?,
            detail_level,
        })
    }

    /// Résout le profil et les filtres contre le catalogue réellement disponible.
    pub fn resolve(&self, catalog: &ElementCatalog) -> Result<Vec<ElementCategory>, ExportError> {
        if self.include.is_some() && self.exclude.is_some() {
            return Err(ExportError::MutuallyExclusiveFilters);
        }
        validate_category_vector(self.include.as_deref())?;
        validate_category_vector(self.exclude.as_deref())?;
        // Demander une catégorie absente est une erreur ; en exclure une qui
        // n'est pas là donne le résultat voulu, donc n'est pas refusé.
        if let Some(categories) = &self.include {
            for category in categories {
                if !catalog.contains(*category) {
                    return Err(ExportError::CategoryUnavailable(category.as_str().to_owned()));
                }
            }
        }

        let mut selected = if let Some(included) = &self.include {
            included.iter().copied().collect::<BTreeSet<_>>()
        } else {
            self.profile
                .categories()
                .into_iter()
                .filter(|category| catalog.contains(*category))
                .collect()
        };

        if let Some(excluded) = &self.exclude {
            for category in excluded {
                selected.remove(category);
            }
        }
        if selected.is_empty() {
            return Err(ExportError::EmptySelection);
        }
        Ok(ALL_CATEGORIES.iter().copied().filter(|category| selected.contains(category)).collect())
    }
}

fn validate_category_vector(categories: Option<&[ElementCategory]>) -> Result<(), ExportError> {
    let Some(categories) = categories else {
        return Ok(());
    };
    if categories.is_empty() {
        return Err(ExportError::EmptyCategoryList);
    }
    if categories.len() > MAX_FILTER_CATEGORIES {
        return Err(ExportError::TooManyCategories);
    }
    let mut seen = HashSet::with_capacity(categories.len());
    for category in categories {
        if !seen.insert(*category) {
            return Err(ExportError::DuplicateCategory(category.as_str().to_owned()));
        }
    }
    Ok(())
}

fn parse_category_list(value: &str) -> Result<Vec<ElementCategory>, ExportError> {
    if value.split(',').nth(MAX_FILTER_CATEGORIES).is_some() {
        return Err(ExportError::TooManyCategories);
    }
    let mut categories = Vec::new();
    let mut seen = HashSet::new();
    for (index, part) in value.split(',').enumerate() {
        if index >= MAX_FILTER_CATEGORIES {
            return Err(ExportError::TooManyCategories);
        }
        let normalized = part.trim();
        if normalized.is_empty() {
            // Une chaîne entièrement vide est une liste vide ; sinon, une virgule de trop.
            return Err(if value.trim().is_empty() {
                ExportError::EmptyCategoryList
            } else {
                ExportError::MalformedCategoryList
            });
        }
        let category = ElementCategory::parse(normalized)
            .ok_or_else(|| ExportError::UnknownCategory(normalized.to_owned()))?;
        if !seen.insert(category) {
            return Err(ExportError::DuplicateCategory(category.as_str().to_owned()));
        }
        categories.push(category);
    }
    if categories.is_empty() {
        return Err(ExportError::EmptyCategoryList);
    }
    Ok(categories)
}
