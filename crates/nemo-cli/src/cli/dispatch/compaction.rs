//! Dispatch des commandes de compaction des sources.
use super::*;

/// OCR et langues des extraits : option, puis préférence, puis valeur livrée.
pub(super) fn resolve_source_extraction(
    ocr: bool,
    no_ocr: bool,
    ocr_languages: Option<String>,
    defaults: &DefaultsRegistry,
) -> Result<(bool, String)> {
    let ocr = resolve_boolean_option(
        ocr,
        no_ocr,
        defaults.values.get("extract.ocr").map(String::as_str),
        nemo_config::defaults().document_extraction.ocr,
    )?;
    let requested = ocr_languages
        .or_else(|| defaults.values.get("extract.ocr_languages").cloned())
        .unwrap_or_else(|| nemo_config::defaults().document_extraction.ocr_languages.clone());
    Ok((ocr, validate_ocr_languages(&requested)?.to_owned()))
}

/// Compaction de `digest prepare` : `--compaction`, puis `digest.compaction`, puis `auto`.
pub(super) fn resolve_digest_compaction(
    explicit: Option<&str>,
    defaults: &DefaultsRegistry,
) -> Result<CompactionSelection> {
    let value = explicit
        .or_else(|| defaults.values.get("digest.compaction").map(String::as_str))
        .unwrap_or("auto");
    CompactionSelection::parse(value).ok_or_else(|| {
        anyhow::anyhow!(
            "compaction inconnue `{value}` ; valeurs : auto, normalisation, nettoyage, condensation"
        )
    })
}

pub(super) fn dispatch(
    app: &NemoApp,
    cli: &DispatchOptions,
    command: Command,
) -> Result<Option<Command>> {
    let Command::Compact { command } = command else {
        return Ok(Some(command));
    };
    let defaults = load_defaults(&defaults_config_path()?)?;
    let source = match &command {
        CompactCommand::Run(args) => &args.source,
        CompactCommand::Show(args) => &args.source,
    };
    let session = app
        .resolve_session_for_context_use_case(&ResolveSessionForContextInput {
            session_reference: source.session.clone(),
        })?
        .data;
    let (ocr, ocr_languages) = resolve_source_extraction(
        source.ocr,
        source.no_ocr,
        source.ocr_languages.clone(),
        &defaults,
    )?;
    let session_reference = session.id.to_string();
    match command {
        CompactCommand::Run(args) => {
            let mode = CompactionMode::parse(&args.mode)
                .ok_or_else(|| anyhow::anyhow!("mode de compaction inconnu `{}`", args.mode))?;
            let mode_preference = format!("compaction.{}.provider", mode.as_str());
            let route = resolve_ai_route(
                &provider_config_store()?,
                &AiRouteChoice {
                    explicit_provider: args.provider.as_deref(),
                    explicit_model: args.model.as_deref(),
                    preference: defaults
                        .values
                        .get(&mode_preference)
                        .or_else(|| defaults.values.get("compaction.provider"))
                        .map(String::as_str),
                    every_route: AiRouteOverrides::default(),
                    no_fallback: false,
                },
            )?;
            let input = CompactSourcesInput {
                session_reference,
                mode,
                ocr,
                ocr_languages,
                excluded_material_references: args.source.excluded_materials,
                recompute: args.recompute,
            };
            let outcome = run_with_cli_operation_events("compact.run", cli.json, |progress| {
                app.compact_sources_use_case(&input, route.as_route(), progress)
                    .map(|result| result.data)
            })?;
            emit_source_compaction_outcome(cli.json, &outcome)?;
        }
        CompactCommand::Show(args) => {
            let status = app
                .source_compaction_status_use_case(&ShowSourceCompactionsInput {
                    session_reference,
                    ocr,
                    ocr_languages,
                    excluded_material_references: args.source.excluded_materials,
                })?
                .data;
            emit_source_compaction_status(cli.json, &status)?;
        }
    }
    Ok(None)
}
