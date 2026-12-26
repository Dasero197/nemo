//! Vues du digest : préparation, plan, exécution, reprise et sélection.

use super::*;
use crate::presentation::vocabulary::state_text;

/// Nombre d'extraits par compaction effectivement appliquée, dans l'ordre
/// normalisation, nettoyage, condensation (modes absents omis).
pub(crate) fn applied_compaction_counts(
    packet: &nemo_app::DigestPreparedPacket,
) -> Vec<(nemo_app::CompactionMode, usize)> {
    use nemo_app::CompactionMode;
    [CompactionMode::Normalisation, CompactionMode::Nettoyage, CompactionMode::Condensation]
        .into_iter()
        .map(|mode| {
            let count = packet
                .chunks
                .iter()
                .filter(|chunk| {
                    chunk.compaction.as_ref().map_or(CompactionMode::Normalisation, |c| c.mode)
                        == mode
                })
                .count();
            (mode, count)
        })
        .filter(|(_, count)| *count > 0)
        .collect()
}

/// Ce que la sélection demandée n'a pas trouvé : un extrait sans compaction IA
/// garde sa normalisation, ce qui passerait inaperçu sans ce rappel. `None` si
/// tout ce qui était demandé a été appliqué.
pub(crate) fn compaction_fallback_notice(
    packet: &nemo_app::DigestPreparedPacket,
    selection: nemo_app::CompactionSelection,
    session_reference: &str,
) -> Option<String> {
    use nemo_app::{CompactionMode, CompactionSelection};
    let counts = applied_compaction_counts(packet);
    let count_of = |wanted: CompactionMode| {
        counts.iter().find(|(mode, _)| *mode == wanted).map_or(0, |(_, count)| *count)
    };
    let normalised = count_of(CompactionMode::Normalisation);
    if normalised == 0 {
        return None;
    }
    match selection {
        CompactionSelection::Only(CompactionMode::Normalisation) => None,
        CompactionSelection::Only(mode) => Some(format!(
            "{normalised} extrait(s) sur {} sans compaction `{}` : normalisation appliquée. \
             `digest prepare` ne compacte pas lui-même ; pour produire cette compaction (appel IA) : \
             `{}`, avec les mêmes options OCR et exclusions.",
            packet.chunks.len(),
            mode.as_str(),
            crate::cli::hints::compact_run(mode.as_str(), session_reference)
        )),
        CompactionSelection::Auto if normalised == packet.chunks.len() => Some(format!(
            "Aucune compaction IA pour cette séance : normalisation appliquée à tous les extraits. \
             Pour compacter (appel IA) : `{}` \
             (ou `--mode condensation`), puis relance `digest prepare`.",
            crate::cli::hints::compact_run(CompactionMode::Nettoyage.as_str(), session_reference)
        )),
        CompactionSelection::Auto => None,
    }
}

