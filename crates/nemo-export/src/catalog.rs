use std::collections::{BTreeMap, BTreeSet};

use nemo_domain::digest::{DigestItem, DigestItemKind};
use serde::{Deserialize, Serialize};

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
    Principle,
    Prerequisite,
    TheoremOrLaw,
    Assumption,
    ProofOutline,
    Algorithm,
    Procedure,
    WorkflowStep,
    CaseStudy,
    Counterexample,
    Analogy,
    Limitation,
    TradeOff,
    CommonPitfall,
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
            Self::Principle => "principle",
            Self::Prerequisite => "prerequisite",
            Self::TheoremOrLaw => "theorem_or_law",
            Self::Assumption => "assumption",
            Self::ProofOutline => "proof_outline",
            Self::Algorithm => "algorithm",
            Self::Procedure => "procedure",
            Self::WorkflowStep => "workflow_step",
            Self::CaseStudy => "case_study",
            Self::Counterexample => "counterexample",
            Self::Analogy => "analogy",
            Self::Limitation => "limitation",
            Self::TradeOff => "trade_off",
            Self::CommonPitfall => "common_pitfall",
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
            Self::Principle => "Principes fondamentaux",
            Self::Prerequisite => "Prérequis",
            Self::TheoremOrLaw => "Théorèmes et lois",
            Self::Assumption => "Hypothèses",
            Self::ProofOutline => "Ébauches de démonstration",
            Self::Algorithm => "Algorithmes",
            Self::Procedure => "Procédures",
            Self::WorkflowStep => "Étapes de workflow",
            Self::CaseStudy => "Études de cas",
            Self::Counterexample => "Contre-exemples",
            Self::Analogy => "Analogies",
            Self::Limitation => "Limites",
            Self::TradeOff => "Compromis",
            Self::CommonPitfall => "Pièges courants",
        }
    }

    pub(crate) fn from_kind(kind: DigestItemKind) -> Self {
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
            DigestItemKind::Principle => Self::Principle,
            DigestItemKind::Prerequisite => Self::Prerequisite,
            DigestItemKind::TheoremOrLaw => Self::TheoremOrLaw,
            DigestItemKind::Assumption => Self::Assumption,
            DigestItemKind::ProofOutline => Self::ProofOutline,
            DigestItemKind::Algorithm => Self::Algorithm,
            DigestItemKind::Procedure => Self::Procedure,
            DigestItemKind::WorkflowStep => Self::WorkflowStep,
            DigestItemKind::CaseStudy => Self::CaseStudy,
            DigestItemKind::Counterexample => Self::Counterexample,
            DigestItemKind::Analogy => Self::Analogy,
            DigestItemKind::Limitation => Self::Limitation,
            DigestItemKind::TradeOff => Self::TradeOff,
            DigestItemKind::CommonPitfall => Self::CommonPitfall,
        }
    }

    pub(crate) fn parse(value: &str) -> Option<Self> {
        ALL_CATEGORIES.iter().copied().find(|category| category.as_str() == value)
    }
}

pub(crate) const ALL_CATEGORIES: [ElementCategory; 33] = [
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
    ElementCategory::Principle,
    ElementCategory::Prerequisite,
    ElementCategory::TheoremOrLaw,
    ElementCategory::Assumption,
    ElementCategory::ProofOutline,
    ElementCategory::Algorithm,
    ElementCategory::Procedure,
    ElementCategory::WorkflowStep,
    ElementCategory::CaseStudy,
    ElementCategory::Counterexample,
    ElementCategory::Analogy,
    ElementCategory::Limitation,
    ElementCategory::TradeOff,
    ElementCategory::CommonPitfall,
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

    pub(crate) fn categories(self) -> BTreeSet<ElementCategory> {
        use ElementCategory as C;
        let categories: &[C] = match self {
            Self::Essential => &[
                C::EssentialPoint,
                C::Definition,
                C::Formula,
                C::KeyCommand,
                C::ProfessorEmphasis,
                C::Principle,
                C::TheoremOrLaw,
            ],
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
                C::Principle,
                C::Prerequisite,
                C::TheoremOrLaw,
                C::Assumption,
                C::ProofOutline,
                C::CaseStudy,
                C::Counterexample,
                C::Analogy,
                C::Limitation,
                C::TradeOff,
                C::CommonPitfall,
            ],
            Self::Practice => &[
                C::Example,
                C::Exercise,
                C::Application,
                C::KeyCommand,
                C::Formula,
                C::Algorithm,
                C::Procedure,
                C::WorkflowStep,
                C::CaseStudy,
                C::CommonPitfall,
            ],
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
                C::Principle,
                C::Prerequisite,
                C::TheoremOrLaw,
                C::Limitation,
                C::TradeOff,
                C::CommonPitfall,
                C::Counterexample,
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
