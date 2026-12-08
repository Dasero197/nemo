use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use crate::service::DigestPreparedPacket;
use nemo_llm::{BudgetEngine, LocalTokenizer, ProviderProfile};

use super::segmentation::{semantic_ranges, split_range_by_token_counter, split_range_by_tokens};

pub const DIGEST_PLAN_SCHEMA_VERSION: u32 = 1;
pub const DIGEST_PLANNER_VERSION: &str = "semantic-map-plan-v1";
pub const DIGEST_TOKEN_ESTIMATOR: &str = "utf8_bytes_div_3_v1";
const MAX_DIGEST_WORK_UNITS: usize = 100_000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DigestPlanConfiguration {
    /// Budget du contenu source d'une unité, chevauchement inclus.
    pub target_content_tokens: u32,
    /// Nombre maximal de tokens estimés repris depuis l'unité précédente.
    pub overlap_tokens: u32,
    /// Identifiant versionné de l'estimateur déterministe utilisé.
    pub token_estimator: String,
}

#[cfg(test)]
impl Default for DigestPlanConfiguration {
    fn default() -> Self {
        Self {
            target_content_tokens: 300,
            overlap_tokens: 40,
            token_estimator: "utf8_ratio_v1:1:3".to_owned(),
        }
    }
}

/// Retourne le ratio tokens/byte d'un estimateur de plan persistant.
/// L'identifiant historique reste lisible pour les anciens checkpoints.
pub(crate) fn token_estimator_ratio(estimator: &str) -> Option<(u32, u32)> {
    if estimator == DIGEST_TOKEN_ESTIMATOR {
        return Some((1, 3));
    }

    let mut parts = estimator.strip_prefix("utf8_ratio_v1:")?.split(':');
    let numerator = parts.next()?.parse::<u32>().ok()?;
    let denominator = parts.next()?.parse::<u32>().ok()?;
    if parts.next().is_some() || numerator == 0 || denominator == 0 {
        return None;
    }
    Some((numerator, denominator))
}

pub(crate) fn valid_token_estimator_id(estimator: &str) -> bool {
    token_estimator_ratio(estimator).is_some()
        || ["tiktoken_v1:", "huggingface_v1:", "sentencepiece_v1:"]
            .iter()
            .any(|prefix| estimator.strip_prefix(prefix).is_some_and(|value| !value.is_empty()))
}

pub(crate) fn estimate_tokens_for_bytes(bytes: usize, estimator: &str) -> Result<u64, String> {
    let (numerator, denominator) = token_estimator_ratio(estimator)
        .ok_or_else(|| format!("estimateur de tokens inconnu : `{estimator}`"))?;
    let scaled = u64::try_from(bytes).unwrap_or(u64::MAX).saturating_mul(u64::from(numerator));
    Ok(scaled.saturating_add(u64::from(denominator) - 1) / u64::from(denominator))
}

#[cfg(test)]
pub(crate) fn estimate_tokens_for_text(text: &str, estimator: &str) -> Result<u64, String> {
    estimate_tokens_for_bytes(text.len(), estimator)
}

