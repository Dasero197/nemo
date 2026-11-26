//! Modèle documentaire déterministe construit à partir d'un digest approuvé.
//!
//! Ce crate ne lit ni le vault ni SQLite et n'appelle aucun fournisseur IA.
//! `nemo-app` lui transmet les éléments et leurs états de revue ; ce crate
//! construit un catalogue, résout les filtres, normalise le document et rend
//! une source Typst déterministe sans compiler ni exécuter de templates.
#![forbid(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet, HashSet};

use nemo_llm::{DigestImportance, DigestItem, DigestItemKind, DigestPurpose};
use serde::{Deserialize, Serialize};
use thiserror::Error;

mod theme;
mod typst;

pub use theme::{
    ElementLayout, ElementTheme, MAX_THEME_TOML_BYTES, PageOrientation, PageTheme, PaperSize,
    PdfTheme, ThemeColors, ThemeIdentity, TypographyTheme,
};
pub use typst::{
    TypstTemplateModules, render_typst_source, render_typst_template_modules,
    typst_template_entry_point,
};

const MAX_FILTER_CATEGORIES: usize = 64;
const MAX_DOCUMENT_ITEMS: usize = 500;

/// Catégories publiques utilisables dans `--include` et `--exclude`.
/// Les identifiants sont stables et correspondent aux noms JSON des types v1/v2.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ElementCategory {
    CourseOutline,
    Section,
    Summary,
    Definition,
    Formula,
    Example,
    Exercise,
    ProfessorEmphasis,
    Uncertainty,
    GlossaryEntry,
    FlashcardDraft,
    QuestionDraft,
    EssentialPoint,
    ComprehensionQuestion,
    Application,
    KeyCommand,
    Comparison,
    ExamGuidance,
    RevisionChecklist,
}

impl ElementCategory {
    /// Identifiant CLI stable (snake_case).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::CourseOutline => "course_outline",
            Self::Section => "section",
            Self::Summary => "summary",
            Self::Definition => "definition",
            Self::Formula => "formula",
            Self::Example => "example",
            Self::Exercise => "exercise",
            Self::ProfessorEmphasis => "professor_emphasis",
            Self::Uncertainty => "uncertainty",
            Self::GlossaryEntry => "glossary_entry",
            Self::FlashcardDraft => "flashcard_draft",
            Self::QuestionDraft => "question_draft",
            Self::EssentialPoint => "essential_point",
            Self::ComprehensionQuestion => "comprehension_question",
            Self::Application => "application",
            Self::KeyCommand => "key_command",
            Self::Comparison => "comparison",
            Self::ExamGuidance => "exam_guidance",
            Self::RevisionChecklist => "revision_checklist",
        }
    }

    /// Libellé lisible pour le catalogue et les titres de section.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::CourseOutline => "Plan du cours",
            Self::Section => "Sections",
            Self::Summary => "Résumés",
            Self::Definition => "Définitions",
            Self::Formula => "Formules",
            Self::Example => "Exemples",
            Self::Exercise => "Exercices",
            Self::ProfessorEmphasis => "Points soulignés par le professeur",
            Self::Uncertainty => "Points à clarifier",
            Self::GlossaryEntry => "Glossaire",
            Self::FlashcardDraft => "Cartes mémoire proposées",
            Self::QuestionDraft => "Questions proposées",
            Self::EssentialPoint => "Points essentiels",
            Self::ComprehensionQuestion => "Questions de compréhension",
            Self::Application => "Applications pratiques",
            Self::KeyCommand => "Commandes clés",
            Self::Comparison => "Comparaisons",
            Self::ExamGuidance => "Préparation aux évaluations",
            Self::RevisionChecklist => "Listes de révision",
        }
    }

    fn from_kind(kind: DigestItemKind) -> Self {
        match kind {
            DigestItemKind::CourseOutline => Self::CourseOutline,
            DigestItemKind::Section => Self::Section,
            DigestItemKind::Summary => Self::Summary,
            DigestItemKind::Definition => Self::Definition,
            DigestItemKind::Formula => Self::Formula,
            DigestItemKind::Example => Self::Example,
            DigestItemKind::Exercise => Self::Exercise,
            DigestItemKind::ProfessorEmphasis => Self::ProfessorEmphasis,
            DigestItemKind::Uncertainty => Self::Uncertainty,
            DigestItemKind::GlossaryEntry => Self::GlossaryEntry,
            DigestItemKind::FlashcardDraft => Self::FlashcardDraft,
            DigestItemKind::QuestionDraft => Self::QuestionDraft,
            DigestItemKind::EssentialPoint => Self::EssentialPoint,
            DigestItemKind::ComprehensionQuestion => Self::ComprehensionQuestion,
            DigestItemKind::Application => Self::Application,
            DigestItemKind::KeyCommand => Self::KeyCommand,
            DigestItemKind::Comparison => Self::Comparison,
            DigestItemKind::ExamGuidance => Self::ExamGuidance,
            DigestItemKind::RevisionChecklist => Self::RevisionChecklist,
        }
    }

    fn parse(value: &str) -> Option<Self> {
        ALL_CATEGORIES.iter().copied().find(|category| category.as_str() == value)
    }
}

