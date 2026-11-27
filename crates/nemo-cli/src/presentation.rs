//! Construction de modèles de présentation pour les données génériques du CLI.
//!
//! Aucun formatage terminal n'est implémenté ici : les tableaux, listes, paires clé-valeur
//! et valeurs imbriquées sont confiés exclusivement aux renderers partagés de `nemo-core`.

pub use nemo_core::{
    BadgeTone, KeyValueGroup, KeyValuePair, PresentationBadge, PresentationList, PresentationModel,
    PresentationTable, PresentationTree, TreeNode,
};
use serde_json::Value;

pub fn presentation_model(value: &Value) -> PresentationModel {
    let mut model = PresentationModel::new().with_data(value.clone());
    match value {
        Value::Array(items) if items.is_empty() => {
            model.add_paragraph("Aucun élément.");
        }
        Value::Array(items) if items.iter().all(Value::is_object) => {
            let columns = [
                ("ref", "Réf."),
                (
                    first_key(items, &["name", "title", "label", "suggested_label"]).unwrap_or(""),
                    "Nom",
                ),
                (first_key(items, &["status", "state", "review_state"]).unwrap_or(""), "État"),
                (
                    first_key(items, &["kind", "source_kind", "media_kind", "question_type"])
                        .unwrap_or(""),
                    "Type",
                ),
            ]
            .into_iter()
            .filter(|(key, _)| {
                !key.is_empty() && items.iter().any(|item| item.get(*key).is_some_and(is_scalar))
            })
            .collect::<Vec<_>>();
            if columns.is_empty() {
                model.add_list(PresentationList::bullet(items.iter().map(human_summary)));
            } else {
                let mut table = PresentationTable::new(columns.iter().map(|(_, label)| *label));
                table.status_columns = columns
                    .iter()
                    .enumerate()
                    .filter_map(|(index, (key, _))| {
                        matches!(*key, "status" | "state" | "review_state").then_some(index)
                    })
                    .collect();
                for item in items {
                    table.add_row(columns.iter().map(|(key, _)| {
                        item.get(*key).map(human_value).unwrap_or_else(|| "—".to_owned())
                    }));
                }
                model.add_table(table);
            }
        }
        Value::Array(items) => {
            let mut table = PresentationTable::new(["Résultat"]);
            for item in items {
                table.add_row([human_value(item)]);
            }
            model.add_table(table);
        }
        Value::Object(fields) if fields.is_empty() => {
            model.add_paragraph("Aucun détail.");
        }
        Value::Object(fields) => {
            let mut rows = Vec::new();
            for (key, child) in fields {
                flatten_value(&human_label(key), child, &mut rows);
            }
            let mut table = PresentationTable::new(["Champ", "Valeur"]).with_status_columns([1]);
            for row in rows {
                table.add_row(row);
            }
            model.add_table(table);
        }
        scalar => {
            model.add_paragraph(human_value(scalar));
        }
    }
    model
}

#[allow(dead_code)]
/// Fournit un titre sémantique ; le rendu effectif est effectué par `cli::output`.
pub fn heading_text(value: &str) -> String {
    value.to_owned()
}

#[allow(dead_code)]
/// Fournit une paire clé/valeur textuelle pour les messages courts ; le renderer central gère sa sortie.
pub fn key_value_text(label: &str, value: &str) -> String {
    format!("{label} : {value}")
}

#[allow(dead_code)]
/// Fournit le libellé du statut sans appliquer de style local.
pub fn status_text(status: &str) -> String {
    status.to_owned()
}

fn first_key(items: &[Value], candidates: &[&'static str]) -> Option<&'static str> {
    candidates
        .iter()
        .copied()
        .find(|key| items.iter().any(|item| item.get(*key).is_some_and(is_scalar)))
}

fn is_scalar(value: &Value) -> bool {
    matches!(value, Value::String(_) | Value::Number(_) | Value::Bool(_) | Value::Null)
}

fn human_summary(value: &Value) -> String {
    let Some(fields) = value.as_object() else {
        return human_value(value);
    };
    let label = ["name", "title", "label", "suggested_label"]
        .iter()
        .find_map(|key| fields.get(*key).and_then(Value::as_str));
    let reference = fields.get("ref").and_then(Value::as_str);
    let date = fields.get("session_date").and_then(Value::as_str);
    let status = ["status", "state", "review_state"]
        .iter()
        .find_map(|key| fields.get(*key).and_then(Value::as_str));
    let mut parts = Vec::new();
    if let Some(label) = label {
        parts.push(label.to_owned());
    }
    if let Some(date) = date {
        parts.push(date.to_owned());
    }
    if let Some(reference) = reference {
        parts.push(format!("réf. {reference}"));
    }
    if let Some(status) = status {
        parts.push(format!("état {status}"));
    }
    if parts.is_empty() { human_value(value) } else { parts.join(" — ") }
}

fn flatten_value(path: &str, value: &Value, rows: &mut Vec<Vec<String>>) {
    match value {
        Value::Object(fields) if !fields.is_empty() => {
            for (key, child) in fields {
                flatten_value(&format!("{path}.{key}"), child, rows);
            }
        }
        Value::Array(items) if !items.is_empty() => {
            for (index, child) in items.iter().enumerate() {
                flatten_value(&format!("{path}[{index}]"), child, rows);
            }
        }
        _ => rows.push(vec![path.to_owned(), human_value(value)]),
    }
}

fn human_value(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => "—".to_owned(),
        Value::Object(_) | Value::Array(_) => value.to_string(),
        scalar => scalar.to_string(),
    }
}

fn human_label(key: &str) -> String {
    match key {
        "id" | "ref" => "Référence".to_owned(),
        "name" => "Nom".to_owned(),
        "title" => "Titre".to_owned(),
        "status" | "state" | "review_state" => "État".to_owned(),
        "created_at" => "Créé le".to_owned(),
        "updated_at" => "Modifié le".to_owned(),
        "session_date" => "Date de séance".to_owned(),
        "kind" | "question_type" => "Type".to_owned(),
        "source_kind" => "Provenance".to_owned(),
        "media_kind" => "Média".to_owned(),
        "size_bytes" | "total_bytes" => "Taille (octets)".to_owned(),
        _ => key.replace('_', " "),
    }
}

#[cfg(test)]
mod tests {
    use super::{heading_text, key_value_text, presentation_model, status_text};
    use serde_json::json;

    #[test]
    fn generic_presentation_builds_a_structured_table_for_object_arrays() {
        let value = json!([
            {"ref":"abc12345","name":"Analyse","status":"ready","kind":"document"},
            {"ref":"def67890","name":"Séance","status":"pending","kind":"audio"}
        ]);
        let model = presentation_model(&value);
        assert_eq!(model.data(), Some(&value));
        assert!(matches!(model.sections.first(), Some(nemo_core::PresentationSection::Table(_))));
    }

    #[test]
    fn short_text_helpers_do_not_render_or_style_terminal_output() {
        assert_eq!(heading_text("Titre"), "Titre");
        assert_eq!(key_value_text("Cours", "Bases de données"), "Cours : Bases de données");
        assert_eq!(status_text("Opération terminée"), "Opération terminée");
    }
}