pub(crate) fn emit_digest_prepared(
    json: bool,
    preparation: &nemo_app::DigestPreparation,
    path: &str,
) -> Result<()> {
    let packet = &preparation.packet;
    let compaction_counts = applied_compaction_counts(packet);
    let compaction_summary = compaction_counts
        .iter()
        .map(|(mode, count)| format!("{count} {}", mode.as_str()))
        .collect::<Vec<_>>()
        .join(" · ");
    // Le plan dépend du profil fournisseur : il est calculé à la demande.
    // Sans extrait, aucun plan n'est possible : annoncer la commande promettrait un échec.
    let plan_command = (!packet.chunks.is_empty())
        .then(|| crate::cli::hints::digest_plan(&short_or_full(&packet.session_id)).to_string());
    let data = serde_json::json!({
        "status": packet.status,
        "reused_existing": preparation.reused_existing,
        "input_fingerprint": packet.input_fingerprint,
        "packet_id": packet.packet_id,
        "session_id": packet.session_id,
        "session_title": packet.session_title,
        "chunk_count": packet.chunks.len(),
        "applied_compaction": compaction_counts
            .iter()
            .map(|(mode, count)| (mode.as_str().to_owned(), serde_json::json!(count)))
            .collect::<serde_json::Map<_, _>>(),
        "lexicon_term_count": packet.lexicon_terms.len(),
        "omitted_material_count": packet.omitted_materials.len(),
        "omitted_materials": packet.omitted_materials,
        "path": path,
        "plan_command": plan_command,
    });
    let title = if preparation.reused_existing {
        "Sources inchangées — paquet de contexte existant réutilisé, aucun digest IA généré"
    } else {
        "Paquet de contexte préparé — aucun digest IA généré"
    };
    let mut model = presentation_from_data(title, &data)?;
    let mut kv = KeyValueGroup::new();
    kv.add("Séance", format!("{} · {}", packet.session_title, short_or_full(&packet.session_id)))
        .add(
            "Contenu",
            format!(
                "{} extrait(s) · {} terme(s) de lexique · {} ressource(s) ignorée(s)",
                packet.chunks.len(),
                packet.lexicon_terms.len(),
                packet.omitted_materials.len()
            ),
        )
        .add(
            "Compaction appliquée",
            if compaction_summary.is_empty() { "—".to_owned() } else { compaction_summary },
        )
        .add("Fichier", path.to_owned());
    if let Some(plan_command) = &plan_command {
        kv.add("Plan de génération", plan_command.clone());
    }
    model.add_key_values(kv);
    if plan_command.is_none() {
        let advice = packet.empty_packet_advice();
        model.add_paragraph(format!(
            "Ce paquet ne contient aucun extrait : {advice}. Aucun digest ne peut être planifié tant qu'il reste vide."
        ));
    }
    for unusable in &preparation.unusable_compactions {
        model.add_paragraph(format!(
            "{} extrait(s) avaient une compaction `{}` qui ne passe plus les contrôles de fidélité (fichier modifié ou seuils changés) : elle est ignorée et la normalisation est appliquée. Refais-la avec `{}`.",
            unusable.count,
            unusable.mode.as_str(),
            crate::cli::hints::compact_run(unusable.mode.as_str(), &packet.session_id)
        ));
    }

    if !packet.omitted_materials.is_empty() {
        let mut table = PresentationTable::new(["Ressource ignorée", "Média", "Motif"]);
        for omitted in &packet.omitted_materials {
            table.add_row([
                omitted.title.clone(),
                omitted.media_kind.clone(),
                omitted.reason.clone(),
            ]);
        }
        model.add_table(table);
    }
    emit_presentation(json, &model)
}

pub(crate) fn emit_digest_plan(
    json: bool,
    report: &nemo_app::DigestPlanningReport,
    explain: bool,
    ollama: bool,
) -> Result<()> {
    let model = digest_plan_presentation_model(report, explain, ollama)?;
    emit_presentation(json, &model)
}

fn planned_request_summary(request: &nemo_ai::AiPlannedRequest) -> String {
    format!(
        "entrée ≤ {} / budget {} · sortie estimée {} / budget {}{}",
        request.input_tokens_upper_bound,
        request.input_budget,
        request.expected_output_tokens,
        request.output_budget,
        if request.within_context { "" } else { " · hors fenêtre sûre" }
    )
}

