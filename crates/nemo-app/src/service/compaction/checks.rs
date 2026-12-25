//! Contrôles de fidélité d'une compaction IA (nombres, termes clés, ratio, mots nouveaux).

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use super::*;

/// Mesures des contrôles automatiques d'une compaction IA.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CompactionChecks {
    /// Caractères de sortie / caractères d'entrée.
    pub ratio: f64,
    /// Part des termes clés de la source retrouvés dans la sortie.
    pub term_coverage: f64,
    /// Part des mots de la sortie absents de la source.
    pub novel_word_ratio: f64,
}

/// Unités trop courtes pour des contrôles statistiques fiables.
const MIN_CHARS_FOR_STATISTICAL_CHECKS: usize = 80;

fn numbers(text: &str) -> HashSet<String> {
    text.split(|character: char| {
        !(character.is_ascii_digit() || character == ',' || character == '.')
    })
    .map(|token| token.trim_matches([',', '.']))
    .filter(|token| token.bytes().any(|byte| byte.is_ascii_digit()))
    .map(|token| token.replace(',', "."))
    .collect()
}

fn key_terms(text: &str) -> HashSet<String> {
    let mut terms = nemo_search::tokens(text)
        .into_iter()
        .filter(|token| {
            token.chars().count() >= 7 || token.bytes().any(|byte| byte.is_ascii_digit())
        })
        .collect::<HashSet<_>>();
    // Sigles (deux majuscules ou plus) du texte d'origine.
    for word in text.split(|character: char| !character.is_alphanumeric()) {
        if word.chars().count() >= 2 && word.chars().all(|character| character.is_uppercase()) {
            terms.insert(nemo_search::normalize(word));
        }
    }
    terms
}

fn percent(part: usize, total: usize) -> u64 {
    if total == 0 {
        return 100;
    }
    let part = u64::try_from(part).unwrap_or(u64::MAX);
    let total = u64::try_from(total).unwrap_or(u64::MAX);
    part.saturating_mul(100) / total
}

fn ratio(part: usize, total: usize) -> f64 {
    if total == 0 {
        return 1.0;
    }
    // Arrondi au millième pour des artefacts stables.
    let value = part as f64 / total as f64;
    (value * 1000.0).round() / 1000.0
}

/// Vérifie qu'une compaction IA reste fidèle à sa source ; renvoie les
/// mesures, ou la raison du refus.
pub(super) fn check_compaction(
    mode: CompactionMode,
    source: &str,
    output: &str,
) -> Result<CompactionChecks, String> {
    let output = output.trim();
    if output.is_empty() {
        return Err("texte compacté vide".to_owned());
    }
    let source_numbers = numbers(source);
    let invented = numbers(output)
        .into_iter()
        .filter(|number| !source_numbers.contains(number))
        .collect::<Vec<_>>();
    if !invented.is_empty() {
        return Err(format!("nombre(s) absent(s) de la source : {}", invented.join(", ")));
    }
    let source_chars = source.chars().count();
    let output_chars = output.chars().count();
    let source_terms = key_terms(source);
    let output_tokens = nemo_search::tokens(output).into_iter().collect::<HashSet<_>>();
    let covered = source_terms.iter().filter(|term| output_tokens.contains(*term)).count();
    let source_tokens = nemo_search::tokens(source).into_iter().collect::<HashSet<_>>();
    let long_output_words = nemo_search::tokens(output)
        .into_iter()
        .filter(|token| token.chars().count() >= 5)
        .collect::<Vec<_>>();
    let novel = long_output_words.iter().filter(|token| !source_tokens.contains(*token)).count();
    let checks = CompactionChecks {
        ratio: ratio(output_chars, source_chars),
        term_coverage: ratio(covered, source_terms.len()),
        novel_word_ratio: ratio(novel, long_output_words.len()),
    };
    if source_chars < MIN_CHARS_FOR_STATISTICAL_CHECKS {
        // Extrait court : pas de plancher statistique, mais la sortie ne peut
        // ni dépasser la source ni introduire des mots qu'elle ne contient pas.
        if output_chars > source_chars {
            return Err(format!(
                "extrait court : la sortie ({}) dépasse la source ({source_chars})",
                nemo_core::count_noun(output_chars as u64, "caractère", "caractères")
            ));
        }
        if novel > 0 {
            return Err(
                "extrait court : la sortie contient des mots absents de la source".to_owned()
            );
        }
        return Ok(checks);
    }
    let (minimum_ratio, maximum_ratio) = mode.ratio_bounds_percent();
    let ratio_percent = percent(output_chars, source_chars);
    if ratio_percent < minimum_ratio || ratio_percent > maximum_ratio {
        return Err(format!(
            "taille {ratio_percent} % de la source, hors des bornes {minimum_ratio}–{maximum_ratio} % du mode {}",
            mode.as_str()
        ));
    }
    let coverage = percent(covered, source_terms.len());
    if coverage < mode.minimum_term_coverage_percent() {
        return Err(format!(
            "seulement {coverage} % des termes clés de la source conservés (minimum {} %)",
            mode.minimum_term_coverage_percent()
        ));
    }
    let novel_percent = percent(novel, long_output_words.len());
    if novel_percent > mode.maximum_novel_word_percent() {
        return Err(format!(
            "{novel_percent} % de mots absents de la source (maximum {} %)",
            mode.maximum_novel_word_percent()
        ));
    }
    Ok(checks)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checks_refuse_invented_numbers_and_unfaithful_outputs() {
        let source = "La vitesse de la lumière vaut 299792 kilomètres par seconde dans le vide absolu, selon les mesures expérimentales modernes.";
        let invented =
            check_compaction(CompactionMode::Condensation, source, "La lumière va à 300000 km/s.");
        assert!(invented.is_err_and(|reason| reason.contains("300000")));
        let too_short =
            check_compaction(CompactionMode::Nettoyage, source, "La lumière vaut 299792.");
        assert!(too_short.is_err_and(|reason| reason.contains("hors des bornes")));
        let faithful = check_compaction(
            CompactionMode::Condensation,
            source,
            "Vitesse de la lumière dans le vide : 299792 kilomètres par seconde (mesures expérimentales modernes).",
        );
        assert!(faithful.is_ok(), "{faithful:?}");
        let rewritten = check_compaction(
            CompactionMode::Condensation,
            source,
            "Célérité photonique cosmologique : grandeur fondamentale déterminée électromagnétiquement par 299792 unités.",
        );
        assert!(rewritten.is_err());
    }

    #[test]
    fn a_faithful_output_is_accepted_when_the_source_keeps_its_ligatures() {
        let plain = "La définition de l'efficacité d'un workflow dépend du bureau : chaque office                      décrit son flux de travail officiel avec des termes différents et précis.";
        let ligatured = "La déﬁnition de l'efﬁcacité d'un workﬂow dépend du bureau : chaque ofﬁce                          décrit son ﬂux de travail ofﬁciel avec des termes différents et précis.";
        assert_ne!(plain, ligatured);
        for source in [plain, ligatured] {
            let checks = check_compaction(CompactionMode::Nettoyage, source, plain);
            assert!(checks.is_ok(), "{checks:?}");
        }
        let checks = check_compaction(CompactionMode::Nettoyage, plain, ligatured);
        assert!(checks.is_ok(), "{checks:?}");
    }
}