const ALL_CATEGORIES: [ElementCategory; 19] = [
    ElementCategory::CourseOutline,
    ElementCategory::Section,
    ElementCategory::Summary,
    ElementCategory::Definition,
    ElementCategory::Formula,
    ElementCategory::Example,
    ElementCategory::Exercise,
    ElementCategory::ProfessorEmphasis,
    ElementCategory::Uncertainty,
    ElementCategory::GlossaryEntry,
    ElementCategory::FlashcardDraft,
    ElementCategory::QuestionDraft,
    ElementCategory::EssentialPoint,
    ElementCategory::ComprehensionQuestion,
    ElementCategory::Application,
    ElementCategory::KeyCommand,
    ElementCategory::Comparison,
    ElementCategory::ExamGuidance,
    ElementCategory::RevisionChecklist,
];

/// Profil pédagogique appliqué avant les filtres explicites.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PdfProfile {
    Essential,
    Understanding,
    Practice,
    Exam,
    Complete,
}

impl PdfProfile {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Essential => "essential",
            Self::Understanding => "understanding",
            Self::Practice => "practice",
            Self::Exam => "exam",
            Self::Complete => "complete",
        }
    }

    /// Profil utilisé quand l'utilisateur ne précise aucun profil.
    #[must_use]
    pub fn default_profile() -> Self {
        match nemo_config::defaults().cli.pdf_build_profile.as_str() {
            "essential" => Self::Essential,
            "understanding" => Self::Understanding,
            "practice" => Self::Practice,
            "exam" => Self::Exam,
            "complete" => Self::Complete,
            _ => unreachable!("les defaults PDF sont validés avant leur exposition"),
        }
    }

    fn categories(self) -> BTreeSet<ElementCategory> {
        use ElementCategory as C;
        let categories: &[C] = match self {
            Self::Essential => {
                &[C::EssentialPoint, C::Definition, C::Formula, C::KeyCommand, C::ProfessorEmphasis]
            }
            Self::Understanding => &[
                C::CourseOutline,
                C::Section,
                C::Summary,
                C::Definition,
                C::Formula,
                C::Example,
                C::Comparison,
                C::ComprehensionQuestion,
                C::GlossaryEntry,
            ],
            Self::Practice => &[C::Example, C::Exercise, C::Application, C::KeyCommand, C::Formula],
            Self::Exam => &[
                C::EssentialPoint,
                C::Summary,
                C::Definition,
                C::Formula,
                C::ProfessorEmphasis,
                C::ComprehensionQuestion,
                C::ExamGuidance,
                C::RevisionChecklist,
                C::QuestionDraft,
                C::Example,
                C::Exercise,
            ],
            Self::Complete => &ALL_CATEGORIES,
        };
        categories.iter().copied().collect()
    }
}

