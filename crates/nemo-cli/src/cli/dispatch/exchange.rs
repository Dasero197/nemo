//! Dispatch des commandes d'échange `nemo export` et `nemo import`.
use super::*;

/// Demande confirmation avant d'appliquer un plan, sauf `--yes`.
fn confirm_apply(cli: &DispatchOptions, plan: &nemo_app::ImportPlanReport) -> Result<()> {
    if cli.yes {
        return Ok(());
    }
    if !can_ask(cli.json, cli.no_interactive) {
        bail!(
            "l'application d'un import exige `--yes` en mode `--json` ou non interactif ; le plan \
             reste disponible : `{}` (ou `{}`)",
            crate::cli::hints::import_apply(&plan.plan_id, true),
            crate::cli::hints::import_abandon(&plan.plan_id)
        );
    }
    if !prompt_yes_no("Appliquer ce plan d'import ?")? {
        bail!(
            "import non appliqué ; le plan reste disponible : `{}` (ou `{}`)",
            crate::cli::hints::import_apply(&plan.plan_id, false),
            crate::cli::hints::import_abandon(&plan.plan_id)
        );
    }
    Ok(())
}

/// Longueur minimale d'une phrase secrète d'export, quelle que soit sa source.
const MIN_EXPORT_PASSPHRASE_CHARS: usize = 8;

/// Première ligne de l'entrée standard, sans son saut de ligne, dans un
/// tampon effacé à sa libération.
fn read_stdin_passphrase() -> Result<zeroize::Zeroizing<String>> {
    let mut line = zeroize::Zeroizing::new(String::new());
    io::stdin().read_line(&mut line).context("lecture de la phrase secrète impossible")?;
    let passphrase = zeroize::Zeroizing::new(line.trim_end_matches(['\r', '\n']).to_owned());
    if passphrase.is_empty() {
        bail!("phrase secrète vide sur l'entrée standard");
    }
    Ok(passphrase)
}

fn passphrase_from_stdin() -> Result<nemo_app::SecretString> {
    read_stdin_passphrase().map(|passphrase| nemo_app::SecretString::from(passphrase.to_string()))
}

/// Refuse une phrase secrète d'export trop courte, saisie ou lue sur stdin.
fn ensure_export_passphrase_length(passphrase: &str) -> Result<()> {
    if passphrase.chars().count() < MIN_EXPORT_PASSPHRASE_CHARS {
        bail!(
            "phrase secrète trop courte : {MIN_EXPORT_PASSPHRASE_CHARS} caractères au minimum, plusieurs mots de préférence"
        );
    }
    Ok(())
}

fn interactive(cli: &DispatchOptions) -> bool {
    !cli.no_interactive && io::stdin().is_terminal()
}

/// Phrase secrète d'export : entrée standard, ou deux saisies masquées identiques.
fn export_passphrase(
    cli: &DispatchOptions,
    args: &ExportArgs,
) -> Result<Option<nemo_app::SecretString>> {
    if args.passphrase_stdin {
        let passphrase = read_stdin_passphrase()?;
        ensure_export_passphrase_length(&passphrase)?;
        return Ok(Some(nemo_app::SecretString::from(passphrase.to_string())));
    }
    if !args.encrypt {
        return Ok(None);
    }
    if !interactive(cli) {
        bail!(
            "--encrypt demande la phrase secrète en saisie masquée ; en mode non interactif, utilise --passphrase-stdin"
        );
    }
    let passphrase = zeroize::Zeroizing::new(crate::cli::interactions::prompt_masked(
        "Phrase secrète du package (saisie masquée) : ",
    )?);
    ensure_export_passphrase_length(&passphrase)?;
    let confirmation = zeroize::Zeroizing::new(crate::cli::interactions::prompt_masked(
        "Confirme la phrase secrète : ",
    )?);
    if *passphrase != *confirmation {
        bail!("les deux saisies ne correspondent pas ; aucun package n'a été écrit");
    }
    Ok(Some(nemo_app::SecretString::from(passphrase.to_string())))
}

/// Options de lecture d'un package reçu ; la phrase secrète n'est demandée que s'il est chiffré.
fn package_options(
    cli: &DispatchOptions,
    package: &Path,
    access: &PackageAccessArgs,
) -> Result<nemo_app::ImportPackageOptions> {
    let passphrase = if access.passphrase_stdin {
        Some(passphrase_from_stdin()?)
    } else if package.is_file() && nemo_app::package_is_encrypted(package).unwrap_or(false) {
        if !interactive(cli) {
            bail!("ce package est chiffré ; fournis sa phrase secrète avec --passphrase-stdin");
        }
        let passphrase = crate::cli::interactions::prompt_masked(
            "Phrase secrète du package (saisie masquée) : ",
        )?;
        Some(nemo_app::SecretString::from(passphrase))
    } else {
        None
    };
    Ok(nemo_app::ImportPackageOptions { passphrase, expect_code: access.expect.clone() })
}

fn plan_package(
    app: &NemoApp,
    cli: &DispatchOptions,
    package: &Path,
    target: &ImportTargetArgs,
    access: &PackageAccessArgs,
) -> Result<nemo_app::ImportPlanReport> {
    let options = package_options(cli, package, access)?;
    run_with_cli_operation_events("import.plan", cli.json, |progress| {
        app.plan_import(package, &target.input(), &options, progress)
    })
}

