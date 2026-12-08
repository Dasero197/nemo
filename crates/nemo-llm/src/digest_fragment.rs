//! Contrats des fragments intermédiaires produits par les unités Map.
//!
//! Un fragment référence exclusivement les chunks remis à son unité de travail.
//! Il ne contient pas encore les preuves finales au niveau des ressources : cette
//! résolution est réservée à l'étape Reduce, qui dispose du paquet source immuable.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use crate::outcome::unwrap_model_outcome;
use crate::{
    DigestImportance, DigestItemKind, DigestItemOrigin, DigestItemPresentation, DigestOriginType,
    DigestPurpose, LlmError, TokenUsage, digest::validate_optional_short_label,
    model_outcome_schema,
};

pub const DIGEST_FRAGMENT_LEGACY_SCHEMA_VERSION: u32 = 1;
pub const DIGEST_FRAGMENT_SCHEMA_VERSION: u32 = 2;
pub const DIGEST_FRAGMENT_ARTIFACT_SCHEMA_VERSION: u32 = 1;
pub const DIGEST_FRAGMENT_LEGACY_PROMPT_VERSION: &str = "digest-map-fragment-v1";
pub const DIGEST_FRAGMENT_V2_PROMPT_VERSION: &str = "digest-map-fragment-v2";
pub const DIGEST_FRAGMENT_V3_PROMPT_VERSION: &str = "digest-map-fragment-v3";
pub const DIGEST_FRAGMENT_PROMPT_VERSION: &str = "digest-map-fragment-v4";

#[must_use]
pub const fn supports_digest_fragment_schema_version(version: u32) -> bool {
    matches!(version, DIGEST_FRAGMENT_LEGACY_SCHEMA_VERSION | DIGEST_FRAGMENT_SCHEMA_VERSION)
}

#[must_use]
pub fn supports_digest_fragment_prompt_version(version: &str) -> bool {
    matches!(
        version,
        DIGEST_FRAGMENT_LEGACY_PROMPT_VERSION
            | DIGEST_FRAGMENT_V2_PROMPT_VERSION
            | DIGEST_FRAGMENT_V3_PROMPT_VERSION
            | DIGEST_FRAGMENT_PROMPT_VERSION
    )
}

const MAX_DIGEST_FRAGMENT_RESPONSE_BYTES: usize = 8 * 1024 * 1024;
const MAX_DIGEST_FRAGMENT_ITEMS: usize = 500;
const MAX_DIGEST_FRAGMENT_INPUT_CHUNKS: usize = 4_096;
const MAX_FRAGMENT_ID_CHARS: usize = 256;
const MAX_FRAGMENT_ITEM_ID_CHARS: usize = 128;
const MAX_FRAGMENT_ITEM_CONTENT_CHARS: usize = 20_000;
const MAX_FRAGMENT_TOPIC_IDS: usize = 32;
const MAX_FRAGMENT_EVIDENCE: usize = 32;
const MAX_FRAGMENT_QUOTE_CHARS: usize = 4_000;

/// Référence d'une preuve intermédiaire vers un chunk effectivement fourni au Map.
///
/// La correspondance textuelle d'un extrait sera vérifiée par la couche qui
/// détient le contenu du paquet ; ce contrat vérifie ici l'appartenance du chunk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DigestFragmentEvidence {
    pub chunk_id: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_optional_nonblank_excerpt"
    )]
    pub quote_or_excerpt: Option<String>,
}

/// Canonicalise les chaînes vides/blanches en absence de citation.
///
/// Les fournisseurs structurés renvoient parfois `""` ou une chaîne de
/// retours à la ligne pour un champ optionnel. Une absence de citation est
/// représentée par `None`; les sources texte non paginées restent soumises à
/// l'exigence d'un extrait exact lors de la validation Map/finalisation.
fn deserialize_optional_nonblank_excerpt<'de, D>(
    deserializer: D,
) -> Result<Option<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let excerpt = Option::<String>::deserialize(deserializer)?;
    Ok(excerpt.filter(|value| !value.trim().is_empty()))
}

