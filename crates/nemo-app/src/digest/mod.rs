//! Fondations déterministes du pipeline de digest.
//!
//! La planification reste indépendante des fournisseurs LLM. Elle référence les
//! extraits immuables du paquet préparé et ne copie pas leur contenu.

mod map;
mod orchestration;
mod persistence;
mod planner;
mod reduce;
mod reduce_persistence;
mod segmentation;

use serde::{Deserialize, Serialize};

/// Niveau pédagogique demandé au générateur ; la couverture reste bornée par les sources.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DigestDetailLevel {
    Concise,
    Standard,
    #[default]
    Detailed,
}

impl DigestDetailLevel {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Concise => "concise",
            Self::Standard => "standard",
            Self::Detailed => "detailed",
        }
    }

    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "concise" => Some(Self::Concise),
            "standard" => Some(Self::Standard),
            "detailed" => Some(Self::Detailed),
            _ => None,
        }
    }
}

pub use map::{DigestMapExecution, build_digest_map_request, execute_digest_map_unit};
pub(crate) use map::{
    DigestMapExecutionOptions, execute_digest_map_unit_with_output_budget_and_capture,
    normalize_optional_map_evidence_excerpts, validate_map_fragment_evidence_against_request,
};
pub(crate) use orchestration::is_output_budget_retry_candidate;
pub use orchestration::{
    DIGEST_MAP_REDUCE_ORCHESTRATOR_VERSION, DigestGenerationMode, DigestMapReduceInput,
    execute_digest_map_reduce, select_digest_generation_mode,
    validate_existing_digest_reduce_checkpoints,
};
pub use persistence::{
    DIGEST_PIPELINE_MANIFEST_SCHEMA_VERSION, DigestMapUnitStatus, DigestPipelineManifest,
    DigestPipelineStatus, DigestPipelineStore, DigestPipelineUnitCheckpoint,
};
#[cfg(test)]
pub(crate) use planner::build_digest_generation_plan;
pub(crate) use planner::build_digest_generation_plan_for_safe_requests_with_instructions;
pub(crate) use planner::estimate_work_unit_tokens_for_profile;
pub use planner::{
    DIGEST_TOKEN_ESTIMATOR, DigestGenerationPlan, DigestPlanConfiguration, DigestWorkUnit,
    DigestWorkUnitInput, build_digest_generation_plan_for_safe_requests,
};
pub use reduce::{
    DIGEST_REDUCE_PLAN_SCHEMA_VERSION, DIGEST_REDUCE_PROMPT_VERSION, DIGEST_REDUCE_TOKEN_ESTIMATOR,
    DigestReduceChild, DigestReduceConfiguration, DigestReduceExecution, DigestReducePlan,
    DigestReduceWorkUnit, build_digest_reduce_plan, build_digest_reduce_request,
    digest_reduce_plan_schema, execute_digest_reduce_unit, finalize_digest_fragments,
};
pub(crate) use reduce::{
    DigestReduceExecutionOptions, execute_digest_reduce_unit_with_output_budget_and_capture,
    validate_reduce_request_against_context, validate_reduced_fragment,
};
pub use reduce_persistence::DigestReduceLevelStore;
#[cfg(test)]
pub(crate) use segmentation::split_semantic_text_by_chars;
