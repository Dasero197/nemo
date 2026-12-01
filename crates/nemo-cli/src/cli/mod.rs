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
use chrono::Utc;
use clap::Parser;
use nemo_app::{
    AbandonQuizInput, AccumulateQuestionsInput, AccumulateTopicsInput, AdoptDigestNotesInput,
    AnswerQuizInput, ArchiveCourseInput, ArchiveQuestionInput, ArchiveSessionInput,
    ArchiveYearInput, AttachTopicToMaterialInput, AttachTopicToSessionInput,
    BuildDigestExportDocumentInput, CancelProcessingJobInput, ChooseAllReviewItemsInput,
    ChooseReviewItemInput, ClearCurrentContextInput, CompareQuestionFormulationsInput,
    CompareTopicFormulationsInput, CorrectAiOperationInput, CorrectReviewItemInput,
    CreateBackupInput, CreateCourseInput, CreateQuestionDraftInput, CreateSessionInput,
    CreateTopicInput, CreateYearInput, CurrentContextInput, CurrentReviewIterationInput,
    DecideTopicSuggestionInput, DetachTopicFromMaterialInput, DetachTopicFromSessionInput,
    DiffDigestRunsInput, DigestDetailLevel, DigestReviewAction, DigestRunDiagnosticsInput,
    DiscardAudioCaptureInput, DoctorInput, EditDigestItemInput, ExportAnkiCardsInput,
    ExtractPdfInput, FindInput, FinishQuizInput, GenerateQuestionDraftsInput, IngestAddInput,
    InspectAudioInput, InspectDigestPlanInput, LinkMaterialInput, ListAiOperationsInput,
    ListArchivedMaterialsInput, ListAudioCaptureRecoveriesInput, ListAudioInputDevicesInput,
    ListAudioResourcesInput, ListBackupsInput, ListCoursesInput, ListMaterialsInput,
    ListProcessingJobsInput, ListQuestionVersionsInput, ListQuestionsInput, ListQuizSessionsInput,
    ListResumableDigestRunsInput, ListReviewIterationHistoryInput, ListSessionsInput,
    ListTopicRelationsInput, ListTopicSuggestionsInput, ListTopicsInput, ListYearsInput,
    LoadDigestExportCatalogInput, LoadDigestReviewInput, LoadTranscriptionEditDraftInput,
    MAX_FORCED_DIGEST_JOB_ATTEMPTS, MergeTopicsInput, NemoApp, NormalizeAudioInput,
    PrepareDigestContextInput, QuestionPayload, QuestionState, QuestionType, QuizStatisticsInput,
    RebuildSearchIndexInput, RecoverAudioCaptureInput, RecoverTranscriptionInput,
    RelateTopicsInput, RemoveMaterialInput, RenameCourseInput, RenameSessionInput,
    RenameTopicInput, RenameYearInput, ReopenReviewIterationInput, ResolveCourseForContextInput,
    ResolveSessionForContextInput, ResolveTranscriptionForMaterialInput, RespondReviewItemInput,
    RestoreBackupInput, ResumeDigestRunInput, RetryAiOperationInput, RetryProcessingJobInput,
    ReviewDigestItemInput, ReviseQuestionInput, RunDigestInput, SaveTranscriptionRevisionInput,
    SelectDigestRunInput, SetCourseTranscriptionProfileInput, ShowAiOperationInput,
    ShowCourseDetailsInput, ShowCourseInput, ShowMaterialInput, ShowProcessingJobInput,
    ShowQuestionInput, ShowQuizSessionInput, ShowSessionInput, ShowYearInput,
    StartDigestReviewIterationInput, StartQuestionReviewIterationInput, StartQuizInput,
    StartTopicSuggestionReviewInput, SuggestTopicsForSessionInput, TodayInput,
    TopicSuggestionDecision, TopicSuggestionState, TranscribeAudioInput, TranscriptionOutcome,
    UnlinkMaterialInput, UseReferenceInput, UseYearInput, VerifyBackupInput, VerifyBackupPathInput,
    short_ref_from_str,
};
use nemo_core::{
    AudioNormalizationOptions, ExecutionProgress, KeyValueGroup, OperationEvent,
    OperationEventKind, PresentationBadge, PresentationList, PresentationModel, PresentationTable,
    SelectedReference, TranscriptionOptions,
};
use nemo_domain::MediaKind;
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
use serde::Serialize;

pub(crate) mod commands;
mod configuration;
mod dependency_commands;
#[path = "../discovery.rs"]
mod discovery;
mod dispatch;
mod handlers;
mod interactions;
mod logging;
pub(crate) mod output;
mod support;
mod update;

use crate::{history, pdf_export, presentation};
use discovery::{discover_cli_tree, discovery_presentation_model};

pub(crate) use commands::Cli;
#[cfg(test)]
pub(crate) use commands::Command;
#[cfg(test)]
pub(crate) use commands::{audio::*, digest::*, iteration::*, topics::*};
pub(crate) use commands::{
    configuration::*, pdf::*, questions::*, quiz::*, resources::*, system::*, transcript::*,
};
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