fn digest_plan_presentation_model(
    report: &nemo_app::DigestPlanningReport,
    explain: bool,
    ollama: bool,
) -> Result<PresentationModel> {
    let plan = &report.plan;
    let (mode, decision) = match (plan.mode, plan.decision) {
        (nemo_ai::AiExecutionMode::OneShot, _) => (
            "One-Shot",
            "le prompt complet et la sortie estimée tiennent dans les budgets One-Shot",
        ),
        (nemo_ai::AiExecutionMode::MapReduce, nemo_ai::AiPlanDecision::OutputExceedsOneShot) => {
            ("Map-Reduce", "la sortie estimée dépasse le budget de sortie One-Shot")
        }
        (nemo_ai::AiExecutionMode::MapReduce, _) => (
            "Map-Reduce",
            "le prompt complet dépasse le budget d'entrée One-Shot ou la fenêtre sûre",
        ),
    };
    let mut model = presentation_from_data(format!("Plan Digest — {mode}"), report)?
        .with_badge(PresentationBadge::info("SANS APPEL IA"));
    let mut kv = KeyValueGroup::new();
    kv.add("Séance", short_or_full(&report.session_id))
        .add("Paquet", short_or_full(&report.packet_id))
        .add("Niveau de détail", detail_level_label(&report.detail_level))
        .add("Profil / modèle", format!("{} / {}", plan.provider_profile_id, plan.model))
        .add(
            "Décompte des jetons",
            format!("{} (incertitude {} %)", plan.tokenizer_id, plan.tokenizer_uncertainty_percent),
        )
        .add("Décision", decision.to_owned())
        .add("One-Shot", planned_request_summary(&plan.one_shot))
        .add(
            "Sortie calibrée",
            plan.calibrated_output_percent.map_or_else(
                || "aucune calibration (usage insuffisant)".to_owned(),
                |percent| format!("{percent} % de l'entrée"),
            ),
        );
    if !plan.map_units.is_empty() {
        let input_total = plan
            .map_units
            .iter()
            .map(|unit| unit.request.input_tokens_upper_bound)
            .fold(0_u64, u64::saturating_add);
        kv.add(
            "Unités Map",
            format!(
                "{} · entrée totale ≤ {} jetons · contenu ≤ {} par unité, instructions fixes en plus",
                plan.map_units.len(),
                input_total,
                plan.budgets.map_input_tokens
            ),
        );
    }
    if let Some(reduce) = plan.reduce.as_ref() {
        kv.add(
            "Reduce",
            match reduce.reduction {
                nemo_ai::AiReduction::Local => "consolidation locale, sans appel IA".to_owned(),
                nemo_ai::AiReduction::Model => format!(
                    "≥ {} niveau(x) · entrée estimée {} / budget {} · fan-in ≤ {}",
                    reduce.minimum_levels,
                    reduce.estimated_input_tokens,
                    reduce.input_budget,
                    reduce.max_children
                ),
            },
        );
    }
    let level = report.assessment.level;
    let load = crate::cli::handlers::workload_charge_row(&report.workload);
    kv.add_pair(match level {
        nemo_app::WorkloadLevel::Ok => nemo_core::KeyValuePair::new("Charge", load),
        nemo_app::WorkloadLevel::Warning => nemo_core::KeyValuePair::new("Charge", load)
            .with_badge(PresentationBadge::warning("VOLUMINEUX")),
        nemo_app::WorkloadLevel::ConfirmationRequired => {
            nemo_core::KeyValuePair::new("Charge", load)
                .with_badge(PresentationBadge::error("ACCORD REQUIS"))
        }
    });
    model.add_key_values(kv);
    if level == nemo_app::WorkloadLevel::Ok {
        if let Some(line) = crate::cli::handlers::workload_fixed_instructions_line(&report.workload)
        {
            model.add_paragraph(line);
        }
    } else {
        let notice = crate::cli::handlers::workload_notice_model(
            &report.workload,
            &report.assessment,
            &crate::cli::handlers::WorkloadNoticeContext {
                operation: crate::cli::handlers::WorkloadOperation::Digest,
                target: &report.session_id,
                accept_command: crate::cli::hints::digest_run_yes(&report.session_id).to_string(),
                profile_id: &plan.provider_profile_id,
                ollama,
                enrichment: report.workload.enrichment_not_counted,
                resume: None,
            },
        );
        if let Some(title) = notice.title.clone() {
            model.add_heading(title);
        }
        model.sections.extend(notice.sections);
    }
    if explain && !plan.map_units.is_empty() {
        let mut table = PresentationTable::new(["Unité", "Éléments", "Entrée ≤", "Sortie estimée"]);
        for unit in &plan.map_units {
            table.add_row([
                unit.unit_id.clone(),
                unit.item_ids.len().to_string(),
                unit.request.input_tokens_upper_bound.to_string(),
                unit.request.expected_output_tokens.to_string(),
            ]);
        }
        model.add_table(table);
    }
    model.add_paragraph(
        "Les groupes Reduce réels sont formés à l'exécution à partir des sorties Map produites."
            .to_owned(),
    );
    Ok(model)
}

pub(crate) fn emit_digest_run_outcome(
    json: bool,
    title: &str,
    outcome: &nemo_app::DigestRunOutcome,
) -> Result<()> {
    let model = digest_run_outcome_presentation_model(title, outcome)?;
    emit_presentation(json, &model)
}

