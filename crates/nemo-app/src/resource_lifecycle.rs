use std::collections::HashSet;

use serde::Serialize;

/// Comparaison déterministe de formulations pédagogiques.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ResourceSimilarity {
    pub left_id: String,
    pub right_id: String,
    /// Début lisible du texte de gauche (énoncé ou nom), pour reconnaître la ressource.
    pub left_label: String,
    /// Début lisible du texte de droite.
    pub right_label: String,
    pub exact_duplicate: bool,
    pub similarity_percent: u8,
}

/// Compare deux textes sans modifier ni supprimer les ressources.
#[must_use]
pub fn compare_resource_text(
    left_id: &str,
    left: &str,
    right_id: &str,
    right: &str,
) -> ResourceSimilarity {
    let left_normalized = normalize(left);
    let right_normalized = normalize(right);
    let exact_duplicate = left_normalized == right_normalized && !left_normalized.is_empty();
    let similarity_percent = jaccard_percent(&left_normalized, &right_normalized);
    ResourceSimilarity {
        left_id: left_id.to_owned(),
        right_id: right_id.to_owned(),
        left_label: label_of(left),
        right_label: label_of(right),
        exact_duplicate,
        similarity_percent,
    }
}

/// Extrait d'au plus 80 caractères, sur une seule ligne, avec « … » s'il est coupé.
fn label_of(text: &str) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= 80 {
        return flat;
    }
    let mut cut = flat.chars().take(79).collect::<String>();
    cut.push('…');
    cut
}

/// Repli d'un énoncé avant comparaison : le repli commun de Nemo ([`nemo_search::normalize`] :
/// ligatures, lettres pleine chasse, accents, casse, caractères invisibles) est appliqué
/// aux lettres, aux chiffres et aux marques, jamais aux signes. Un signe garde ainsi son
/// sens (« ≠ » ne devient pas « = », « x² » reste distinct de « x2 »), sauf sa forme pleine
/// chasse, ramenée à sa forme ordinaire.
pub(crate) fn fold_statement(text: &str) -> String {
    let mut folded = String::with_capacity(text.len());
    let mut run = String::new();
    for character in text.chars() {
        let foldable = character.is_alphabetic()
            || nemo_search::is_without_glyph(character)
            || ('\u{0300}'..='\u{036f}').contains(&character)
            || ('\u{ff01}'..='\u{ff5e}').contains(&character)
            || (character.is_numeric()
                && !matches!(character, '\u{b2}' | '\u{b3}' | '\u{b9}' | '\u{2070}'..='\u{209f}'));
        if foldable {
            run.push(character);
        } else {
            folded.push_str(&nemo_search::normalize(&std::mem::take(&mut run)));
            folded.extend(character.to_lowercase());
        }
    }
    folded.push_str(&nemo_search::normalize(&run));
    folded
}

