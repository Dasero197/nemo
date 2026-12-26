//! Construction de modèles de présentation pour les données génériques du CLI.
//!
//! Aucun formatage terminal n'est implémenté ici : les tableaux, listes, paires clé-valeur
//! et valeurs imbriquées sont confiés exclusivement aux renderers partagés de `nemo-core`.

pub use nemo_core::{
    BadgeTone, KeyValueGroup, KeyValuePair, PresentationBadge, PresentationList, PresentationModel,
    PresentationTable, PresentationTree, TreeNode,
};
use serde_json::Value;

pub(crate) mod vocabulary;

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
                        item.get(*key)
                            .map(|value| human_field(key, value))
                            .unwrap_or_else(|| "—".to_owned())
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
            flatten_object(&[], fields, &mut rows);
            let mut group = KeyValueGroup::new();
            for (label, value) in rows {
                group.add(label, value);
            }
            model.add_key_values(group);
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
        parts.push(format!("état {}", vocabulary::state_label(status).unwrap_or(status)));
    }
    if parts.is_empty() { human_value(value) } else { parts.join(" — ") }
}

/// Un segment du chemin d'une valeur imbriquée : clé d'objet ou rang dans un tableau.
#[derive(Clone)]
enum Segment<'a> {
    Key(&'a str),
    Index(usize),
}