fn digest_run_outcome_presentation_model(
    title: &str,
    outcome: &nemo_app::DigestRunOutcome,
) -> Result<PresentationModel> {
    let mut model =
        presentation_from_data(title, outcome)?.with_badge(PresentationBadge::info("À RELIRE"));
    let mut kv = KeyValueGroup::new();
    kv.add("Séance", format!("{} · {}", outcome.session_title, short_or_full(&outcome.session_id)))
        .add(
            "Fournisseur demandé",
            format!(
                "{} / {} / {}",
                outcome.provider_profile_id, outcome.provider_kind, outcome.model
            ),
        )
        .add(
            "Profils utilisés",
            if outcome.provider_profiles_used.is_empty() {
                "aucun".to_owned()
            } else {
                outcome.provider_profiles_used.join(", ")
            },
        )
        .add(
            "Éléments / état",
            format!(
                "{} · {}",
                outcome.item_count,
                crate::presentation::vocabulary::state_text(&outcome.review_state)
            ),
        )
        .add(
            "Questions sources",
            format!(
                "{} · {}",
                crate::cli::handlers::count_noun(
                    outcome.source_questions_created_count as u64,
                    "brouillon",
                    "brouillons"
                ),
                crate::cli::handlers::count_noun(
                    outcome.source_questions_revised_count as u64,
                    "version enrichie",
                    "versions enrichies"
                ),
            ),
        )
        .add("Compléments IA", outcome.enriched_item_count.to_string())
        .add("Job / run", format!("{} · {}", outcome.job_reference, outcome.run_reference))
        .add("Paquet source", short_or_full(&outcome.packet_id))
        .add("Digest", outcome.digest_path.clone())
        .add("Requête envoyée", outcome.request_path.clone())
        .add("Réponse brute", outcome.raw_response_path.clone())
        .add("Manifeste du run", outcome.manifest_path.clone())
        .add(
            "Origine",
            match outcome.disposition {
                nemo_app::DigestRunDisposition::Generated => "nouvelle génération",
                nemo_app::DigestRunDisposition::Resumed => "reprise : étapes validées non rejouées",
                nemo_app::DigestRunDisposition::ResumedReplayed => {
                    "reprise : aucune étape validée réutilisable, tout rejoué"
                }
                nemo_app::DigestRunDisposition::ReusedExisting => {
                    "run existant réutilisé, aucun appel IA"
                }
            },
        );
    if !outcome.abandoned_run_references.is_empty() {
        kv.add("Runs abandonnés", outcome.abandoned_run_references.join(", "));
    }
    model.add_key_values(kv);
    if let Some(paragraph) = dropped_questions_paragraph(&outcome.source_questions_dropped) {
        model.add_paragraph(paragraph);
    }
    if let Some(paragraph) = dropped_digest_items_paragraph(&outcome.digest_items_dropped) {
        model.add_paragraph(paragraph);
    }
    if outcome.disposition == nemo_app::DigestRunDisposition::ResumedReplayed {
        model.add_paragraph(
            "Les étapes validées du premier lancement n'étaient plus réutilisables : les limites du profil (`nemo config providers set-model-limits`), son modèle ou ses entrées ont changé, donc le découpage aussi. Tout a été rejoué et facturé de nouveau.",
        );
    }
    model.add_paragraph(review_actions(&outcome.run_reference));
    Ok(model)
}

pub(crate) fn emit_resumable_digest_runs(
    json: bool,
    runs: &[nemo_app::DigestResumableRunSummary],
) -> Result<()> {
    let mut model = presentation_from_data("Runs Digest reprenables", runs)?;
    if runs.is_empty() {
        model.add_paragraph("Aucun run Digest non abouti parmi les 100 derniers jobs.");
        return emit_presentation(json, &model);
    }

    let mut table = PresentationTable::new([
        "Run",
        "Job / tentative",
        "Tentatives",
        "Opération IA",
        "Exécutions IA",
        "Étapes validées",
        "Profil",
        "Reprise",
    ])
    .with_status_columns([1, 3, 7]);
    for run in runs {
        table.add_row([
            run.run_reference.clone(),
            format!("{} / {}", state_text(&run.job_state), state_text(&run.run_state)),
            run.attempt_count.to_string(),
            state_text(&run.ai_operation_state),
            run.ai_executions.to_string(),
            run.validated_steps.to_string(),
            run.provider_profile_id.clone(),
            if run.can_resume { "oui" } else { "non" }.to_owned(),
        ]);
    }
    model.add_table(table);

    for run in runs.iter().filter(|run| run.failure_message.is_some()) {
        model.add_heading(format!("Diagnostic du run {}", run.run_reference));
        let mut diag = KeyValueGroup::new();
        if let Some(code) = run.failure_code.as_deref() {
            diag.add("Cause", crate::presentation::vocabulary::failure_code_label(code));
        }
        if let Some(message) = run.failure_message.as_deref() {
            diag.add("Échec du traitement", message.to_owned());
        }
        if let Some(operation_id) = run.ai_operation_id.as_deref() {
            diag.add("Opération IA", operation_id.to_owned());
        }
        diag.add("Détails complets", crate::cli::hints::jobs_show(&run.job_reference).to_string());
        model.add_key_values(diag);
    }

    let notes = runs
        .iter()
        .filter(|run| !run.can_resume && !run.empty_result)
        .filter_map(|run| {
            run.unavailable_reason
                .as_deref()
                .map(|reason| format!("{} : {}", run.run_reference, reason))
        })
        .collect::<Vec<_>>();
    if !notes.is_empty() {
        model.add_list(PresentationList::bullet(notes));
    }
    let empty = runs.iter().filter(|run| run.empty_result).collect::<Vec<_>>();
    if !empty.is_empty() {
        model.add_list(PresentationList::bullet(empty.iter().map(|run| {
            format!(
                "{} : aucun élément dans le résultat, inutile de le reprendre ; vérifie les sources avec `nemo doc list`, puis relance avec `nemo digest run <séance> --abandon`",
                run.run_reference
            )
        })));
    }
    if runs.iter().any(|run| run.can_resume) {
        model.add_paragraph(
            "Reprendre : `nemo digest resume <run-ref>` ; seules les étapes non validées sont rejouées.",
        );
    }
    emit_presentation(json, &model)
}