/// Réestime les plages d'une unité historique avec le ratio du profil courant.
/// Le plan persisté reste immuable ; seule la prévalidation d'une reprise change.
pub(crate) fn estimate_work_unit_tokens_for_profile(
    packet: &DigestPreparedPacket,
    unit: &DigestWorkUnit,
    profile: &ProviderProfile,
) -> Result<u64, String> {
    let chunks = packet
        .chunks
        .iter()
        .map(|chunk| (chunk.chunk_id.as_str(), chunk))
        .collect::<std::collections::HashMap<_, _>>();
    let mut total = 0_u64;
    let mut tokenizer = LocalTokenizer::new();
    for input in &unit.inputs {
        let chunk = chunks.get(input.chunk_id.as_str()).ok_or_else(|| {
            format!("chunk `{}` absent du paquet lors de la reprise", input.chunk_id)
        })?;
        let start = usize::try_from(input.start_byte)
            .map_err(|_| "offset de début de plage non représentable".to_owned())?;
        let end = usize::try_from(input.end_byte)
            .map_err(|_| "offset de fin de plage non représentable".to_owned())?;
        let content = chunk.content.get(start..end).ok_or_else(|| {
            format!("plage historique invalide pour le chunk `{}`", input.chunk_id)
        })?;
        let count = tokenizer.count_text(profile, content)?;
        total = total
            .checked_add(count.upper_bound)
            .ok_or_else(|| "estimation des plages Map débordée".to_owned())?;
    }
    Ok(total)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DigestGenerationPlan {
    pub schema_version: u32,
    pub artifact_kind: String,
    pub planner_version: String,
    pub plan_id: String,
    pub packet_id: String,
    pub packet_sha256: String,
    pub configuration: DigestPlanConfiguration,
    /// Estimation du texte source sans compter les chevauchements.
    pub estimated_source_tokens: u64,
    /// Estimation du texte effectivement envoyé, chevauchements inclus.
    pub estimated_planned_tokens: u64,
    /// Estimation cumulée du texte réintroduit par les chevauchements.
    pub estimated_overlap_tokens: u64,
    pub work_units: Vec<DigestWorkUnit>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DigestWorkUnit {
    pub work_unit_id: String,
    pub sequence: u32,
    pub estimated_content_tokens: u64,
    pub estimated_new_content_tokens: u64,
    pub estimated_overlap_tokens: u64,
    pub inputs: Vec<DigestWorkUnitInput>,
}

impl DigestWorkUnit {
    /// Retourne les identifiants de chunks uniques dans leur ordre d'apparition.
    ///
    /// Une unité peut référencer plusieurs plages du même chunk source. Le
    /// fragment Map reçoit une seule identité par chunk, tout en conservant
    /// toutes les plages détaillées dans `inputs` pour le rendu du prompt.
    /// Identifiant stable du fragment attendu pour cette unité.
    #[must_use]
    pub fn fragment_id(&self) -> String {
        format!("fragment-{}", self.work_unit_id)
    }

    #[must_use]
    pub fn input_chunk_ids(&self) -> Vec<String> {
        let mut seen = HashSet::with_capacity(self.inputs.len());
        self.inputs
            .iter()
            .filter_map(|input| {
                if seen.insert(input.chunk_id.as_str()) {
                    Some(input.chunk_id.clone())
                } else {
                    None
                }
            })
            .collect()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DigestWorkUnitInput {
    /// Identifiant d'un extrait du paquet préparé immuable.
    pub chunk_id: String,
    /// Bornes UTF-8 en octets, début inclus et fin exclue.
    pub start_byte: u64,
    pub end_byte: u64,
    pub estimated_tokens: u64,
    pub overlap: bool,
    pub boundary_before: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PlannedSpan {
    input: DigestWorkUnitInput,
}

/// Construit un plan déterministe à partir du budget et de l'estimateur du profil actif.
/// Les bornes référencent toujours le texte original ; aucun contenu source
/// n'est dupliqué dans le plan.
#[cfg(test)]
pub fn build_digest_generation_plan(
    packet: &DigestPreparedPacket,
    packet_sha256: &str,
    configuration: DigestPlanConfiguration,
) -> Result<DigestGenerationPlan, String> {
    let estimator = configuration.token_estimator.clone();
    build_digest_generation_plan_with_counter(packet, packet_sha256, configuration, |text| {
        estimate_tokens_for_text(text, &estimator)
    })
}

#[cfg(test)]
pub fn build_digest_generation_plan_for_profile(
    packet: &DigestPreparedPacket,
    packet_sha256: &str,
    configuration: DigestPlanConfiguration,
    profile: &ProviderProfile,
) -> Result<DigestGenerationPlan, String> {
    let mut tokenizer = LocalTokenizer::new();
    build_digest_generation_plan_with_counter(packet, packet_sha256, configuration, |text| {
        tokenizer.count_text(profile, text).map(|count| count.upper_bound)
    })
}

pub fn build_digest_generation_plan_for_safe_requests(
    packet: &DigestPreparedPacket,
    packet_sha256: &str,
    configuration: DigestPlanConfiguration,
    profile: &ProviderProfile,
) -> Result<DigestGenerationPlan, String> {
    build_digest_generation_plan_for_safe_requests_with_instructions(
        packet,
        packet_sha256,
        configuration,
        profile,
        None,
    )
}

pub(crate) fn build_digest_generation_plan_for_safe_requests_with_instructions(
    packet: &DigestPreparedPacket,
    packet_sha256: &str,
    configuration: DigestPlanConfiguration,
    profile: &ProviderProfile,
    user_instructions: Option<&str>,
) -> Result<DigestGenerationPlan, String> {
    let mut low = 1_u32;
    let mut high = configuration.target_content_tokens;
    let mut best = None;
    let mut tokenizer = LocalTokenizer::new();
    let map_output_tokens =
        profile.digest_token_budgets().map_err(|error| error.to_string())?.map_output_tokens;
    while low <= high {
        let target = low + (high - low) / 2;
        let mut candidate_configuration = configuration.clone();
        candidate_configuration.target_content_tokens = target;
        let candidate = build_digest_generation_plan_with_counter(
            packet,
            packet_sha256,
            candidate_configuration,
            |text| tokenizer.count_text(profile, text).map(|count| count.upper_bound),
        )?;
        let mut fits = !candidate.work_units.is_empty();
        if fits {
            for unit in &candidate.work_units {
                let request = super::map::build_digest_map_request_with_output_budget_detail_and_instructions(
                    packet,
                    unit,
                    profile,
                    map_output_tokens,
                    crate::digest::DigestDetailLevel::Detailed,
                    user_instructions,
                )
                .map_err(|error| {
                    format!("construction de la requête Map `{}` : {error}", unit.work_unit_id)
                })?;
                let (safe, _, _) = BudgetEngine::safe_structured_request_with_tokenizer(
                    profile,
                    &request,
                    &mut tokenizer,
                )?;
                if !safe {
                    fits = false;
                    break;
                }
            }
        }
        if fits {
            best = Some(candidate);
            if target == u32::MAX {
                break;
            }
            low = target + 1;
        } else if target == 0 {
            break;
        } else {
            high = target - 1;
        }
    }
    best.ok_or_else(|| {
        "aucune requête Map du paquet ne tient dans les budgets sûrs après comptabilisation du prompt et du schéma complets"
            .to_owned()
    })
}

fn build_digest_generation_plan_with_counter<F>(
    packet: &DigestPreparedPacket,
    packet_sha256: &str,
    configuration: DigestPlanConfiguration,
    mut count_upper_bound: F,
) -> Result<DigestGenerationPlan, String>
where
    F: FnMut(&str) -> Result<u64, String>,
{
    validate_configuration(&configuration)?;
    if packet.packet_id.trim().is_empty()
        || packet_sha256.len() != 64
        || !packet_sha256.chars().all(|character| character.is_ascii_hexdigit())
    {
        return Err("identité du paquet ou empreinte SHA-256 invalide".to_owned());
    }

    let mut seen_chunk_ids = HashSet::with_capacity(packet.chunks.len());
    let mut spans = Vec::new();
    let mut estimated_source_tokens = 0_u64;
    // Une plage atomique doit tenir dans la partie nouvelle de l'unité ;
    // l'overlap sera ajouté ensuite depuis l'unité précédente.
    let atomic_limit =
        configuration.target_content_tokens.saturating_sub(configuration.overlap_tokens);

    for chunk in &packet.chunks {
        if chunk.chunk_id.trim().is_empty()
            || !seen_chunk_ids.insert(chunk.chunk_id.as_str())
            || chunk.content.trim().is_empty()
        {
            return Err("le paquet contient un extrait vide ou un identifiant dupliqué".to_owned());
        }

        for semantic_range in semantic_ranges(&chunk.content) {
            let ranges = if token_estimator_ratio(&configuration.token_estimator).is_some() {
                let (numerator, denominator) =
                    token_estimator_ratio(&configuration.token_estimator)
                        .ok_or_else(|| "estimateur de tokens inconnu".to_owned())?;
                split_range_by_tokens(
                    &chunk.content,
                    semantic_range,
                    atomic_limit,
                    numerator,
                    denominator,
                )
            } else {
                split_range_by_token_counter(
                    &chunk.content,
                    semantic_range,
                    u64::from(atomic_limit),
                    &mut count_upper_bound,
                )?
            };
            for range in ranges {
                let content =
                    chunk.content.get(range.start_byte..range.end_byte).ok_or_else(|| {
                        "une frontière de segmentation coupe un caractère UTF-8".to_owned()
                    })?;
                let estimated_tokens = count_upper_bound(content)?;
                estimated_source_tokens = estimated_source_tokens
                    .checked_add(estimated_tokens)
                    .ok_or_else(|| "le total estimé de tokens déborde".to_owned())?;
                if estimated_tokens == 0 || estimated_tokens > u64::from(atomic_limit) {
                    return Err("un segment dépasse le budget atomique du plan".to_owned());
                }
                spans.push(PlannedSpan {
                    input: DigestWorkUnitInput {
                        chunk_id: chunk.chunk_id.clone(),
                        start_byte: u64::try_from(range.start_byte)
                            .map_err(|_| "offset de segment non représentable".to_owned())?,
                        end_byte: u64::try_from(range.end_byte)
                            .map_err(|_| "offset de segment non représentable".to_owned())?,
                        estimated_tokens,
                        overlap: false,
                        boundary_before: range.boundary_before.as_str().to_owned(),
                    },
                });
            }
        }
    }

    let mut work_units: Vec<DigestWorkUnit> = Vec::new();
    let mut next_span = 0_usize;
    while next_span < spans.len() {
        if work_units.len() >= MAX_DIGEST_WORK_UNITS {
            return Err(format!("le plan dépasse la limite de {MAX_DIGEST_WORK_UNITS} unités"));
        }

        let mut inputs = Vec::new();
        let mut overlap_tokens = 0_u64;
        if let Some(previous) = work_units.last() {
            let mut suffix = Vec::new();
            for previous_input in previous.inputs.iter().rev() {
                if previous_input.overlap {
                    break;
                }
                let next_total = overlap_tokens.saturating_add(previous_input.estimated_tokens);
                if next_total > u64::from(configuration.overlap_tokens) {
                    break;
                }
                let mut overlap_input = previous_input.clone();
                overlap_input.overlap = true;
                suffix.push(overlap_input);
                overlap_tokens = next_total;
            }
            suffix.reverse();
            inputs.extend(suffix);
        }

        let mut new_content_tokens = 0_u64;
        let new_content_budget =
            u64::from(configuration.target_content_tokens).saturating_sub(overlap_tokens);
        while next_span < spans.len() {
            let next_tokens = spans[next_span].input.estimated_tokens;
            let proposed = new_content_tokens.saturating_add(next_tokens);
            if proposed > new_content_budget && new_content_tokens > 0 {
                break;
            }
            if proposed > new_content_budget {
                return Err("un segment ne tient pas dans le budget d'une unité".to_owned());
            }
            inputs.push(spans[next_span].input.clone());
            new_content_tokens = proposed;
            next_span = next_span.saturating_add(1);
        }

        if new_content_tokens == 0 {
            return Err("le planificateur n'a pas pu avancer vers le segment suivant".to_owned());
        }
        let sequence = u32::try_from(work_units.len().saturating_add(1))
            .map_err(|_| "trop d'unités de travail".to_owned())?;
        let total_content_tokens = overlap_tokens.saturating_add(new_content_tokens);
        work_units.push(DigestWorkUnit {
            work_unit_id: format!("map-{sequence:06}"),
            sequence,
            estimated_content_tokens: total_content_tokens,
            estimated_new_content_tokens: new_content_tokens,
            estimated_overlap_tokens: overlap_tokens,
            inputs,
        });
    }

    let estimated_planned_tokens = work_units
        .iter()
        .try_fold(0_u64, |total, unit| total.checked_add(unit.estimated_content_tokens))
        .ok_or_else(|| "le total planifié de tokens déborde".to_owned())?;
    let estimated_overlap_tokens = work_units
        .iter()
        .try_fold(0_u64, |total, unit| total.checked_add(unit.estimated_overlap_tokens))
        .ok_or_else(|| "le total des chevauchements déborde".to_owned())?;

    Ok(DigestGenerationPlan {
        schema_version: DIGEST_PLAN_SCHEMA_VERSION,
        artifact_kind: "digest_generation_plan".to_owned(),
        planner_version: DIGEST_PLANNER_VERSION.to_owned(),
        plan_id: format!("map-plan-{}", packet.packet_id),
        packet_id: packet.packet_id.clone(),
        packet_sha256: packet_sha256.to_ascii_lowercase(),
        configuration,
        estimated_source_tokens,
        estimated_planned_tokens,
        estimated_overlap_tokens,
        work_units,
    })
}

fn validate_configuration(configuration: &DigestPlanConfiguration) -> Result<(), String> {
    if configuration.target_content_tokens == 0
        || configuration.overlap_tokens >= configuration.target_content_tokens
        || !valid_token_estimator_id(&configuration.token_estimator)
    {
        return Err("configuration de segmentation invalide".to_owned());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{
        DigestPlanConfiguration, build_digest_generation_plan,
        build_digest_generation_plan_for_profile,
    };
    use crate::service::{DigestContextChunk, DigestPreparedPacket};
    use nemo_llm::{LocalTokenizer, ProviderKind, ProviderProfile, ProviderTokenizerBackend};

    fn packet(chunks: Vec<DigestContextChunk>) -> DigestPreparedPacket {
        DigestPreparedPacket {
            schema_version: 2,
            packet_id: "packet-test".to_owned(),
            session_id: "session-test".to_owned(),
            session_title: "Séance de test".to_owned(),
            created_at: "2026-11-19T00:00:00Z".to_owned(),
            chunks,
            lexicon_terms: Vec::new(),
            omitted_materials: Vec::new(),
            status: "prepared_for_ai_generation".to_owned(),
        }
    }

    fn chunk(chunk_id: &str, content: &str) -> DigestContextChunk {
        DigestContextChunk {
            chunk_id: chunk_id.to_owned(),
            source_id: "source-1".to_owned(),
            source_kind: "course_material".to_owned(),
            source_title: "Document de test".to_owned(),
            source_media_kind: "text".to_owned(),
            source_format: "text_file".to_owned(),
            source_revision_id: None,
            page_number: None,
            start_ms: None,
            end_ms: None,
            content: content.to_owned(),
        }
    }

    #[test]
    fn plan_is_deterministic_and_keeps_original_packet_references() {
        let packet = packet(vec![chunk(
            "source-1:text:c1",
            "Première définition. Deuxième définition.\n\nTroisième paragraphe.",
        )]);
        let Ok(first) = build_digest_generation_plan(
            &packet,
            &"a".repeat(64),
            DigestPlanConfiguration::default(),
        ) else {
            panic!("le plan doit être construit");
        };
        let Ok(second) = build_digest_generation_plan(
            &packet,
            &"a".repeat(64),
            DigestPlanConfiguration::default(),
        ) else {
            panic!("le même plan doit être reconstruit");
        };

        assert_eq!(first, second);
        assert_eq!(first.work_units.len(), 1);
        assert!(
            first.work_units[0].inputs.iter().all(|input| input.chunk_id == "source-1:text:c1")
        );
        assert_eq!(first.estimated_source_tokens, first.estimated_planned_tokens);
    }

    #[test]
    fn work_units_respect_content_budget_and_overlap_references_are_exact() {
        let repeated =
            "Une phrase pédagogique contient une définition, une explication et un exemple. ";
        let content = repeated.repeat(180);
        let packet = packet(vec![chunk("large-text", &content)]);
        let configuration = DigestPlanConfiguration {
            target_content_tokens: 300,
            overlap_tokens: 40,
            token_estimator: "utf8_ratio_v1:1:3".to_owned(),
        };
        let Ok(plan) = build_digest_generation_plan(&packet, &"b".repeat(64), configuration) else {
            panic!("le plan doit respecter les budgets");
        };

        assert!(plan.work_units.len() > 1);
        assert!(plan.work_units.iter().all(|unit| unit.estimated_content_tokens <= 300));
        assert!(plan.work_units.iter().all(|unit| unit.estimated_overlap_tokens <= 40));
        assert!(plan.work_units.iter().all(|unit| {
            unit.estimated_content_tokens
                == unit.inputs.iter().map(|input| input.estimated_tokens).sum::<u64>()
        }));
        let reconstructed = plan
            .work_units
            .iter()
            .flat_map(|unit| unit.inputs.iter().filter(|input| !input.overlap))
            .map(|input| {
                let start = usize::try_from(input.start_byte).unwrap_or(usize::MAX);
                let end = usize::try_from(input.end_byte).unwrap_or(usize::MAX);
                &content[start..end]
            })
            .collect::<String>();
        assert_eq!(reconstructed, content);
        assert_eq!(
            plan.estimated_planned_tokens,
            plan.estimated_source_tokens + plan.estimated_overlap_tokens
        );

        for pair in plan.work_units.windows(2) {
            let next_overlap =
                pair[1].inputs.iter().filter(|input| input.overlap).collect::<Vec<_>>();
            assert!(!next_overlap.is_empty());
            let previous_new =
                pair[0].inputs.iter().filter(|input| !input.overlap).collect::<Vec<_>>();
            let previous_tail =
                previous_new.iter().rev().take(next_overlap.len()).collect::<Vec<_>>();
            assert_eq!(
                next_overlap
                    .iter()
                    .rev()
                    .map(|item| (item.chunk_id.as_str(), item.start_byte, item.end_byte))
                    .collect::<Vec<_>>(),
                previous_tail
                    .iter()
                    .map(|item| (item.chunk_id.as_str(), item.start_byte, item.end_byte))
                    .collect::<Vec<_>>(),
            );
        }
    }

    #[test]
    fn work_unit_input_chunk_ids_are_unique_and_keep_first_occurrence_order() {
        let mut work_unit = super::DigestWorkUnit {
            work_unit_id: "map-000001".to_owned(),
            sequence: 1,
            estimated_content_tokens: 3,
            estimated_new_content_tokens: 3,
            estimated_overlap_tokens: 0,
            inputs: Vec::new(),
        };
        for (chunk_id, start_byte) in [("chunk-a", 0), ("chunk-b", 10), ("chunk-a", 20)] {
            work_unit.inputs.push(super::DigestWorkUnitInput {
                chunk_id: chunk_id.to_owned(),
                start_byte,
                end_byte: start_byte + 5,
                estimated_tokens: 1,
                overlap: false,
                boundary_before: "paragraph".to_owned(),
            });
        }

        assert_eq!(work_unit.fragment_id(), "fragment-map-000001");
        assert_eq!(work_unit.input_chunk_ids(), vec!["chunk-a".to_owned(), "chunk-b".to_owned()]);
    }

    #[test]
    fn empty_packet_produces_an_empty_but_valid_plan() {
        let Ok(plan) = build_digest_generation_plan(
            &packet(Vec::new()),
            &"c".repeat(64),
            DigestPlanConfiguration::default(),
        ) else {
            panic!("un paquet vide peut être planifié");
        };
        assert!(plan.work_units.is_empty());
        assert_eq!(plan.estimated_source_tokens, 0);
    }

    #[test]
    fn defaults_match_the_initial_pipeline_design() {
        let configuration = DigestPlanConfiguration::default();
        assert!(configuration.target_content_tokens > configuration.overlap_tokens);
        assert!(configuration.token_estimator.starts_with("utf8_ratio_v1:"));
    }

    #[test]
    fn profile_tokenizer_controls_maximal_map_segmentation() {
        let content = "hello world this is a token-aware map segment. ".repeat(100);
        let packet = packet(vec![chunk("tokenized", &content)]);
        let mut profile = ProviderProfile::new(
            "tokenizer-map".to_owned(),
            ProviderKind::OpenAiCompatible,
            "test-model".to_owned(),
        );
        profile.model_contract.tokenizer.backend = ProviderTokenizerBackend::Tiktoken;
        profile.model_contract.tokenizer.encoding = Some("cl100k_base".to_owned());
        profile.model_contract.tokenizer.uncertainty_percent = 0;
        let configuration = DigestPlanConfiguration {
            target_content_tokens: 32,
            overlap_tokens: 0,
            token_estimator: profile.digest_tokenizer_id(),
        };
        let Ok(plan) = build_digest_generation_plan_for_profile(
            &packet,
            &"d".repeat(64),
            configuration,
            &profile,
        ) else {
            panic!("le tokenizer du profil doit construire le plan");
        };
        let mut tokenizer = LocalTokenizer::new();
        for unit in &plan.work_units {
            let mut measured = 0_u64;
            for input in &unit.inputs {
                let start = usize::try_from(input.start_byte).unwrap_or(usize::MAX);
                let end = usize::try_from(input.end_byte).unwrap_or(usize::MAX);
                let count = tokenizer
                    .count_text(&profile, &content[start..end])
                    .unwrap_or_else(|error| panic!("{error}"));
                measured = measured.saturating_add(count.upper_bound);
            }
            assert!(measured <= 32);
            assert_eq!(measured, unit.estimated_content_tokens);
        }
        assert!(plan.work_units.len() > 1);
    }
}
