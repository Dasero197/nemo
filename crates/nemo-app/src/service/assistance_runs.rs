//! Champs de manifeste communs aux runs d'assistance IA (suggestions de topics, brouillons de questions).

/// Ajoute au manifeste d'un run les champs issus du rapport d'exécution du moteur d'IA.
pub(super) fn apply_engine_fields(
    manifest: &mut serde_json::Value,
    report: &nemo_ai::AiExecutionReport,
) {
    manifest["ai_operation_id"] = serde_json::json!(report.operation_id);
    manifest["generation_mode"] = serde_json::json!(match report.mode {
        nemo_ai::AiExecutionMode::OneShot => "single_shot",
        nemo_ai::AiExecutionMode::MapReduce => "map_reduce",
    });
    manifest["map_unit_count"] = serde_json::json!(report.map_units);
    manifest["reused_checkpoints"] = serde_json::json!(report.reused_checkpoints);
    manifest["reused_result"] = serde_json::json!(report.reused_result);
    manifest["token_usage"] = serde_json::json!(report.usage);
}