/// Diagnostic d'un run Digest : les champs du run en texte, puis les étapes
/// validées en un tableau compact (une ligne par étape). Le document `--json`
/// garde toutes les données.
pub(crate) fn emit_digest_run_diagnostics(
    json: bool,
    diagnostics: &serde_json::Value,
) -> Result<()> {
    emit_presentation(json, &digest_run_diagnostics_model(diagnostics)?)
}

fn digest_run_diagnostics_model(diagnostics: &serde_json::Value) -> Result<PresentationModel> {
    let steps = diagnostics
        .get("validated_steps")
        .and_then(serde_json::Value::as_array)
        .filter(|steps| !steps.is_empty());
    let Some(steps) = steps else {
        return Ok(crate::presentation::presentation_model(&presentation_data_value(diagnostics)?));
    };
    let mut summary = diagnostics.clone();
    if let Some(fields) = summary.as_object_mut() {
        fields.remove("validated_steps");
    }
    let mut model = crate::presentation::presentation_model(&presentation_data_value(&summary)?)
        .with_data(presentation_data_value(diagnostics)?);
    model.add_heading(format!("Étapes validées ({})", steps.len()));
    let text = |step: &serde_json::Value, key: &str| {
        step.get(key).and_then(serde_json::Value::as_str).unwrap_or("-").to_owned()
    };
    let tokens = |step: &serde_json::Value, key: &str| {
        step.get("usage")
            .and_then(|usage| usage.get(key))
            .and_then(serde_json::Value::as_u64)
            .map_or_else(|| "-".to_owned(), workload::format_count)
    };
    let mut table =
        PresentationTable::new(["Étape", "Profil", "Modèle", "Jetons entrée", "Jetons sortie"]);
    for step in steps {
        table.add_row([
            state_text(&text(step, "stage")),
            text(step, "provider_profile_id"),
            text(step, "model"),
            tokens(step, "input_tokens"),
            tokens(step, "output_tokens"),
        ]);
    }
    model.add_table(table);
    Ok(model)
}

/// Décision ou correction d'un élément de digest : un titre, un badge et des phrases ;
/// le document `--json` garde l'instantané complet.
pub(crate) fn emit_digest_review_outcome(
    json: bool,
    action: DigestReviewVerb,
    outcome: &nemo_app::DigestReviewOutcome,
) -> Result<()> {
    let (title, badge, sentence) = match action {
        DigestReviewVerb::Approve => (
            "Élément approuvé",
            PresentationBadge::success("APPROUVÉ"),
            format!("L'élément `{}` est approuvé.", outcome.item_id),
        ),
        DigestReviewVerb::Reject => (
            "Élément rejeté",
            PresentationBadge::warning("REJETÉ"),
            format!("L'élément `{}` est rejeté.", outcome.item_id),
        ),
        DigestReviewVerb::Edit => (
            "Élément corrigé",
            PresentationBadge::success("CORRIGÉ"),
            format!("L'élément `{}` est corrigé.", outcome.item_id),
        ),
    };
    let mut model = outcome_model(
        title,
        badge,
        [
            sentence,
            format!(
                "État de l'élément : {}. Révision de la revue : {}.",
                crate::presentation::vocabulary::state_text(&outcome.review_state),
                outcome.review_revision
            ),
        ],
        outcome,
    )?;
    model.add_paragraph(review_actions(&outcome.run_reference));
    emit_presentation(json, &model)
}

