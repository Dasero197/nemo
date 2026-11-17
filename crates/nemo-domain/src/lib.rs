//! Types métier de Nemo. Ce crate ne dépend d'aucune infrastructure.
#![forbid(unsafe_code)]

mod entities;
mod error;
mod ids;
mod processing;
mod review;

pub use entities::{
    AcademicYear, Course, CourseStatus, JobState, Material, MediaKind, Session, SessionStatus,
    SourceKind, Topic, TopicRelation, TopicRelationKind, TopicRelationOrigin, TopicReviewState,
    TopicSuggestion, TopicSuggestionEvidence, TopicSuggestionState,
    TopicSuggestionReviewAction, TopicSuggestionReviewActionKind, QuestionType, QuestionOption,
    QuestionEvidence, QuestionPayload, QuestionState, QuestionVersionState, QuizQuestion, QuestionVersion,
    QuestionVersionReviewAction, QuestionVersionReviewActionKind,
};
pub use error::DomainError;
pub use review::{ReviewIteration, ReviewIterationItem, ReviewIterationState, ReviewOption};
pub use ids::{
    CourseId, JobId, MaterialId, QuestionId, QuestionVersionId, QuizPlanId, QuizSessionId, ReviewIterationId, RunId, SessionId, TopicId,
    TopicRelationId, TopicSuggestionId, YearId, short_ref_from_str,
};
pub use processing::{
    DEFAULT_MAX_JOB_ATTEMPTS, ProcessingFailure, ProcessingJob, ProcessingJobType,
    ProcessingRun, ProcessingRunState, ProcessingStage, ProcessingTarget, RunMetadata,
    RunValidationState,
};
