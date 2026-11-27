use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    ffi::{OsStr, OsString},
    fmt::Write as FmtWrite,
    fs::{self, OpenOptions},
    io::{self, BufRead, IsTerminal, Write},
    path::{Path, PathBuf},
    process::{Command as ProcessCommand, ExitCode, Stdio},
    str::FromStr,
    sync::mpsc,
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result, bail};
use chrono::{NaiveDate, Utc};
use clap::{Args, Parser, Subcommand, ValueEnum};
use nemo_app::{
    AbandonQuizInput, AccumulateQuestionsInput, AccumulateTopicsInput, AnswerQuizInput,
    ArchiveCourseInput, ArchiveQuestionInput, ArchiveSessionInput, ArchiveYearInput,
    AttachTopicToMaterialInput, SelectDigestRunInput,
    AttachTopicToSessionInput, ListBackupsInput, CreateBackupInput, VerifyBackupInput, VerifyBackupPathInput, RestoreBackupInput,
    ClearCurrentContextInput, CreateCourseInput,
    CreateQuestionDraftInput, CreateSessionInput, CreateTopicInput, CreateYearInput,
    CurrentContextInput,
    ChooseAllReviewItemsInput, ChooseReviewItemInput, CorrectReviewItemInput,
    CurrentReviewIterationInput, DecideTopicSuggestionInput, DetachTopicFromMaterialInput,
    DetachTopicFromSessionInput,
    DigestDetailLevel, DigestReviewAction, EditDigestItemInput, JobState, ListCoursesInput,
    ListArchivedMaterialsInput, ListMaterialsInput, ListQuestionVersionsInput,
    ListQuestionsInput, ListQuizSessionsInput,
    IngestAddInput, FindInput, RebuildSearchIndexInput, ExtractPdfInput,
    ListProcessingJobsInput, ShowProcessingJobInput, RetryProcessingJobInput,
    CancelProcessingJobInput, ListAiOperationsInput, ShowAiOperationInput,
    RetryAiOperationInput, CorrectAiOperationInput, DoctorInput, PrepareDigestContextInput,
    ListAudioResourcesInput, ListAudioInputDevicesInput, ListAudioCaptureRecoveriesInput,
    RunDigestInput, ResumeDigestRunInput, SuggestTopicsForSessionInput,
    GenerateQuestionDraftsInput, InspectAudioInput, NormalizeAudioInput, TranscribeAudioInput,
    ListResumableDigestRunsInput, InspectDigestPlanInput, DigestRunDiagnosticsInput,
    AdoptDigestNotesInput, CompareTopicFormulationsInput, CompareQuestionFormulationsInput,
    QuizStatisticsInput, ExportAnkiCardsInput, LoadDigestExportCatalogInput,
    BuildDigestExportDocumentInput, DiscardAudioCaptureInput, RecoverAudioCaptureInput,
    ResolveTranscriptionForMaterialInput, LoadTranscriptionEditDraftInput,
    SaveTranscriptionRevisionInput, ResolveSessionForContextInput,
    ListSessionsInput, ListTopicRelationsInput, ListTopicSuggestionsInput,
    ListTopicsInput, ListYearsInput, LoadDigestReviewInput, RenameCourseInput, RenameSessionInput,
    RenameYearInput, ReviewDigestItemInput, ShowCourseDetailsInput, ShowCourseInput, ShowYearInput,
    TodayInput,
    LinkMaterialInput, MergeTopicsInput, RemoveMaterialInput, RenameTopicInput,
    RelateTopicsInput, ReviseQuestionInput, TopicSuggestionDecision, UnlinkMaterialInput,
    DiffDigestRunsInput, FinishQuizInput, ListReviewIterationHistoryInput,
    ReopenReviewIterationInput, RespondReviewItemInput, ShowQuizSessionInput, StartDigestReviewIterationInput,
    StartQuestionReviewIterationInput, StartQuizInput, StartTopicSuggestionReviewInput,
    ShowMaterialInput, ShowQuestionInput, ShowSessionInput, UseReferenceInput, UseYearInput,
    MAX_FORCED_DIGEST_JOB_ATTEMPTS, NemoApp, QuestionEvidence, QuestionOption, QuestionPayload,
    QuestionState, QuestionType, TopicSuggestionState, TranscriptionOutcome,
    short_ref_from_str,
};
use nemo_core::{
    AudioEnhancementPreset, AudioNormalizationOptions, ExecutionProgress, KeyValueGroup,
    OperationEvent, OperationEventKind, PresentationBadge, PresentationList, PresentationModel,
    PresentationTable, SelectedReference, TranscriptionOptions,
};
use nemo_domain::{MediaKind, TopicId};
use nemo_export::{
    DetailLevel, ElementCategory, MAX_THEME_TOML_BYTES, PdfProfile, PdfTheme, SelectionOptions,
    render_typst_source,
};
use nemo_llm::{
    BudgetEngine, DefaultsRegistry, FallbackProvider, KeyringCredentialResolver, LlmProvider,
    ProviderAdapter, ProviderContextAccounting, ProviderKind, ProviderMultimodalAccounting,
    ProviderProfile, ProviderRegistry, ProviderRoute, ProviderRuntimeManager,
    ProviderTokenCountingScope, ProviderTokenizerBackend, delete_provider_credential,
    inspect_provider_credential, store_provider_credential,
};
use serde::{Deserialize, Serialize};

#[path = "../discovery.rs"]
mod discovery;
mod commands;
mod configuration;
mod dispatch;
mod handlers;
mod interactions;
pub(crate) mod output;
mod logging;
mod support;

use crate::{history, pdf_export, presentation};
use discovery::{discover_cli_tree, discovery_presentation_model};

pub(crate) use commands::*;
pub(crate) use configuration::*;
pub(crate) use handlers::*;
pub(crate) use interactions::*;
use support::*;

pub(crate) fn run() -> Result<ExitCode> {
    dispatch::run()
}

#[cfg(test)]
#[path = "../tests.rs"]
mod tests;
