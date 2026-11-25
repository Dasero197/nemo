use std::{
    env,
    io::{self, IsTerminal},
};

#[allow(unused_imports)]
pub use nemo_core::{
    BadgeTone, JsonRenderer, KeyValueGroup, KeyValuePair, PresentationBadge, PresentationList,
    PresentationModel, PresentationPanel, PresentationRenderer, PresentationSection,
    PresentationTable, PresentationTree, PrettyRenderer, TreeNode,
};
use serde_json::Value;

const MAX_CELL_CHARS: usize = 36;

#[derive(Clone, Copy)]
enum Tone {
    Heading,
    Success,
    Warning,
    Error,
    Muted,
}

pub fn render_value(value: &Value) -> String {
    let color = color_enabled();
    match value {
        Value::Array(items) => render_array(items, color),
        Value::Object(fields) => render_object(fields, color),
        _ => format!("{}\n", clean_cell(&human_value(value))),
    }
}

pub fn heading(value: &str) -> String {
    heading_with_color(value, color_enabled())
}

fn heading_with_color(value: &str, color: bool) -> String {
    format!("{}\n", paint(&clean_cell(value), Tone::Heading, color))
}

pub fn label_value(label: &str, value: &str) -> String {
    format!(
        "{}: {}\n",
        paint(&clean_cell(label), Tone::Heading, color_enabled()),
        clean_cell(value)
    )
}

pub fn status_label(status: &str) -> String {
    status_label_with_color(status, color_enabled())
}

fn status_label_with_color(status: &str, color: bool) -> String {
    let status = clean_cell(status);
    style_status(&status, &status, color)
}

pub fn render_table(headers: &[&str], rows: &[Vec<String>], status_columns: &[usize]) -> String {
    render_table_with_color(headers, rows, status_columns, color_enabled())
}

