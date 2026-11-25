use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    ffi::{OsStr, OsString},
    fmt::Write as FmtWrite,
    fs::{self, OpenOptions},
    io::{self, BufRead, IsTerminal, Write},
    path::{Path, PathBuf},
    process::{Command as ProcessCommand, ExitCode, Stdio},
    str::FromStr,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result, bail};
use chrono::{NaiveDate, Utc};
use clap::{Args, Parser, Subcommand, ValueEnum};
use nemo_app::{
    ArchiveQuestionInput, BackupOptions, CreateQuestionDraftInput, DecideTopicSuggestionInput,
    DigestDetailLevel, DigestReviewAction, EditDigestItemInput, JobState, ListCoursesInput,
    ListQuestionsInput, ListQuizSessionsInput, ListSessionsInput, ListTopicSuggestionsInput,
    ListTopicsInput, ListYearsInput, LoadDigestReviewInput, ReviewDigestItemInput,
    ReviseQuestionInput, TopicSuggestionDecision, DiffDigestRunsInput,
    MAX_FORCED_DIGEST_JOB_ATTEMPTS, NemoApp, QuestionEvidence, QuestionOption, QuestionPayload,
    QuestionState, QuestionType, QuizAnswer, TopicSuggestionState, TranscriptionOutcome,
    short_ref_from_str,
};
use nemo_core::{
    AudioEnhancementPreset, AudioNormalizationOptions, ExecutionProgress, SelectedReference,
    TranscriptionOptions,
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
use tracing_subscriber::EnvFilter;

#[path = "../discovery.rs"]
mod discovery;
mod commands;
mod configuration;
mod dispatch;
mod handlers;
mod interactions;
mod support;

use crate::{history, pdf_export, pretty};
use discovery::{discover_cli_tree, print_discovery_pretty};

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
