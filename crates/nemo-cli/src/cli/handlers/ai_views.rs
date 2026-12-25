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

/// État de l'opération en français ; une valeur inconnue (manifeste plus récent) reste telle quelle.
fn state_label(value: &Value) -> String {
    value
        .get("state")
        .and_then(|state| serde_json::from_value::<nemo_ai::AiRunState>(state.clone()).ok())
        .map_or_else(|| text(value, "state"), |state| state.label().to_owned())
}

/// Cause de l'échec de l'opération en français ; « — » quand elle n'a pas échoué.
fn failure_text(value: &Value) -> String {
    match value.get("failure_code").and_then(Value::as_str) {
        Some(code) => crate::presentation::vocabulary::failure_code_label(code),
        None => "—".to_owned(),
    }
}

/// Horodatage RFC 3339 au format commun des fiches (minute, fuseau explicite).
fn short_time(value: &Value, key: &str) -> String {
    super::format_instant_text(&text(value, key))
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
            state_label(run),
            text(run, "executions"),
            failure_text(run),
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
        .add("État", state_label(&record))
        .add("Exécutions", text(&record, "executions"))
        .add("Version sémantique", text(&record, "semantic_version"))
        .add("Créée", short_time(&record, "created_at"))
        .add("Mise à jour", short_time(&record, "updated_at"));
    if record.get("failure_code").is_some_and(|code| !code.is_null()) {
        summary.add("Échec", failure_text(&record));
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
            crate::presentation::vocabulary::state_text(&text(checkpoint, "stage")),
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

/// Totaux d'usage et, si demandé, agrégats regroupés.
#[derive(Debug, Serialize)]
pub(crate) struct AiUsageReport {
    pub(crate) since: Option<chrono::DateTime<chrono::Utc>>,
    pub(crate) total: nemo_ai::AiUsageSummary,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) grouped_by: Option<nemo_ai::AiUsageGrouping>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) groups: Vec<nemo_ai::AiUsageAggregate>,
}

fn usage_costs(summary: &nemo_ai::AiUsageSummary) -> String {
    let mut parts = summary
        .cost_by_currency
        .iter()
        .map(|(currency, amount)| format_money(*amount, currency))
        .collect::<Vec<_>>();
    if summary.uncosted_count > 0 {
        parts.push(format!("{} sans tarif", format_count(summary.uncosted_count)));
    }
    if parts.is_empty() { "—".to_owned() } else { parts.join(" + ") }
}

fn usage_row(label: String, summary: &nemo_ai::AiUsageSummary) -> Vec<String> {
    vec![
        label,
        format_count(summary.request_count),
        format_count(summary.succeeded_count),
        format_count(summary.failed_count),
        format_count(summary.reported_input_tokens),
        format_count(summary.reported_output_tokens),
        usage_costs(summary),
        format_duration_ms(summary.duration_ms),
    ]
}

fn usage_grouping_label(grouping: nemo_ai::AiUsageGrouping) -> &'static str {
    match grouping {
        nemo_ai::AiUsageGrouping::ProviderProfile => "Profil",
        nemo_ai::AiUsageGrouping::ProviderKind => "Fournisseur",
        nemo_ai::AiUsageGrouping::Model => "Modèle",
        nemo_ai::AiUsageGrouping::Capability => "Capacité",
        nemo_ai::AiUsageGrouping::OperationType => "Type d'opération",
        nemo_ai::AiUsageGrouping::Day => "Jour (UTC)",
    }
}

/// `nemo ai usage` : un tableau Total puis un par groupe, des phrases quand rien ne
/// correspond. Le JSON `data` reste le rapport complet.
pub(crate) fn ai_usage_model(report: &AiUsageReport) -> Result<PresentationModel> {
    let mut model = presentation_from_data("Consommation IA", report)?;
    if let Some(since) = report.since {
        let mut kv = KeyValueGroup::new();
        kv.add("Depuis le", crate::cli::format_instant(&since));
        model.add_key_values(kv);
    }
    if report.total.request_count == 0 {
        model.add_paragraph(
            "Aucun appel IA enregistré pour ce filtre ; élargis la période ou retire un filtre.",
        );
        return Ok(model);
    }
    let first_column = report.grouped_by.map_or("", usage_grouping_label);
    let mut table = nemo_core::PresentationTable::new([
        if first_column.is_empty() { "Total" } else { first_column },
        "Requêtes",
        "Réussies",
        "Échecs",
        "Jetons d'entrée",
        "Jetons de sortie",
        "Coût",
        "Durée",
    ]);
    if report.grouped_by.is_some() {
        for group in &report.groups {
            table.add_row(usage_row(group.key.clone(), &group.summary));
        }
        table.add_row(usage_row("Total".to_owned(), &report.total));
    } else {
        table.add_row(usage_row("Total".to_owned(), &report.total));
    }
    model.add_table(table);
    if report.total.uncosted_count > 0 {
        model.add_paragraph(
            "Les appels « sans tarif » n'ont pas de coût connu : aucun tarif n'est déclaré pour leur profil ; déclare-le avec `nemo config providers set-pricing <profil> --currency <devise> --input-per-million <prix> --output-per-million <prix>`.",
        );
    }
    Ok(model)
}

