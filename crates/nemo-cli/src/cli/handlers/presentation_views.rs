use super::*;

pub(crate) fn emit_restore_report(
    json: bool,
    report: &nemo_app::BackupRestoreReport,
) -> Result<()> {
    let title = if report.dry_run {
        "Prévalidation de restauration réussie"
    } else {
        "Restauration terminée"
    };
    let mut model = presentation_from_data(title, report)?
        .with_badge(PresentationBadge::success(if report.dry_run { "DRY-RUN" } else { "OK" }));
    let mut kv = KeyValueGroup::new();
    kv.add("Sauvegarde", report.backup_id.clone())
        .add("Destination", report.destination.display().to_string())
        .add("Fichiers", format!("{} · {} octets", report.files_count, report.total_bytes))
        .add("Médias", if report.media_included { "inclus" } else { "exclus" })
        .add(
            "SQLite",
            format!(
                "migrations jusqu'à {} · {} document(s) FTS5 {}",
                report.database_migration_version,
                report.search_documents_reindexed,
                if report.dry_run { "reconstruisible(s)" } else { "reconstruits" }
            ),
        );
    model.add_key_values(kv);
    if report.dry_run {
        model.add_paragraph("Aucun fichier n'a été restauré ; la destination n'a pas été créée.");
    }
    emit_presentation(json, &model)
}

pub(crate) fn emit_doctor_report(json: bool, report: &nemo_app::DoctorReport) -> Result<()> {
    let mut model = presentation_from_data(
        format!("Nemo {} — doctor {}", report.version, if report.full { "--full" } else { "" })
            .trim_end()
            .to_owned(),
        report,
    )?
    .with_badge(if report.has_errors() {
        PresentationBadge::error("ERREURS")
    } else {
        PresentationBadge::success("OK")
    });

    let mut table =
        PresentationTable::new(["État", "Vérification", "Détail"]).with_status_columns([0]);
    for check in &report.checks {
        let marker = match check.status {
            nemo_app::CheckStatus::Ok => "OK",
            nemo_app::CheckStatus::NotConfigured => "INFO",
            nemo_app::CheckStatus::OptionalMissing => "OPTIONNEL",
            nemo_app::CheckStatus::Warning => "ATTENTION",
            nemo_app::CheckStatus::Error => "ERREUR",
        };
        table.add_row([marker.to_owned(), check.name.clone(), check.detail.clone()]);
    }
    model.add_table(table);
    emit_presentation(json, &model)
}

pub(crate) fn emit_context_show(
    json: bool,
    today: &nemo_app::TodaySummary,
    course: Option<&nemo_domain::Course>,
) -> Result<()> {
    let data = if let Some(course) = course {
        serde_json::json!({
            "date": today.date,
            "context": today.current_context,
            "active_year": today.active_year,
            "course": course
        })
    } else {
        serde_json::to_value(today)?
    };
    let mut model = presentation_from_data("Contexte courant", &data)?;
    let mut kv = KeyValueGroup::new();
    kv.add("Date", today.date.to_string())
        .add("Année", today.active_year.as_deref().unwrap_or("—"))
        .add("Cours", today.current_course.as_deref().unwrap_or("—"))
        .add("Séance", today.current_session.as_deref().unwrap_or("—"));
    if let Some(course) = course {
        kv.add("Cours filtré", format!("{} ({})", course.name, course.id.short_ref()));
    }
    model.add_key_values(kv);
    model.add_paragraph(
        "Utilise `nemo context use <référence>` pour changer le contexte ou `nemo context clear` pour l'effacer.",
    );
    emit_presentation(json, &model)
}