/// Élément pédagogique produit par une seule unité Map.
///
/// L'identifiant est unique dans le fragment ; Reduce le renommera de manière
/// déterministe pour éviter les collisions entre fragments distincts.
/// `review_state` est volontairement absent : aucun fragment intermédiaire ne
/// peut modifier le workflow de revue humaine du digest final.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DigestFragmentItem {
    pub id: String,
    pub kind: DigestItemKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtype: Option<String>,
    pub content: String,
    pub topic_ids: Vec<String>,
    pub evidence: Vec<DigestFragmentEvidence>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latex: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub explanation: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub purposes: Vec<DigestPurpose>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub importance: Option<DigestImportance>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub presentation: Option<DigestItemPresentation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<DigestItemOrigin>,
}

/// Sortie structurée d'une unité Map.
///
/// `input_chunk_ids` doit reproduire exactement, dans l'ordre, les identifiants
/// uniques des chunks fournis à l'unité de travail. Les preuves référencent ces
/// identifiants plutôt que des ressources globales : la consolidation effectuera
/// ensuite la résolution vers les preuves finales.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DigestFragment {
    pub schema_version: u32,
    pub fragment_id: String,
    pub work_unit_id: String,
    pub input_chunk_ids: Vec<String>,
    /// Un chunk peut légitimement ne produire aucun élément pédagogique.
    pub items: Vec<DigestFragmentItem>,
}

impl DigestFragment {
    /// Parse une réponse Map et vérifie son rattachement exact à l'unité planifiée.
    pub fn parse_and_validate(
        raw_json: &str,
        expected_fragment_id: &str,
        expected_work_unit_id: &str,
        expected_input_chunk_ids: &[String],
    ) -> Result<Self, LlmError> {
        if raw_json.len() > MAX_DIGEST_FRAGMENT_RESPONSE_BYTES {
            return Err(LlmError::InvalidResponse(format!(
                "le fragment dépasse la limite de {MAX_DIGEST_FRAGMENT_RESPONSE_BYTES} octets"
            )));
        }
        let unwrapped = unwrap_model_outcome(raw_json, expected_input_chunk_ids)?;
        let raw_json = unwrapped.as_deref().unwrap_or(raw_json);
        let fragment: Self = serde_json::from_str(raw_json).map_err(|error| {
            LlmError::InvalidResponse(format!("JSON de fragment non conforme au contrat : {error}"))
        })?;
        fragment.validate(expected_fragment_id, expected_work_unit_id, expected_input_chunk_ids)?;
        Ok(fragment)
    }

    /// Valide les identités, la couverture d'entrée et les preuves locales du Map.
    pub fn validate(
        &self,
        expected_fragment_id: &str,
        expected_work_unit_id: &str,
        expected_input_chunk_ids: &[String],
    ) -> Result<(), LlmError> {
        if !supports_digest_fragment_schema_version(self.schema_version) {
            return Err(LlmError::InvalidResponse(format!(
                "schema_version de fragment {} non prise en charge (versions attendues : {}, {})",
                self.schema_version,
                DIGEST_FRAGMENT_LEGACY_SCHEMA_VERSION,
                DIGEST_FRAGMENT_SCHEMA_VERSION
            )));
        }
        if expected_fragment_id.trim().is_empty()
            || expected_fragment_id.chars().count() > MAX_FRAGMENT_ID_CHARS
            || expected_work_unit_id.trim().is_empty()
            || expected_work_unit_id.chars().count() > MAX_FRAGMENT_ID_CHARS
            || self.fragment_id != expected_fragment_id
            || self.work_unit_id != expected_work_unit_id
        {
            return Err(LlmError::InvalidResponse(
                "le fragment ne correspond pas à l'unité Map attendue".to_owned(),
            ));
        }
        if expected_input_chunk_ids.is_empty()
            || expected_input_chunk_ids.len() > MAX_DIGEST_FRAGMENT_INPUT_CHUNKS
        {
            return Err(LlmError::InvalidRequest(
                "liste des chunks attendus vide ou supérieure à la limite autorisée".to_owned(),
            ));
        }

        let mut expected_ids = HashSet::with_capacity(expected_input_chunk_ids.len());
        for chunk_id in expected_input_chunk_ids {
            if chunk_id.trim().is_empty() || !expected_ids.insert(chunk_id.as_str()) {
                return Err(LlmError::InvalidRequest(
                    "la liste attendue contient un identifiant de chunk vide ou dupliqué"
                        .to_owned(),
                ));
            }
        }
        if self.input_chunk_ids.as_slice() != expected_input_chunk_ids {
            return Err(LlmError::InvalidResponse(
                "les chunks déclarés par le fragment ne correspondent pas exactement à l'unité Map"
                    .to_owned(),
            ));
        }
        if self.items.len() > MAX_DIGEST_FRAGMENT_ITEMS {
            return Err(LlmError::InvalidResponse(format!(
                "le fragment dépasse la limite de {MAX_DIGEST_FRAGMENT_ITEMS} éléments"
            )));
        }

        let mut item_ids = HashSet::with_capacity(self.items.len());
        for item in &self.items {
            validate_fragment_item(item, self.schema_version, &expected_ids, &mut item_ids)?;
        }
        Ok(())
    }
}