/// Variante de contenu à utiliser sans modifier le contenu canonique.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DetailLevel {
    Compact,
    Standard,
    Detailed,
}

/// État de revue fourni par `nemo-app`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewState {
    Approved,
    Rejected,
    Pending,
    Unsupported,
}

/// Élément du digest associé à son état de revue courant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewedDigestItem {
    pub item: DigestItem,
    pub review_state: ReviewState,
}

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
}

/// Une entrée du catalogue ne compte que les éléments effectivement approuvés.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CatalogEntry {
    pub category: ElementCategory,
    pub label: String,
    pub approved_count: usize,
}

/// Catalogue dynamique d'un digest approuvé.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ElementCatalog {
    pub entries: Vec<CatalogEntry>,
    pub approved_item_count: usize,
    pub pending_item_count: usize,
    pub rejected_item_count: usize,
    pub unsupported_item_count: usize,
}

impl ElementCatalog {
    #[must_use]
    pub fn from_reviewed_items(items: &[ReviewedDigestItem]) -> Self {
        let mut counts = BTreeMap::<ElementCategory, usize>::new();
        let mut pending_item_count = 0_usize;
        let mut rejected_item_count = 0_usize;
        let mut unsupported_item_count = 0_usize;
        for reviewed in items {
            match reviewed.review_state {
                ReviewState::Approved => {
                    let category = ElementCategory::from_kind(reviewed.item.kind);
                    *counts.entry(category).or_default() += 1;
                }
                ReviewState::Rejected => rejected_item_count += 1,
                ReviewState::Pending => pending_item_count += 1,
                ReviewState::Unsupported => unsupported_item_count += 1,
            }
        }
        let approved_item_count = counts.values().sum();
        let entries = counts
            .into_iter()
            .map(|(category, approved_count)| CatalogEntry {
                category,
                label: category.label().to_owned(),
                approved_count,
            })
            .collect();
        Self {
            entries,
            approved_item_count,
            pending_item_count,
            rejected_item_count,
            unsupported_item_count,
        }
    }

    #[must_use]
    pub fn contains(&self, category: ElementCategory) -> bool {
        self.entries.iter().any(|entry| entry.category == category)
    }

    #[must_use]
    pub fn count(&self, category: ElementCategory) -> usize {
        self.entries
            .iter()
            .find(|entry| entry.category == category)
            .map_or(0, |entry| entry.approved_count)
    }
}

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
                _ => unreachable!("les defaults PDF sont validés avant leur exposition"),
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
        let requested = self.include.as_ref().or(self.exclude.as_ref());
        if let Some(categories) = requested {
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
    if categories.is_empty() || categories.len() > MAX_FILTER_CATEGORIES {
        return Err(ExportError::InvalidCategoryList);
    }
    let mut seen = HashSet::with_capacity(categories.len());
    for category in categories {
        if !seen.insert(*category) {
            return Err(ExportError::DuplicateCategory(category.as_str().to_owned()));
        }
    }
    Ok(())
}

fn validate_metadata(metadata: &DocumentMetadata) -> Result<(), ExportError> {
    if metadata.title.trim().is_empty()
        || metadata.title.chars().count() > 512
        || metadata.digest_run_ref.trim().is_empty()
        || metadata.digest_run_ref.chars().count() > 128
        || !nemo_llm::supports_digest_schema_version(metadata.digest_schema_version)
    {
        return Err(ExportError::InvalidMetadata);
    }
    for optional in [&metadata.course_title, &metadata.session_title, &metadata.session_date] {
        if optional.as_ref().is_some_and(|value| value.chars().count() > 512) {
            return Err(ExportError::InvalidMetadata);
        }
    }
    Ok(())
}

