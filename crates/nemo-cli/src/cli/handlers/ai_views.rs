//! Vues terminal de `nemo ai list` et `nemo ai show`. Le JSON (`data`) reste
//! celui du cas d'usage : seules les sections lisibles sont construites ici.
use super::*;
use serde_json::Value;

fn text(value: &Value, key: &str) -> String {
    match value.get(key) {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Null) | None => "—".to_owned(),
        Some(other) => other.to_string(),
    }
}

/// « 2026-12-11T04:11:16.96Z » → « 2026-12-11 04:11 ».
fn short_time(value: &Value, key: &str) -> String {
    let raw = text(value, key);
    match (raw.get(..10), raw.get(11..16)) {
        (Some(day), Some(time)) => format!("{day} {time}"),
        _ => raw,
    }
}

fn short_id(value: &Value, key: &str) -> String {
    let id = text(value, key);
    short_ref_from_str(&id).unwrap_or(id)
}

pub(crate) fn ai_runs_model(data: Value) -> PresentationModel {
    let runs = data.as_array().cloned().unwrap_or_default();
    let mut model = PresentationModel::with_title("Opérations nemo-ai").with_data(data.clone());
    if runs.is_empty() {
        model.add_paragraph("Aucune opération nemo-ai dans ce vault.");
        return model;
    }
    let mut table = nemo_core::PresentationTable::new([
        "Opération",
        "Type",
        "État",
        "Exécutions",
        "Échec",
        "Créée",
        "Mise à jour",
    ]);
    table.status_columns = vec![2];
    for run in &runs {
        table.add_row([
            short_id(run, "operation_id"),
            text(run, "operation_type"),
            text(run, "state"),
            text(run, "executions"),
            text(run, "failure_code"),
            short_time(run, "created_at"),
            short_time(run, "updated_at"),
        ]);
    }
    model.add_table(table);
    model.add_paragraph("Détail et unités validées : `nemo ai show <opération>`.");
    model
}

pub(crate) fn ai_run_model(data: Value) -> PresentationModel {
    let record = data.get("record").cloned().unwrap_or(Value::Null);
    let checkpoints =
        data.get("checkpoints").and_then(Value::as_array).cloned().unwrap_or_default();
    let mut model = PresentationModel::with_title("Opération nemo-ai").with_data(data.clone());
    let mut summary = KeyValueGroup::with_title("Opération");
    summary
        .add("Identifiant", text(&record, "operation_id"))
        .add("Type", text(&record, "operation_type"))
        .add("État", text(&record, "state"))
        .add("Exécutions", text(&record, "executions"))
        .add("Version sémantique", text(&record, "semantic_version"))
        .add("Créée", short_time(&record, "created_at"))
        .add("Mise à jour", short_time(&record, "updated_at"));
    if record.get("failure_code").is_some_and(|code| !code.is_null()) {
        summary.add("Échec", text(&record, "failure_code"));
    }
    model.add_key_values(summary);
    if checkpoints.is_empty() {
        model.add_paragraph("Aucune unité validée pour le moment.");
        return model;
    }
    let mut sorted = checkpoints;
    sorted.sort_by_key(|checkpoint| text(checkpoint, "created_at"));
    let mut table = nemo_core::PresentationTable::new([
        "Étape",
        "Unité",
        "Profil",
        "Entrée",
        "Sortie",
        "Raisonnement",
        "Validée",
    ]);
    for checkpoint in &sorted {
        let usage = checkpoint.get("usage").cloned().unwrap_or(Value::Null);
        table.add_row([
            text(checkpoint, "stage"),
            text(checkpoint, "checkpoint_key"),
            text(checkpoint, "provider_profile_id"),
            text(&usage, "input_tokens"),
            text(&usage, "output_tokens"),
            text(&usage, "reasoning_tokens"),
            short_time(checkpoint, "created_at"),
        ]);
    }
    model.add_table(table);
    model.add_paragraph(format!(
        "{} unité(s) validée(s) ; elles ne seront pas rejouées à la reprise. Consommation : `{}`.",
        sorted.len(),
        crate::cli::hints::ai_usage_of_operation(&text(&record, "operation_id"))
    ));
    model
}
