//! Dispatch des commandes digest de Nemo.
use super::workload;
use super::*;
use crate::cli::handlers::{WorkloadNoticeContext, WorkloadOperation, WorkloadResume};
use nemo_fs::ReadablePath;
use std::io::Read;

fn resolve_digest_user_instructions(
    inline: Option<&str>,
    file: Option<&std::path::Path>,
) -> Result<Option<String>> {
    let value = match (inline, file) {
        (Some(_), Some(_)) => {
            bail!("--instructions et --instructions-file sont mutuellement exclusifs")
        }
        (Some(instructions), None) => Some(instructions.to_owned()),
        (None, Some(path)) => Some(read_digest_instruction_file(path)?),
        (None, None) => None,
    };
    if value.as_ref().is_some_and(|text| {
        text.trim().is_empty() || nemo_domain::has_disallowed_text_char(text, true)
    }) {
        bail!("la consigne doit être non vide et ne contenir que du texte UTF-8");
    }
    if value.as_ref().is_some_and(|text| text.len() > nemo_app::MAX_DIGEST_USER_INSTRUCTIONS_BYTES)
    {
        bail!(
            "la consigne dépasse la limite de {} octets",
            nemo_app::MAX_DIGEST_USER_INSTRUCTIONS_BYTES
        );
    }
    Ok(value)
}

/// Référence du run à reprendre pour une session : chaque reprise crée un
/// nouveau run, donc la référence du run repris n'est plus listée.
fn newest_resumable_run_reference(app: &NemoApp, session_id: &str) -> Option<String> {
    let runs = app
        .list_resumable_digest_runs_use_case(&ListResumableDigestRunsInput { limit: 100 })
        .ok()?;
    newest_run_reference_for_session(runs.data, session_id)
}

fn newest_run_reference_for_session(
    runs: Vec<nemo_app::DigestResumableRunSummary>,
    session_id: &str,
) -> Option<String> {
    runs.into_iter().find(|run| run.session_id == session_id).map(|run| run.run_reference)
}

/// Message d'un run remplacé par une reprise plus récente, avec les commandes
/// de la tentative la plus récente. `None` si la référence n'est pas celle d'un
/// run remplacé (ou si la recherche échoue : l'erreur d'origine est conservée).
fn replaced_run_message(app: &NemoApp, run_reference: &str) -> Option<String> {
    let replacement = app.digest_run_replacement(run_reference).ok()??;
    Some(replaced_run_text(&replacement))
}

fn replaced_run_text(replacement: &nemo_app::DigestRunReplacement) -> String {
    let show = hints::digest_runs_show(&replacement.newest_reference);
    let next = if replacement.newest_succeeded {
        format!("elle a abouti : consulte-la avec `{show}`")
    } else {
        format!(
            "reprends-la avec `{}` ou consulte-la avec `{show}`",
            hints::digest_resume(&replacement.newest_reference)
        )
    };
    format!(
        "le run {} a été remplacé par une reprise plus récente, le run {} ; {next}",
        replacement.replaced_reference, replacement.newest_reference
    )
}

/// Run Digest reprenable désigné par l'utilisateur.
fn digest_resume_candidate(
    app: &NemoApp,
    run_reference: &str,
) -> Result<nemo_app::DigestResumableRunSummary> {
    let candidates =
        app.list_resumable_digest_runs_use_case(&ListResumableDigestRunsInput { limit: 100 })?.data;
    let mut matching = candidates.into_iter().filter(|candidate| {
        candidate.run_reference.eq_ignore_ascii_case(run_reference)
            || candidate.run_id.eq_ignore_ascii_case(run_reference)
    });
    let candidate = match (matching.next(), matching.next()) {
        (Some(candidate), None) => candidate,
        (None, _) => {
            if let Some(message) = replaced_run_message(app, run_reference) {
                bail!("{message}");
            }
            bail!(
                "run digest reprenable `{run_reference}` introuvable dans les 100 derniers jobs ; utilise `nemo digest runs list`"
            )
        }
        (Some(_), Some(_)) => {
            bail!("référence de run ambiguë `{run_reference}` ; utilise une référence plus longue")
        }
    };
    if candidate.empty_result {
        bail!(
            "le run {} a échoué faute d'aucun élément dans le résultat ; le reprendre rejouerait le même résultat vide. Vérifie les sources avec `nemo doc list`, précise au besoin `--instructions`, puis relance avec `nemo digest run <séance> --abandon`",
            candidate.run_reference
        );
    }
    if candidate.locked {
        bail!(
            "le run {} est en cours dans une autre commande : attends sa fin (suis-la avec `nemo jobs list`), puis relance `{}`",
            candidate.run_reference,
            crate::cli::hints::digest_resume(&candidate.run_reference)
        );
    }
    if !candidate.can_resume {
        bail!(
            "le run {} n'est pas reprenable : {}",
            candidate.run_reference,
            candidate.unavailable_reason.as_deref().unwrap_or("état incompatible")
        );
    }
    Ok(candidate)
}