fn parse_category_list(value: &str) -> Result<Vec<ElementCategory>, ExportError> {
    if value.split(',').nth(MAX_FILTER_CATEGORIES).is_some() {
        return Err(ExportError::InvalidCategoryList);
    }
    let mut categories = Vec::new();
    let mut seen = HashSet::new();
    for (index, part) in value.split(',').enumerate() {
        if index >= MAX_FILTER_CATEGORIES {
            return Err(ExportError::InvalidCategoryList);
        }
        let normalized = part.trim();
        if normalized.is_empty() {
            return Err(ExportError::InvalidCategoryList);
        }
        let category = ElementCategory::parse(normalized)
            .ok_or_else(|| ExportError::UnknownCategory(normalized.to_owned()))?;
        if !seen.insert(category) {
            return Err(ExportError::DuplicateCategory(category.as_str().to_owned()));
        }
        categories.push(category);
    }
    if categories.is_empty() {
        return Err(ExportError::InvalidCategoryList);
    }
    Ok(categories)
}

/// Élément du document normalisé, indépendant du digest et du stockage.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DocumentItem {
    pub id: String,
    pub category: ElementCategory,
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

/// Erreurs de sélection et de normalisation, sans dépendance au CLI.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum ExportError {
    #[error("--include et --exclude sont mutuellement exclusifs")]
    MutuallyExclusiveFilters,
    #[error("liste de catégories vide, mal formée ou trop longue")]
    InvalidCategoryList,
    #[error("catégorie inconnue : {0}")]
    UnknownCategory(String),
    #[error("catégorie dupliquée : {0}")]
    DuplicateCategory(String),
    #[error("catégorie du digest absente ou non approuvée : {0}")]
    CategoryUnavailable(String),
    #[error("la sélection ne contient aucun élément exportable")]
    EmptySelection,
    #[error("trop d'éléments pour un document (maximum {MAX_DOCUMENT_ITEMS})")]
    TooManyItems,
    #[error("métadonnées du document invalides")]
    InvalidMetadata,
    #[error("identifiant d'élément dupliqué : {0}")]
    DuplicateItemId(String),
    #[error("thème PDF invalide : {0}")]
    InvalidTheme(String),
    #[error("document normalisé invalide : {0}")]
    InvalidDocument(String),
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used)]

    use super::*;
    use nemo_llm::DigestEvidence;

    fn item(id: &str, kind: DigestItemKind, content: &str) -> DigestItem {
        DigestItem {
            id: id.to_owned(),
            kind,
            content: content.to_owned(),
            review_state: nemo_llm::DigestReviewState::NeedsReview,
            topic_ids: vec!["topic-1".to_owned()],
            evidence: vec![DigestEvidence {
                resource_id: "resource-1".to_owned(),
                session_id: Some("session-1".to_owned()),
                page_number: Some(3),
                start_ms: None,
                end_ms: None,
                quote_or_excerpt: Some("extrait source".to_owned()),
            }],
            latex: None,
            explanation: None,
            purposes: vec![DigestPurpose::Understand],
            importance: Some(DigestImportance::Important),
            presentation: None,
        }
    }

    fn reviewed(id: &str, kind: DigestItemKind, state: ReviewState) -> ReviewedDigestItem {
        ReviewedDigestItem { item: item(id, kind, &format!("contenu {id}")), review_state: state }
    }

    fn metadata() -> DocumentMetadata {
        DocumentMetadata {
            title: "Support de cours".to_owned(),
            course_title: Some("Mathématiques".to_owned()),
            session_title: Some("Séance 1".to_owned()),
            session_date: Some("2026-11-17".to_owned()),
            digest_run_ref: "run-123".to_owned(),
            digest_schema_version: 2,
            review_revision: 4,
        }
    }

    #[test]
    fn catalogue_is_dynamic_and_counts_only_approved_items() {
        let items = vec![
            reviewed("a", DigestItemKind::Definition, ReviewState::Approved),
            reviewed("b", DigestItemKind::Definition, ReviewState::Approved),
            reviewed("c", DigestItemKind::Formula, ReviewState::Pending),
            reviewed("d", DigestItemKind::Example, ReviewState::Rejected),
            reviewed("e", DigestItemKind::Application, ReviewState::Unsupported),
        ];
        let catalog = ElementCatalog::from_reviewed_items(&items);
        assert_eq!(catalog.approved_item_count, 2);
        assert_eq!(catalog.pending_item_count, 1);
        assert_eq!(catalog.rejected_item_count, 1);
        assert_eq!(catalog.unsupported_item_count, 1);
        assert_eq!(catalog.entries.len(), 1);
        assert_eq!(catalog.count(ElementCategory::Definition), 2);
        assert_eq!(catalog.count(ElementCategory::Formula), 0);
    }

    #[test]
    fn all_five_profiles_are_named_and_default_is_understanding() {
        assert_eq!(PdfProfile::Essential.as_str(), "essential");
        assert_eq!(PdfProfile::Understanding.as_str(), "understanding");
        assert_eq!(PdfProfile::Practice.as_str(), "practice");
        assert_eq!(PdfProfile::Exam.as_str(), "exam");
        assert_eq!(PdfProfile::Complete.as_str(), "complete");
        assert_eq!(PdfProfile::default_profile(), PdfProfile::Understanding);
    }

    #[test]
    fn every_digest_kind_has_a_stable_public_category_identifier() {
        let cases = [
            (DigestItemKind::CourseOutline, "course_outline"),
            (DigestItemKind::Section, "section"),
            (DigestItemKind::Summary, "summary"),
            (DigestItemKind::Definition, "definition"),
            (DigestItemKind::Formula, "formula"),
            (DigestItemKind::Example, "example"),
            (DigestItemKind::Exercise, "exercise"),
            (DigestItemKind::ProfessorEmphasis, "professor_emphasis"),
            (DigestItemKind::Uncertainty, "uncertainty"),
            (DigestItemKind::GlossaryEntry, "glossary_entry"),
            (DigestItemKind::FlashcardDraft, "flashcard_draft"),
            (DigestItemKind::QuestionDraft, "question_draft"),
            (DigestItemKind::EssentialPoint, "essential_point"),
            (DigestItemKind::ComprehensionQuestion, "comprehension_question"),
            (DigestItemKind::Application, "application"),
            (DigestItemKind::KeyCommand, "key_command"),
            (DigestItemKind::Comparison, "comparison"),
            (DigestItemKind::ExamGuidance, "exam_guidance"),
            (DigestItemKind::RevisionChecklist, "revision_checklist"),
        ];
        for (kind, expected) in cases {
            assert_eq!(ElementCategory::from_kind(kind).as_str(), expected);
            assert_eq!(ElementCategory::parse(expected), Some(ElementCategory::from_kind(kind)));
        }
    }

    #[test]
    fn profiles_intersect_the_dynamic_catalogue_without_requiring_missing_types() {
        let items = vec![
            reviewed("a", DigestItemKind::Definition, ReviewState::Approved),
            reviewed("b", DigestItemKind::Application, ReviewState::Approved),
            reviewed("c", DigestItemKind::QuestionDraft, ReviewState::Approved),
        ];
        let catalog = ElementCatalog::from_reviewed_items(&items);
        let essential = SelectionOptions {
            profile: PdfProfile::Essential,
            include: None,
            exclude: None,
            detail_level: DetailLevel::Standard,
        };
        assert_eq!(
            essential.resolve(&catalog).expect("resolved"),
            vec![ElementCategory::Definition]
        );
        let complete = SelectionOptions {
            profile: PdfProfile::Complete,
            include: None,
            exclude: None,
            detail_level: DetailLevel::Standard,
        };
        assert_eq!(
            complete.resolve(&catalog).expect("resolved"),
            vec![
                ElementCategory::Definition,
                ElementCategory::QuestionDraft,
                ElementCategory::Application
            ]
        );
    }

    #[test]
    fn resolve_revalidates_publicly_constructed_options() {
        let catalog = ElementCatalog::from_reviewed_items(&[reviewed(
            "a",
            DigestItemKind::Definition,
            ReviewState::Approved,
        )]);
        let both = SelectionOptions {
            profile: PdfProfile::Complete,
            include: Some(vec![ElementCategory::Definition]),
            exclude: Some(vec![ElementCategory::Formula]),
            detail_level: DetailLevel::Standard,
        };
        assert_eq!(both.resolve(&catalog), Err(ExportError::MutuallyExclusiveFilters));
        let empty = SelectionOptions {
            profile: PdfProfile::Complete,
            include: Some(Vec::new()),
            exclude: None,
            detail_level: DetailLevel::Standard,
        };
        assert_eq!(empty.resolve(&catalog), Err(ExportError::InvalidCategoryList));
    }

    #[test]
    fn include_replaces_profile_and_is_resolved_in_stable_order() {
        let items = vec![
            reviewed("a", DigestItemKind::Formula, ReviewState::Approved),
            reviewed("b", DigestItemKind::Definition, ReviewState::Approved),
        ];
        let catalog = ElementCatalog::from_reviewed_items(&items);
        let options = SelectionOptions::parse(
            PdfProfile::Exam,
            Some("formula,definition"),
            None,
            DetailLevel::Standard,
        )
        .expect("valid selection");
        assert_eq!(
            options.resolve(&catalog).expect("resolved"),
            vec![ElementCategory::Definition, ElementCategory::Formula]
        );
    }

    #[test]
    fn exclude_removes_categories_from_profile() {
        let items = vec![
            reviewed("a", DigestItemKind::Definition, ReviewState::Approved),
            reviewed("b", DigestItemKind::Formula, ReviewState::Approved),
            reviewed("c", DigestItemKind::Example, ReviewState::Approved),
        ];
        let catalog = ElementCatalog::from_reviewed_items(&items);
        let options = SelectionOptions::parse(
            PdfProfile::Understanding,
            None,
            Some("formula"),
            DetailLevel::Standard,
        )
        .expect("valid selection");
        assert_eq!(
            options.resolve(&catalog).expect("resolved"),
            vec![ElementCategory::Definition, ElementCategory::Example]
        );
    }

    #[test]
    fn include_and_exclude_are_mutually_exclusive() {
        assert_eq!(
            SelectionOptions::parse(
                PdfProfile::Complete,
                Some("definition"),
                Some("formula"),
                DetailLevel::Standard,
            ),
            Err(ExportError::MutuallyExclusiveFilters)
        );
    }

    #[test]
    fn rejects_unknown_duplicate_empty_and_unavailable_categories() {
        assert!(matches!(
            SelectionOptions::parse(
                PdfProfile::Complete,
                Some("not_real"),
                None,
                DetailLevel::Standard
            ),
            Err(ExportError::UnknownCategory(_))
        ));
        assert_eq!(
            SelectionOptions::parse(
                PdfProfile::Complete,
                Some("definition,definition"),
                None,
                DetailLevel::Standard
            ),
            Err(ExportError::DuplicateCategory("definition".to_owned()))
        );
        assert_eq!(
            SelectionOptions::parse(
                PdfProfile::Complete,
                Some("definition,,formula"),
                None,
                DetailLevel::Standard
            ),
            Err(ExportError::InvalidCategoryList)
        );
        let catalog = ElementCatalog::from_reviewed_items(&[reviewed(
            "a",
            DigestItemKind::Definition,
            ReviewState::Approved,
        )]);
        let options = SelectionOptions::parse(
            PdfProfile::Complete,
            Some("formula"),
            None,
            DetailLevel::Standard,
        )
        .expect("syntactically valid");
        assert_eq!(
            options.resolve(&catalog),
            Err(ExportError::CategoryUnavailable("formula".to_owned()))
        );
    }

    #[test]
    fn rejects_filter_lists_over_limit_and_whitespace_only_entries() {
        let too_many = std::iter::repeat_n("definition", MAX_FILTER_CATEGORIES + 1)
            .collect::<Vec<_>>()
            .join(",");
        assert_eq!(
            SelectionOptions::parse(
                PdfProfile::Complete,
                Some(&too_many),
                None,
                DetailLevel::Standard
            ),
            Err(ExportError::InvalidCategoryList)
        );
        assert_eq!(
            SelectionOptions::parse(
                PdfProfile::Complete,
                Some("definition,  "),
                None,
                DetailLevel::Standard
            ),
            Err(ExportError::InvalidCategoryList)
        );
    }

    #[test]
    fn refuses_export_when_profile_or_exclusions_leave_no_approved_items() {
        let items = vec![reviewed("a", DigestItemKind::Exercise, ReviewState::Approved)];
        let catalog = ElementCatalog::from_reviewed_items(&items);
        let options = SelectionOptions::default();
        assert_eq!(options.resolve(&catalog), Err(ExportError::EmptySelection));
        let items = vec![reviewed("a", DigestItemKind::Definition, ReviewState::Approved)];
        let catalog = ElementCatalog::from_reviewed_items(&items);
        let options = SelectionOptions::parse(
            PdfProfile::Understanding,
            None,
            Some("definition"),
            DetailLevel::Standard,
        )
        .expect("valid");
        assert_eq!(options.resolve(&catalog), Err(ExportError::EmptySelection));
    }

    #[test]
    fn compact_and_detailed_variants_fall_back_to_canonical_content() {
        let mut digest_item = item("a", DigestItemKind::Definition, "contenu canonique");
        digest_item.presentation = Some(nemo_llm::DigestItemPresentation {
            compact: Some("version courte".to_owned()),
            detailed: Some("version développée".to_owned()),
        });
        let source =
            vec![ReviewedDigestItem { item: digest_item, review_state: ReviewState::Approved }];
        for (level, expected) in [
            (DetailLevel::Compact, "version courte"),
            (DetailLevel::Standard, "contenu canonique"),
            (DetailLevel::Detailed, "version développée"),
        ] {
            let options = SelectionOptions {
                profile: PdfProfile::Understanding,
                include: Some(vec![ElementCategory::Definition]),
                exclude: None,
                detail_level: level,
            };
            let document = ApprovedDigestDocument::build(metadata(), &source, &options)
                .expect("document construit");
            let rendered_item = &document.sections[0].items[0];
            assert_eq!(rendered_item.content, expected);
            assert_eq!(rendered_item.canonical_content, "contenu canonique");
        }
    }

    #[test]
    fn detail_variants_never_rewrite_key_commands() {
        let mut command = item("a", DigestItemKind::KeyCommand, "nemo digest run");
        command.presentation = Some(nemo_llm::DigestItemPresentation {
            compact: Some("digest run".to_owned()),
            detailed: Some("lance la génération du digest".to_owned()),
        });
        let source =
            vec![ReviewedDigestItem { item: command, review_state: ReviewState::Approved }];
        let options = SelectionOptions {
            profile: PdfProfile::Practice,
            include: Some(vec![ElementCategory::KeyCommand]),
            exclude: None,
            detail_level: DetailLevel::Compact,
        };
        let document = ApprovedDigestDocument::build(metadata(), &source, &options)
            .expect("document construit");
        assert_eq!(document.sections[0].items[0].content, "nemo digest run");
        assert_eq!(document.sections[0].items[0].canonical_content, "nemo digest run");
    }

    #[test]
    fn absent_variant_falls_back_to_canonical_content() {
        let source = vec![reviewed("a", DigestItemKind::Definition, ReviewState::Approved)];
        let options = SelectionOptions {
            profile: PdfProfile::Understanding,
            include: Some(vec![ElementCategory::Definition]),
            exclude: None,
            detail_level: DetailLevel::Detailed,
        };
        let document = ApprovedDigestDocument::build(metadata(), &source, &options)
            .expect("document construit");
        assert_eq!(document.sections[0].items[0].content, "contenu a");
    }

    #[test]
    fn normalized_document_contains_only_approved_selected_items_and_keeps_evidence() {
        let source = vec![
            reviewed("approved", DigestItemKind::Definition, ReviewState::Approved),
            reviewed("pending", DigestItemKind::Definition, ReviewState::Pending),
            reviewed("rejected", DigestItemKind::Definition, ReviewState::Rejected),
            reviewed("formula", DigestItemKind::Formula, ReviewState::Approved),
        ];
        let options = SelectionOptions {
            profile: PdfProfile::Complete,
            include: Some(vec![ElementCategory::Definition]),
            exclude: None,
            detail_level: DetailLevel::Standard,
        };
        let document = ApprovedDigestDocument::build(metadata(), &source, &options)
            .expect("document construit");
        assert_eq!(document.sections.len(), 1);
        assert_eq!(document.sections[0].items.len(), 1);
        let output = &document.sections[0].items[0];
        assert_eq!(output.id, "approved");
        assert_eq!(output.evidence[0].resource_id, "resource-1");
        assert_eq!(output.evidence[0].page_number, Some(3));
        assert_eq!(output.topic_ids, vec!["topic-1"]);
    }

    #[test]
    fn document_model_round_trips_as_json() {
        let source = vec![reviewed("a", DigestItemKind::Definition, ReviewState::Approved)];
        let options = SelectionOptions {
            profile: PdfProfile::Understanding,
            include: Some(vec![ElementCategory::Definition]),
            exclude: None,
            detail_level: DetailLevel::Standard,
        };
        let document = ApprovedDigestDocument::build(metadata(), &source, &options)
            .expect("document construit");
        let serialized = serde_json::to_vec(&document).expect("serialization");
        let decoded: ApprovedDigestDocument =
            serde_json::from_slice(&serialized).expect("désérialisation");
        assert_eq!(decoded, document);
    }

    #[test]
    fn invalid_metadata_and_duplicate_item_ids_are_rejected() {
        let source = vec![
            reviewed("duplicate", DigestItemKind::Definition, ReviewState::Approved),
            reviewed("duplicate", DigestItemKind::Formula, ReviewState::Approved),
        ];
        let options = SelectionOptions {
            profile: PdfProfile::Complete,
            include: Some(vec![ElementCategory::Definition]),
            exclude: None,
            detail_level: DetailLevel::Standard,
        };
        assert_eq!(
            ApprovedDigestDocument::build(metadata(), &source, &options),
            Err(ExportError::DuplicateItemId("duplicate".to_owned()))
        );
        let mut invalid = metadata();
        invalid.digest_schema_version = 99;
        let source = vec![reviewed("a", DigestItemKind::Definition, ReviewState::Approved)];
        assert_eq!(
            ApprovedDigestDocument::build(invalid, &source, &options),
            Err(ExportError::InvalidMetadata)
        );
    }

    #[test]
    fn document_item_limit_is_enforced() {
        let items = (0..=MAX_DOCUMENT_ITEMS)
            .map(|index| {
                reviewed(&index.to_string(), DigestItemKind::Definition, ReviewState::Approved)
            })
            .collect::<Vec<_>>();
        let options = SelectionOptions {
            profile: PdfProfile::Complete,
            include: Some(vec![ElementCategory::Definition]),
            exclude: None,
            detail_level: DetailLevel::Standard,
        };
        assert_eq!(
            ApprovedDigestDocument::build(metadata(), &items, &options),
            Err(ExportError::TooManyItems)
        );
    }
}
