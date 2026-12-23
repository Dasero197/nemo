//! Correspondance d'une référence saisie avec un identifiant UUID : la forme commune à tous
//! les résolveurs (cours, séances, sauvegardes, plans d'import…).

/// Vrai si `query` désigne `full_id` : UUID complet, préfixe de l'UUID (tirets facultatifs)
/// ou référence courte affichée (4 premiers et 12 derniers caractères) et ses préfixes.
pub(crate) fn id_matches(full_id: &str, query: &str) -> bool {
    let normalized_id = full_id.to_ascii_lowercase().replace('-', "");
    let normalized_query = query.to_ascii_lowercase().replace('-', "");
    if normalized_query.is_empty()
        || !normalized_query.is_ascii()
        || normalized_query.len() > normalized_id.len()
    {
        return false;
    }

    // Un préfixe de l'UUID est toujours accepté. Les références affichées sont
    // formées des 4 premiers et 12 derniers caractères : leurs préfixes partiels
    // sont acceptés aussi, jusqu'à la référence entière (16 caractères).
    if normalized_id.starts_with(&normalized_query) {
        return true;
    }
    // Un identifiant qui n'est pas un UUID (32 caractères) n'a pas de référence courte.
    normalized_id.len() == 32
        && normalized_query.len() > 4
        && normalized_query.len() <= 16
        && normalized_id.starts_with(&normalized_query[..4])
        && normalized_id[20..].starts_with(&normalized_query[4..])
}

#[cfg(test)]
mod tests {
    use super::id_matches;

    #[test]
    fn a_short_reference_matches_its_uuid_and_nothing_else() {
        let id = "01a1b4db-686b-7070-bbb2-b163fd385b85";
        assert!(id_matches(id, "01a1b163fd385b85"));
        assert!(id_matches(id, "01a1b4db-686b"));
        assert!(!id_matches(id, "01a1b163fd385b86"));
        // Un identifiant qui n'est pas un UUID n'a pas de référence courte et ne fait pas échouer.
        assert!(id_matches("short", "sho"));
        assert!(!id_matches("short", "hor"));
        assert!(!id_matches("ab", "abcdef"));
        assert!(!id_matches("abcdefghijklmnopqrstuvwxyz", "abcdz"));
    }
}
