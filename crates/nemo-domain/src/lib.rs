//! Types métier de Nemo. Ce crate ne dépend d'aucune infrastructure.
#![forbid(unsafe_code)]

pub mod digest;
mod entities;
mod error;
mod ids;
mod page_ranges;
mod processing;
mod review;
mod text;

pub use entities::{
    AcademicYear, Course, CourseStatus, CourseTranscriptionProfile, JobState, Material, MediaKind,
    QuestionAnswerStatus, QuestionEvidence, QuestionOption, QuestionOrigin, QuestionPayload,
    QuestionState, QuestionType, QuestionVersion, QuestionVersionReviewAction,
    QuestionVersionReviewActionKind, QuestionVersionState, QuizQuestion, Session, SessionStatus,
    SourceKind, Topic, TopicRelation, TopicRelationKind, TopicRelationOrigin, TopicReviewState,
    TopicSuggestion, TopicSuggestionEvidence, TopicSuggestionReviewAction,
    TopicSuggestionReviewActionKind, TopicSuggestionState,
};
pub use error::DomainError;
pub use ids::{
    CourseId, JobId, MaterialId, QuestionId, QuestionVersionId, QuizPlanId, QuizSessionId,
    ReviewIterationId, RunId, SessionId, TopicId, TopicRelationId, TopicSuggestionId, YearId,
    short_ref_from_str,
};
pub use page_ranges::{PageRange, PageRanges, PageSelection};
pub use processing::{
    ProcessingFailure, ProcessingJob, ProcessingJobType, ProcessingRun, ProcessingRunState,
    ProcessingStage, ProcessingTarget, RunMetadata, RunValidationState,
};
pub use review::{ReviewIteration, ReviewIterationItem, ReviewIterationState, ReviewOption};
pub use text::{
    MAX_LEXICON_TERM_CHARS, clean_lexicon_term, has_disallowed_text_char, is_invisible_format,
    is_joiner_or_selector, is_usable_lexicon_term, is_without_glyph, lexicon_key,
    strip_invisible_format,
};
