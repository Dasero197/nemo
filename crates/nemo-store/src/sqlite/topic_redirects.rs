//! Redirections des notions fusionnées vers la notion conservée.
//!
//! Le contenu d'une version de question est immuable et cite ses notions par
//! identifiant. Après une fusion, la notion absorbée n'existe plus : toute lecture
//! d'une version passe par ces fonctions pour retrouver la notion conservée.

use std::collections::HashMap;

use nemo_core::ExchangeRow;

use super::*;

pub(super) type TopicRedirects = HashMap<TopicId, TopicId>;

pub(super) fn load_topic_redirects(connection: &Connection) -> CoreResult<TopicRedirects> {
    let mut statement = connection
        .prepare("SELECT absorbed_topic_id,kept_topic_id FROM topic_redirects")
        .map_err(map_sql_error)?;
    let rows = statement
        .query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)))
        .map_err(map_sql_error)?;
    let mut redirects = HashMap::new();
    for row in rows {
        let (absorbed, kept) = row.map_err(map_sql_error)?;
        let absorbed = absorbed.parse::<TopicId>().map_err(|error| {
            CoreError::Persistence(format!("redirection de notion illisible : {error}"))
        })?;
        let kept = kept.parse::<TopicId>().map_err(|error| {
            CoreError::Persistence(format!("redirection de notion illisible : {error}"))
        })?;
        redirects.insert(absorbed, kept);
    }
    Ok(redirects)
}

/// Remplace les notions absorbées par la notion conservée, sans doublon et en
/// gardant l'ordre d'origine.
pub(super) fn redirect_payload_topics(redirects: &TopicRedirects, payload: &mut QuestionPayload) {
    if redirects.is_empty() || !payload.topic_ids.iter().any(|id| redirects.contains_key(id)) {
        return;
    }
    let mut seen = HashSet::with_capacity(payload.topic_ids.len());
    payload.topic_ids = payload
        .topic_ids
        .iter()
        .map(|id| redirects.get(id).copied().unwrap_or(*id))
        .filter(|id| seen.insert(*id))
        .collect();
}

pub(super) fn redirect_versions(
    connection: &Connection,
    versions: &mut [QuestionVersion],
) -> CoreResult<()> {
    let redirects = load_topic_redirects(connection)?;
    for version in versions {
        redirect_payload_topics(&redirects, &mut version.payload);
    }
    Ok(())
}

/// Applique les redirections au `payload_json` d'une ligne `question_versions`
/// échangée (export ou import de package), sur la copie seulement. Une ligne sans
/// notion absorbée est laissée telle quelle, octet pour octet.
pub(super) fn redirect_exchange_row(redirects: &TopicRedirects, row: &mut ExchangeRow) {
    if redirects.is_empty() {
        return;
    }
    let Some(raw) = row.get("payload_json").and_then(serde_json::Value::as_str).map(str::to_owned)
    else {
        return;
    };
    let Ok(mut payload) = serde_json::from_str::<serde_json::Value>(&raw) else { return };
    let Some(topics) = payload.get("topic_ids").and_then(serde_json::Value::as_array) else {
        return;
    };
    let parsed = topics
        .iter()
        .map(|value| value.as_str().and_then(|text| text.parse::<TopicId>().ok()))
        .collect::<Option<Vec<_>>>();
    let Some(parsed) = parsed else { return };
    if !parsed.iter().any(|id| redirects.contains_key(id)) {
        return;
    }
    let mut seen = HashSet::with_capacity(parsed.len());
    let redirected = parsed
        .iter()
        .map(|id| redirects.get(id).copied().unwrap_or(*id))
        .filter(|id| seen.insert(*id))
        .map(|id| serde_json::Value::String(id.to_string()))
        .collect::<Vec<_>>();
    payload["topic_ids"] = serde_json::Value::Array(redirected);
    if let Ok(text) = serde_json::to_string(&payload) {
        row.insert("payload_json".to_owned(), serde_json::Value::String(text));
    }
}

/// Réécrit une ligne de package qui cite une notion absorbée dans ce vault. Renvoie
/// `false` quand la ligne ne doit pas être insérée : la notion absorbée elle-même, ou une
/// relation qui deviendrait une auto-relation.
pub(super) fn absorb_topic_references(
    redirects: &TopicRedirects,
    table: nemo_core::ExchangeTable,
    row: &mut ExchangeRow,
) -> bool {
    use nemo_core::ExchangeTable as Table;
    if redirects.is_empty() {
        return true;
    }
    let kept_of = |row: &ExchangeRow, column: &str| -> Option<(String, String)> {
        let value = row.get(column)?.as_str()?;
        let id = value.parse::<TopicId>().ok()?;
        let kept = redirects.get(&id)?;
        Some((column.to_owned(), kept.to_string()))
    };
    let columns: &[&str] = match table {
        Table::Topics => {
            let own = row.get("id").and_then(serde_json::Value::as_str);
            if own
                .and_then(|id| id.parse::<TopicId>().ok())
                .is_some_and(|id| redirects.contains_key(&id))
            {
                return false;
            }
            &["parent_id"]
        }
        Table::TopicRelations => &["source_topic_id", "target_topic_id"],
        Table::SessionTopics | Table::MaterialTopics | Table::QuestionTopics => &["topic_id"],
        _ => return true,
    };
    for column in columns {
        if let Some((name, kept)) = kept_of(row, column) {
            row.insert(name, serde_json::Value::String(kept));
        }
    }
    match table {
        Table::Topics => {
            if row.get("parent_id") == row.get("id") {
                row.insert("parent_id".to_owned(), serde_json::Value::Null);
            }
            true
        }
        Table::TopicRelations => row.get("source_topic_id") != row.get("target_topic_id"),
        _ => true,
    }
}
