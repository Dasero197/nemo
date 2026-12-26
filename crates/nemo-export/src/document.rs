use std::collections::HashSet;

use nemo_domain::digest::{DigestImportance, DigestItemKind, DigestOriginType, DigestPurpose};
use serde::{Deserialize, Serialize};

use crate::{
    DetailLevel, ElementCatalog, ElementCategory, ExportError, MAX_DOCUMENT_ITEMS, PdfProfile,
    ReviewState, ReviewedDigestItem, SelectionOptions,
};

/// Métadonnées de la séance/run connues de `nemo-app`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DocumentMetadata {
    pub title: String,
    pub course_title: Option<String>,
    pub session_title: Option<String>,
    pub session_date: Option<String>,
    pub digest_run_ref: String,
    pub digest_schema_version: u32,
    pub review_revision: u64,
    /// Instant (RFC 3339) du run digest qui a produit le contenu : il date le PDF.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub digest_created_at: Option<String>,
}

pub(crate) fn validate_metadata(metadata: &DocumentMetadata) -> Result<(), ExportError> {
    if metadata.title.trim().is_empty() {
        return Err(ExportError::InvalidMetadata("le titre du document est vide"));
    }
    if metadata.title.chars().count() > 512 {
        return Err(ExportError::InvalidMetadata("le titre du document dépasse 512 caractères"));
    }
    if metadata.digest_run_ref.trim().is_empty() {
        return Err(ExportError::InvalidMetadata("la référence du run digest est vide"));
    }
    if metadata.digest_run_ref.chars().count() > 128 {
        return Err(ExportError::InvalidMetadata(
            "la référence du run digest dépasse 128 caractères",
        ));
    }
    if !nemo_domain::digest::supports_digest_schema_version(metadata.digest_schema_version) {
        return Err(ExportError::InvalidMetadata(
            "la version du schéma du digest n'est pas prise en charge par cette version de Nemo",
        ));
    }
    for (label, optional) in [
        ("le titre du cours dépasse 512 caractères", &metadata.course_title),
        ("le titre de la séance dépasse 512 caractères", &metadata.session_title),
        ("la date de la séance dépasse 512 caractères", &metadata.session_date),
        ("la date du run digest dépasse 512 caractères", &metadata.digest_created_at),
    ] {
        if optional.as_ref().is_some_and(|value| value.chars().count() > 512) {
            return Err(ExportError::InvalidMetadata(label));
        }
    }
    Ok(())
}

/// Élément du document normalisé, indépendant du digest et du stockage.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DocumentItem {
    pub id: String,
    pub category: ElementCategory,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtype: Option<String>,
    pub origin_type: DigestOriginType,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub derived_from_item_ids: Vec<String>,
    pub canonical_content: String,
    pub content: String,
    pub latex: Option<String>,
    pub explanation: Option<String>,
    pub purposes: Vec<DigestPurpose>,
    pub importance: Option<DigestImportance>,
    pub topic_ids: Vec<String>,
    pub evidence: Vec<DocumentEvidence>,
}

/// Preuve de digest avec un titre de ressource enrichi par `nemo-app`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DocumentEvidence {
    pub resource_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resource_title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page_number: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quote_or_excerpt: Option<String>,
}

/// Section documentaire homogène, ordonnée selon le catalogue stable.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DocumentSection {
    pub category: ElementCategory,
    pub title: String,
    pub items: Vec<DocumentItem>,
}

/// Document normalisé remis aux futurs rendus Markdown/Typst.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApprovedDigestDocument {
    pub document_schema_version: u32,
    pub metadata: DocumentMetadata,
    pub profile: PdfProfile,
    pub detail_level: DetailLevel,
    pub selected_categories: Vec<ElementCategory>,
    pub sections: Vec<DocumentSection>,
}

impl ApprovedDigestDocument {
    /// Assemble uniquement les éléments approuvés et sélectionnés.
    pub fn build(
        metadata: DocumentMetadata,
        reviewed_items: &[ReviewedDigestItem],
        options: &SelectionOptions,
    ) -> Result<Self, ExportError> {
        if reviewed_items.len() > MAX_DOCUMENT_ITEMS {
            return Err(ExportError::TooManyItems);
        }
        validate_metadata(&metadata)?;
        let mut item_ids = HashSet::with_capacity(reviewed_items.len());
        for reviewed in reviewed_items {
            if !item_ids.insert(reviewed.item.id.as_str()) {
                return Err(ExportError::DuplicateItemId(reviewed.item.id.clone()));
            }
        }
        let catalog = ElementCatalog::from_reviewed_items(reviewed_items);
        let selected_categories = options.resolve(&catalog)?;
        let mut sections = Vec::new();
        for category in selected_categories.iter().copied() {
            let mut items = Vec::new();
            for reviewed in reviewed_items {
                if reviewed.review_state != ReviewState::Approved
                    || ElementCategory::from_kind(reviewed.item.kind) != category
                {
                    continue;
                }
                let canonical_content = reviewed.item.content.clone();
                let content = if reviewed.item.kind == DigestItemKind::KeyCommand {
                    canonical_content.clone()
                } else {
                    match options.detail_level {
                        DetailLevel::Compact => reviewed
                            .item
                            .presentation
                            .as_ref()
                            .and_then(|presentation| presentation.compact.as_ref())
                            .unwrap_or(&reviewed.item.content)
                            .clone(),
                        DetailLevel::Standard => reviewed.item.content.clone(),
                        DetailLevel::Detailed => reviewed
                            .item
                            .presentation
                            .as_ref()
                            .and_then(|presentation| presentation.detailed.as_ref())
                            .unwrap_or(&reviewed.item.content)
                            .clone(),
                    }
                };
                items.push(DocumentItem {
                    id: reviewed.item.id.clone(),
                    category,
                    subtype: reviewed.item.subtype.clone(),
                    origin_type: reviewed.item.effective_origin_type(),
                    derived_from_item_ids: reviewed
                        .item
                        .origin
                        .as_ref()
                        .map(|origin| origin.derived_from_item_ids.clone())
                        .unwrap_or_default(),
                    canonical_content,
                    content,
                    latex: reviewed.item.latex.clone(),
                    explanation: reviewed.item.explanation.clone(),
                    purposes: reviewed.item.purposes.clone(),
                    importance: reviewed.item.importance,
                    topic_ids: reviewed.item.topic_ids.clone(),
                    evidence: reviewed
                        .item
                        .evidence
                        .iter()
                        .map(|evidence| DocumentEvidence {
                            resource_id: evidence.resource_id.clone(),
                            resource_title: None,
                            session_id: evidence.session_id.clone(),
                            page_number: evidence.page_number,
                            start_ms: evidence.start_ms,
                            end_ms: evidence.end_ms,
                            quote_or_excerpt: evidence.quote_or_excerpt.clone(),
                        })
                        .collect(),
                });
            }
            if !items.is_empty() {
                sections.push(DocumentSection {
                    category,
                    title: category.label().to_owned(),
                    items,
                });
            }
        }
        if sections.iter().flat_map(|section| &section.items).count() == 0 {
            return Err(ExportError::EmptySelection);
        }
        Ok(Self {
            document_schema_version: 2,
            metadata,
            profile: options.profile,
            detail_level: options.detail_level,
            selected_categories,
            sections,
        })
    }
}
