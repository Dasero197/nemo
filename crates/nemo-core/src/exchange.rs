//! Contrats d'échange de données entre vaults (packages `nemo export` / `nemo import`).
//!
//! L'échange manipule des lignes portables : un objet JSON par ligne, dont les colonnes
//! sont celles de la table. Les identifiants UUIDv7 d'origine sont conservés ; seules les
//! colonnes de rattachement sont remappées par l'application avant l'écriture.
use serde::{Deserialize, Serialize};

use crate::CoreResult;

/// Ligne portable : colonnes de la table et leurs valeurs JSON (texte, nombre ou nul).
pub type ExchangeRow = serde_json::Map<String, serde_json::Value>;

/// Tables qu'un package peut transporter, dans l'ordre d'insertion (parents d'abord).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExchangeTable {
    AcademicYears,
    Courses,
    Sessions,
    Materials,
    SessionMaterials,
    ProcessingJobs,
    ProcessingRuns,
    Topics,
    TopicRelations,
    SessionTopics,
    MaterialTopics,
    QuizQuestions,
    QuestionVersions,
    QuizOptions,
    QuestionTopics,
    QuestionEvidence,
    SearchDocuments,
}

impl ExchangeTable {
    /// Toutes les tables, dans l'ordre d'insertion.
    pub const ALL: [Self; 17] = [
        Self::AcademicYears,
        Self::Courses,
        Self::Sessions,
        Self::Materials,
        Self::SessionMaterials,
        Self::ProcessingJobs,
        Self::ProcessingRuns,
        Self::Topics,
        Self::TopicRelations,
        Self::SessionTopics,
        Self::MaterialTopics,
        Self::QuizQuestions,
        Self::QuestionVersions,
        Self::QuizOptions,
        Self::QuestionTopics,
        Self::QuestionEvidence,
        Self::SearchDocuments,
    ];

    /// Nom SQL de la table.
    #[must_use]
    pub const fn table_name(self) -> &'static str {
        match self {
            Self::AcademicYears => "academic_years",
            Self::Courses => "courses",
            Self::Sessions => "sessions",
            Self::Materials => "materials",
            Self::SessionMaterials => "session_materials",
            Self::ProcessingJobs => "processing_jobs",
            Self::ProcessingRuns => "processing_runs",
            Self::Topics => "topics",
            Self::TopicRelations => "topic_relations",
            Self::SessionTopics => "session_topics",
            Self::MaterialTopics => "material_topics",
            Self::QuizQuestions => "quiz_questions",
            Self::QuestionVersions => "question_versions",
            Self::QuizOptions => "quiz_options",
            Self::QuestionTopics => "question_topics",
            Self::QuestionEvidence => "question_evidence",
            Self::SearchDocuments => "search_documents",
        }
    }

    /// Type d'enregistrement dans un package.
    #[must_use]
    pub const fn entity_type(self) -> &'static str {
        match self {
            Self::AcademicYears => "academic_year",
            Self::Courses => "course",
            Self::Sessions => "session",
            Self::Materials => "material",
            Self::SessionMaterials => "session_material",
            Self::ProcessingJobs => "processing_job",
            Self::ProcessingRuns => "processing_run",
            Self::Topics => "topic",
            Self::TopicRelations => "topic_relation",
            Self::SessionTopics => "session_topic",
            Self::MaterialTopics => "material_topic",
            Self::QuizQuestions => "question",
            Self::QuestionVersions => "question_version",
            Self::QuizOptions => "question_option",
            Self::QuestionTopics => "question_topic",
            Self::QuestionEvidence => "question_evidence",
            Self::SearchDocuments => "search_document",
        }
    }

    /// Table d'un type d'enregistrement.
    #[must_use]
    pub fn from_entity_type(entity_type: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|table| table.entity_type() == entity_type)
    }

    /// Colonnes de la clé primaire (ou d'unicité pour les liens).
    #[must_use]
    pub const fn key_columns(self) -> &'static [&'static str] {
        match self {
            Self::SessionMaterials => &["session_id", "material_id"],
            Self::SessionTopics => &["session_id", "topic_id"],
            Self::MaterialTopics => &["material_id", "topic_id"],
            Self::QuestionTopics => &["question_id", "topic_id"],
            Self::QuestionEvidence => {
                &["question_id", "material_id", "page_number", "start_ms", "end_ms"]
            }
            Self::SearchDocuments => &["target_type", "target_id"],
            _ => &["id"],
        }
    }
}

/// Identifiant stable d'une ligne : valeurs de sa clé jointes par `~`.
#[must_use]
pub fn exchange_row_key(table: ExchangeTable, row: &ExchangeRow) -> String {
    table
        .key_columns()
        .iter()
        .map(|column| match row.get(*column) {
            Some(serde_json::Value::String(value)) => value.clone(),
            Some(serde_json::Value::Null) | None => "-".to_owned(),
            Some(other) => other.to_string(),
        })
        .collect::<Vec<_>>()
        .join("~")
}

/// Provenance d'une entité créée par un import.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EntityOrigin {
    pub entity_type: String,
    pub local_id: String,
    pub origin_id: String,
}

/// Trace d'un package importé, pour l'idempotence et la provenance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportedPackage {
    pub import_id: String,
    pub package_id: String,
    pub archive_sha256: String,
    pub source_vault_id: String,
    pub scope_kind: String,
    pub root_origin_id: String,
    /// Contexte de destination (par exemple `course:<id>`), pour reconnaître un réimport.
    pub target_key: String,
    pub format_version: String,
    pub imported_at: String,
    pub report_json: String,
}

/// Lignes à insérer en une transaction, avec leur provenance.
#[derive(Debug, Clone, PartialEq)]
pub struct ExchangeBatch {
    /// Lignes dans l'ordre de [`ExchangeTable::ALL`].
    pub rows: Vec<(ExchangeTable, ExchangeRow)>,
    pub package: ImportedPackage,
    pub origins: Vec<EntityOrigin>,
    /// Ressources archivées dont l'import restaure l'original : elles redeviennent actives.
    pub reactivate_materials: Vec<String>,
    /// Originaux retirés localement dont le package complet restaure le contenu, dans la
    /// même transaction que l'enregistrement de l'import.
    pub restore_material_originals: Vec<String>,
}

/// Bilan d'écriture d'un lot.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct ExchangeApplied {
    pub inserted: usize,
    pub already_present: usize,
}

/// Port de lecture et d'écriture des lignes portables.
pub trait ExchangeRepository: Send + Sync {
    /// Lignes de `table` dont la colonne `column` vaut l'une des `values`. Le nom de
    /// colonne est vérifié contre le schéma réel.
    fn exchange_rows(
        &self,
        table: ExchangeTable,
        column: &str,
        values: &[String],
    ) -> CoreResult<Vec<ExchangeRow>>;

    /// Insère les lignes absentes (même clé) dans une transaction unique et enregistre le
    /// package importé. Une ligne déjà présente est laissée intacte. Les versions de
    /// question sont rejouées selon leur cycle de vie (brouillon, options, état final),
    /// puis la version active de chaque question est rétablie.
    fn exchange_apply(&self, batch: &ExchangeBatch) -> CoreResult<ExchangeApplied>;

    /// Imports déjà enregistrés pour ce package, du plus récent au plus ancien.
    fn imported_packages(&self, package_id: &str) -> CoreResult<Vec<ImportedPackage>>;

    /// Import validé en base sous cet identifiant, s'il existe.
    fn imported_package(&self, import_id: &str) -> CoreResult<Option<ImportedPackage>>;
}