fn apply_plan(
    app: &NemoApp,
    cli: &DispatchOptions,
    plan: &nemo_app::ImportPlanReport,
    keep_local: bool,
) -> Result<()> {
    if !plan.conflicts.is_empty() && !keep_local {
        bail!(
            "{} fichier(s) en conflit : relance avec --keep-local pour garder la version locale",
            plan.conflicts.len()
        );
    }
    confirm_apply(cli, plan)?;
    let outcome = run_with_cli_operation_events("import.apply", cli.json, |progress| {
        app.apply_import(&plan.plan_id, keep_local, progress)
    })?;
    emit_import_outcome(cli.json, plan.scope, &outcome)
}

pub(super) fn dispatch(
    app: &NemoApp,
    cli: &DispatchOptions,
    command: Command,
) -> Result<Option<Command>> {
    match command {
        Command::Export(args) if args.format != ExportFormatArg::Pack => {
            if args.encrypt || args.passphrase_stdin {
                bail!("--encrypt et --passphrase-stdin ne s'appliquent qu'au format pack");
            }
            if args.compression != ExportCompressionArg::default() {
                bail!("--compression ne s'applique qu'au format pack");
            }
            let input = nemo_app::ExportDocumentsInput {
                scope: args.scope.scope(),
                reference: args.reference,
                output: args.output,
                format: if args.format == ExportFormatArg::Zip {
                    nemo_app::DocumentsExportFormat::Zip
                } else {
                    nemo_app::DocumentsExportFormat::Folder
                },
                overwrite: args.force,
            };
            let report = run_with_cli_operation_events("export.documents", cli.json, |progress| {
                app.export_documents(&input, progress)
            })?;
            emit_documents_export_report(cli.json, &report)?;
            Ok(None)
        }
        Command::Export(args) => {
            // Avant toute saisie de phrase secrète : inutile de la demander deux fois
            // pour une destination refusée.
            app.check_export_destination(
                args.scope.scope(),
                &args.reference,
                &args.output,
                args.force,
            )?;
            let passphrase = export_passphrase(cli, &args)?;
            let input = nemo_app::ExportPackageInput {
                scope: args.scope.scope(),
                reference: args.reference,
                output: args.output,
                compression: args.compression.compression(),
                overwrite: args.force,
                passphrase,
            };
            let report = run_with_cli_operation_events("export", cli.json, |progress| {
                app.export_package(&input, progress)
            })?;
            emit_export_report(cli.json, &report)?;
            Ok(None)
        }
        Command::Import(args) => {
            match args.command {
                Some(ImportCommand::Inspect { package, access }) => {
                    let options = package_options(cli, &package, &access)?;
                    let inspection = app.inspect_package(&package, false, &options, &mut |_| {})?;
                    emit_package_inspection(cli.json, &inspection)?;
                }
                Some(ImportCommand::Verify { package, access }) => {
                    let options = package_options(cli, &package, &access)?;
                    let inspection =
                        run_with_cli_operation_events("import.verify", cli.json, |progress| {
                            app.inspect_package(&package, true, &options, progress)
                        })?;
                    emit_package_inspection(cli.json, &inspection)?;
                }
                Some(ImportCommand::Plan { package, target, access }) => {
                    let plan = plan_package(app, cli, &package, &target, &access)?;
                    emit_import_plan(cli.json, &plan)?;
                }
                Some(ImportCommand::Apply { plan, keep_local }) => {
                    if plan.trim().is_empty() {
                        bail!("indique la référence du plan à appliquer (`nemo import list`)");
                    }
                    let report = app
                        .list_import_plans()?
                        .into_iter()
                        .filter(|stored| stored.plan_id.starts_with(plan.trim()))
                        .collect::<Vec<_>>();
                    match report.as_slice() {
                        [one] => {
                            if !cli.yes {
                                emit_import_plan(cli.json, one)?;
                            }
                            apply_plan(app, cli, one, keep_local)?;
                        }
                        [] => bail!(
                            "aucun plan d'import ne correspond à `{}` ; voir `nemo import list`",
                            plan.trim()
                        ),
                        _ => bail!(
                            "référence de plan ambiguë : `{}` ; utilise un identifiant plus long",
                            plan.trim()
                        ),
                    }
                }
                Some(ImportCommand::List) => {
                    emit_import_plans(cli.json, &app.list_import_plans()?)?;
                }
                Some(ImportCommand::Abandon { plan }) => {
                    emit_import_plan(cli.json, &app.abandon_import(&plan)?)?;
                }
                None => {
                    let Some(package) = args.package else {
                        bail!(
                            "indique un package à importer, ou une sous-commande (inspect, verify, plan, apply, list, abandon)"
                        );
                    };
                    let plan = plan_package(app, cli, &package, &args.target, &args.access)?;
                    emit_import_plan(cli.json, &plan)?;
                    if !args.dry_run {
                        apply_plan(app, cli, &plan, args.keep_local)?;
                    }
                }
            }
            Ok(None)
        }
        other => Ok(Some(other)),
    }
}