/// Décision prise sur un élément de digest, pour le titre du résultat.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DigestReviewVerb {
    Approve,
    Reject,
    Edit,
}

pub(crate) fn emit_digest_notes_adopted(
    json: bool,
    outcome: &nemo_app::DigestNotesAdoptionOutcome,
) -> Result<()> {
    let mut model = presentation_from_data("Notes approuvées adoptées", outcome)?
        .with_badge(PresentationBadge::success("ADOPTÉ"));
    let mut kv = KeyValueGroup::new();
    kv.add("Run", outcome.run_reference.clone())
        .add("Révision de revue", outcome.review_revision.to_string())
        .add("Éléments adoptés", outcome.approved_items.to_string())
        .add("Fichier", outcome.path.clone())
        .add("SHA-256", outcome.sha256.clone());
    model.add_key_values(kv);
    emit_presentation(json, &model)
}

pub(crate) fn emit_digest_run_selected(
    json: bool,
    summary: &nemo_app::DigestRunSummary,
) -> Result<()> {
    let mut model = presentation_from_data("Run Digest sélectionné", summary)?
        .with_badge(PresentationBadge::success("VALIDE"));
    let mut kv = KeyValueGroup::new();
    kv.add("Run", summary.run_reference.clone())
        .add("ID complet", summary.run_id.clone())
        .add("Créé le", crate::cli::handlers::format_instant_text(&summary.created_at))
        .add(
            "Fournisseur",
            format!(
                "{} / {} / {}",
                summary.provider_profile_id, summary.provider_kind, summary.model
            ),
        )
        .add("Éléments", summary.item_count.to_string());
    model.add_key_values(kv);
    emit_presentation(json, &model)
}

#[cfg(test)]
mod specialized_output_tests {
    use std::io::Cursor;

    use super::{
        applied_compaction_counts, compaction_fallback_notice, digest_plan_presentation_model,
        digest_run_outcome_presentation_model,
    };

    const SESSION_UUID: &str = "01a29d12-f539-744b-a0d2-ecf3b35d268f";

