use serde_json::json;

use super::{
    DIGEST_SCHEMA_VERSION, DigestDraft, DigestEvidenceSource, DigestSourceMap, DigestTimeRange,
    MAX_DIGEST_DRAFT_BYTES, supports_digest_schema_version,
};

fn source() -> DigestEvidenceSource {
    DigestEvidenceSource {
        resource_id: "res-1".to_owned(),
        session_id: None,
        page_numbers: vec![1, 2],
        time_ranges: vec![DigestTimeRange { start_ms: 1_000, end_ms: 8_000 }],
        text_chunks: Vec::new(),
        allow_resource_only: false,
    }
}

fn v3_item(id: &str) -> serde_json::Value {
    json!({
        "id": id,
        "kind": "definition",
        "content": "Une définition sourcée.",
        "review_state": "needs_review",
        "topic_ids": [],
        "evidence": [{"resource_id": "res-1", "page_number": 1}],
        "purposes": ["understand"],
        "importance": "essential",
        "presentation": {},
        "origin": {"type": "source_extracted"}
    })
}

#[test]
fn a_valid_v3_draft_is_accepted_without_any_model_envelope()
-> Result<(), Box<dyn std::error::Error>> {
    let raw = json!({"schema_version": DIGEST_SCHEMA_VERSION, "items": [v3_item("a")]});
    let draft = DigestDraft::parse_and_validate(&raw.to_string(), &[source()])?;
    assert_eq!(draft.items.len(), 1);
    Ok(())
}

#[test]
fn evidence_outside_the_prepared_packet_is_rejected() {
    let mut item = v3_item("a");
    item["evidence"] = json!([{"resource_id": "res-1", "page_number": 9}]);
    let raw = json!({"schema_version": DIGEST_SCHEMA_VERSION, "items": [item]});
    let result = DigestDraft::parse_and_validate(&raw.to_string(), &[source()]);
    assert!(result.is_err_and(|error| error.message().contains("page 9")));
}

#[test]
fn ai_enriched_items_cannot_derive_from_other_enrichments() {
    let mut enriched = v3_item("b");
    enriched["evidence"] = json!([]);
    enriched["origin"] = json!({"type": "ai_enriched", "derived_from_item_ids": ["a"]});
    let mut second = enriched.clone();
    second["id"] = json!("c");
    second["origin"] = json!({"type": "ai_enriched", "derived_from_item_ids": ["b"]});
    let accepted = json!({"schema_version": 3, "items": [v3_item("a"), enriched.clone()]});
    assert!(DigestDraft::parse_and_validate(&accepted.to_string(), &[source()]).is_ok());
    let rejected = json!({"schema_version": 3, "items": [v3_item("a"), enriched, second]});
    assert!(DigestDraft::parse_and_validate(&rejected.to_string(), &[source()]).is_err());
}

#[test]
fn oversized_drafts_and_unknown_versions_are_refused() {
    let oversized = " ".repeat(MAX_DIGEST_DRAFT_BYTES + 1);
    assert!(DigestDraft::parse_and_validate(&oversized, &[source()]).is_err());
    let unknown = json!({"schema_version": 99, "items": [v3_item("a")]});
    assert!(DigestDraft::parse_and_validate(&unknown.to_string(), &[source()]).is_err());
    assert!(supports_digest_schema_version(1));
    assert!(!supports_digest_schema_version(4));
}

#[test]
fn inconsistent_source_bounds_are_refused() {
    let mut broken = source();
    broken.page_numbers = vec![0];
    assert!(DigestSourceMap::new(&[broken]).is_err());
    let mut text = source();
    text.allow_resource_only = true;
    assert!(DigestSourceMap::new(&[text]).is_err());
}

#[test]
fn control_characters_in_item_text_are_refused_by_the_domain_validation() {
    for field in ["content", "latex", "explanation"] {
        let mut item = v3_item("a");
        item["kind"] = json!("formula");
        item["latex"] = json!("x = 1");
        item["explanation"] = json!("Une explication.");
        item[field] = json!("texte \u{7} piégé \u{0}");
        let raw = json!({"schema_version": DIGEST_SCHEMA_VERSION, "items": [item]});
        let result = DigestDraft::parse_and_validate(&raw.to_string(), &[source()]);
        assert!(
            result.is_err_and(|error| error.message().contains(field)),
            "le champ {field} doit être refusé"
        );
    }
}

#[test]
fn invisible_format_characters_are_stripped_from_displayed_text_but_ligatures_stay()
-> Result<(), Box<dyn std::error::Error>> {
    let mut item = v3_item("a");
    item["content"] =
        json!("Avant \u{202e}RTL\u{200b} zéro\u{feff} fin \u{2066}x\u{2069} é\u{200d}f");
    item["subtype"] = json!("sous\u{202e}type");
    item["presentation"] = json!({"compact": "co\u{200b}mpact", "detailed": "dé\u{202a}tail"});
    let raw = json!({"schema_version": DIGEST_SCHEMA_VERSION, "items": [item]});
    let draft = DigestDraft::parse_and_validate(&raw.to_string(), &[source()])?;
    let item = &draft.items[0];
    assert_eq!(item.content, "Avant RTL zéro fin x é\u{200d}f");
    assert_eq!(item.subtype.as_deref(), Some("soustype"));
    let presentation = item.presentation.as_ref().ok_or("présentation attendue")?;
    assert_eq!(presentation.compact.as_deref(), Some("compact"));
    assert_eq!(presentation.detailed.as_deref(), Some("détail"));
    Ok(())
}

#[test]
fn an_invisible_character_in_an_identifier_is_still_refused() {
    let mut item = v3_item("a");
    item["origin"] = json!({"type": "source_extracted", "instruction_ref": "consigne\u{202e}"});
    let raw = json!({"schema_version": DIGEST_SCHEMA_VERSION, "items": [item]});
    assert!(DigestDraft::parse_and_validate(&raw.to_string(), &[source()]).is_err());
}
