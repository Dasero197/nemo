//! Tests du cycle de vie Digest, répartis par thème dans `digest_context_tests/`.

use super::*;
use std::path::PathBuf;

use super::{
    DIGEST_PROMPT_VERSION, DigestContextChunk, DigestPreparedPacket, NemoApp,
    build_digest_user_prompt_with_instructions, digest_evidence_sources, read_regular_file_limited,
    resolve_digest_chunk_evidence, split_context_text, split_transcription_context,
    validate_digest_topics,
};
use chrono::{NaiveDate, Utc};
use nemo_ai::{
    LlmError, LlmProvider, ProviderCapabilities, ProviderKind, ProviderProfile, StructuredRequest,
    StructuredResponse, TokenUsage,
};
use nemo_core::TranscriptionSegment;
use nemo_domain::digest::{
    DigestDraft, DigestImportance, DigestItem, DigestItemKind, DigestItemPresentation,
    DigestPurpose, DigestReviewState,
};
use nemo_domain::{
    JobState, QuestionAnswerStatus, QuestionOrigin, QuestionState, QuestionType,
    ReviewIterationState, RunValidationState, TopicSuggestionState,
};
use nemo_vault::Vault;

mod calibration;
mod generation;
mod preparation;
mod reprise;
mod revue;
mod support;