/// Aplatit un objet en lignes « libellé français : valeur lisible ». Une référence courte
/// remplace l'identifiant complet (jamais deux lignes « Référence »), les tableaux de
/// scalaires tiennent sur une ligne, les tableaux d'objets donnent une ligne numérotée par
/// champ.
fn flatten_object(
    path: &[Segment<'_>],
    fields: &serde_json::Map<String, Value>,
    rows: &mut Vec<(String, String)>,
) {
    let has_reference = fields.get("ref").is_some_and(Value::is_string);
    for (key, child) in fields {
        if key == "id" && has_reference {
            continue;
        }
        let mut next = path.to_vec();
        next.push(Segment::Key(key));
        flatten_value(&next, key, child, rows);
    }
}

fn flatten_value(path: &[Segment<'_>], key: &str, value: &Value, rows: &mut Vec<(String, String)>) {
    match value {
        Value::Object(fields) if !fields.is_empty() => flatten_object(path, fields, rows),
        Value::Array(items) if !items.is_empty() && items.iter().all(is_scalar) => {
            let joined = items.iter().map(|item| human_field(key, item)).collect::<Vec<_>>();
            rows.push((path_label(path), joined.join(", ")));
        }
        Value::Array(items) if !items.is_empty() => {
            for (index, child) in items.iter().enumerate() {
                let mut next = path.to_vec();
                next.push(Segment::Index(index));
                flatten_value(&next, key, child, rows);
            }
        }
        _ => rows.push((path_label(path), human_field(key, value))),
    }
}

/// Libellé d'un chemin : « Séances récentes 1 · Titre ».
fn path_label(path: &[Segment<'_>]) -> String {
    let mut parts: Vec<String> = Vec::new();
    for segment in path {
        match segment {
            Segment::Key(key) => parts.push(human_label(key)),
            Segment::Index(index) => {
                if let Some(last) = parts.last_mut() {
                    last.push_str(&format!(" {}", index + 1));
                }
            }
        }
    }
    parts.join(" · ")
}

/// Décimal lisible : au plus quatre décimales (un `f32` sérialisé en `f64` traîne du bruit),
/// zéros inutiles retirés mais une décimale conservée, virgule décimale.
fn decimal_text(number: f64) -> String {
    let text = format!("{number:.4}");
    let trimmed = text.trim_end_matches('0');
    let trimmed = if trimmed.ends_with('.') { format!("{trimmed}0") } else { trimmed.to_owned() };
    trimmed.replace('.', ",")
}

fn human_value(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => "—".to_owned(),
        Value::Bool(true) => "oui".to_owned(),
        Value::Bool(false) => "non".to_owned(),
        Value::Number(number) if number.is_f64() => {
            decimal_text(number.as_f64().unwrap_or_default())
        }
        Value::Array(items) if items.is_empty() => "—".to_owned(),
        Value::Object(fields) if fields.is_empty() => "—".to_owned(),
        Value::Object(_) | Value::Array(_) => value.to_string(),
        scalar => scalar.to_string(),
    }
}

/// Valeur d'un champ nommé : états traduits, identifiants réduits à leur référence courte,
/// horodatages au format commun, tailles et durées lisibles.
fn human_field(key: &str, value: &Value) -> String {
    match value {
        Value::String(text) => {
            if let Some(reference) = nemo_domain::short_ref_from_str(text) {
                return reference;
            }
            if let Ok(instant) = chrono::DateTime::parse_from_rfc3339(text) {
                return crate::cli::format_instant(&instant);
            }
            if key == "failure_code" {
                return vocabulary::failure_code_label(text);
            }
            if is_vocabulary_key(key)
                && let Some(label) = vocabulary::state_label(text)
            {
                return label.to_owned();
            }
            text.clone()
        }
        Value::Number(number) if key.ends_with("_bytes") && number.is_u64() => {
            crate::cli::format_size_bytes(number.as_u64().unwrap_or_default())
        }
        Value::Number(number) if key.ends_with("_ms") && number.is_u64() => {
            format!("{} ms", number.as_u64().unwrap_or_default())
        }
        other => human_value(other),
    }
}

/// Les clés dont la valeur est un état ou un type tiré d'un vocabulaire fermé de Nemo ;
/// un titre ou un nom saisi par l'utilisateur n'est jamais traduit.
fn is_vocabulary_key(key: &str) -> bool {
    matches!(
        key,
        "status"
            | "state"
            | "review_state"
            | "outcome"
            | "kind"
            | "media_kind"
            | "source_kind"
            | "relation_kind"
            | "origin"
            | "question_type"
            | "imported_from"
            | "context_accounting"
            | "backend"
            | "counting_scope"
            | "structured_output_mode"
            | "capabilities"
            | "job_state"
            | "run_state"
            | "ai_operation_state"
            | "generation_mode"
            | "mode"
            | "transport"
    )
}

fn human_label(key: &str) -> String {
    if let Some(label) = vocabulary::key_label(key) {
        return label.to_owned();
    }
    if let Some(base) = key.strip_suffix("_id") {
        return format!("{} (réf.)", human_label_text(base));
    }
    human_label_text(key)
}

fn human_label_text(key: &str) -> String {
    let text = key.replace('_', " ");
    let mut chars = text.chars();
    chars.next().map_or_else(String::new, |first| first.to_uppercase().chain(chars).collect())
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

    fn rendered(value: &serde_json::Value) -> Result<String, Box<dyn std::error::Error>> {
        let mut output = std::io::Cursor::new(Vec::new());
        crate::cli::output::render_model_to(&mut output, false, &presentation_model(value), false)?;
        Ok(String::from_utf8(output.into_inner())?)
    }

    #[test]
    fn a_generic_object_reads_as_french_pairs_without_internal_keys_or_ids()
    -> Result<(), Box<dyn std::error::Error>> {
        let value = json!({
            "id": "01a2a112-5547-71fa-b33b-a48c06f4b450",
            "ref": "01a2a48c06f4b450",
            "status": "unlinked",
            "created_at": "2026-12-22T09:26:35.168454188Z",
            "course_id": "01a2a112-416a-72a6-ae6a-62e8db10f416",
            "material": {"metadata": {"noise_sample_duration_ms": 5000}, "size_bytes": 2048},
            "aliases": ["equations", "eq"],
            "cooldowns": [],
            "progress": 1.0,
            "done": true,
            "recent_sessions": [{"title": "Intro", "status": "sources_added"}]
        });
        let text = rendered(&value)?;
        for banned in
            ["Champ", "Valeur", "[0]", "unlinked", "initialized", "01a2a112-", "_ms", "created_at"]
        {
            assert!(!text.contains(banned), "{banned} dans :\n{text}");
        }
        assert_eq!(text.matches("Référence").count(), 1, "{text}");
        for expected in [
            "détaché",
            "2026-12-22 09:26 UTC",
            "Cours                                                : 01a262e8db10f416",
            "Durée de l'échantillon de bruit : 5000 ms",
            "2 Kio",
            "equations, eq",
            "Pauses                                               : —",
            "1,0",
            "oui",
            "Séances récentes 1 · Titre : Intro",
            "sources ajoutées",
        ] {
            let found = expected.split_whitespace().all(|word| text.contains(word));
            assert!(found, "« {expected} » absent de :\n{text}");
        }
        Ok(())
    }

    #[test]
    fn a_long_key_is_never_cut_in_the_middle_of_a_word() -> Result<(), Box<dyn std::error::Error>> {
        let value = json!({"model_contract": {"context_accounting": "shared_window"}});
        let text = rendered(&value)?;
        let line = text.lines().find(|line| line.contains("fenêtre partagée")).unwrap_or_default();
        assert!(line.contains("Contrat du modèle · Comptabilisation du contexte"), "{text}");
        Ok(())
    }

    #[test]
    fn short_text_helpers_do_not_render_or_style_terminal_output() {
        assert_eq!(heading_text("Titre"), "Titre");
        assert_eq!(key_value_text("Cours", "Bases de données"), "Cours : Bases de données");
        assert_eq!(status_text("Opération terminée"), "Opération terminée");
    }
}