/// Découpe un texte en jetons comparables : les lettres et chiffres sont conservés, la
/// ponctuation ordinaire sépare les mots, mais les symboles qui portent un sens (opérateurs,
/// exposants, `#`, `%`...) restent des jetons à part et la virgule décimale vaut le point.
/// Ainsi « 3,5 + 2 » et « 35 - 2 » ou « x^2 » et « x2 » restent distincts.
fn normalize(text: &str) -> String {
    let characters = fold_statement(text.trim()).chars().collect::<Vec<_>>();
    let mut output = String::new();
    for (index, &character) in characters.iter().enumerate() {
        if character.is_alphanumeric() {
            output.extend(character.to_lowercase());
        } else if matches!(character, ',' | '.')
            && index > 0
            && characters[index - 1].is_ascii_digit()
            && characters.get(index + 1).is_some_and(char::is_ascii_digit)
        {
            output.push('.');
        } else if matches!(
            character,
            '+' | '-'
                | '−'
                | '*'
                | '×'
                | '÷'
                | '/'
                | '^'
                | '='
                | '<'
                | '>'
                | '≤'
                | '≥'
                | '≠'
                | '%'
                | '#'
                | '√'
                | '∑'
                | '∫'
                | 'π'
                | '±'
        ) {
            output.push(' ');
            output.push(character);
            output.push(' ');
        } else {
            output.push(' ');
        }
    }
    output.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn jaccard_percent(left: &str, right: &str) -> u8 {
    if left.is_empty() || right.is_empty() {
        return 0;
    }
    let left_tokens = left.split_whitespace().map(str::to_owned).collect::<HashSet<_>>();
    let right_tokens = right.split_whitespace().map(str::to_owned).collect::<HashSet<_>>();
    if left_tokens.is_empty() || right_tokens.is_empty() {
        return 0;
    }
    let intersection = left_tokens.intersection(&right_tokens).count();
    let union = left_tokens.union(&right_tokens).count();
    ((intersection * 100).checked_div(union).unwrap_or(0)).min(100) as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_duplicate_uses_normalized_text_and_preserves_both_ids() {
        let result = compare_resource_text(
            "q1",
            "  Quel est le coefficient ? ",
            "q2",
            "quel est le coefficient?",
        );
        assert!(result.exact_duplicate);
        assert_eq!(result.left_id, "q1");
        assert_eq!(result.right_id, "q2");
    }

    #[test]
    fn math_symbols_and_decimal_commas_keep_formulations_distinct() {
        for (left, right) in [
            ("Calcule 3,5 + 2 ?", "Calcule 35 - 2 ?"),
            ("Que vaut x^2 ?", "Que vaut x2 ?"),
            ("Le langage C++", "Le langage C"),
        ] {
            let result = compare_resource_text("a", left, "b", right);
            assert!(!result.exact_duplicate, "{left} / {right}");
        }
        let same = compare_resource_text("a", "Calcule 3,5 + 2 ?", "b", "calcule 3.5+2");
        assert!(same.exact_duplicate);
    }

    #[test]
    fn one_formulation_written_with_ligatures_soft_hyphens_or_fullwidth_letters_is_a_duplicate() {
        let plain = "Quelle est la définition formelle d'une application linéaire ?";
        for variant in [
            "Quelle est la déﬁnition formelle d'une application linéaire ?",
            "Quelle est la défi\u{ad}nition formelle d'une application linéaire ?",
            "Quelle est la défi\u{200b}nition formelle d'une application linéaire ?",
            "Ｑuelle est la définition formelle d'une application linéaire ？",
            "Quelle est la definition formelle d'une application lineaire ?",
        ] {
            let result = compare_resource_text("a", plain, "b", variant);
            assert!(result.exact_duplicate, "{variant}");
            assert_eq!(result.similarity_percent, 100, "{variant}");
        }
    }

    #[test]
    fn signs_keep_their_meaning_through_the_fold() {
        for (left, right) in [("x ≠ 0", "x = 0"), ("Calcule x²", "Calcule x2"), ("a ≤ b", "a < b")]
        {
            assert!(!compare_resource_text("a", left, "b", right).exact_duplicate, "{left}");
        }
    }

    #[test]
    fn labels_are_short_single_line_excerpts() {
        let long = format!("Premier\n  mot {}", "x".repeat(200));
        let result = compare_resource_text("a", &long, "b", "Court");
        assert_eq!(result.right_label, "Court");
        assert!(result.left_label.starts_with("Premier mot x"));
        assert_eq!(result.left_label.chars().count(), 80);
        assert!(result.left_label.ends_with('…'));
    }

    #[test]
    fn distinct_formulations_remain_distinct_with_similarity() {
        let result = compare_resource_text(
            "q1",
            "Calcule la dérivée de x au carré",
            "q2",
            "Quelle dérivée obtient-on pour x multiplié par lui-même",
        );
        assert!(!result.exact_duplicate);
        assert!(result.similarity_percent < 100);
    }
}