/// Route d'origine d'un run repris : `digest run` applique les defaults
/// transversaux à chaque route ; la reprise reconstruit la même route effective
/// depuis le profil d'origine. Capacités et ratios peuvent évoluer, l'identité
/// du modèle reste vérifiée.
fn digest_resume_route(
    defaults: &DefaultsRegistry,
    candidate: &nemo_app::DigestResumableRunSummary,
    no_fallback: bool,
) -> Result<AiStructuredRoute> {
    resolve_digest_ai_route(
        defaults,
        Some(candidate.provider_profile_id.as_str()),
        Some(candidate.model.as_str()),
        no_fallback,
    )
    .context("restauration des paramètres digest du run source")
}

/// Questions posées dans un terminal quand des runs existent déjà pour la
/// séance. `None` : l'utilisateur renonce à la génération.
fn ask_digest_run_mode(
    preflight: &nemo_app::DigestRunPreflight,
) -> Result<Option<nemo_app::DigestRunMode>> {
    let cancel = "Annuler : ne rien générer".to_owned();
    if let Some(run) = preflight.incomplete.iter().find(|run| run.same_inputs && run.can_resume) {
        let options = [
            if run.validated_steps > 0 {
                format!(
                    "Reprendre le run incomplet {} ({}, non rejouées)",
                    run.run_reference,
                    crate::cli::handlers::count_noun(
                        run.validated_steps as u64,
                        "unité déjà validée",
                        "unités déjà validées"
                    )
                )
            } else {
                // Un run coupé avant son manifeste ne connaît pas encore son
                // opération IA : la reprise la retrouve quand même et réutilise
                // ses unités validées, mais leur nombre n'est pas connu ici.
                format!(
                    "Reprendre le run incomplet {} (les unités déjà validées ne sont pas rejouées)",
                    run.run_reference
                )
            },
            "Abandonner ce run et tout recalculer".to_owned(),
            cancel,
        ];
        return Ok(
            match prompt_function_key_choice(
                "Un run Digest incomplet existe aux mêmes entrées",
                &options,
            )? {
                0 => Some(nemo_app::DigestRunMode::Resume {
                    run_reference: run.run_reference.clone(),
                }),
                1 => Some(nemo_app::DigestRunMode::Abandon),
                _ => None,
            },
        );
    }
    if let Some(run) =
        preflight.incomplete.iter().find(|run| !run.legacy_pipeline && !run.same_inputs)
    {
        let mut options = vec![format!(
            "Abandonner le run {} et générer sur les entrées actuelles",
            run.run_reference
        )];
        if run.can_resume {
            options.push(format!(
                "Reprendre le run {} avec ses entrées d'origine ({} / {})",
                run.run_reference, run.provider_profile_id, run.model
            ));
        }
        options.push(cancel);
        let title = "Un run Digest incomplet existe sur d'autres entrées (sources, consigne, niveau, profil ou modèle)";
        return Ok(match prompt_function_key_choice(title, &options)? {
            0 => Some(nemo_app::DigestRunMode::Abandon),
            1 if run.can_resume => {
                Some(nemo_app::DigestRunMode::Resume { run_reference: run.run_reference.clone() })
            }
            _ => None,
        });
    }
    if let Some(run) = preflight.completed.as_ref() {
        let options = [
            format!("Réutiliser le run {} (aucun appel au fournisseur)", run.run_reference),
            "Recalculer un nouveau digest".to_owned(),
            cancel,
        ];
        return Ok(
            match prompt_function_key_choice("Un digest existe déjà pour ces entrées", &options)?
            {
                0 => Some(nemo_app::DigestRunMode::Reuse),
                1 => Some(nemo_app::DigestRunMode::Recompute),
                _ => None,
            },
        );
    }
    Ok(Some(nemo_app::DigestRunMode::Auto))
}