pub(crate) fn emit_audio_devices(
    json: bool,
    devices: &[nemo_core::AudioInputDevice],
) -> Result<()> {
    let mut model = presentation_from_data("Périphériques audio", devices)?;
    if devices.is_empty() {
        model.add_paragraph("Aucun périphérique d'entrée audio détecté.");
    } else {
        let mut table =
            PresentationTable::new(["#", "Périphérique", "Défaut", "ID", "Configuration"]);
        for (index, device) in devices.iter().enumerate() {
            let configuration = device.default_config.as_ref().map_or_else(
                || device.configuration_error.clone().unwrap_or_else(|| "indisponible".to_owned()),
                |config| {
                    format!(
                        "{} Hz · {} canal(aux) · {}",
                        config.sample_rate_hz, config.channels, config.sample_format
                    )
                },
            );
            table.add_row([
                (index + 1).to_string(),
                device.name.clone(),
                if device.is_default { "Oui" } else { "Non" }.to_owned(),
                device.id.clone().unwrap_or_else(|| "indisponible".to_owned()),
                configuration,
            ]);
        }
        model.add_table(table);
    }
    emit_presentation(json, &model)
}

pub(crate) fn emit_audio_resources(
    json: bool,
    resources: &[nemo_app::AudioResourceSummary],
) -> Result<()> {
    let mut model = presentation_from_data("Ressources audio", resources)?;
    if resources.is_empty() {
        model.add_paragraph("Aucune ressource audio trouvée.");
    } else {
        let mut table = PresentationTable::new(["ID", "Nom", "Format", "Chemin", "Séances"])
            .with_status_columns([1]);
        for entry in resources {
            table.add_row([
                entry.material.id.short_ref(),
                entry.material.original_name.clone(),
                entry.material.media_kind.to_string(),
                entry.material.stored_path.clone(),
                entry.session_ids.len().to_string(),
            ]);
        }
        model.add_table(table);
    }
    emit_presentation(json, &model)
}

pub(crate) fn emit_audio_inspect_outcome(
    json: bool,
    outcome: &nemo_app::AudioInspectOutcome,
) -> Result<()> {
    let mut model = presentation_from_data("Inspection audio", outcome)?;
    let mut kv = KeyValueGroup::new();
    kv.add("Ressource", outcome.material_id.short_ref())
        .add("Nom", outcome.original_name.clone())
        .add("Format", outcome.inspection.format_name.clone())
        .add("Durée", format_duration_ms(outcome.inspection.duration_ms))
        .add("Taille", format_size_bytes(outcome.inspection.size_bytes))
        .add("Flux audio", outcome.inspection.audio_streams.len().to_string());
    model.add_key_values(kv);
    emit_presentation(json, &model)
}

pub(crate) fn emit_audio_normalize_outcome(
    json: bool,
    outcome: &nemo_app::AudioNormalizationOutcome,
) -> Result<()> {
    let mut model = presentation_from_data("Normalisation audio terminée", outcome)?
        .with_badge(PresentationBadge::success("OK"));
    let mut kv = KeyValueGroup::new();
    kv.add("Ressource", outcome.material_id.short_ref())
        .add("Sortie", outcome.output_path.clone())
        .add(
            "Job / run",
            format!("{} · {}", outcome.job.id.short_ref(), outcome.run.id.short_ref()),
        );
    model.add_key_values(kv);
    emit_presentation(json, &model)
}