#[cfg(test)]
mod usage_tests {
    use std::io::Cursor;

    use super::{AiUsageReport, ai_usage_model};

    fn render(report: &AiUsageReport) -> Result<String, Box<dyn std::error::Error>> {
        let mut output = Cursor::new(Vec::new());
        crate::cli::output::render_model_to(&mut output, false, &ai_usage_model(report)?, false)?;
        Ok(String::from_utf8(output.into_inner())?)
    }

    fn summary(requests: u64, euros: f64) -> nemo_ai::AiUsageSummary {
        let mut summary = nemo_ai::AiUsageSummary {
            request_count: requests,
            succeeded_count: requests,
            reported_input_tokens: 1_234_567,
            reported_output_tokens: 89,
            duration_ms: 65_000,
            ..nemo_ai::AiUsageSummary::default()
        };
        summary.cost_by_currency.insert("EUR".to_owned(), euros);
        summary
    }

    #[test]
    fn usage_is_a_french_table_with_decimal_comma_currency_and_no_cut_keys()
    -> Result<(), Box<dyn std::error::Error>> {
        let report = AiUsageReport {
            since: None,
            total: summary(3, 0.000_246),
            grouped_by: Some(nemo_ai::AiUsageGrouping::Day),
            groups: vec![nemo_ai::AiUsageAggregate {
                key: "2026-12-20".to_owned(),
                summary: summary(3, 0.000_246),
            }],
        };
        let text = render(&report)?;
        for expected in ["Jour", "Requêtes", "Jetons d'entrée", "2026-12-20", "0,000246\u{a0}EUR"]
        {
            assert!(text.contains(expected), "{expected} absent de :\n{text}");
        }
        assert!(text.contains("1\u{202f}234\u{202f}567"), "{text}");
        for banned in ["cost_by_currency", "reported_total_tokens", "0.000246", "Champ"] {
            assert!(!text.contains(banned), "{banned} dans :\n{text}");
        }
        Ok(())
    }

    #[test]
    fn instants_use_the_common_format_with_an_explicit_zone() {
        let value = serde_json::json!({ "created_at": "2026-12-11T04:11:16.96123Z" });
        assert_eq!(super::short_time(&value, "created_at"), "2026-12-11 04:11 UTC");
        let value = serde_json::json!({ "created_at": "2026-12-11T23:30:00+02:00" });
        assert_eq!(super::short_time(&value, "created_at"), "2026-12-11 21:30 UTC");
    }

    #[test]
    fn an_empty_filter_says_so_in_a_sentence() -> Result<(), Box<dyn std::error::Error>> {
        let report = AiUsageReport {
            since: None,
            total: nemo_ai::AiUsageSummary::default(),
            grouped_by: None,
            groups: Vec::new(),
        };
        let text = render(&report)?;
        assert!(text.contains("Aucun appel IA enregistré pour ce filtre"), "{text}");
        Ok(())
    }

    #[test]
    fn run_states_are_shown_in_french_while_the_json_keeps_the_raw_value()
    -> Result<(), Box<dyn std::error::Error>> {
        let run = serde_json::json!({
            "operation_id": "01980000-0000-7000-8000-000000000001",
            "operation_type": "digest",
            "state": "failed",
            "executions": 2,
            "failure_code": "provider_error",
            "created_at": "2026-12-11T04:11:00Z",
            "updated_at": "2026-12-11T04:12:00Z",
        });
        let list = super::ai_runs_model(serde_json::json!([run.clone()]));
        let mut output = Cursor::new(Vec::new());
        crate::cli::output::render_model_to(&mut output, false, &list, false)?;
        let text = String::from_utf8(output.into_inner())?;
        assert!(text.contains("échouée"), "{text}");
        assert!(!text.contains("failed"), "{text}");
        let show = super::ai_run_model(serde_json::json!({ "record": run, "checkpoints": [] }));
        let mut output = Cursor::new(Vec::new());
        crate::cli::output::render_model_to(&mut output, false, &show, false)?;
        let text = String::from_utf8(output.into_inner())?;
        assert!(text.contains("échouée"), "{text}");
        assert!(!text.contains("failed"), "{text}");
        assert_eq!(nemo_ai::AiRunState::Running.label(), "en cours");
        Ok(())
    }
}