const fn digest_run_outcome_title(disposition: nemo_app::DigestRunDisposition) -> &'static str {
    match disposition {
        nemo_app::DigestRunDisposition::Generated => {
            "Digest généré et validé — revue humaine requise"
        }
        nemo_app::DigestRunDisposition::Resumed => {
            "Digest repris et validé — revue humaine requise"
        }
        nemo_app::DigestRunDisposition::ResumedReplayed => {
            "Digest repris, étapes rejouées, et validé — revue humaine requise"
        }
        nemo_app::DigestRunDisposition::ReusedExisting => {
            "Digest existant réutilisé : entrées inchangées, aucun appel IA — revue humaine requise"
        }
    }
}

fn read_digest_instruction_file(path: &std::path::Path) -> Result<String> {
    let metadata_before = fs::symlink_metadata(path)
        .with_context(|| format!("inspection du fichier d'instructions {}", path.readable()))?;
    if metadata_before.file_type().is_symlink() || !metadata_before.is_file() {
        bail!("le fichier d'instructions doit être un fichier régulier sans lien symbolique");
    }
    let maximum_bytes = nemo_app::MAX_DIGEST_USER_INSTRUCTIONS_BYTES;
    if metadata_before.len() > maximum_bytes as u64 {
        bail!("le fichier d'instructions dépasse la limite de {maximum_bytes} octets");
    }

    let file = fs::File::open(path)
        .with_context(|| format!("lecture du fichier d'instructions {}", path.readable()))?;
    let opened_metadata = file.metadata().with_context(|| {
        format!("inspection du fichier d'instructions ouvert {}", path.readable())
    })?;
    if !opened_metadata.is_file()
        || !same_file_identity(&metadata_before, &opened_metadata)
        || opened_metadata.len() > maximum_bytes as u64
    {
        bail!("le fichier d'instructions a changé pendant son ouverture");
    }

    let mut bytes = Vec::new();
    file.take(maximum_bytes as u64 + 1)
        .read_to_end(&mut bytes)
        .with_context(|| format!("lecture du fichier d'instructions {}", path.readable()))?;
    if bytes.len() > maximum_bytes {
        bail!("le fichier d'instructions dépasse la limite de {maximum_bytes} octets");
    }
    let metadata_after = fs::symlink_metadata(path)
        .with_context(|| format!("réinspection du fichier d'instructions {}", path.readable()))?;
    if metadata_after.file_type().is_symlink()
        || !metadata_after.is_file()
        || !same_file_identity(&opened_metadata, &metadata_after)
        || metadata_after.len() != opened_metadata.len()
    {
        bail!("le fichier d'instructions a changé pendant sa lecture");
    }

    String::from_utf8(bytes).context("le fichier d'instructions doit être en UTF-8")
}

#[cfg(unix)]
fn same_file_identity(left: &std::fs::Metadata, right: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    left.dev() == right.dev() && left.ino() == right.ino()
}

#[cfg(not(unix))]
fn same_file_identity(left: &std::fs::Metadata, right: &std::fs::Metadata) -> bool {
    left.len() == right.len() && left.is_file() && right.is_file()
}

/// Reprise mesurée : étapes validées, appels restants et croissance du plan.
fn digest_resume_notice(assessed: &nemo_app::DigestRunAssessment) -> Option<WorkloadResume> {
    let nemo_app::DigestRunPlanDecision::Resume { validated_steps, .. } = &assessed.decision else {
        return None;
    };
    Some(WorkloadResume {
        validated_steps: *validated_steps,
        remaining_calls: assessed.effective_workload()?.total_calls,
        grown_from_calls: assessed.grown_from_calls(),
    })
}

/// Garde de la charge d'un run ou d'une reprise. `Ok(None)` : l'utilisateur a refusé
/// dans un terminal ; `Ok(Some(charge))` : lancer, en consignant la charge acceptée.
fn guard_digest_workload(
    cli: &DispatchOptions,
    assessed: &nemo_app::DigestRunAssessment,
    context: &WorkloadNoticeContext<'_>,
) -> Result<Option<Option<nemo_app::WorkloadRecord>>> {
    let (Some(full), Some(effective), Some(assessment)) =
        (assessed.workload.as_ref(), assessed.effective_workload(), assessed.assessment.as_ref())
    else {
        // Rien à envoyer (réutilisation) ou plan impossible : le vrai run le dira.
        return Ok(Some(None));
    };
    match workload::guard_workload(
        cli,
        &workload::WorkloadCheck {
            full,
            effective: &effective,
            assessment,
            already_confirmed: assessed.already_confirmed(),
            context,
        },
    )? {
        workload::WorkloadOutcome::Go(record) => Ok(Some(record)),
        workload::WorkloadOutcome::Cancelled => Ok(None),
    }
}

