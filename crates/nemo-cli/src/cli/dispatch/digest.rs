//! Dispatch des commandes digest de Nemo.
use super::*;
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
        text.trim().is_empty()
            || text
                .chars()
                .any(|character| character.is_control() && !matches!(character, '\n' | '\r' | '\t'))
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

fn read_digest_instruction_file(path: &std::path::Path) -> Result<String> {
    let metadata_before = fs::symlink_metadata(path)
        .with_context(|| format!("inspection du fichier d'instructions {}", path.display()))?;
    if metadata_before.file_type().is_symlink() || !metadata_before.is_file() {
        bail!("le fichier d'instructions doit être un fichier régulier sans lien symbolique");
    }
    let maximum_bytes = nemo_app::MAX_DIGEST_USER_INSTRUCTIONS_BYTES;
    if metadata_before.len() > maximum_bytes as u64 {
        bail!("le fichier d'instructions dépasse la limite de {maximum_bytes} octets");
    }

    let file = fs::File::open(path)
        .with_context(|| format!("lecture du fichier d'instructions {}", path.display()))?;
    let opened_metadata = file.metadata().with_context(|| {
        format!("inspection du fichier d'instructions ouvert {}", path.display())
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
        .with_context(|| format!("lecture du fichier d'instructions {}", path.display()))?;
    if bytes.len() > maximum_bytes {
        bail!("le fichier d'instructions dépasse la limite de {maximum_bytes} octets");
    }
    let metadata_after = fs::symlink_metadata(path)
        .with_context(|| format!("réinspection du fichier d'instructions {}", path.display()))?;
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
                let ocr = resolve_boolean_option(
                    args.ocr,
                    args.no_ocr,
                    defaults.values.get("extract.ocr").map(String::as_str),
                    nemo_config::defaults().document_extraction.ocr,
                )?;
                let requested_languages = args
                    .ocr_languages
                    .or_else(|| defaults.values.get("extract.ocr_languages").cloned())
                    .unwrap_or_else(|| {
                        nemo_config::defaults().document_extraction.ocr_languages.clone()
                    });
                let languages = validate_ocr_languages(&requested_languages)?;
                let session_reference = session.id.to_string();
                let input = PrepareDigestContextInput {
                    session_reference: session_reference.clone(),
                    ocr,
                    ocr_languages: languages.to_owned(),
                    excluded_material_references: args.excluded_materials.clone(),
                };
                let packet =
                    run_with_cli_operation_events("digest.prepare", cli.json, |progress| {
                        app.prepare_digest_context_use_case(&input, progress)
                            .map(|result| result.data)
                    })?;
                if args.session.is_some() {
                    app.use_reference_use_case(&UseReferenceInput {
                        reference: session_reference.to_owned(),
                    })?;
                }
                let path = format!(
                    ".nemo/digests/prepared/{}/{}.json",
                    packet.session_id, packet.packet_id
                );
                let plan_path =
                    format!(".nemo/digests/plans/{}/{}.json", packet.session_id, packet.packet_id);
                emit_digest_prepared(cli.json, &packet, &path, &plan_path)?;
            };
            Ok(None)
        }
        Command::Digest { command: DigestCommand::Run(args) } => {
            {
                let user_instructions = resolve_digest_user_instructions(
                    args.instructions.as_deref(),
                    args.instructions_file.as_deref(),
                )?;
                let registry = load_provider_registry(&provider_config_path()?)?;
                let defaults = load_defaults(&defaults_config_path()?)?;
                let detail_level =
                    resolve_digest_detail_level(args.detail_level.as_deref(), &defaults)?;
                let available =
                    registry.providers.iter().map(|profile| profile.id.clone()).collect::<Vec<_>>();
                let resolved_provider = defaults
                    .resolve(
                        "digest.provider",
                        args.provider.as_deref(),
                        registry.default_provider.as_deref(),
                        &available,
                    )
                    .context("impossible de choisir le fournisseur LLM")?;
                let stored_profile =
                    registry.get(&resolved_provider.value).cloned().with_context(|| {
                        format!("profil fournisseur `{}` introuvable", resolved_provider.value)
                    })?;
                let mut profile = stored_profile.clone();
                apply_digest_profile_defaults(&mut profile, args.model.as_deref(), &defaults)?;
                if !args.no_fallback
                    && !stored_profile.fallback_profiles.is_empty()
                    && profile.model != stored_profile.model
                {
                    bail!(
                        "le modèle a été remplacé pour ce run, mais la chaîne fallback est liée aux limites de contexte du modèle enregistré ; modifie le profil avec `nemo config providers add` avant d'utiliser un autre modèle"
                    );
                }
                let session = app
                    .resolve_session_for_context_use_case(&ResolveSessionForContextInput {
                        session_reference: args.session.clone(),
                    })?
                    .data;
                let session_reference = session.id.to_string();
                let route_profiles = resolve_provider_route_profiles(
                    &registry,
                    &profile,
                    args.no_fallback,
                    "impossible de résoudre la chaîne fallback du fournisseur digest",
                )?;
                let provider_owner: Box<dyn LlmProvider> = if route_profiles.len() == 1 {
                    Box::new(ProviderAdapter::from_profile(
                        profile.clone(),
                        &KeyringCredentialResolver,
                    )?)
                } else {
                    let mut routes = Vec::with_capacity(route_profiles.len());
                    for route_profile in route_profiles {
                        let mut route_profile = if route_profile.id == profile.id {
                            profile.clone()
                        } else {
                            route_profile
                        };
                        if route_profile.id != profile.id {
                            apply_digest_non_model_defaults(&mut route_profile, &defaults)
                                .context("application des paramètres digest au profil fallback")?;
                        }
                        match ProviderAdapter::from_profile(
                            route_profile.clone(),
                            &KeyringCredentialResolver,
                        ) {
                            Ok(adapter) => routes
                                .push(ProviderRoute::available(route_profile, Box::new(adapter))?),
                            Err(_) => routes.push(ProviderRoute::unavailable(route_profile)?),
                        }
                    }
                    Box::new(FallbackProvider::new_with_runtime_manager(
                        routes,
                        ProviderRuntimeManager::global(),
                    )?)
                };
                let mut progress = DigestProgressReporter::new(cli.json)?;
                progress.report(ExecutionProgress::activity(format!(
                    "Digest — {} · profil {} · modèle {}",
                    session.title, profile.id, profile.model
                )));
                let generation = nemo_app::run_with_operation_events(
                    "digest.run",
                    None,
                    &mut |event| progress.report_operation_event(event),
                    |operation_progress| {
                        app.run_digest_use_case(
                            &RunDigestInput {
                                session_reference: session_reference.clone(),
                                packet_reference: args.packet_reference.clone(),
                                detail_level,
                                user_instructions,
                            },
                            &profile,
                            provider_owner.as_ref(),
                            operation_progress,
                        )
                        .map(|result| result.data)
                    },
                );
                progress.finish()?;
                let outcome = match generation {
                    Ok(outcome) => outcome,
                    Err(error) => {
                        let detail = format!("{error:#}");
                        if !cli.json
                            && (detail.contains("503")
                                || detail.contains("502")
                                || detail.contains("504"))
                        {
                            super::output::emit_notice_to_stderr(
                                false,
                                super::output::PresentationEventClass::Warning,
                                "Le fournisseur est temporairement indisponible. La préparation et le dernier paquet sont conservés. Attends quelques instants, puis relance : nemo digest run.",
                                "Fournisseur indisponible",
                                nemo_core::BadgeTone::Warning,
                            )?;
                        } else if !cli.json && detail.contains("429") {
                            super::output::emit_notice_to_stderr(
                                false,
                                super::output::PresentationEventClass::Warning,
                                "Le quota ou le débit du fournisseur est atteint. Vérifie le compte Gemini puis relance : nemo digest run.",
                                "Quota fournisseur",
                                nemo_core::BadgeTone::Warning,
                            )?;
                        }
                        return Err(error.into());
                    }
                };
                if args.session.is_some() {
                    app.use_reference_use_case(&UseReferenceInput {
                        reference: session_reference.to_owned(),
                    })?;
                }
                emit_digest_run_outcome(
                    cli.json,
                    "Digest généré et validé — revue humaine requise",
                    &outcome,
                )?;
            };
            Ok(None)
        }
        Command::Digest { command: DigestCommand::Inspect { operation_id } } => {
            {
                emit(
                    cli.json,
                    &app.show_ai_operation_use_case(&ShowAiOperationInput { operation_id })?.data,
                )?;
            };
            Ok(None)
        }
        Command::Digest { command: DigestCommand::Retry { operation_id } } => {
            {
                let inspection =
                    app.retry_ai_operation_use_case(&RetryAiOperationInput { operation_id })?.data;
                emit(cli.json, &inspection)?;
            };
            Ok(None)
        }
        Command::Digest {
            command: DigestCommand::Repair(DigestRepairArgs { operation_id, file }),
        } => {
            {
                let bytes = fs::read(&file)
                    .with_context(|| format!("lecture de la correction {}", file.display()))?;
                let correction: serde_json::Value =
                    serde_json::from_slice(&bytes).context("JSON de correction invalide")?;
                app.correct_ai_operation_use_case(&CorrectAiOperationInput {
                    operation_id: operation_id.clone(),
                    correction,
                })?;
                let inspection =
                    app.retry_ai_operation_use_case(&RetryAiOperationInput { operation_id })?.data;
                emit(cli.json, &inspection)?;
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
                let registry = load_provider_registry(&provider_config_path()?)?;
                let defaults = load_defaults(&defaults_config_path()?)?;
                let available =
                    registry.providers.iter().map(|profile| profile.id.clone()).collect::<Vec<_>>();
                let selected = defaults
                    .resolve(
                        "digest.provider",
                        args.provider.as_deref(),
                        registry.default_provider.as_deref(),
                        &available,
                    )
                    .context("impossible de choisir le fournisseur LLM")?;
                let profile = registry.get(&selected.value).ok_or_else(|| {
                    anyhow::anyhow!("profil fournisseur `{}` introuvable", selected.value)
                })?;
                let report = app
                    .inspect_digest_plan_use_case(
                        &InspectDigestPlanInput {
                            session_reference: args.reference.clone(),
                            packet_reference: args.packet.clone(),
                            user_instructions,
                        },
                        profile,
                    )?
                    .data;
                emit(cli.json, &report)?;
            };
            Ok(None)
        }
        Command::Digest { command: DigestCommand::Estimate(args) } => {
            {
                let user_instructions = resolve_digest_user_instructions(
                    args.instructions.as_deref(),
                    args.instructions_file.as_deref(),
                )?;
                let registry = load_provider_registry(&provider_config_path()?)?;
                let defaults = load_defaults(&defaults_config_path()?)?;
                let available =
                    registry.providers.iter().map(|profile| profile.id.clone()).collect::<Vec<_>>();
                let selected = defaults
                    .resolve(
                        "digest.provider",
                        args.provider.as_deref(),
                        registry.default_provider.as_deref(),
                        &available,
                    )
                    .context("impossible de choisir le fournisseur LLM")?;
                let profile = registry.get(&selected.value).ok_or_else(|| {
                    anyhow::anyhow!("profil fournisseur `{}` introuvable", selected.value)
                })?;
                let report = app
                    .inspect_digest_plan_use_case(
                        &InspectDigestPlanInput {
                            session_reference: args.reference.clone(),
                            packet_reference: args.packet.clone(),
                            user_instructions,
                        },
                        profile,
                    )?
                    .data;
                emit(cli.json, &report)?;
            };
            Ok(None)
        }
        Command::Digest { command: DigestCommand::Usage(args) } => {
            {
                let report = app
                    .digest_run_diagnostics_use_case(&DigestRunDiagnosticsInput {
                        run_reference: args.run_ref.clone(),
                    })?
                    .data;
                emit(cli.json, &report)?;
            };
            Ok(None)
        }
        Command::Digest {
            command: DigestCommand::Runs { command: DigestRunsCommand::Show { run_ref, budget } },
        } => {
            {
                let diagnostics = app
                    .digest_run_diagnostics_use_case(&DigestRunDiagnosticsInput {
                        run_reference: run_ref,
                    })?
                    .data;
                let report = if budget {
                    serde_json::json!({
                        "run_reference": diagnostics["run_reference"],
                        "provider_profile_id": diagnostics["provider_profile_id"],
                        "model": diagnostics["model"],
                        "budgets": diagnostics["budgets"],
                        "request_index": diagnostics["request_index"],
                    })
                } else {
                    diagnostics
                };
                emit(cli.json, &report)?;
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
                let candidates = app
                    .list_resumable_digest_runs_use_case(&ListResumableDigestRunsInput {
                        limit: 100,
                    })?
                    .data;
                let matching = candidates
                    .iter()
                    .filter(|candidate| {
                        candidate.run_reference.eq_ignore_ascii_case(&args.run_reference)
                            || candidate.run_id.eq_ignore_ascii_case(&args.run_reference)
                    })
                    .collect::<Vec<_>>();
                let candidate = match matching.as_slice() {
                    [candidate] => *candidate,
                    [] => bail!(
                        "run digest reprenable `{}` introuvable dans les 100 derniers jobs ; utilise `nemo digest runs list`",
                        args.run_reference
                    ),
                    _ => bail!(
                        "référence de run ambiguë `{}` ; utilise une référence plus longue",
                        args.run_reference
                    ),
                };
                let exhausted_attempts =
                    candidate.unavailable_reason.as_deref().is_some_and(|reason| {
                        reason.starts_with("nombre maximal de tentatives atteint")
                    });
                if !candidate.can_resume && !(args.force && exhausted_attempts) {
                    bail!(
                        "le run {} n'est pas reprenable : {}",
                        candidate.run_reference,
                        candidate.unavailable_reason.as_deref().unwrap_or("état incompatible")
                    );
                }
                let registry = load_provider_registry(&provider_config_path()?)?;
                let mut profile =
                    registry.get(&candidate.provider_profile_id).cloned().with_context(|| {
                        format!(
                            "le profil fournisseur d'origine `{}` n'existe plus",
                            candidate.provider_profile_id
                        )
                    })?;
                // `digest run` applique les defaults transversaux au profil avant
                // d'enregistrer les options du run. La reprise doit reconstruire
                // le même profil effectif ; capacités et ratios peuvent évoluer,
                // mais l'identité du modèle et de son endpoint reste vérifiée.
                let defaults = load_defaults(&defaults_config_path()?)?;
                let detail_level = resolve_digest_detail_level(None, &defaults)?;
                apply_digest_profile_defaults(
                    &mut profile,
                    Some(candidate.model.as_str()),
                    &defaults,
                )
                .context("restauration des paramètres digest du run source")?;
                let route_profiles = resolve_provider_route_profiles(
                    &registry,
                    &profile,
                    args.no_fallback,
                    "impossible de résoudre la chaîne fallback du fournisseur d'origine",
                )?;
                let provider_owner: Box<dyn LlmProvider> = if route_profiles.len() == 1 {
                    Box::new(ProviderAdapter::from_profile(
                        profile.clone(),
                        &KeyringCredentialResolver,
                    )?)
                } else {
                    let mut routes = Vec::with_capacity(route_profiles.len());
                    for route_profile in route_profiles {
                        let mut route_profile = if route_profile.id == profile.id {
                            profile.clone()
                        } else {
                            route_profile
                        };
                        if route_profile.id != profile.id {
                            apply_digest_non_model_defaults(&mut route_profile, &defaults)
                                .context("application des paramètres digest au profil fallback")?;
                        }
                        match ProviderAdapter::from_profile(
                            route_profile.clone(),
                            &KeyringCredentialResolver,
                        ) {
                            Ok(adapter) => routes
                                .push(ProviderRoute::available(route_profile, Box::new(adapter))?),
                            Err(_) => routes.push(ProviderRoute::unavailable(route_profile)?),
                        }
                    }
                    Box::new(FallbackProvider::new_with_runtime_manager(
                        routes,
                        ProviderRuntimeManager::global(),
                    )?)
                };
                let mut progress = DigestProgressReporter::new(cli.json)?;
                progress.report(ExecutionProgress::activity(format!(
                    "Reprise de {} avec {} / {}",
                    candidate.run_reference, profile.id, profile.model
                )));
                let resumed = nemo_app::run_with_operation_events(
                    "digest.resume",
                    Some(candidate.run_reference.clone()),
                    &mut |event| progress.report_operation_event(event),
                    |operation_progress| {
                        app.resume_digest_run_use_case(
                            &ResumeDigestRunInput {
                                run_reference: candidate.run_reference.clone(),
                                force: args.force,
                                detail_level,
                            },
                            &profile,
                            provider_owner.as_ref(),
                            operation_progress,
                        )
                        .map(|result| result.data)
                    },
                );
                progress.finish()?;
                let outcome = resumed?;
                if args.force && candidate.attempt_count >= candidate.max_attempts && !cli.json {
                    super::output::emit_notice_to_stderr(
                        false,
                        super::output::PresentationEventClass::Notification,
                        &format!(
                            "Option --force appliquée : plafond porté de {} à {} tentatives (maximum absolu : {}).",
                            candidate.max_attempts,
                            candidate.max_attempts.saturating_add(1),
                            MAX_FORCED_DIGEST_JOB_ATTEMPTS,
                        ),
                        "Information",
                        nemo_core::BadgeTone::Info,
                    )?;
                }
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
                    emit(cli.json, &outcome)?;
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
                    emit(cli.json, &outcome)?;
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
                    emit(cli.json, &outcome)?;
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
