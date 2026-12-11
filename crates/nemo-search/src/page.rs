//! Mélange équitable de plusieurs listes classées et pagination.

use serde::Serialize;

use crate::SearchError;

/// Page de résultats et position dans l'ensemble.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Page<T> {
    /// Éléments de la page.
    pub items: Vec<T>,
    /// Numéro de la page, à partir de 1.
    pub page: usize,
    /// Taille de page demandée.
    pub per_page: usize,
    /// Nombre total d'éléments, toutes pages confondues.
    pub total: usize,
    /// Nombre total de pages (0 s'il n'y a aucun résultat).
    pub total_pages: usize,
    /// Rang global (à partir de 1) du premier élément de la page.
    pub first_rank: usize,
}

/// Mélange plusieurs listes classées en prenant tour à tour le meilleur élément restant
/// de chacune, pour qu'une page contienne un peu de chaque groupe.
#[must_use]
pub fn interleave<T>(groups: Vec<Vec<T>>) -> Vec<T> {
    let total = groups.iter().map(Vec::len).sum();
    let mut iterators: Vec<_> = groups.into_iter().map(Vec::into_iter).collect();
    let mut merged = Vec::with_capacity(total);
    while merged.len() < total {
        for iterator in &mut iterators {
            if let Some(item) = iterator.next() {
                merged.push(item);
            }
        }
    }
    merged
}

/// Découpe une liste en pages de `per_page` éléments et renvoie la page `page`.
///
/// # Errors
///
/// Renvoie [`SearchError::InvalidPage`] si `page` ou `per_page` vaut 0, ou si la page
/// demandée dépasse la dernière page alors qu'il existe des résultats.
pub fn paginate<T>(items: Vec<T>, page: usize, per_page: usize) -> Result<Page<T>, SearchError> {
    if page == 0 {
        return Err(SearchError::InvalidPage("le numéro de page commence à 1".to_owned()));
    }
    if per_page == 0 {
        return Err(SearchError::InvalidPage("la limite par page doit être au moins 1".to_owned()));
    }
    let total = items.len();
    let total_pages = total.div_ceil(per_page);
    if total > 0 && page > total_pages {
        return Err(SearchError::InvalidPage(format!(
            "la page {page} n'existe pas : {total} résultat(s) sur {total_pages} page(s)"
        )));
    }
    let start = (page - 1).saturating_mul(per_page).min(total);
    let items: Vec<T> = items.into_iter().skip(start).take(per_page).collect();
    Ok(Page { items, page, per_page, total, total_pages, first_rank: start + 1 })
}