pub(super) fn dispatch(
    app: &NemoApp,
    cli: &DispatchOptions,
    command: Command,
) -> Result<Option<Command>> {
    match command {
        Command::Digest { command: DigestCommand::Prepare(args) } => {
            {
                let defaults = load_defaults(&defaults_config_path()?)?;
                let session = app
                    .resolve_session_for_context_use_case(&ResolveSessionForContextInput {
                        session_reference: args.session.clone(),
                    })?
                    .data;
                let (ocr, ocr_languages) = super::compaction::resolve_source_extraction(
                    args.ocr,
                    args.no_ocr,
                    args.ocr_languages,
                    &defaults,
                )?;
                let compaction = super::compaction::resolve_digest_compaction(
                    args.compaction.as_deref(),
                    &defaults,
                )?;
                let session_reference = session.id.to_string();
                let input = PrepareDigestContextInput {
                    session_reference: session_reference.clone(),
                    ocr,
                    ocr_languages,
                    excluded_material_references: args.excluded_materials.clone(),
                    compaction,
                };
                let preparation =
                    run_with_cli_operation_events("digest.prepare", cli.json, |progress| {
                        app.prepare_digest_context_use_case(&input, progress)
                            .map(|result| result.data)
                    })?;
                let packet = &preparation.packet;
                let path = format!(
                    ".nemo/digests/prepared/{}/{}.json",
                    packet.session_id, packet.packet_id
                );
                emit_digest_prepared(cli.json, &preparation, &path)?;
                if !cli.json
                    && let Some(notice) =
                        compaction_fallback_notice(packet, compaction, &session.id.short_ref())
                {
                    crate::nemo_eprintln!("{notice}");
                }
            };
            Ok(None)
        }
        Command::Digest { command: DigestCommand::Run(args) } => {
            {
                let user_instructions = resolve_digest_user_instructions(
                    args.instructions.as_deref(),
                    args.instructions_file.as_deref(),
                )?;
                let defaults = load_defaults(&defaults_config_path()?)?;
                let detail_level =
                    resolve_digest_detail_level(args.detail_level.as_deref(), &defaults)?;
                let enrich = resolve_digest_enrichment(
                    match (args.enrich, args.no_enrich) {
                        (true, _) => Some(true),
                        (false, true) => Some(false),
                        (false, false) => None,
                    },
                    &defaults,
                )?;
                let session = app
                    .resolve_session_for_context_use_case(&ResolveSessionForContextInput {
                        session_reference: args.session.clone(),
                    })?
                    .data;
                let session_reference = session.id.to_string();
                let mut input = RunDigestInput {
                    session_reference: session_reference.clone(),
                    packet_reference: args.packet_reference.clone(),
                    detail_level,
                    user_instructions,
                    mode: match (args.recompute, args.abandon, args.resume.as_deref()) {
                        (_, _, Some(run_reference)) => nemo_app::DigestRunMode::Resume {
                            run_reference: run_reference.to_owned(),
                        },
                        (_, true, None) => nemo_app::DigestRunMode::Abandon,
                        (true, false, None) => nemo_app::DigestRunMode::Recompute,
                        (false, false, None) => nemo_app::DigestRunMode::Auto,
                    },
                    enrich,
                    workload: None,
                };
                let mut route = match &input.mode {
                    nemo_app::DigestRunMode::Resume { run_reference } => {
                        let candidate = digest_resume_candidate(app, run_reference)?;
                        digest_resume_route(&defaults, &candidate, args.no_fallback)?
                    }
                    _ => resolve_digest_ai_route(
                        &defaults,
                        args.provider.as_deref(),
                        args.model.as_deref(),
                        args.no_fallback,
                    )?,
                };
                // Dans un terminal, les runs existants donnent lieu à une question ;
                // sinon le cas d'usage applique les règles automatiques.
                if input.mode == nemo_app::DigestRunMode::Auto
                    && !cli.json
                    && !cli.no_interactive
                    && super::output::is_interactive_terminal()
                {
                    let preflight = app.preflight_digest_run_use_case(&input, &route.profile)?.data;
                    let Some(mode) = ask_digest_run_mode(&preflight)? else {
                        super::output::emit_notice_to_stderr(
                            false,
                            super::output::PresentationEventClass::Notification,
                            "Aucune génération lancée ; les runs existants sont conservés.",
                            "Digest annulé",
                            nemo_core::BadgeTone::Info,
                        )?;
                        return Ok(None);
                    };
                    if let nemo_app::DigestRunMode::Resume { run_reference } = &mode {
                        let candidate = digest_resume_candidate(app, run_reference)?;
                        route = digest_resume_route(&defaults, &candidate, args.no_fallback)?;
                    }
                    input.mode = mode;
                }
                // Charge du run mesurée sans appel : avertit, demande l'accord ou refuse
                // avant tout job, dossier de run ou appel fournisseur.
                let thresholds = resolve_workload_thresholds(&defaults)?;
                let assessed =
                    app.assess_digest_run_use_case(&input, route.as_route(), &thresholds)?.data;
                if let nemo_app::DigestRunPlanDecision::Resume { run_reference, .. } =
                    &assessed.decision
                {
                    // Le run fait ce qui a été mesuré, même si la décision est automatique.
                    input.mode =
                        nemo_app::DigestRunMode::Resume { run_reference: run_reference.clone() };
                }
                let short_session = session.id.short_ref();
                let accept_command = match &assessed.decision {
                    nemo_app::DigestRunPlanDecision::Resume { run_reference, .. } => {
                        hints::digest_resume_yes(run_reference).to_string()
                    }
                    _ => hints::digest_run_yes(&short_session).to_string(),
                };
                if let Some(workload) = guard_digest_workload(
                    cli,
                    &assessed,
                    &workload::notice_context(
                        WorkloadOperation::Digest,
                        &short_session,
                        accept_command,
                        &route.profile,
                        enrich,
                        digest_resume_notice(&assessed),
                    ),
                )? {
                    input.workload = workload;
                } else {
                    return Ok(None);
                }
                let profile = &route.profile;
                let mut progress = DigestProgressReporter::new(cli.json)?;
                progress.report(ExecutionProgress::activity(format!(
                    "Digest — {} · profil {} · modèle {}",
                    session.title, profile.id, profile.model
                )));
                let exit_hold = super::shutdown::ExitHold::arm("Annonce de la reprise du digest");
                let generation = nemo_app::run_with_operation_events(
                    "digest.run",
                    None,
                    &mut |event| progress.report_operation_event(event),
                    |operation_progress| {
                        app.run_digest_use_case(&input, route.as_route(), operation_progress)
                            .map(|result| result.data)
                    },
                );
                progress.finish()?;
                let outcome = match generation {
                    Ok(outcome) => outcome,
                    Err(error) => {
                        let error: anyhow::Error = error.into();
                        if is_ai_cancelled(&error) {
                            let resume = newest_resumable_run_reference(app, &session_reference)
                                .map(|reference| hints::digest_resume(&reference).to_string());
                            let advice = emit_cancelled_digest_advice(cli.json, resume.as_deref());
                            exit_hold.release();
                            advice?;
                            return Err(interruption_after_cancellation(&error));
                        }
                        emit_ai_failure_advice(
                            cli.json,
                            &error,
                            FailureContext::DigestRun,
                            &profile.id,
                            "nemo digest run",
                        )?;
                        return Err(error);
                    }
                };
                emit_digest_run_outcome(
                    cli.json,
                    digest_run_outcome_title(outcome.disposition),
                    &outcome,
                )?;
            };
            Ok(None)
        }
        Command::Digest {
            command: DigestCommand::Runs { command: DigestRunsCommand::List { limit } },
        } => {
            {
                let runs = app
                    .list_resumable_digest_runs_use_case(&ListResumableDigestRunsInput { limit })?
                    .data;
                emit_resumable_digest_runs(cli.json, &runs)?;
            };
            Ok(None)
        }
        Command::Digest { command: DigestCommand::Plan(args) } => {
            {
                let user_instructions = resolve_digest_user_instructions(
                    args.instructions.as_deref(),
                    args.instructions_file.as_deref(),
                )?;
                let defaults = load_defaults(&defaults_config_path()?)?;
                let detail_level =
                    resolve_digest_detail_level(args.detail_level.as_deref(), &defaults)?;
                // Même route que `digest run` : profil, defaults et calibration du moteur.
                let route = resolve_digest_ai_route(
                    &defaults,
                    args.provider.as_deref(),
                    args.model.as_deref(),
                    false,
                )?;
                let session = app
                    .resolve_session_for_context_use_case(&ResolveSessionForContextInput {
                        session_reference: args.session.clone(),
                    })?
                    .data;
                let report = app
                    .inspect_digest_plan_use_case(
                        &InspectDigestPlanInput {
                            session_reference: session.id.to_string(),
                            packet_reference: args.packet.clone(),
                            user_instructions,
                            detail_level,
                            // Empreinte alignée sur `digest run` sans option explicite.
                            enrich: resolve_digest_enrichment(None, &defaults)?,
                            thresholds: resolve_workload_thresholds(&defaults)?,
                        },
                        route.as_route(),
                    )?
                    .data;
                emit_digest_plan(
                    cli.json,
                    &report,
                    args.explain,
                    workload::is_ollama(&route.profile),
                )?;
            };
            Ok(None)
        }
        Command::Digest { command: DigestCommand::Estimate(args) } => {
            {
                let user_instructions = resolve_digest_user_instructions(
                    args.instructions.as_deref(),
                    args.instructions_file.as_deref(),
                )?;
                let defaults = load_defaults(&defaults_config_path()?)?;
                let detail_level =
                    resolve_digest_detail_level(args.detail_level.as_deref(), &defaults)?;
                // Même route que `digest run` : profil, defaults et calibration du moteur.
                let route = resolve_digest_ai_route(
                    &defaults,
                    args.provider.as_deref(),
                    args.model.as_deref(),
                    false,
                )?;
                let session = app
                    .resolve_session_for_context_use_case(&ResolveSessionForContextInput {
                        session_reference: args.session.clone(),
                    })?
                    .data;
                let report = app
                    .inspect_digest_plan_use_case(
                        &InspectDigestPlanInput {
                            session_reference: session.id.to_string(),
                            packet_reference: args.packet.clone(),
                            user_instructions,
                            detail_level,
                            // Empreinte alignée sur `digest run` sans option explicite.
                            enrich: resolve_digest_enrichment(None, &defaults)?,
                            thresholds: resolve_workload_thresholds(&defaults)?,
                        },
                        route.as_route(),
                    )?
                    .data;
                emit_digest_plan(cli.json, &report, false, workload::is_ollama(&route.profile))?;
            };
            Ok(None)
        }
        Command::Digest {
            command: DigestCommand::Runs { command: DigestRunsCommand::Show { run_ref, budget } },
        } => {
            {
                let diagnostics =
                    match app.digest_run_diagnostics_use_case(&DigestRunDiagnosticsInput {
                        run_reference: run_ref.clone(),
                    }) {
                        Ok(result) => result.data,
                        Err(error) => {
                            return Err(match replaced_run_message(app, &run_ref) {
                                Some(message) => anyhow::anyhow!(message),
                                None => error.into(),
                            });
                        }
                    };
                if budget {
                    let report = serde_json::json!({
                        "run_reference": diagnostics["run_reference"],
                        "provider_profile_id": diagnostics["provider_profile_id"],
                        "model": diagnostics["model"],
                        "generation_mode": diagnostics["generation_mode"],
                        "calibrated_output_percent": diagnostics["calibrated_output_percent"],
                        "ai_report": diagnostics["ai_run"]["report"],
                    });
                    emit(cli.json, &report)?;
                } else {
                    emit_digest_run_diagnostics(cli.json, &diagnostics)?;
                }
            };
            Ok(None)
        }
        Command::Digest {
            command: DigestCommand::Runs { command: DigestRunsCommand::Select { session, run } },
        } => {
            {
                let resolved = app
                    .resolve_session_for_context_use_case(&ResolveSessionForContextInput {
                        session_reference: session,
                    })?
                    .data;
                let summary = app
                    .select_digest_run_use_case(&SelectDigestRunInput {
                        session_reference: resolved.id.to_string(),
                        run_reference: run,
                    })?
                    .data;
                emit_digest_run_selected(cli.json, &summary)?;
            };
            Ok(None)
        }
        Command::Digest { command: DigestCommand::Resume(args) } => {
            {
                let candidate = digest_resume_candidate(app, &args.run_reference)?;
                let defaults = load_defaults(&defaults_config_path()?)?;
                let detail_level = resolve_digest_detail_level(None, &defaults)?;
                let route = digest_resume_route(&defaults, &candidate, args.no_fallback)?;
                // Une reprise déjà acceptée dont le plan n'a pas grandi ne redemande rien.
                let thresholds = resolve_workload_thresholds(&defaults)?;
                let assessed = app
                    .assess_digest_run_use_case(
                        &RunDigestInput {
                            session_reference: candidate.session_id.clone(),
                            packet_reference: None,
                            detail_level,
                            user_instructions: None,
                            mode: nemo_app::DigestRunMode::Resume {
                                run_reference: candidate.run_reference.clone(),
                            },
                            enrich: false,
                            workload: None,
                        },
                        route.as_route(),
                        &thresholds,
                    )?
                    .data;
                let Some(workload) = guard_digest_workload(
                    cli,
                    &assessed,
                    &workload::notice_context(
                        WorkloadOperation::Digest,
                        &candidate.session_id,
                        hints::digest_resume_yes(&candidate.run_reference).to_string(),
                        &route.profile,
                        false,
                        digest_resume_notice(&assessed),
                    ),
                )?
                else {
                    return Ok(None);
                };
                let profile = &route.profile;
                let mut progress = DigestProgressReporter::new(cli.json)?;
                progress.report(ExecutionProgress::activity(format!(
                    "Reprise de {} avec {} / {}",
                    candidate.run_reference, profile.id, profile.model
                )));
                let exit_hold = super::shutdown::ExitHold::arm("Annonce de la reprise du digest");
                let resumed = nemo_app::run_with_operation_events(
                    "digest.resume",
                    Some(candidate.run_reference.clone()),
                    &mut |event| progress.report_operation_event(event),
                    |operation_progress| {
                        app.resume_digest_run_use_case(
                            &ResumeDigestRunInput {
                                run_reference: candidate.run_reference.clone(),
                                detail_level,
                                workload: workload.clone(),
                            },
                            route.as_route(),
                            operation_progress,
                        )
                        .map(|result| result.data)
                    },
                );
                progress.finish()?;
                let outcome = match resumed {
                    Ok(outcome) => outcome,
                    Err(error) => {
                        let error: anyhow::Error = error.into();
                        if is_ai_cancelled(&error) {
                            let resume = newest_resumable_run_reference(app, &candidate.session_id)
                                .map(|reference| hints::digest_resume(&reference).to_string());
                            let advice = emit_cancelled_digest_advice(cli.json, resume.as_deref());
                            exit_hold.release();
                            advice?;
                            return Err(interruption_after_cancellation(&error));
                        }
                        let resume = newest_resumable_run_reference(app, &candidate.session_id)
                            .map(|reference| hints::digest_resume(&reference).to_string())
                            .unwrap_or_else(|| "nemo digest resume <run>".to_owned());
                        emit_ai_failure_advice(
                            cli.json,
                            &error,
                            FailureContext::DigestResume,
                            &profile.id,
                            &resume,
                        )?;
                        return Err(error);
                    }
                };
                emit_digest_run_outcome(
                    cli.json,
                    "Digest repris et validé — revue humaine requise",
                    &outcome,
                )?;
            };
            Ok(None)
        }
        Command::Review(args) => {
            match args.action {
                None => {
                    let review = app
                        .load_digest_review_use_case(&LoadDigestReviewInput {
                            run_reference: args.run_reference.clone(),
                        })?
                        .data;
                    app.use_reference_use_case(&UseReferenceInput {
                        reference: review.session_id.clone(),
                    })?;
                    emit_digest_review(cli.json, &review)?;
                }
                Some(ReviewAction::Approve { item_id }) => {
                    let outcome = app
                        .review_digest_item_use_case(&ReviewDigestItemInput {
                            run_reference: args.run_reference.clone(),
                            item_id,
                            decision: DigestReviewAction::Approve,
                            reason: None,
                        })?
                        .data;
                    app.use_reference_use_case(&UseReferenceInput {
                        reference: outcome.session_id.clone(),
                    })?;
                    emit_digest_review_outcome(cli.json, DigestReviewVerb::Approve, &outcome)?;
                }
                Some(ReviewAction::Reject { item_id, reason }) => {
                    let outcome = app
                        .review_digest_item_use_case(&ReviewDigestItemInput {
                            run_reference: args.run_reference.clone(),
                            item_id,
                            decision: DigestReviewAction::Reject,
                            reason,
                        })?
                        .data;
                    app.use_reference_use_case(&UseReferenceInput {
                        reference: outcome.session_id.clone(),
                    })?;
                    emit_digest_review_outcome(cli.json, DigestReviewVerb::Reject, &outcome)?;
                }
                Some(ReviewAction::Edit { item_id, content, latex, explanation }) => {
                    let outcome = app
                        .edit_digest_item_use_case(&EditDigestItemInput {
                            run_reference: args.run_reference.clone(),
                            item_id,
                            content,
                            latex,
                            explanation,
                        })?
                        .data;
                    app.use_reference_use_case(&UseReferenceInput {
                        reference: outcome.session_id.clone(),
                    })?;
                    emit_digest_review_outcome(cli.json, DigestReviewVerb::Edit, &outcome)?;
                }
                Some(ReviewAction::Adopt) => {
                    let outcome = app
                        .adopt_digest_notes_use_case(&AdoptDigestNotesInput {
                            run_reference: args.run_reference.clone(),
                        })?
                        .data;
                    app.use_reference_use_case(&UseReferenceInput {
                        reference: outcome.session_id.clone(),
                    })?;
                    emit_digest_notes_adopted(cli.json, &outcome)?;
                }
            };
            Ok(None)
        }
        Command::Runs { command: RunsCommand::Diff { reference, against } } => {
            {
                let diff = app
                    .diff_digest_runs_use_case(&DiffDigestRunsInput {
                        run_reference: reference,
                        against_run_reference: against,
                    })?
                    .data;
                emit_digest_run_diff(cli.json, &diff)?;
            };
            Ok(None)
        }
        other => Ok(Some(other)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn summary(reference: &str, session: &str) -> nemo_app::DigestResumableRunSummary {
        nemo_app::DigestResumableRunSummary {
            job_reference: format!("job-{reference}"),
            run_id: reference.to_owned(),
            run_reference: reference.to_owned(),
            session_id: session.to_owned(),
            job_state: "interrupted".to_owned(),
            run_state: "interrupted".to_owned(),
            ai_operation_id: None,
            ai_operation_state: "interrupted".to_owned(),
            ai_executions: 1,
            validated_steps: 0,
            provider_profile_id: "p".to_owned(),
            model: "m".to_owned(),
            packet_id: "packet".to_owned(),
            attempt_count: 1,
            legacy_pipeline: false,
            digest_input_fingerprint: None,
            can_resume: true,
            abandonable: true,
            locked: false,
            unavailable_reason: None,
            workload: None,
            failure_code: None,
            failure_message: None,
            empty_result: false,
        }
    }

    #[test]
    fn the_resume_advice_names_the_listed_attempt_of_the_session_not_the_resumed_one() {
        // Après la reprise de `old`, seule la nouvelle tentative `new` est listée.
        let listed = vec![summary("other", "S2"), summary("new", "S1")];
        assert_eq!(newest_run_reference_for_session(listed.clone(), "S1").as_deref(), Some("new"));
        assert_eq!(newest_run_reference_for_session(listed, "S3"), None);
    }

    #[test]
    fn a_replaced_run_names_the_newest_attempt_and_its_commands() {
        let incomplete = replaced_run_text(&nemo_app::DigestRunReplacement {
            replaced_reference: "old1".to_owned(),
            newest_reference: "new2".to_owned(),
            newest_succeeded: false,
        });
        assert!(incomplete.contains("remplacé par une reprise plus récente"), "{incomplete}");
        assert!(
            incomplete.contains("`nemo digest resume new2`")
                && incomplete.contains("`nemo digest runs show new2`"),
            "{incomplete}"
        );
        let finished = replaced_run_text(&nemo_app::DigestRunReplacement {
            replaced_reference: "old1".to_owned(),
            newest_reference: "new2".to_owned(),
            newest_succeeded: true,
        });
        assert!(
            finished.contains("`nemo digest runs show new2`") && !finished.contains("resume"),
            "{finished}"
        );
    }

    #[test]
    fn instruction_file_read_is_bounded_and_utf8_checked() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("instructions.txt");
        let maximum = nemo_app::MAX_DIGEST_USER_INSTRUCTIONS_BYTES;
        fs::write(&path, "x".repeat(maximum))?;
        assert_eq!(read_digest_instruction_file(&path)?, "x".repeat(maximum),);

        fs::write(&path, "x".repeat(maximum + 1))?;
        assert!(read_digest_instruction_file(&path).is_err());

        fs::write(&path, [0xff, 0xfe])?;
        assert!(read_digest_instruction_file(&path).is_err());
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn instruction_file_rejects_symlinks() -> Result<()> {
        use std::os::unix::fs::symlink;

        let directory = tempfile::tempdir()?;
        let target = directory.path().join("target.txt");
        let link = directory.path().join("instructions.txt");
        fs::write(&target, "Consigne valide.")?;
        symlink(&target, &link)?;

        assert!(read_digest_instruction_file(&link).is_err());
        Ok(())
    }
}
