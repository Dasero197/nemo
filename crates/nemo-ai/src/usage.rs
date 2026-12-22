//! Catalogue persistant des consommations IA.
//!
//! Une ligne correspond à une tentative HTTP réellement envoyée (`http_attempt`).
//! Les fournisseurs personnalisés qui ne passent pas par la couche de quotas
//! produisent une ligne par appel logique (`logical_call`). Les coûts ne sont
//! calculés que si une tarification versionnée est configurée pour le profil :
//! Nemo n'invente jamais un tarif fournisseur.
use std::{collections::BTreeMap, path::Path, sync::Mutex};

use chrono::{DateTime, Utc};
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};

use crate::AiStorageError;

mod model;
mod query;
mod store;

pub use model::{
    AiUsageAggregate, AiUsageEvent, AiUsageGrouping, AiUsageQuery, AiUsageRecordKind,
    AiUsageSummary,
};

/// Base de données partagée entre les vaults pour mesurer la consommation d'un compte provider.
pub struct AiUsageStore {
    connection: Mutex<Connection>,
}

impl AiUsageStore {}

fn to_i64(value: u64) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}
fn from_i64(value: i64) -> u64 {
    u64::try_from(value).unwrap_or(0)
}
fn sql_error(error: rusqlite::Error) -> AiStorageError {
    sql_error_at(&error, None)
}
fn sql_error_at(error: &rusqlite::Error, file: Option<&std::path::Path>) -> AiStorageError {
    let explained = nemo_fs::sqlite::explain(error, file, nemo_fs::sqlite::Role::Disposable);
    AiStorageError::Persistence(format!("catalogue de consommation IA : {}", explained.message))
}

#[cfg(test)]
mod tests;