    #[test]
    fn digest_plan_view_explains_the_engine_decision_and_map_units()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut profile = nemo_ai::ProviderProfile::new(
            "plan-profile".to_owned(),
            nemo_ai::ProviderKind::Ollama,
            "plan-model".to_owned(),
        );
        profile.max_context_tokens = Some(16_384);
        profile.max_supported_output_tokens = Some(4_096);
        let budgets = profile.token_budgets()?;
        let request = nemo_ai::AiPlannedRequest {
            input_tokens_upper_bound: 900,
            input_budget: 1_000,
            expected_output_tokens: 200,
            output_budget: 400,
            within_context: true,
            fixed_overhead_tokens: 0,
        };
        let plan = nemo_ai::AiExecutionPlan {
            operation_type: "digest".to_owned(),
            semantic_version: "v1".to_owned(),
            provider_profile_id: "plan-profile".to_owned(),
            model: "plan-model".to_owned(),
            tokenizer_id: "tokenizer".to_owned(),
            tokenizer_uncertainty_percent: 10,
            mode: nemo_ai::AiExecutionMode::MapReduce,
            decision: nemo_ai::AiPlanDecision::OutputExceedsOneShot,
            budgets,
            calibrated_output_percent: Some(30),
            one_shot: request,
            map_units: vec![nemo_ai::AiPlannedMapUnit {
                unit_id: "map-0123".to_owned(),
                item_ids: vec!["a".to_owned(), "b".to_owned()],
                request,
            }],
            reduce: Some(nemo_ai::AiPlannedReduce {
                reduction: nemo_ai::AiReduction::Model,
                estimated_input_tokens: 200,
                input_budget: 1_000,
                max_children: 4,
                minimum_levels: 0,
            }),
        };
        let workload = nemo_app::AiWorkload::from_digest_plans(&plan, None, false);
        let assessment = workload.assess(&nemo_app::WorkloadThresholds::default());
        let report = nemo_app::DigestPlanningReport {
            session_id: SESSION_UUID.to_owned(),
            packet_id: "packet-id".to_owned(),
            packet_sha256: "sha".to_owned(),
            detail_level: "detailed".to_owned(),
            digest_input_fingerprint: "fingerprint".to_owned(),
            plan,
            source_questions_plan: None,
            workload,
            assessment,
        };
        let model = digest_plan_presentation_model(&report, true, false)?;
        let mut pretty = Cursor::new(Vec::new());
        crate::cli::output::render_model_to(&mut pretty, false, &model, false)?;
        let pretty = String::from_utf8(pretty.into_inner())?;
        for expected in [
            "Plan Digest — Map-Reduce",
            "SANS APPEL IA",
            "la sortie estimée dépasse le budget de sortie One-Shot",
            "30 % de l'entrée",
            "Charge",
            "appel (Map 1)",
            "map-0123",
            "plan-profile / plan-model",
            "01a2ecf3b35d268f",
            "détaillé",
        ] {
            assert!(pretty.contains(expected), "information de plan absente : {expected}");
        }
        assert!(!pretty.contains(SESSION_UUID), "l'identifiant complet ne doit pas s'afficher");
        assert!(!pretty.contains("detailed"));
        Ok(())
    }

    #[test]
    fn digest_run_summary_exposes_replay_artifacts_and_review_command()
    -> Result<(), Box<dyn std::error::Error>> {
        let outcome = nemo_app::DigestRunOutcome {
            job_id: "job-id".to_owned(),
            job_reference: "job-ref".to_owned(),
            run_id: "run-id".to_owned(),
            run_reference: "run-ref".to_owned(),
            session_id: SESSION_UUID.to_owned(),
            session_title: "Séance de test".to_owned(),
            packet_id: "packet-id".to_owned(),
            provider_profile_id: "provider".to_owned(),
            provider_kind: "local".to_owned(),
            model: "model".to_owned(),
            provider_profiles_used: vec!["provider".to_owned()],
            item_count: 3,
            source_questions_created_count: 1,
            source_questions_revised_count: 0,
            source_questions_dropped: Vec::new(),
            digest_items_dropped: Vec::new(),
            enriched_item_count: 0,
            review_state: "pending".to_owned(),
            digest_path: "digests/run.md".to_owned(),
            raw_response_path: "runs/raw-response.json".to_owned(),
            request_path: "runs/request.json".to_owned(),
            manifest_path: "runs/manifest.json".to_owned(),
            disposition: nemo_app::DigestRunDisposition::ReusedExisting,
            abandoned_run_references: vec!["old-run".to_owned()],
        };
        let model = digest_run_outcome_presentation_model("Digest généré", &outcome)?;

        let mut pretty = Cursor::new(Vec::new());
        crate::cli::output::render_model_to(&mut pretty, false, &model, false)?;
        let pretty = String::from_utf8(pretty.into_inner())?;
        for expected in [
            "runs/request.json",
            "runs/raw-response.json",
            "runs/manifest.json",
            "Questions sources",
            "Compléments IA",
            "run existant réutilisé, aucun appel IA",
            "old-run",
            "nemo review run-ref approve <item-id>",
            "Séance de test · 01a2ecf3b35d268f",
        ] {
            assert!(pretty.contains(expected), "information Digest absente : {expected}");
        }
        assert!(!pretty.contains(SESSION_UUID), "l'identifiant complet ne doit pas s'afficher");

        let mut json_output = Cursor::new(Vec::new());
        crate::cli::output::render_model_to(&mut json_output, true, &model, false)?;
        let json: serde_json::Value = serde_json::from_slice(&json_output.into_inner())?;
        assert_eq!(json["data"]["request_path"], "runs/request.json");
        assert_eq!(json["data"]["manifest_path"], "runs/manifest.json");
        Ok(())
    }

    fn packet_with(modes: &[Option<nemo_app::CompactionMode>]) -> nemo_app::DigestPreparedPacket {
        let chunks = modes
            .iter()
            .enumerate()
            .map(|(index, mode)| nemo_app::DigestContextChunk {
                chunk_id: format!("chunk-{index}"),
                source_id: "source".to_owned(),
                source_kind: "professor_material".to_owned(),
                source_title: "Cours".to_owned(),
                source_media_kind: "text".to_owned(),
                source_format: "text".to_owned(),
                source_revision_id: None,
                page_number: None,
                start_ms: None,
                end_ms: None,
                content: "texte".to_owned(),
                compaction: mode.map(|mode| nemo_app::ChunkCompaction {
                    mode,
                    mode_version: "test".to_owned(),
                    source_sha256: "0".repeat(64),
                }),
            })
            .collect();
        nemo_app::DigestPreparedPacket {
            schema_version: 2,
            packet_id: "packet".to_owned(),
            session_id: "session".to_owned(),
            session_title: "Séance".to_owned(),
            created_at: "2026-12-14T00:00:00Z".to_owned(),
            chunks,
            lexicon_terms: Vec::new(),
            omitted_materials: Vec::new(),
            status: "prepared_for_ai_generation".to_owned(),
            input_fingerprint: None,
        }
    }

    #[test]
    fn prepare_reports_the_compaction_actually_applied_and_its_fallbacks() {
        use nemo_app::{CompactionMode as Mode, CompactionSelection as Selection};
        // Aucune `compact run` : tout retombe sur la normalisation.
        let none = packet_with(&[Some(Mode::Normalisation), Some(Mode::Normalisation)]);
        assert_eq!(applied_compaction_counts(&none), vec![(Mode::Normalisation, 2)]);
        let notice = compaction_fallback_notice(&none, Selection::Only(Mode::Nettoyage), "s1")
            .unwrap_or_default();
        assert!(notice.contains("2 extrait(s) sur 2 sans compaction `nettoyage`"), "{notice}");
        assert!(notice.contains("nemo compact run --mode nettoyage s1"), "{notice}");
        let notice = compaction_fallback_notice(&none, Selection::Auto, "s1").unwrap_or_default();
        assert!(notice.contains("Aucune compaction IA"), "{notice}");
        assert_eq!(
            compaction_fallback_notice(&none, Selection::Only(Mode::Normalisation), "s1"),
            None
        );

        // Compaction partielle : auto ne signale rien, un mode demandé signale le reste.
        let partial = packet_with(&[Some(Mode::Nettoyage), Some(Mode::Normalisation), None]);
        assert_eq!(
            applied_compaction_counts(&partial),
            vec![(Mode::Normalisation, 2), (Mode::Nettoyage, 1)]
        );
        assert_eq!(compaction_fallback_notice(&partial, Selection::Auto, "s1"), None);
        let notice = compaction_fallback_notice(&partial, Selection::Only(Mode::Nettoyage), "s1")
            .unwrap_or_default();
        assert!(notice.starts_with("2 extrait(s) sur 3"), "{notice}");

        let complete = packet_with(&[Some(Mode::Condensation)]);
        assert_eq!(
            compaction_fallback_notice(&complete, Selection::Only(Mode::Condensation), "s1"),
            None
        );
    }
}

