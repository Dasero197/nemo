use std::{fmt, str::FromStr};

use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{CourseId, DomainError, MaterialId, SessionId, YearId};

fn non_empty(field: &'static str, value: String, max_chars: usize) -> Result<String, DomainError> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(DomainError::invalid_field(field, "ne peut pas être vide"));
    }
    if trimmed.chars().count() > max_chars {
        return Err(DomainError::invalid_field(field, format!("dépasse {max_chars} caractères")));
    }
    Ok(trimmed.to_owned())
}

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