/// Métadonnées ajoutées par Nemo après la réponse du fournisseur.
///
/// Elles ne font pas partie du JSON demandé au modèle et ne peuvent donc pas être
/// falsifiées par le contenu généré.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DigestFragmentProcessingMetadata {
    pub provider_id: String,
    pub model: String,
    pub prompt_version: String,
    pub attempt: u32,
    pub recorded_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<TokenUsage>,
}

/// Artefact immuable destiné à la persistance d'un fragment Map validé.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DigestFragmentArtifact {
    pub schema_version: u32,
    pub artifact_kind: String,
    pub fragment: DigestFragment,
    pub processing_metadata: DigestFragmentProcessingMetadata,
}

impl DigestFragmentArtifact {
    /// Valide l'enveloppe et les métadonnées ajoutées par l'orchestrateur.
    pub fn validate(&self) -> Result<(), LlmError> {
        if self.schema_version != DIGEST_FRAGMENT_ARTIFACT_SCHEMA_VERSION
            || self.artifact_kind != "digest_fragment"
        {
            return Err(LlmError::InvalidResponse(
                "type ou version d'artefact de fragment invalide".to_owned(),
            ));
        }
        self.fragment.validate(
            &self.fragment.fragment_id,
            &self.fragment.work_unit_id,
            &self.fragment.input_chunk_ids,
        )?;
        let metadata = &self.processing_metadata;
        for (field, value, max_chars) in [
            ("provider_id", metadata.provider_id.as_str(), 128_usize),
            ("model", metadata.model.as_str(), 256_usize),
            ("prompt_version", metadata.prompt_version.as_str(), 128_usize),
            ("recorded_at", metadata.recorded_at.as_str(), 128_usize),
        ] {
            if value.trim().is_empty()
                || value.chars().count() > max_chars
                || value.chars().any(char::is_control)
            {
                return Err(LlmError::InvalidResponse(format!(
                    "métadonnée {field} vide, trop longue ou invalide"
                )));
            }
        }
        if metadata.attempt == 0 || metadata.attempt > 100 {
            return Err(LlmError::InvalidResponse(
                "numéro de tentative de génération invalide".to_owned(),
            ));
        }
        Ok(())
    }
}

/// Schéma JSON utilisé pour demander un fragment au fournisseur LLM.
pub fn digest_fragment_schema() -> Result<serde_json::Value, LlmError> {
    let schema =
        serde_json::from_str(include_str!("../../../schemas/digest-fragment-v2.schema.json"))
            .map_err(|error| {
                LlmError::InvalidResponse(format!("schéma de fragment embarqué invalide : {error}"))
            })?;
    model_outcome_schema(&schema)
}

/// Schéma JSON de l'artefact persisté avec ses métadonnées d'exécution.
pub fn digest_fragment_artifact_schema() -> Result<serde_json::Value, LlmError> {
    serde_json::from_str(include_str!("../../../schemas/digest-fragment-artifact.schema.json"))
        .map_err(|error| {
            LlmError::InvalidResponse(format!(
                "schéma d'artefact de fragment embarqué invalide : {error}"
            ))
        })
}

