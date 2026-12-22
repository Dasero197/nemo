use std::{fmt, str::FromStr};

use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::text::{non_empty, non_empty_multiline, non_empty_name, non_empty_stored_multiline};
use crate::{CourseId, DomainError, MaterialId, SessionId, YearId};

mod academic;
mod materials;
mod processing_state;
mod questions;
#[cfg(test)]
mod tests;
mod topics;

pub use academic::*;
pub use materials::*;
pub use processing_state::*;
pub use questions::*;
pub use topics::*;
