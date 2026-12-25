#[cfg(unix)]
use std::process::Stdio;
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    ffi::{OsStr, OsString},
    fmt::Write as FmtWrite,
    fs::{self, OpenOptions},
    io::{self, BufRead, IsTerminal, Write},
    path::{Path, PathBuf},
    process::{Command as ProcessCommand, ExitCode},
    str::FromStr,
    sync::mpsc,
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result, bail};
use chrono::Utc;
use nemo_ai::{
    AiCapability, AiConfigStore, AiEngine, AiProfileAdjustment, AiProfileSelection,
    AiRouteOverrides, AiRouteRequest, AiStructuredRoute,
};
use nemo_ai::{
    BudgetEngine, ProviderConnection, ProviderContextAccounting, ProviderKind, ProviderProfile,
    ProviderRegistry, ProviderTokenCountingScope, ProviderTokenizerBackend,
};
use nemo_app::{
    AbandonQuizInput, AccumulateQuestionsInput, AccumulateTopicsInput, AddTopicAliasInput,
    AdoptDigestNotesInput, AnswerQuizInput, ArchiveCourseInput, ArchiveQuestionInput,
    ArchiveSessionInput, ArchiveYearInput, AttachTopicToMaterialInput, AttachTopicToSessionInput,
    BuildDigestExportDocumentInput, CancelProcessingJobInput, ChooseAllReviewItemsInput,
    ChooseReviewItemInput, ClearCurrentContextInput, CompactSourcesInput, CompactionMode,
    CompactionSelection, CompareQuestionFormulationsInput, CompareTopicFormulationsInput,
    CorrectReviewItemInput, CreateBackupInput, CreateCourseInput, CreateQuestionDraftInput,
    CreateSessionInput, CreateTopicInput, CreateYearInput, CurrentContextInput,
    CurrentReviewIterationInput, DecideTopicSuggestionInput, DetachTopicFromMaterialInput,
    DetachTopicFromSessionInput, DiffDigestRunsInput, DigestDetailLevel, DigestReviewAction,
    DigestRunDiagnosticsInput, DiscardAudioCaptureInput, DoctorInput, EditDigestItemInput,
    EndCourseInput, ExportAnkiCardsInput, ExtractPdfInput, FinishQuizInput,
    GenerateQuestionDraftsInput, IngestAddInput, InspectAudioInput, InspectDigestPlanInput,
    LinkMaterialInput, ListAiRunsInput, ListArchivedMaterialsInput,
    ListAudioCaptureRecoveriesInput, ListAudioInputDevicesInput, ListAudioResourcesInput,
    ListBackupsInput, ListCoursesInput, ListMaterialsInput, ListProcessingJobsInput,
    ListQuestionVersionsInput, ListQuestionsInput, ListQuizSessionsInput,
    ListResumableDigestRunsInput, ListReviewIterationHistoryInput, ListSessionsInput,
    ListTopicRelationsInput, ListTopicSuggestionsInput, ListTopicsInput, ListYearsInput,
    LoadDigestExportCatalogInput, LoadDigestReviewInput, LoadTranscriptionEditDraftInput,
    MergeTopicsInput, NemoApp, NormalizeAudioInput, PrepareDigestContextInput, QuestionPayload,
    QuestionState, QuestionType, QuizStatisticsInput, RebuildSearchIndexInput,
    RecoverAudioCaptureInput, RecoverTranscriptionInput, RefreshMaterialInput, RelateTopicsInput,
    RemoveMaterialInput, RemoveTopicAliasInput, RenameCourseInput, RenameSessionInput,
    RenameTopicInput, RenameYearInput, ReopenCourseInput, ReopenReviewIterationInput,
    ResolveCourseForContextInput, ResolveSessionForContextInput,
    ResolveTranscriptionForMaterialInput, RespondReviewItemInput, RestoreBackupInput,
    ResumeDigestRunInput, RetryProcessingJobInput, ReviewDigestItemInput, ReviseQuestionInput,
    RunDigestInput, SaveTranscriptionRevisionInput, SelectDigestRunInput, SetContextInput,
    SetCourseTranscriptionProfileInput, ShowAiRunInput, ShowCourseDetailsInput, ShowCourseInput,
    ShowMaterialInput, ShowProcessingJobInput, ShowQuestionInput, ShowQuizSessionInput,
    ShowSessionInput, ShowSourceCompactionsInput, ShowYearInput, StartDigestReviewIterationInput,
    StartQuestionReviewIterationInput, StartQuizInput, StartTopicSuggestionReviewInput,
    SuggestTopicsForSessionInput, TodayInput, TopicSuggestionDecision, TopicSuggestionState,
    TranscribeAudioInput, TranscriptionOutcome, UnarchiveSessionInput, UnlinkMaterialInput,
    UnrelateTopicsInput, UseReferenceInput, UseYearInput, VerifyBackupInput, VerifyBackupPathInput,
    short_ref_from_str,
};
use nemo_config::DefaultsRegistry;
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
use serde::Serialize;

mod child;
mod clap_text;
mod clean;
pub(crate) mod commands;
mod configuration;
mod dependency_commands;
#[path = "../discovery.rs"]
mod discovery;
mod dispatch;
mod editor;
mod handlers;
pub(crate) mod hints;
mod interactions;
mod logging;
mod moved;
mod notifications;
mod onboarding;
pub(crate) mod output;
mod prompter;
mod shell;
mod shutdown;
mod support;
mod terminal;
mod transcript_workspace;
mod update;

use crate::{history, pdf_export, presentation};
use discovery::{discover_cli_tree, discovery_presentation_model};

use crate::history::run_git_history;
#[cfg(all(test, unix))]
use crate::history::run_git_history_with_binary;
pub(crate) use commands::Cli;
#[cfg(test)]
pub(crate) use commands::Command;
#[cfg(test)]
pub(crate) use commands::{academic::*, audio::*, digest::*, iteration::*, topics::*};
pub(crate) use commands::{
    configuration::*, pdf::*, questions::*, quiz::*, resources::*, system::*, transcript::*,
};
pub(crate) use configuration::*;
pub(crate) use handlers::*;
pub(crate) use interactions::*;
pub(crate) use shutdown::{BROKEN_PIPE_EXIT_CODE, interruption_exit_code, is_broken_pipe};
use support::*;
pub(crate) use support::{
    error_text, explain_insecure_http, insecure_http_flag_fix, insecure_http_setup_fix,
    missing_credential_hint, typed_error_text,
};

pub(crate) fn run() -> Result<ExitCode> {
    nemo_notify::mark_start();
    let result = dispatch::run();
    notifications::command_finished(&result);
    result
}

#[cfg(test)]
mod claims_scan_tests;
#[cfg(test)]
mod command_scan_tests;
#[cfg(test)]
mod debug_scan_tests;
#[cfg(test)]
mod error_chain_scan_tests;
#[cfg(test)]
mod path_display_scan_tests;
#[cfg(test)]
mod plural_scan_tests;
#[cfg(test)]
#[path = "../tests.rs"]
mod tests;
