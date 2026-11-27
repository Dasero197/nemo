//! Sélection et correction déterministes des QCM.
//!
//! Ce crate ne dépend ni de SQLite, ni du CLI, ni d'un fournisseur IA. Il reçoit
//! un pool déjà chargé et vérifie lui-même l'état de chaque version avant de
//! produire un plan reproductible. La persistance des sessions et tentatives
//! est fournie par la couche applicative/store.
#![forbid(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use chrono::{DateTime, Utc};
use nemo_domain::{
    CourseId, MaterialId, QuestionEvidence, QuestionId, QuestionPayload, QuestionState, QuestionType,
    QuestionVersion, QuestionVersionId, QuestionVersionState, QuizPlanId, QuizQuestion,
    QuizSessionId, TopicId,
};
use serde::{Deserialize, Serialize};
use thiserror::Error;

#[path = "quiz/error.rs"]
mod error;
#[path = "quiz/selection.rs"]
mod selection;
#[path = "quiz/grading.rs"]
mod grading;
#[cfg(test)]
#[path = "quiz/tests.rs"]
mod tests;

pub use error::QuizError;
pub use selection::*;
pub use grading::*;
