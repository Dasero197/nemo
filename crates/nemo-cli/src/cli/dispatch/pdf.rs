//! Dispatch des commandes pdf de Nemo.
use super::*;
use nemo_fs::ReadablePath;

pub(super) fn dispatch(
    app: &NemoApp,
    cli: &DispatchOptions,
    command: Command,
) -> Result<Option<Command>> {
    match command {
        Command::Extract(args) => {
            {
                if args.output.is_some() && batch::distinct(&args.references).len() > 1 {
                    bail!(
                        "--output n'accepte qu'une ressource : l'extraction de plusieurs PDF reste dans le vault"
                    );
                }
                // Le fichier demandé est contrôlé avant l'extraction, pas après un long OCR.
                if let Some(path) = args.output.as_deref() {
                    check_new_export_target(path)?;
                }
                let defaults = load_defaults(&defaults_config_path()?)?;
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
                batch::for_each_restartable(
                    cli,
                    "Extraction PDF",
                    &args.references,
                    |reference| {
                        if ocr {
                            hints::extract_with_ocr(reference).to_string()
                        } else {
                            hints::extract(reference).to_string()
                        }
                    },
                    |reference| {
                        let input = ExtractPdfInput {
                            material_reference: reference.to_owned(),
                            ocr,
                            ocr_languages: languages.to_owned(),
                        };
                        let result =
                            run_with_cli_operation_events("pdf.extract", cli.json, |progress| {
                                app.extract_pdf_use_case(&input, progress).map(|result| result.data)
                            })?;
                        let extraction = &result.extraction;
                        let rendered = extraction
                            .pages
                            .iter()
                            .map(|page| {
                                let blocks = page
                                    .blocks
                                    .iter()
                                    .map(|block| {
                                        let origin = match block.origin {
                                            nemo_docs::ExtractionOrigin::Native => "NATIF",
                                            nemo_docs::ExtractionOrigin::Ocr => "OCR",
                                        };
                                        let image = block
                                            .image_index
                                            .map(|index| format!(" · image {index}"))
                                            .unwrap_or_default();
                                        let overlap = if block.possible_overlap_with_native {
                                            " · chevauchement possible avec le natif"
                                        } else {
                                            ""
                                        };
                                        format!("[{origin}{image}{overlap}]\n{}", block.text)
                                    })
                                    .collect::<Vec<_>>()
                                    .join("\n\n");
                                let content =
                                    if page.blocks.is_empty() { &page.text } else { &blocks };
                                let method = match page.extraction_method {
                                    nemo_docs::ExtractionMethod::Native => "natif",
                                    nemo_docs::ExtractionMethod::Ocr => "OCR",
                                    nemo_docs::ExtractionMethod::Mixed => "mixte",
                                    nemo_docs::ExtractionMethod::Empty => "vide",
                                };
                                format!(
                                    "--- Page {} ({method}) ---\n{}\n",
                                    page.page_number, content
                                )
                            })
                            .collect::<Vec<_>>()
                            .join("\n");
                        if let Some(path) = args.output.as_deref() {
                            let bytes = if cli.json {
                                serde_json::to_vec_pretty(extraction)?
                            } else {
                                rendered.into_bytes()
                            };
                            write_new_export(path, &bytes)?;
                            emit_pdf_extraction(cli.json, &result, Some(path), ocr)?;
                            if args.open {
                                try_open_created_file(path, cli.json);
                            }
                        } else {
                            emit_pdf_extraction(cli.json, &result, None, ocr)?;
                            if args.open {
                                let artifact = app.vault().resolve_relative(&result.output_path)?;
                                try_open_created_file(&artifact, cli.json);
                            }
                        }
                        Ok(())
                    },
                )?;
            };
            Ok(None)
        }
        Command::Build { command, mut args } => {
            {
                let list_elements = match command {
                    Some(PdfBuildCommand::ListBuilds { course }) => {
                        if args.session.is_some()
                            || args.run.is_some()
                            || args.open
                            || args.output.is_some()
                            || args.theme.is_some()
                            || args.theme_file.is_some()
                            || args.include.is_some()
                            || args.exclude.is_some()
                            || !args.resources.is_empty()
                        {
                            bail!(
                                "`build list-builds` n'accepte que --course et les options globales"
                            );
                        }
                        let course = app
                            .show_course_use_case(&ShowCourseInput {
                                course_reference: course.clone(),
                            })?
                            .data;
                        let course_id = course.id.to_string();
                        let listing = list_pdf_builds(app, &course_id)?;
                        warn_skipped_builds(&listing.skipped);
                        let records = listing.records;
                        emit_pdf_builds(cli.json, &course_id, &course.name, &records)?;
                        return Ok(None);
                    }
                    Some(PdfBuildCommand::ListElements {
                        session,
                        run,
                        profile,
                        include,
                        exclude,
                        resources,
                        detail_level,
                    }) => {
                        args.session = session.or(args.session.take());
                        if run.is_some() && args.run.is_some() {
                            bail!("--run ne peut être fourni qu'une seule fois");
                        }
                        args.run = run.or(args.run);
                        if let Some(profile) = profile {
                            args.profile = profile;
                        }
                        args.include = include.or(args.include);
                        args.exclude = exclude.or(args.exclude);
                        args.resources.extend(resources);
                        if let Some(detail_level) = detail_level {
                            args.detail_level = detail_level;
                        }
                        true
                    }
                    None => false,
                };
                if args.open && list_elements {
                    bail!("--open ne s'utilise pas avec `build list-elements`");
                }
                let options = SelectionOptions::parse(
                    args.profile.into(),
                    args.include.as_deref(),
                    args.exclude.as_deref(),
                    args.detail_level.into(),
                )
                .map_err(|error| with_export_hint(error.into()))?;
                let session = app
                    .resolve_session_for_context_use_case(&ResolveSessionForContextInput {
                        session_reference: args.session.clone(),
                    })?
                    .data;
                if args.session.is_some() {
                    app.use_reference_use_case(&UseReferenceInput {
                        reference: session.id.to_string(),
                    })?;
                }
                let detail_level = match args.detail_level {
                    PdfBuildDetailLevel::Compact => "compact",
                    PdfBuildDetailLevel::Standard => "standard",
                    PdfBuildDetailLevel::Detailed => "detailed",
                };
                match args.format {
                    PdfBuildFormat::Pdf => {
                        if list_elements {
                            if args.output.is_some()
                                || args.open
                                || args.theme.is_some()
                                || args.theme_file.is_some()
                            {
                                bail!(
                                    "--output et les options de thème ne s'utilisent pas avec `build list-elements`"
                                );
                            }
                            let catalog = app
                                .load_digest_export_catalog_use_case(
                                    &LoadDigestExportCatalogInput {
                                        session_reference: session.id.to_string(),
                                        run_reference: args.run.clone(),
                                        resource_references: args.resources.clone(),
                                    },
                                )?
                                .data;
                            let selected_categories = match options.resolve(&catalog.catalog) {
                                Ok(categories) => categories,
                                Err(nemo_export::ExportError::EmptySelection)
                                    if args.include.is_none() && args.exclude.is_none() =>
                                {
                                    Vec::new()
                                }
                                Err(error) => return Err(with_export_hint(error.into())),
                            };
                            emit_pdf_export_catalog(
                                cli.json,
                                &catalog,
                                options.profile,
                                detail_level,
                                &selected_categories,
                            )?;
                        } else {
                            let theme_bundle = args
                                .theme
                                .as_deref()
                                .map(|name| pdf_export::load_theme(&pdf_themes_directory()?, name))
                                .transpose()?;
                            let theme = match (theme_bundle.as_ref(), args.theme_file.as_deref()) {
                                (Some(bundle), None) => bundle.theme.clone(),
                                (None, Some(path)) => read_pdf_theme_file(path)?,
                                (None, None) => PdfTheme::default(),
                                (Some(_), Some(_)) => {
                                    bail!("--theme et --theme-file sont mutuellement exclusifs");
                                }
                            };
                            let document = app
                                .build_digest_export_document_use_case(
                                    &BuildDigestExportDocumentInput {
                                        session_reference: session.id.to_string(),
                                        run_reference: args.run.clone(),
                                        resource_references: args.resources.clone(),
                                        options: options.clone(),
                                    },
                                )
                                .map_err(|error| with_export_hint(error.into()))?
                                .data;
                            let output_path = match args.output.clone() {
                                Some(path) => path,
                                None => {
                                    let timestamp = SystemTime::now()
                                        .duration_since(UNIX_EPOCH)
                                        .context("horloge système antérieure à l'époque Unix")?
                                        .as_nanos();
                                    PathBuf::from(format!(
                                        "nemo-{}-r{}-{timestamp}.pdf",
                                        session.id.short_ref(),
                                        document.metadata.review_revision
                                    ))
                                }
                            };
                            let manifest_path = pdf_export::compile_pdf_document(
                                &document,
                                &theme,
                                theme_bundle.as_ref(),
                                &output_path,
                            )?;
                            let output_path =
                                fs::canonicalize(&output_path).with_context(|| {
                                    format!(
                                        "résolution du PDF construit {}",
                                        output_path.readable()
                                    )
                                })?;
                            let manifest_path =
                                fs::canonicalize(&manifest_path).with_context(|| {
                                    format!(
                                        "résolution du manifeste PDF {}",
                                        manifest_path.readable()
                                    )
                                })?;
                            let build_record_path = record_pdf_build(
                                app,
                                &session,
                                &document,
                                "pdf",
                                &output_path,
                                Some(&manifest_path),
                            )?;
                            let open_command = open_command(&output_path);
                            // Le fichier existe déjà : un échec d'ouverture n'annule pas la commande.
                            let opened = args.open && try_open_created_file(&output_path, cli.json);
                            let mut output = serde_json::json!({
                                "status": "pdf_created",
                                "format": "pdf",
                                "path": output_path.readable(),
                                "manifest_path": manifest_path.readable(),
                                "run_reference": document.metadata.digest_run_ref,
                                "session_id": session.id.to_string(),
                                "review_revision": document.metadata.review_revision,
                                "profile": document.profile.as_str(),
                                "detail_level": detail_level,
                                "selected_categories": document.selected_categories.iter().map(|category| category.as_str()).collect::<Vec<_>>(),
                                "theme": theme.theme.name,
                                "open_command": open_command,
                                "catalog_record": build_record_path.readable(),
                            });
                            if args.open {
                                output["opened"] = serde_json::Value::Bool(opened);
                            }
                            emit_build_output(
                                cli.json,
                                "PDF créé",
                                &output,
                                &output_path,
                                Some(&manifest_path),
                                &open_command,
                                &build_record_path,
                                &document.metadata.digest_run_ref,
                                document.metadata.review_revision,
                                &theme.theme.name,
                                args.open,
                            )?;
                        }
                    }
                    PdfBuildFormat::Typst => {
                        if list_elements {
                            bail!("`build list-elements` est réservé au format pdf");
                        }
                        if args.theme.is_some() {
                            bail!(
                                "--theme sélectionne un thème installé pour la compilation PDF ; utilise --theme-file pour un rendu Typst seul"
                            );
                        }
                        let output_path = args
                            .output
                            .as_deref()
                            .context("--output PATH est requis avec `--format typst`")?;
                        if !pdf_export::has_extension(output_path, "typ") {
                            bail!("le fichier source Typst doit porter l'extension .typ");
                        }
                        let theme = match args.theme_file.as_deref() {
                            Some(path) => read_pdf_theme_file(path)?,
                            None => PdfTheme::default(),
                        };
                        let document = app
                            .build_digest_export_document_use_case(
                                &BuildDigestExportDocumentInput {
                                    session_reference: session.id.to_string(),
                                    run_reference: args.run.clone(),
                                    resource_references: args.resources.clone(),
                                    options: options.clone(),
                                },
                            )
                            .map_err(|error| with_export_hint(error.into()))?
                            .data;
                        let source = render_typst_source(&document, &theme)?;
                        write_new_export(output_path, source.as_bytes())?;
                        let output_path = fs::canonicalize(output_path).with_context(|| {
                            format!(
                                "résolution de la source Typst construite {}",
                                output_path.readable()
                            )
                        })?;
                        let build_record_path = record_pdf_build(
                            app,
                            &session,
                            &document,
                            "typst",
                            &output_path,
                            None,
                        )?;
                        let open_command = open_command(&output_path);
                        // Le fichier existe déjà : un échec d'ouverture n'annule pas la commande.
                        let opened = args.open && try_open_created_file(&output_path, cli.json);
                        let mut output = serde_json::json!({
                            "status": "typst_source_created",
                            "format": "typst",
                            "path": output_path.readable(),
                            "run_reference": document.metadata.digest_run_ref,
                            "session_id": session.id.to_string(),
                            "review_revision": document.metadata.review_revision,
                            "profile": document.profile.as_str(),
                            "detail_level": detail_level,
                            "selected_categories": document.selected_categories.iter().map(|category| category.as_str()).collect::<Vec<_>>(),
                            "theme": theme.theme.name,
                            "open_command": open_command,
                            "catalog_record": build_record_path.readable(),
                        });
                        if args.open {
                            output["opened"] = serde_json::Value::Bool(opened);
                        }
                        emit_build_output(
                            cli.json,
                            "Source Typst créé",
                            &output,
                            &output_path,
                            None,
                            &open_command,
                            &build_record_path,
                            &document.metadata.digest_run_ref,
                            document.metadata.review_revision,
                            &theme.theme.name,
                            args.open,
                        )?;
                    }
                }
            };
            Ok(None)
        }
        other => Ok(Some(other)),
    }
}