#[cfg(test)]
mod diagnostics_tests {
    use super::*;

    fn run_with_steps(count: usize) -> serde_json::Value {
        let steps: Vec<_> = (0..count)
            .map(|index| {
                serde_json::json!({
                    "stage": format!("map-{index}"),
                    "provider_profile_id": "profil-principal",
                    "model": "modele-x",
                    "prompt_version": "v1",
                    "usage": {"input_tokens": 1200, "output_tokens": 300, "total_tokens": 1500},
                    "created_at": "2026-12-22T10:00:00Z",
                })
            })
            .collect();
        serde_json::json!({
            "run_reference": "abc123",
            "provider_profile_id": "profil-principal",
            "model": "modele-x",
            "status": "needs_review",
            "validated_steps": steps,
        })
    }

    #[test]
    fn validated_steps_render_as_one_compact_row_each_and_stay_whole_in_json() -> Result<()> {
        let diagnostics = run_with_steps(40);
        let model = digest_run_diagnostics_model(&diagnostics)?;
        let rendered = format!("{model:?}");
        assert!(!rendered.contains("validated steps["), "{rendered}");
        assert_eq!(model.data(), Some(&diagnostics), "le JSON garde les étapes complètes");
        let mut buffer = Vec::new();
        crate::cli::output::render_model_to(&mut buffer, false, &model, false)?;
        let text = String::from_utf8(buffer)?;
        assert!(text.contains("Étapes validées (40)"), "{text}");
        assert!(text.contains("map-39") && text.contains(&workload::format_count(1_200)), "{text}");
        assert!(!text.contains("provider_profile_id"), "{text}");
        assert!(text.lines().count() < 80, "{} lignes", text.lines().count());
        Ok(())
    }
}