fn validate_fragment_item(
    item: &DigestFragmentItem,
    schema_version: u32,
    input_chunk_ids: &HashSet<&str>,
    item_ids: &mut HashSet<String>,
) -> Result<(), LlmError> {
    if item.id.trim().is_empty()
        || item.id.chars().count() > MAX_FRAGMENT_ITEM_ID_CHARS
        || !item_ids.insert(item.id.clone())
    {
        return Err(LlmError::InvalidDigest(format!(
            "identifiant d'élément de fragment vide, trop long ou dupliqué : `{}`",
            item.id
        )));
    }
    if item.content.trim().is_empty()
        || item.content.chars().count() > MAX_FRAGMENT_ITEM_CONTENT_CHARS
        || item
            .content
            .chars()
            .any(|character| character.is_control() && !matches!(character, '\n' | '\r' | '\t'))
    {
        return Err(LlmError::InvalidDigest(format!(
            "contenu vide, trop long ou invalide pour l'élément `{}`",
            item.id
        )));
    }
    if item.topic_ids.len() > MAX_FRAGMENT_TOPIC_IDS {
        return Err(LlmError::InvalidDigest(format!(
            "trop de topics pour l'élément `{}`",
            item.id
        )));
    }
    let mut topic_ids = HashSet::with_capacity(item.topic_ids.len());
    for topic_id in &item.topic_ids {
        if topic_id.trim().is_empty()
            || topic_id.chars().count() > MAX_FRAGMENT_ITEM_ID_CHARS
            || !topic_ids.insert(topic_id)
        {
            return Err(LlmError::InvalidDigest(format!(
                "topic vide ou dupliqué pour l'élément `{}`",
                item.id
            )));
        }
    }
    if item.evidence.is_empty() || item.evidence.len() > MAX_FRAGMENT_EVIDENCE {
        return Err(LlmError::InvalidDigest(format!(
            "l'élément `{}` doit avoir entre 1 et {MAX_FRAGMENT_EVIDENCE} preuves de chunk",
            item.id
        )));
    }
    let mut evidence_keys = HashSet::with_capacity(item.evidence.len());
    for evidence in &item.evidence {
        if evidence.chunk_id.trim().is_empty()
            || !input_chunk_ids.contains(evidence.chunk_id.as_str())
        {
            return Err(LlmError::InvalidDigest(format!(
                "la preuve de `{}` référence un chunk absent de l'unité Map : `{}`",
                item.id, evidence.chunk_id
            )));
        }
        let quote = evidence.quote_or_excerpt.as_deref().unwrap_or_default();
        if let Some(value) = evidence.quote_or_excerpt.as_deref() {
            if value.trim().is_empty() {
                return Err(LlmError::InvalidDigest(format!(
                    "extrait de preuve vide pour `{}` dans le chunk `{}`",
                    item.id, evidence.chunk_id
                )));
            }
            let quote_chars = value.chars().count();
            if quote_chars > MAX_FRAGMENT_QUOTE_CHARS {
                return Err(LlmError::InvalidDigest(format!(
                    "extrait de preuve trop long pour `{}` dans le chunk `{}` : {quote_chars} caractères (maximum {MAX_FRAGMENT_QUOTE_CHARS})",
                    item.id, evidence.chunk_id
                )));
            }
            // Les extraits exacts issus de PDF et de documents peuvent
            // légitimement contenir des retours à la ligne ou des tabulations.
            // Ils restent comparés octet pour octet au chunk source lors de la
            // résolution des preuves ; seuls les contrôles non textuels sont
            // interdits ici.
            if value
                .chars()
                .any(|character| character.is_control() && !matches!(character, '\n' | '\r' | '\t'))
            {
                return Err(LlmError::InvalidDigest(format!(
                    "extrait de preuve contenant un caractère de contrôle interdit pour `{}` dans le chunk `{}`",
                    item.id, evidence.chunk_id
                )));
            }
        }
        if !evidence_keys.insert((evidence.chunk_id.as_str(), quote)) {
            return Err(LlmError::InvalidDigest(format!(
                "preuve de chunk dupliquée pour l'élément `{}`",
                item.id
            )));
        }
    }
    if item.kind == DigestItemKind::Formula
        && (item.latex.as_deref().is_none_or(str::is_empty)
            || item.explanation.as_deref().is_none_or(str::is_empty))
    {
        return Err(LlmError::InvalidDigest(format!(
            "la formule `{}` exige latex et explanation",
            item.id
        )));
    }
    if item.purposes.is_empty() || item.purposes.len() > 5 {
        return Err(LlmError::InvalidDigest(format!(
            "l'élément `{}` doit déclarer entre 1 et 5 finalités pédagogiques",
            item.id
        )));
    }
    let mut purposes = HashSet::with_capacity(item.purposes.len());
    if item.purposes.iter().any(|purpose| !purposes.insert(*purpose)) {
        return Err(LlmError::InvalidDigest(format!(
            "finalité pédagogique dupliquée pour l'élément `{}`",
            item.id
        )));
    }
    if item.importance.is_none() {
        return Err(LlmError::InvalidDigest(format!(
            "importance pédagogique absente pour l'élément `{}`",
            item.id
        )));
    }
    let presentation = item.presentation.as_ref().ok_or_else(|| {
        LlmError::InvalidDigest(format!("objet presentation absent pour l'élément `{}`", item.id))
    })?;
    for (field, value, max_chars) in [
        ("compact", presentation.compact.as_deref(), 4_000_usize),
        ("detailed", presentation.detailed.as_deref(), MAX_FRAGMENT_ITEM_CONTENT_CHARS),
    ] {
        if value.is_some_and(|text| {
            text.trim().is_empty()
                || text.chars().count() > max_chars
                || text.chars().any(|character| {
                    character.is_control() && !matches!(character, '\n' | '\r' | '\t')
                })
        }) {
            return Err(LlmError::InvalidDigest(format!(
                "représentation {field} vide, trop longue ou invalide pour `{}`",
                item.id
            )));
        }
    }
    if let Some(subtype) = item.subtype.as_deref() {
        validate_optional_short_label(subtype, 64, "subtype", &item.id)?;
    }
    if schema_version == DIGEST_FRAGMENT_SCHEMA_VERSION {
        let origin = item.origin.as_ref().ok_or_else(|| {
            LlmError::InvalidDigest(format!("objet origin absent pour l'élément `{}`", item.id))
        })?;
        if !matches!(
            origin.origin_type,
            DigestOriginType::SourceExtracted | DigestOriginType::SourceSynthesized
        ) {
            return Err(LlmError::InvalidDigest(format!(
                "un fragment Map/Reduce ne peut contenir que des éléments source_extracted ou source_synthesized (`{}`)",
                item.id
            )));
        }
        if !origin.derived_from_item_ids.is_empty() {
            return Err(LlmError::InvalidDigest(format!(
                "un fragment Map/Reduce ne doit pas référencer derived_from_item_ids (`{}`)",
                item.id
            )));
        }
        if let Some(instruction_ref) = origin.instruction_ref.as_deref() {
            validate_optional_short_label(
                instruction_ref,
                MAX_FRAGMENT_ITEM_ID_CHARS,
                "instruction_ref",
                &item.id,
            )?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{
        DIGEST_FRAGMENT_SCHEMA_VERSION, DigestFragment, DigestFragmentArtifact,
        DigestFragmentEvidence, DigestFragmentItem, DigestFragmentProcessingMetadata,
        MAX_FRAGMENT_QUOTE_CHARS, digest_fragment_artifact_schema, digest_fragment_schema,
    };
    use crate::{
        DigestImportance, DigestItemKind, DigestItemOrigin, DigestItemPresentation,
        DigestOriginType, DigestPurpose, TokenUsage,
    };

    fn item() -> DigestFragmentItem {
        DigestFragmentItem {
            id: "item-1".to_owned(),
            kind: DigestItemKind::Definition,
            subtype: None,
            content: "Une définition pédagogique".to_owned(),
            topic_ids: vec!["topic-1".to_owned()],
            evidence: vec![DigestFragmentEvidence {
                chunk_id: "chunk-1".to_owned(),
                quote_or_excerpt: Some("définition pédagogique".to_owned()),
            }],
            latex: None,
            explanation: None,
            purposes: vec![DigestPurpose::Understand],
            importance: Some(DigestImportance::Essential),
            presentation: Some(DigestItemPresentation {
                compact: Some("Définition".to_owned()),
                detailed: None,
            }),
            origin: Some(DigestItemOrigin {
                origin_type: DigestOriginType::SourceExtracted,
                derived_from_item_ids: Vec::new(),
                instruction_ref: None,
            }),
        }
    }

    fn fragment(items: Vec<DigestFragmentItem>) -> DigestFragment {
        DigestFragment {
            schema_version: DIGEST_FRAGMENT_SCHEMA_VERSION,
            fragment_id: "fragment-map-000001".to_owned(),
            work_unit_id: "map-000001".to_owned(),
            input_chunk_ids: vec!["chunk-1".to_owned(), "chunk-2".to_owned()],
            items,
        }
    }

    fn expected_chunks() -> Vec<String> {
        vec!["chunk-1".to_owned(), "chunk-2".to_owned()]
    }

    #[test]
    fn validates_fragment_identity_input_coverage_and_chunk_evidence() {
        let candidate = fragment(vec![item()]);
        assert!(
            candidate.validate("fragment-map-000001", "map-000001", &expected_chunks()).is_ok()
        );
    }

    #[test]
    fn parses_and_validates_a_fragment_json_response() {
        let candidate = fragment(vec![item()]);
        let Ok(json) = serde_json::to_string(&candidate) else {
            panic!("le fragment doit être sérialisable");
        };
        let parsed = DigestFragment::parse_and_validate(
            &json,
            "fragment-map-000001",
            "map-000001",
            &expected_chunks(),
        );
        let Ok(parsed) = parsed else {
            panic!("le fragment valide doit être accepté");
        };
        assert_eq!(parsed, candidate);
    }

    #[test]
    fn accepts_an_empty_fragment_for_a_chunk_without_pedagogical_content() {
        let candidate = fragment(Vec::new());
        assert!(
            candidate.validate("fragment-map-000001", "map-000001", &expected_chunks()).is_ok()
        );
    }

    #[test]
    fn rejects_foreign_or_reordered_input_chunks() {
        let mut candidate = fragment(vec![item()]);
        candidate.input_chunk_ids.swap(0, 1);
        assert!(
            candidate.validate("fragment-map-000001", "map-000001", &expected_chunks()).is_err()
        );
    }

    #[test]
    fn rejects_wrong_work_unit_and_unreferenced_chunk_evidence() {
        let candidate = fragment(vec![item()]);
        assert!(
            candidate.validate("fragment-map-000001", "map-000002", &expected_chunks()).is_err()
        );

        let mut invalid = item();
        invalid.evidence[0].chunk_id = "chunk-outside-unit".to_owned();
        assert!(
            fragment(vec![invalid])
                .validate("fragment-map-000001", "map-000001", &expected_chunks())
                .is_err()
        );
    }

    #[test]
    fn rejects_duplicate_items_and_duplicate_chunk_evidence() {
        let mut duplicate = item();
        duplicate.evidence.push(duplicate.evidence[0].clone());
        assert!(
            fragment(vec![duplicate])
                .validate("fragment-map-000001", "map-000001", &expected_chunks())
                .is_err()
        );
        assert!(
            fragment(vec![item(), item()])
                .validate("fragment-map-000001", "map-000001", &expected_chunks())
                .is_err()
        );
    }

    #[test]
    fn rejects_pedagogically_incomplete_items() {
        let mut invalid = item();
        invalid.purposes.clear();
        assert!(
            fragment(vec![invalid])
                .validate("fragment-map-000001", "map-000001", &expected_chunks())
                .is_err()
        );

        let mut invalid_formula = item();
        invalid_formula.kind = DigestItemKind::Formula;
        assert!(
            fragment(vec![invalid_formula])
                .validate("fragment-map-000001", "map-000001", &expected_chunks())
                .is_err()
        );
    }

    #[test]
    fn validates_processing_metadata_separately_from_model_output() {
        let artifact = DigestFragmentArtifact {
            schema_version: 1,
            artifact_kind: "digest_fragment".to_owned(),
            fragment: fragment(vec![item()]),
            processing_metadata: DigestFragmentProcessingMetadata {
                provider_id: "provider-1".to_owned(),
                model: "model-1".to_owned(),
                prompt_version: "digest-map-fragment-v1".to_owned(),
                attempt: 1,
                recorded_at: "2026-11-19T20:00:00Z".to_owned(),
                usage: Some(TokenUsage {
                    input_tokens: Some(100),
                    output_tokens: Some(40),
                    total_tokens: Some(140),
                    reasoning_tokens: None,
                }),
            },
        };
        assert!(artifact.validate().is_ok());
    }

    #[test]
    fn rejects_invalid_processing_metadata() {
        let mut artifact = DigestFragmentArtifact {
            schema_version: 1,
            artifact_kind: "digest_fragment".to_owned(),
            fragment: fragment(Vec::new()),
            processing_metadata: DigestFragmentProcessingMetadata {
                provider_id: "provider-1".to_owned(),
                model: "model-1".to_owned(),
                prompt_version: "digest-map-fragment-v1".to_owned(),
                attempt: 1,
                recorded_at: "2026-11-19T20:00:00Z".to_owned(),
                usage: None,
            },
        };
        artifact.processing_metadata.attempt = 0;
        assert!(artifact.validate().is_err());
    }

    #[test]
    fn accepts_multiline_and_tabbed_exact_excerpts() {
        let mut candidate = fragment(vec![item()]);
        candidate.items[0].evidence[0].quote_or_excerpt =
            Some("première ligne\nseconde ligne\tfin".to_owned());
        assert!(
            candidate.validate("fragment-map-000001", "map-000001", &expected_chunks()).is_ok()
        );
    }

    #[test]
    fn normalizes_blank_optional_excerpt_to_absence() {
        let json = serde_json::json!({
            "schema_version": 1,
            "fragment_id": "fragment-map-000001",
            "work_unit_id": "map-000001",
            "input_chunk_ids": ["chunk-1", "chunk-2"],
            "items": [{
                "id": "item-1",
                "kind": "definition",
                "content": "Une définition pédagogique",
                "topic_ids": [],
                "evidence": [{"chunk_id": "chunk-1", "quote_or_excerpt": "  \n\t "}],
                "latex": null,
                "explanation": null,
                "purposes": ["understand"],
                "importance": "important",
                "presentation": {"compact": null, "detailed": null},
                "origin": {"type": "source_extracted", "derived_from_item_ids": [], "instruction_ref": null}
            }]
        })
        .to_string()
        .replacen("\"schema_version\":1", "\"schema_version\":2", 1);
        let parsed_result = DigestFragment::parse_and_validate(
            &json,
            "fragment-map-000001",
            "map-000001",
            &expected_chunks(),
        );
        assert!(
            parsed_result.is_ok(),
            "un extrait blanc optionnel doit être normalisé en absence : {:?}",
            parsed_result.as_ref().err()
        );
        let Ok(parsed) = parsed_result else {
            return;
        };
        assert_eq!(parsed.items[0].evidence[0].quote_or_excerpt, None);
    }

    #[test]
    fn reports_overlong_excerpts_with_the_actual_limit() {
        let mut candidate = fragment(vec![item()]);
        candidate.items[0].evidence[0].quote_or_excerpt =
            Some("x".repeat(MAX_FRAGMENT_QUOTE_CHARS + 1));
        let validation =
            candidate.validate("fragment-map-000001", "map-000001", &expected_chunks());
        assert!(validation.is_err(), "un extrait trop long doit être refusé");
        let Some(error) = validation.err() else {
            return;
        };
        let message = error.to_string();
        assert!(message.contains("trop long"));
        assert!(message.contains("4001"));
        assert!(message.contains("4000"));
    }

    #[test]
    fn rejects_non_text_control_characters_in_excerpts() {
        let mut candidate = fragment(vec![item()]);
        candidate.items[0].evidence[0].quote_or_excerpt = Some("texte\u{0000}invalide".to_owned());
        let validation =
            candidate.validate("fragment-map-000001", "map-000001", &expected_chunks());
        assert!(validation.is_err(), "un contrôle non textuel doit être refusé");
        let Some(error) = validation.err() else {
            return;
        };
        assert!(error.to_string().contains("caractère de contrôle"));
    }

    #[test]
    fn embedded_fragment_schemas_are_valid_json_objects() {
        assert!(digest_fragment_schema().is_ok_and(|schema| schema.is_object()));
        assert!(digest_fragment_artifact_schema().is_ok_and(|schema| schema.is_object()));
    }
}