fn render_array(items: &[Value], color: bool) -> String {
    if items.is_empty() {
        return format!("{}\n", paint("Aucun élément.", Tone::Muted, color));
    }

    if items.iter().all(Value::is_object) {
        let columns = [
            ("ref", "Réf."),
            (first_key(items, &["name", "title", "label", "suggested_label"]).unwrap_or(""), "Nom"),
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

        if !columns.is_empty() {
            let rows = items
                .iter()
                .map(|item| {
                    columns
                        .iter()
                        .map(|(key, _)| {
                            item.get(*key).map(human_value).unwrap_or_else(|| "—".to_owned())
                        })
                        .collect::<Vec<_>>()
                })
                .collect::<Vec<_>>();
            let status_columns = columns
                .iter()
                .enumerate()
                .filter_map(|(index, (key, _))| {
                    matches!(*key, "status" | "state" | "review_state").then_some(index)
                })
                .collect::<Vec<_>>();
            return render_table_with_color(
                &columns.iter().map(|(_, label)| *label).collect::<Vec<_>>(),
                &rows,
                &status_columns,
                color,
            );
        }

        return items
            .iter()
            .map(|item| format!("- {}\n", clean_cell(&human_summary(item))))
            .collect();
    }

    render_table_with_color(
        &["Résultat"],
        &items.iter().map(|item| vec![human_value(item)]).collect::<Vec<_>>(),
        &[],
        color,
    )
}

fn render_object(fields: &serde_json::Map<String, Value>, color: bool) -> String {
    if fields.is_empty() {
        return format!("{}\n", paint("Aucun détail.", Tone::Muted, color));
    }

    let mut rows = Vec::new();
    for (key, value) in fields {
        flatten_value(&human_label(key), value, &mut rows);
    }
    render_wrapped_table_with_color(&["Champ", "Valeur"], &rows, &[1], color)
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

pub fn render_wrapped_table(
    headers: &[&str],
    rows: &[Vec<String>],
    status_columns: &[usize],
) -> String {
    render_wrapped_table_with_color(headers, rows, status_columns, color_enabled())
}

fn render_wrapped_table_with_color(
    headers: &[&str],
    rows: &[Vec<String>],
    status_columns: &[usize],
    color: bool,
) -> String {
    let wrapped_rows = rows
        .iter()
        .map(|row| {
            (0..headers.len())
                .map(|index| {
                    row.get(index)
                        .map(|value| wrap_cell(value, MAX_CELL_CHARS))
                        .unwrap_or_else(|| vec![String::new()])
                })
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    let widths = (0..headers.len())
        .map(|index| {
            let header_width = headers[index].chars().count().min(MAX_CELL_CHARS);
            wrapped_rows
                .iter()
                .filter_map(|row| row.get(index))
                .flatten()
                .map(|line| line.chars().count())
                .fold(header_width, usize::max)
        })
        .collect::<Vec<_>>();

    let mut output = String::new();
    let border = table_border(&widths);
    output.push_str(&border);
    output.push('\n');
    output.push_str(&table_row(
        &headers.iter().map(|header| (*header).to_owned()).collect::<Vec<_>>(),
        &widths,
        color,
        None,
    ));
    output.push('\n');
    output.push_str(&border);
    output.push('\n');
    for row in wrapped_rows {
        let height = row.iter().map(Vec::len).max().unwrap_or(1);
        for line_index in 0..height {
            let mut cells = Vec::with_capacity(headers.len());
            for (column, lines) in row.iter().enumerate() {
                let cell = lines.get(line_index).map(String::as_str).unwrap_or("");
                let padding = widths[column].saturating_sub(cell.chars().count());
                let padded = format!(" {cell}{} ", " ".repeat(padding));
                let styled = if status_columns.contains(&column) {
                    style_status(&padded, lines.first().map_or("", String::as_str), color)
                } else {
                    padded
                };
                cells.push(styled);
            }
            output.push('|');
            output.push_str(&cells.join("|"));
            output.push_str("|\n");
        }
    }
    output.push_str(&border);
    output.push('\n');
    output
}

fn wrap_cell(value: &str, width: usize) -> Vec<String> {
    let characters = clean_cell(value).chars().collect::<Vec<_>>();
    if characters.is_empty() {
        return vec![String::new()];
    }

    let mut lines = Vec::new();
    let mut start = 0;
    while start < characters.len() {
        let mut end = (start + width).min(characters.len());
        if end < characters.len() {
            if let Some(space) =
                characters[start..end].iter().rposition(|character| *character == ' ')
            {
                if space > 0 {
                    end = start + space;
                }
            }
        }
        lines.push(characters[start..end].iter().collect::<String>().trim_end().to_owned());
        start = end;
        while start < characters.len() && characters[start] == ' ' {
            start += 1;
        }
    }
    lines
}

fn render_table_with_color(
    headers: &[&str],
    rows: &[Vec<String>],
    status_columns: &[usize],
    color: bool,
) -> String {
    let widths = (0..headers.len())
        .map(|index| {
            let header_width = headers[index].chars().count().min(MAX_CELL_CHARS);
            rows.iter()
                .filter_map(|row| row.get(index))
                .map(|value| truncate(&clean_cell(value)).chars().count())
                .fold(header_width, usize::max)
        })
        .collect::<Vec<_>>();
    let mut output = String::new();
    let border = table_border(&widths);
    output.push_str(&border);
    output.push('\n');
    output.push_str(&table_row(
        &headers.iter().map(|header| (*header).to_owned()).collect::<Vec<_>>(),
        &widths,
        color,
        None,
    ));
    output.push('\n');
    output.push_str(&border);
    output.push('\n');
    for row in rows {
        output.push_str(&table_row(row, &widths, color, Some(status_columns)));
        output.push('\n');
    }
    output.push_str(&border);
    output.push('\n');
    output
}

fn table_row(
    values: &[String],
    widths: &[usize],
    color: bool,
    status_columns: Option<&[usize]>,
) -> String {
    let mut output = String::from("|");
    for (index, width) in widths.iter().enumerate() {
        let cell = values.get(index).map(|value| truncate(&clean_cell(value))).unwrap_or_default();
        let padding = width.saturating_sub(cell.chars().count());
        let padded = format!(" {cell}{} |", " ".repeat(padding));
        let styled = if status_columns.is_some_and(|columns| columns.contains(&index)) {
            style_status(&padded, &cell, color)
        } else if status_columns.is_none() {
            paint(&padded, Tone::Heading, color)
        } else {
            padded
        };
        output.push_str(&styled);
    }
    output
}

fn table_border(widths: &[usize]) -> String {
    let mut border = String::from("+");
    for width in widths {
        border.push_str(&"-".repeat(width + 2));
        border.push('+');
    }
    border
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

fn clean_cell(value: &str) -> String {
    value.chars().map(|character| if character.is_control() { ' ' } else { character }).collect()
}

fn truncate(value: &str) -> String {
    let clean = clean_cell(value);
    let mut characters = clean.chars();
    let truncated = characters.by_ref().take(MAX_CELL_CHARS).collect::<String>();
    if characters.next().is_some() {
        format!("{}...", truncated.chars().take(MAX_CELL_CHARS - 3).collect::<String>())
    } else {
        truncated
    }
}

fn style_status(value: &str, status: &str, color: bool) -> String {
    let normalized = status.trim().to_ascii_lowercase();
    let tone = if [
        "ok",
        "ready",
        "approved",
        "completed",
        "done",
        "valid",
        "active",
        "restored",
        "réussi",
        "terminé",
        "correct",
        "approuvé",
    ]
    .contains(&normalized.as_str())
    {
        Some(Tone::Success)
    } else if [
        "warning",
        "pending",
        "needs_review",
        "in_progress",
        "optional_missing",
        "attention",
        "avertissement",
        "optionnel",
        "à relire",
        "à vérifier",
    ]
    .contains(&normalized.as_str())
    {
        Some(Tone::Warning)
    } else if [
        "error",
        "failed",
        "rejected",
        "invalid",
        "unsafe",
        "cancelled",
        "erreur",
        "échec",
        "rejeté",
        "incorrect",
        "dangereux",
        "invalide",
    ]
    .contains(&normalized.as_str())
    {
        Some(Tone::Error)
    } else {
        None
    };
    tone.map_or_else(|| value.to_owned(), |tone| paint(value, tone, color))
}

fn paint(value: &str, tone: Tone, color: bool) -> String {
    if !color {
        return value.to_owned();
    }
    let code = match tone {
        Tone::Heading => "1;36",
        Tone::Success => "32",
        Tone::Warning => "33",
        Tone::Error => "31",
        Tone::Muted => "2",
    };
    format!("\x1b[{code}m{value}\x1b[0m")
}

fn color_enabled() -> bool {
    let no_color = env::var_os("NO_COLOR").is_some_and(|value| !value.is_empty());
    let forced = env::var_os("CLICOLOR_FORCE").is_some_and(|value| value != "0");
    let dumb_terminal = env::var("TERM").is_ok_and(|value| value == "dumb");
    !no_color && !dumb_terminal && (io::stdout().is_terminal() || forced)
}

#[cfg(test)]
mod tests {
    use super::{
        Tone, heading_with_color, paint, render_array, render_object, status_label_with_color,
    };
    use serde_json::json;

    #[test]
    fn arrays_render_as_compact_tables_with_short_references() {
        let value = json!([
            {"ref":"abc12345","name":"Analyse","status":"ready","kind":"document"},
            {"ref":"def67890","name":"Séance","status":"pending","kind":"audio"}
        ]);
        let rendered = render_array(value.as_array().map_or(&[], Vec::as_slice), false);
        assert!(rendered.contains("Réf."));
        assert!(rendered.contains("Analyse"));
        assert!(rendered.contains("pending"));
        assert!(rendered.contains("document"));
    }

    #[test]
    fn object_values_are_labeled_and_color_can_be_disabled() {
        let value = json!({"status":"ready","created_at":"2026-11-18"});
        let rendered =
            value.as_object().map(|fields| render_object(fields, false)).unwrap_or_default();
        assert!(rendered.contains("État"));
        assert!(rendered.contains("Créé le"));
        assert!(!rendered.contains('\x1b'));
    }

    #[test]
    fn objects_render_nested_json_as_recursive_paths_and_wrap_full_values() {
        let value = json!({
            "material": {
                "ref": "abc12345",
                "metadata": {
                    "topic": {"label": "Analyse"},
                    "tags": ["cours", {"name": "TP"}],
                    "sha256": "0123456789012345678901234567890123456789012345678901234567890123"
                }
            }
        });
        let rendered =
            value.as_object().map(|fields| render_object(fields, false)).unwrap_or_default();
        assert!(rendered.contains("material.ref"));
        assert!(rendered.contains("material.metadata.topic.label"));
        assert!(rendered.contains("material.metadata.tags[0]"));
        assert!(rendered.contains("material.metadata.tags[1].name"));
        assert!(rendered.contains("012345678901234567890123456789012345"));
        assert!(rendered.contains("6789012345678901234567890123"));
        assert!(!rendered.contains("..."));
    }

    #[test]
    fn status_colors_are_applied_only_when_enabled() {
        assert_eq!(paint("OK", Tone::Success, false), "OK");
        assert_eq!(paint("OK", Tone::Success, true), "\x1b[32mOK\x1b[0m");
    }

    #[test]
    fn headings_and_status_labels_strip_terminal_control_characters() {
        assert_eq!(heading_with_color("Titre\n\x1b[31m", false), "Titre  [31m\n");
        assert_eq!(status_label_with_color("OK\n", false), "OK ");
    }
}