pub(crate) fn emit_pdf_extraction(
    json: bool,
    result: &nemo_app::PdfExtractionOutcome,
    exported_path: Option<&Path>,
) -> Result<()> {
    let extraction = &result.extraction;
    let mut model = if let Some(path) = exported_path {
        let data = serde_json::json!({
            "status": "exported",
            "path": path.display().to_string(),
            "pages": extraction.pages.len(),
            "job_reference": result.job.id.short_ref(),
            "run_reference": result.run.id.short_ref(),
            "artifact_path": result.output_path,
        });
        presentation_from_data("Extraction PDF exportée", &data)?
    } else {
        presentation_from_data("Extraction PDF terminée", result)?
    };

    let mut kv = KeyValueGroup::new();
    if let Some(path) = exported_path {
        kv.add("Export", path.display().to_string());
    }
    kv.add(
        "Pages",
        format!(
            "{} (natif: {}, OCR: {}, mixtes: {}, OCR tentées: {}, images: {}, vides: {})",
            extraction.pages.len(),
            extraction.native_pages,
            extraction.ocr_pages,
            extraction.mixed_pages,
            extraction.ocr_attempted_pages,
            extraction.embedded_images_detected,
            extraction.empty_pages
        ),
    )
    .add("Job / run", format!("{} / {}", result.job.id.short_ref(), result.run.id.short_ref()))
    .add("Artefact Nemo", result.output_path.clone());
    model.add_key_values(kv);

    if exported_path.is_none() {
        model.add_paragraph(
            "Le texte complet est conservé dans l’artefact JSON et n’est pas réaffiché dans le terminal.",
        );
        model.add_paragraph(
            "Utilise --output FICHIER pour exporter du texte ou --open pour l’ouvrir.",
        );
    }
    emit_presentation(json, &model)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn emit_build_output(
    json: bool,
    title: &str,
    data: &serde_json::Value,
    output_path: &Path,
    manifest_path: Option<&Path>,
    open_command: &str,
    build_record_path: &Path,
    run_ref: &str,
    review_revision: u64,
    theme_name: &str,
    opened: bool,
) -> Result<()> {
    let mut model =
        presentation_from_data(title, data)?.with_badge(PresentationBadge::success("OK"));
    let mut kv = KeyValueGroup::new();
    kv.add("Fichier", output_path.display().to_string());
    if let Some(manifest) = manifest_path {
        kv.add("Manifeste", manifest.display().to_string());
    }
    kv.add("Ouvrir", open_command.to_owned())
        .add("Catalogue", build_record_path.display().to_string())
        .add(
            "Détails",
            format!("Run {run_ref} · révision de revue {review_revision} · thème {theme_name}"),
        );
    if opened {
        kv.add("Application système", "ouvert");
    }
    model.add_key_values(kv);
    emit_presentation(json, &model)
}

pub(crate) fn emit_digest_prepared(
    json: bool,
    preparation: &nemo_app::DigestPreparation,
    path: &str,
) -> Result<()> {
    let packet = &preparation.packet;
    // Le plan dépend du profil fournisseur : il est calculé à la demande.
    let plan_command = format!("nemo digest plan {}", packet.session_id);
    let data = serde_json::json!({
        "status": packet.status,
        "reused_existing": preparation.reused_existing,
        "input_fingerprint": packet.input_fingerprint,
        "packet_id": packet.packet_id,
        "session_id": packet.session_id,
        "session_title": packet.session_title,
        "chunk_count": packet.chunks.len(),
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
    kv.add("Séance", format!("{} · {}", packet.session_title, packet.session_id))
        .add(
            "Contenu",
            format!(
                "{} extrait(s) · {} terme(s) de lexique · {} ressource(s) ignorée(s)",
                packet.chunks.len(),
                packet.lexicon_terms.len(),
                packet.omitted_materials.len()
            ),
        )
        .add("Fichier", path.to_owned())
        .add("Plan de génération", plan_command.clone());
    model.add_key_values(kv);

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
) -> Result<()> {
    let model = digest_plan_presentation_model(report, explain)?;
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
    kv.add("Séance", report.session_id.clone())
        .add("Paquet", report.packet_id.clone())
        .add("Niveau de détail", report.detail_level.clone())
        .add("Profil / modèle", format!("{} / {}", plan.provider_profile_id, plan.model))
        .add(
            "Tokenizer",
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
    model.add_key_values(kv);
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
    kv.add("Séance", format!("{} · {}", outcome.session_title, outcome.session_id))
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
        .add("Éléments / état", format!("{} · {}", outcome.item_count, outcome.review_state))
        .add(
            "Questions sources",
            format!(
                "{} brouillons · {} versions enrichies",
                outcome.source_questions_created_count, outcome.source_questions_revised_count
            ),
        )
        .add("Compléments IA", outcome.enriched_item_count.to_string())
        .add("Job / run", format!("{} · {}", outcome.job_reference, outcome.run_reference))
        .add("Paquet source", outcome.packet_id.clone())
        .add("Digest", outcome.digest_path.clone())
        .add("Requête envoyée", outcome.request_path.clone())
        .add("Réponse brute", outcome.raw_response_path.clone())
        .add("Manifeste du run", outcome.manifest_path.clone())
        .add(
            "Origine",
            match outcome.disposition {
                nemo_app::DigestRunDisposition::Generated => "nouvelle génération",
                nemo_app::DigestRunDisposition::Resumed => "reprise : étapes validées non rejouées",
                nemo_app::DigestRunDisposition::ReusedExisting => {
                    "run existant réutilisé, aucun appel IA"
                }
            },
        );
    if !outcome.abandoned_run_references.is_empty() {
        kv.add("Runs abandonnés", outcome.abandoned_run_references.join(", "));
    }
    model.add_key_values(kv);
    model.add_paragraph(format!(
        "Revue humaine : nemo review {} approve <item-id> · reject <item-id> [--reason TEXT] · edit <item-id>",
        outcome.run_reference
    ));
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
            format!("{} / {}", run.job_state, run.run_state),
            run.attempt_count.to_string(),
            run.ai_operation_state.clone(),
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
            diag.add("Code", code.to_owned());
        }
        if let Some(message) = run.failure_message.as_deref() {
            diag.add("Échec du traitement", message.to_owned());
        }
        if let Some(operation_id) = run.ai_operation_id.as_deref() {
            diag.add("Opération IA", operation_id.to_owned());
        }
        diag.add("Détails complets", format!("nemo jobs show {}", run.job_reference));
        model.add_key_values(diag);
    }

    let notes = runs
        .iter()
        .filter(|run| !run.can_resume)
        .filter_map(|run| {
            run.unavailable_reason
                .as_deref()
                .map(|reason| format!("{} : {}", run.run_reference, reason))
        })
        .collect::<Vec<_>>();
    if !notes.is_empty() {
        model.add_list(PresentationList::bullet(notes));
    }
    model.add_paragraph(
        "Reprendre : nemo digest resume <run-ref> — seules les étapes non validées sont rejouées.",
    );
    emit_presentation(json, &model)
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

pub(crate) fn emit_topic_suggestions_outcome(
    json: bool,
    outcome: &nemo_app::TopicSuggestionRunOutcome,
) -> Result<()> {
    let title = if outcome.reused_existing {
        "Suggestions de notions existantes — entrées identiques, aucun appel IA"
    } else {
        "Suggestions de notions générées — revue humaine requise"
    };
    let mut model =
        presentation_from_data(title, outcome)?.with_badge(PresentationBadge::info("REVUE"));
    let mut kv = KeyValueGroup::new();
    kv.add("Séance", format!("{} · {}", outcome.session_title, outcome.session_id))
        .add(
            "Fournisseur",
            format!(
                "{} / {} / {}",
                outcome.provider_profile_id, outcome.provider_kind, outcome.model
            ),
        )
        .add("Suggestions / run", format!("{} · {}", outcome.suggestion_count, outcome.run_id))
        .add("Artefact", outcome.output_path.clone());
    model.add_key_values(kv);

    if !outcome.suggestions.is_empty() {
        let mut table = PresentationTable::new(["Réf.", "Notion proposée", "Confiance", "État"])
            .with_status_columns([3]);
        for suggestion in &outcome.suggestions {
            table.add_row([
                suggestion.id.short_ref(),
                suggestion.suggested_label.clone().unwrap_or_else(|| "notion existante".to_owned()),
                format!("{:.0} %", suggestion.confidence * 100.0),
                topic_suggestion_state_label(suggestion.state).to_owned(),
            ]);
        }
        model.add_table(table);
    }
    add_topic_suggestion_details(&mut model, &outcome.suggestions);
    emit_presentation(json, &model)
}

fn add_topic_suggestion_details(
    model: &mut PresentationModel,
    suggestions: &[nemo_domain::TopicSuggestion],
) {
    for (index, suggestion) in suggestions.iter().enumerate() {
        let target = suggestion.suggested_topic_id.map_or_else(
            || suggestion.suggested_label.clone().unwrap_or_else(|| "nouvelle notion".to_owned()),
            |topic_id| format!("notion existante · {}", topic_id.short_ref()),
        );
        model.add_heading(format!("Suggestion {} · {}", index + 1, target));
        let mut details = KeyValueGroup::new();
        details
            .add("État", topic_suggestion_state_label(suggestion.state))
            .add("Confiance", format!("{:.0} %", suggestion.confidence * 100.0));
        model.add_key_values(details);
        model.add_heading("Justification");
        model.add_paragraph(suggestion.reason.clone());

        if suggestion.evidence.is_empty() {
            model.add_paragraph("Aucune preuve détaillée enregistrée pour cette suggestion.");
            continue;
        }
        model.add_heading("Preuves et provenance");
        for proof in &suggestion.evidence {
            let resource =
                short_ref_from_str(&proof.resource_id).unwrap_or_else(|| proof.resource_id.clone());
            let position = if let Some(page) = proof.page_number {
                format!("page {page}")
            } else if let (Some(start), Some(end)) = (proof.start_ms, proof.end_ms) {
                format!(
                    "{}–{}",
                    format_transcript_timestamp(start, '.'),
                    format_transcript_timestamp(end, '.')
                )
            } else {
                "extrait texte".to_owned()
            };
            model.add_paragraph(format!("Ressource {resource} · {position}"));
            if let Some(quote) = proof.quote_or_excerpt.as_deref() {
                model.add_paragraph(format!("Citation : {}", quote.replace('\n', " ")));
            }
        }
    }
}

fn topic_suggestion_state_label(state: nemo_domain::TopicSuggestionState) -> &'static str {
    match state {
        nemo_domain::TopicSuggestionState::Pending => "En attente de revue",
        nemo_domain::TopicSuggestionState::Accepted => "Acceptée",
        nemo_domain::TopicSuggestionState::Rejected => "Rejetée",
    }
}

pub(crate) fn emit_questions_generated_outcome(
    json: bool,
    outcome: &nemo_app::QuestionDraftGenerationOutcome,
) -> Result<()> {
    let title = if outcome.reused_existing {
        "Questions existantes — entrées identiques, aucun appel IA"
    } else {
        "Questions générées — brouillons à relire"
    };
    let mut model =
        presentation_from_data(title, outcome)?.with_badge(PresentationBadge::info("BROUILLONS"));
    let mut kv = KeyValueGroup::new();
    kv.add("Digest", format!("{} · {}", outcome.session_title, outcome.digest_run_reference))
        .add(
            "Questions / doublons ignorés",
            format!("{} / {}", outcome.generated_count, outcome.duplicate_count),
        )
        .add("Maximum configuré", outcome.max_questions.to_string())
        .add(
            "Fournisseur",
            format!(
                "{} / {} / {}",
                outcome.provider_profile_id, outcome.provider_kind, outcome.model
            ),
        )
        .add("Manifeste", outcome.manifest_path.clone());
    model.add_key_values(kv);

    if outcome.questions.is_empty() {
        model.add_paragraph("Aucune nouvelle question distincte et exploitable n'a été créée.");
    } else {
        model.add_paragraph(format!("Référence du cours : {}", outcome.course_reference));
        for question in &outcome.questions {
            model.add_heading(format!(
                "Question {} · version {} · {}",
                question.question_reference, question.version_reference, question.question_type
            ));
            model.add_paragraph(question.prompt.clone());
        }
        model.add_paragraph(format!(
            "Revue : `nemo iter start questions --course {}`",
            outcome.course_reference
        ));
    }
    model.add_paragraph(
        "Les propositions restent des brouillons immuables ; aucune question n'est activée avant la revue et l'approbation d'une version.",
    );
    emit_presentation(json, &model)
}

pub(crate) fn emit_question_created(
    json: bool,
    question: &nemo_domain::QuizQuestion,
    version: &nemo_domain::QuestionVersion,
) -> Result<()> {
    let data = serde_json::json!({"question": question, "version": version});
    let mut model = presentation_from_data("Question créée", &data)?
        .with_badge(PresentationBadge::info("BROUILLON"));
    let mut kv = KeyValueGroup::new();
    kv.add("Référence", question.id.short_ref())
        .add(
            "Type / cours",
            format!("{} · {}", question.question_type, question.course_id.short_ref()),
        )
        .add(
            format!("Version v{}", version.version_no),
            format!("{} · brouillon", version.id.short_ref()),
        );
    model.add_key_values(kv);
    super::questions::add_question_versions(&mut model, std::slice::from_ref(version));
    model.add_paragraph(format!(
        "Elle reste en brouillon ; lance `nemo iter start questions --course {}` pour la revue.",
        question.course_id.short_ref()
    ));
    emit_presentation(json, &model)
}

pub(crate) fn emit_question_list(
    json: bool,
    questions: &[nemo_app::QuestionListEntry],
) -> Result<()> {
    let mut model = presentation_from_data("Banque de questions", questions)?;
    if questions.is_empty() {
        model.add_paragraph("Aucune question dans ce cours pour ce filtre.");
        return emit_presentation(json, &model);
    }

    let mut table =
        PresentationTable::new(["Réf.", "Type", "État", "Version"]).with_status_columns([2]);
    for entry in questions {
        table.add_row([
            entry.question.id.short_ref(),
            entry.question.question_type.to_string(),
            entry.question.state.to_string(),
            format!(
                "v{} · {}",
                entry.latest_version_no.unwrap_or(0),
                entry
                    .latest_version_state
                    .map_or_else(|| "sans version".to_owned(), |value| value.to_string())
            ),
        ]);
    }
    model.add_table(table);

    let mut prompts = KeyValueGroup::with_title("Énoncés");
    for entry in questions {
        prompts.add(
            format!("Énoncé {}", entry.question.id.short_ref()),
            entry.latest_prompt.as_deref().unwrap_or("(aucune version)"),
        );
    }
    model.add_key_values(prompts);
    emit_presentation(json, &model)
}

pub(crate) fn emit_question_revised(
    json: bool,
    version: &nemo_domain::QuestionVersion,
) -> Result<()> {
    let mut model = presentation_from_data("Nouvelle version créée", version)?
        .with_badge(PresentationBadge::info("BROUILLON"));
    let mut kv = KeyValueGroup::new();
    kv.add("Version", format!("{} · v{} · brouillon", version.id.short_ref(), version.version_no));
    model.add_key_values(kv);
    super::questions::add_question_versions(&mut model, std::slice::from_ref(version));
    model.add_paragraph(
        "La version précédente est conservée ; lance `nemo iter start questions --course <course-ref>` pour revoir la dernière version.",
    );
    emit_presentation(json, &model)
}

pub(crate) fn emit_anki_exported(json: bool, cards_count: usize, output_path: &Path) -> Result<()> {
    let data = serde_json::json!({
        "status": "exported",
        "format": "anki_tsv",
        "cards": cards_count,
        "path": output_path,
    });
    let mut model = presentation_from_data("Export Anki créé", &data)?
        .with_badge(PresentationBadge::success("OK"));
    let mut kv = KeyValueGroup::new();
    kv.add("Cartes", cards_count.to_string()).add("Fichier", output_path.display().to_string());
    model.add_key_values(kv);
    model.add_paragraph(
        "Importe le fichier dans Anki avec le séparateur tabulation et les champs recto, verso, tags.",
    );
    emit_presentation(json, &model)
}

pub(crate) fn emit_backups_list(json: bool, backups: &[nemo_app::BackupListEntry]) -> Result<()> {
    let mut model = presentation_from_data("Sauvegardes locales", backups)?;
    if backups.is_empty() {
        model.add_paragraph("Aucune sauvegarde dans ce vault.");
        return emit_presentation(json, &model);
    }

    model.add_paragraph("Le contenu n'est pas intégralement vérifié par cette liste.");
    let mut table =
        PresentationTable::new(["Réf.", "Créée le", "Fichiers", "Octets", "Médias", "Manifest"])
            .with_status_columns([5]);
    let mut issues = Vec::new();
    for backup in backups {
        let status = match backup.manifest_status {
            nemo_app::BackupManifestStatus::Valid => "À vérifier",
            nemo_app::BackupManifestStatus::Invalid => "Invalide",
            nemo_app::BackupManifestStatus::Unsafe => "Dangereux",
        };
        let created_at = backup
            .created_at
            .map(|value| value.to_rfc3339())
            .unwrap_or_else(|| "date inconnue".to_owned());
        let files =
            backup.files_count.map(|value| value.to_string()).unwrap_or_else(|| "?".to_owned());
        let bytes =
            backup.total_bytes.map(|value| value.to_string()).unwrap_or_else(|| "?".to_owned());
        let media = match backup.media_included {
            Some(true) => "médias inclus",
            Some(false) => "médias exclus",
            None => "médias inconnus",
        };
        table.add_row([
            backup.backup_id.clone(),
            created_at,
            files,
            bytes,
            media.to_owned(),
            status.to_owned(),
        ]);
        if let Some(issue) = &backup.issue {
            issues.push(format!("{} : {issue}", backup.backup_id));
        }
    }
    model.add_table(table);
    if !issues.is_empty() {
        model.add_list(PresentationList::bullet(issues));
    }
    model.add_paragraph("Pour contrôler les empreintes : nemo backup verify <BACKUP_REF>");
    emit_presentation(json, &model)
}

pub(crate) fn emit_backup_verification(
    json: bool,
    verification: &nemo_app::BackupVerification,
) -> Result<()> {
    let mut model = presentation_from_data("Intégrité de la sauvegarde vérifiée", verification)?
        .with_badge(PresentationBadge::success("OK"));
    let mut kv = KeyValueGroup::new();
    kv.add("Référence", verification.backup_id.clone())
        .add(
            "Fichiers contrôlés",
            format!("{} · {} octets", verification.files_checked, verification.total_bytes),
        )
        .add("Base SQLite", "présente");
    model.add_key_values(kv);
    emit_presentation(json, &model)
}

pub(crate) fn emit_backup_created(
    json: bool,
    summary: &nemo_app::BackupSummary,
    verification: Option<&nemo_app::BackupVerification>,
) -> Result<()> {
    let data = serde_json::json!({
        "backup": summary,
        "verification": verification,
    });
    let mut model = presentation_from_data("Sauvegarde créée", &data)?
        .with_badge(PresentationBadge::success("OK"));
    let mut kv = KeyValueGroup::new();
    kv.add("Fichier", summary.path.display().to_string())
        .add("Identifiant", summary.backup_id.clone())
        .add("Fichiers", format!("{} · {} octets", summary.files_count, summary.total_bytes))
        .add(
            "Médias",
            if summary.media_included {
                "inclus (comportement par défaut)".to_owned()
            } else {
                format!("{} fichier(s) exclus", summary.excluded_media_count)
            },
        );
    if let Some(verification) = verification {
        kv.add(
            "Vérification",
            format!("OK · {} fichier(s) contrôlé(s)", verification.files_checked),
        );
    }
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
        .add("Créé le", summary.created_at.clone())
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

pub(crate) fn emit_accumulated_topics(
    json: bool,
    outcome: &nemo_app::AccumulatedTopicsOutcome,
) -> Result<()> {
    let mut model = presentation_from_data("Notions accumulées (multi-runs)", outcome)?;
    let mut kv = KeyValueGroup::new();
    kv.add("Séance", outcome.session_id.clone())
        .add("Runs utilisés", outcome.runs_used.len().to_string())
        .add("Total accumulé", outcome.total_accumulated.to_string())
        .add("Doublons détectés", outcome.deduplicated_count.to_string());
    model.add_key_values(kv);
    if outcome.topics.is_empty() {
        model.add_paragraph("Aucune notion validée trouvée pour les runs demandés.");
    } else {
        let mut table = PresentationTable::new(["Notion", "Run source", "Doublon"]);
        for entry in &outcome.topics {
            table.add_row([
                entry.topic_name.clone(),
                entry.source_run_id.clone(),
                if entry.is_duplicate { "oui" } else { "non" }.to_owned(),
            ]);
        }
        model.add_table(table);
    }
    emit_presentation(json, &model)
}

pub(crate) fn emit_accumulated_questions(
    json: bool,
    outcome: &nemo_app::AccumulatedQuestionsOutcome,
) -> Result<()> {
    let mut model = presentation_from_data("Questions accumulées (multi-runs)", outcome)?;
    let mut kv = KeyValueGroup::new();
    kv.add("Séance", outcome.session_id.clone())
        .add("Runs utilisés", outcome.runs_used.len().to_string())
        .add("Total accumulé", outcome.total_accumulated.to_string())
        .add("Doublons détectés", outcome.deduplicated_count.to_string());
    model.add_key_values(kv);
    if outcome.questions.is_empty() {
        model.add_paragraph("Aucune question validée trouvée pour les runs demandés.");
    } else {
        let mut table =
            PresentationTable::new(["Type", "Version", "Énoncé", "Run source", "Doublon"]);
        for entry in &outcome.questions {
            table.add_row([
                entry.question_type.clone(),
                entry.version_reference.clone(),
                entry.prompt_preview.clone(),
                entry.source_run_id.clone(),
                if entry.is_duplicate { "oui" } else { "non" }.to_owned(),
            ]);
        }
        model.add_table(table);
    }
    emit_presentation(json, &model)
}

#[cfg(test)]
mod specialized_output_tests {
    use std::io::Cursor;

    use super::{
        add_topic_suggestion_details, digest_plan_presentation_model,
        digest_run_outcome_presentation_model,
    };
    use nemo_core::PresentationModel;
    use nemo_domain::{MaterialId, SessionId, TopicSuggestion, TopicSuggestionEvidence};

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
        };
        let report = nemo_app::DigestPlanningReport {
            session_id: "session-id".to_owned(),
            packet_id: "packet-id".to_owned(),
            packet_sha256: "sha".to_owned(),
            detail_level: "detailed".to_owned(),
            digest_input_fingerprint: "fingerprint".to_owned(),
            plan: nemo_ai::AiExecutionPlan {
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
            },
        };
        let model = digest_plan_presentation_model(&report, true)?;
        let mut pretty = Cursor::new(Vec::new());
        crate::cli::output::render_model_to(&mut pretty, false, &model, false)?;
        let pretty = String::from_utf8(pretty.into_inner())?;
        for expected in [
            "Plan Digest — Map-Reduce",
            "SANS APPEL IA",
            "la sortie estimée dépasse le budget de sortie One-Shot",
            "30 % de l'entrée",
            "map-0123",
            "plan-profile / plan-model",
        ] {
            assert!(pretty.contains(expected), "information de plan absente : {expected}");
        }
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
            session_id: "session-id".to_owned(),
            session_title: "Séance de test".to_owned(),
            packet_id: "packet-id".to_owned(),
            provider_profile_id: "provider".to_owned(),
            provider_kind: "local".to_owned(),
            model: "model".to_owned(),
            provider_profiles_used: vec!["provider".to_owned()],
            item_count: 3,
            source_questions_created_count: 1,
            source_questions_revised_count: 0,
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
        ] {
            assert!(pretty.contains(expected), "information Digest absente : {expected}");
        }

        let mut json_output = Cursor::new(Vec::new());
        crate::cli::output::render_model_to(&mut json_output, true, &model, false)?;
        let json: serde_json::Value = serde_json::from_slice(&json_output.into_inner())?;
        assert_eq!(json["data"]["request_path"], "runs/request.json");
        assert_eq!(json["data"]["manifest_path"], "runs/manifest.json");
        Ok(())
    }

    #[test]
    fn topic_suggestion_pretty_details_include_reason_and_source_evidence()
    -> Result<(), Box<dyn std::error::Error>> {
        let session_id = SessionId::new();
        let suggestion = TopicSuggestion::new(
            session_id,
            None,
            Some("Régression régularisée".to_owned()),
            0.92,
            vec![TopicSuggestionEvidence {
                resource_id: MaterialId::new().to_string(),
                session_id: Some(session_id.to_string()),
                page_number: Some(7),
                start_ms: None,
                end_ms: None,
                quote_or_excerpt: Some(
                    "la pénalisation ridge réduit nettement la variance du modèle".to_owned(),
                ),
            }],
            "Lien entre pénalisation et variance.",
            "run-topic-preview",
        )?;
        let mut model = PresentationModel::with_title("Suggestions");
        add_topic_suggestion_details(&mut model, std::slice::from_ref(&suggestion));

        let mut output = Cursor::new(Vec::new());
        crate::cli::output::render_model_to(&mut output, false, &model, false)?;
        let rendered = String::from_utf8(output.into_inner())?;
        for expected in [
            "Régression régularisée",
            "Justification",
            "Lien entre pénalisation et variance.",
            "page 7",
            "la pénalisation ridge réduit nettement la variance du modèle",
            "En attente de revue",
            "92 %",
        ] {
            assert!(rendered.contains(expected), "détail de suggestion absent : {expected}");
        }
        Ok(())
    }
}