/// Pauses IA actives : un tableau français (profils, clé de quota, fin, reste, échecs
/// consécutifs). Le document `--json` garde `cooldowns` tel quel.
pub(crate) fn ai_cooldowns_model(data: Value) -> PresentationModel {
    let cooldowns = data.get("cooldowns").and_then(Value::as_array).cloned().unwrap_or_default();
    let mut model = PresentationModel::with_title("Pauses IA").with_data(data);
    if cooldowns.is_empty() {
        model.add_paragraph("Aucune pause IA active.");
        return model;
    }
    let mut table = nemo_core::PresentationTable::new([
        "Profils",
        "Clé de quota",
        "Fin",
        "Reste",
        "Échecs consécutifs",
    ]);
    for cooldown in &cooldowns {
        let profiles = cooldown
            .get("profiles")
            .and_then(Value::as_array)
            .map(|profiles| {
                profiles.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", ")
            })
            .filter(|profiles| !profiles.is_empty())
            .unwrap_or_else(|| "—".to_owned());
        table.add_row([
            profiles,
            text(cooldown, "quota_key"),
            short_time(cooldown, "until"),
            text(cooldown, "remaining"),
            text(cooldown, "consecutive_failures"),
        ]);
    }
    model.add_table(table);
    model.add_paragraph(
        "Lever une pause : `nemo ai cooldowns clear <profil>` ou `nemo ai cooldowns clear --all`.",
    );
    model
}

/// Résultat de `nemo ai cooldowns clear` : une phrase, jamais l'identifiant interne de l'état.
pub(crate) fn ai_cooldowns_cleared_model(
    data: Value,
    profile: Option<&str>,
    cleared: usize,
) -> PresentationModel {
    let scope = profile.map_or_else(
        || "pour tous les profils".to_owned(),
        |profile| format!("du profil `{profile}`"),
    );
    let sentence = match cleared {
        0 => format!("Aucune pause IA active {scope}."),
        1 => format!("1 pause IA levée {scope}."),
        count => format!("{count} pauses IA levées {scope}."),
    };
    let mut model = PresentationModel::with_title("Pauses IA levées")
        .with_badge(nemo_core::PresentationBadge::success("LEVÉES"))
        .with_data(data);
    model.add_paragraph(sentence);
    model
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rendered(model: &PresentationModel) -> String {
        let mut output = std::io::Cursor::new(Vec::new());
        crate::cli::output::render_model_to(&mut output, false, model, false).map_or_else(
            |error| error.to_string(),
            |()| String::from_utf8(output.into_inner()).unwrap_or_default(),
        )
    }

    #[test]
    fn cooldowns_are_a_french_table_with_a_year_and_no_internal_fields() {
        let model = ai_cooldowns_model(serde_json::json!({"cooldowns": [{
            "profiles": ["gemini", "autre"],
            "quota_key": "google",
            "until": "2026-12-23T14:43:41+00:00",
            "until_local": "23/12 14:43:41",
            "remaining": "10 min 00 s",
            "remaining_ms": 600_000,
            "consecutive_failures": 3
        }]}));
        let text = rendered(&model);
        for expected in [
            "Pauses IA",
            "Clé de quota",
            "Échecs consécutifs",
            "gemini, autre",
            "2026-12-23 14:43 UTC",
            "10 min 00 s",
        ] {
            assert!(text.contains(expected), "« {expected} » absent de :\n{text}");
        }
        for banned in ["Consecutive", "Remaining ms", "Until local", "Quota key"] {
            assert!(!text.contains(banned), "{banned} dans :\n{text}");
        }
    }

    #[test]
    fn clearing_cooldowns_says_how_many_in_a_sentence() {
        let model = ai_cooldowns_cleared_model(serde_json::json!({}), Some("loc"), 1);
        let text = rendered(&model);
        assert!(text.contains("1 pause IA levée du profil `loc`"), "{text}");
        assert!(!text.contains("cooldowns_cleared"), "{text}");
        let none = rendered(&ai_cooldowns_cleared_model(serde_json::json!({}), None, 0));
        assert!(none.contains("Aucune pause IA active pour tous les profils"), "{none}");
    }

    #[test]
    fn an_operation_failure_is_explained_in_french() {
        let table = ai_runs_model(serde_json::json!([{
            "operation_id": "01a2b4738a310feb0000000000000000",
            "operation_type": "digest",
            "state": "failed",
            "executions": 1,
            "failure_code": "cannot_reduce",
            "created_at": "2026-12-23T10:00:00Z",
            "updated_at": "2026-12-23T10:00:00Z"
        }]));
        let text = rendered(&table);
        assert!(!text.contains("cannot_reduce"), "{text}");
        assert!(text.contains("synthèse impossible"), "{text}");
    }
}
