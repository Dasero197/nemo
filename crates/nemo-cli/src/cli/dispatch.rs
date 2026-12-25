use super::commands::*;
use super::*;
use nemo_fs::ReadablePath;

mod academic;
mod ai;
mod audio;
mod batch;
mod compaction;
mod context_target;
mod digest;
mod doctor;
mod exchange;
mod operations;
mod pdf;
mod questions;
mod quiz;
mod resources;
mod topics;
mod transcript;
mod workload;

pub(super) fn run() -> Result<ExitCode> {
    // Les valeurs par défaut des options (`default_value_t`) lisent les defaults
    // de Nemo pendant l'analyse des arguments : un fichier installé invalide doit
    // produire un message, pas une panique, même pour `--help` ou `doctor`.
    if let Err(error) = nemo_config::initialize() {
        let mut model = nemo_core::PresentationModel::with_title("Configuration invalide");
        model.add_paragraph(format!(
            "Les valeurs par défaut de Nemo ne peuvent pas être chargées : {error}. Réinstalle Nemo ; si le message cite un fichier, corrige-le ou supprime-le."
        ));
        super::output::emit_model_to_stderr(false, &model)?;
        return Ok(ExitCode::from(1));
    }
    // La configuration IA charge les valeurs par défaut : la lire avant le
    // contrôle ci-dessus ferait paniquer au lieu d'afficher le message.
    super::register_user_credential_variables();
    // Les correspondances brutes donnent aussi le nom de la commande, que la
    // proposition de l'accueil consulte.
    let parsed = {
        use clap::{CommandFactory, FromArgMatches};
        Cli::command().try_get_matches().and_then(|matches| {
            let name = matches.subcommand_name().unwrap_or_default().to_owned();
            Cli::from_arg_matches(&matches)
                .map(|cli| (cli, name))
                .map_err(|error| error.format(&mut Cli::command()))
        })
    };
    let (cli, command_name) = match parsed {
        Ok(parsed) => parsed,
        Err(error) => {
            let displays_help = matches!(
                error.kind(),
                clap::error::ErrorKind::DisplayHelp | clap::error::ErrorKind::DisplayVersion
            );
            let mut model = nemo_core::PresentationModel::with_title(if displays_help {
                "Nemo"
            } else {
                "Arguments invalides"
            });
            model.add_paragraph(super::clap_text::localize(error.to_string().trim_end()));
            if displays_help {
                super::output::emit_model(false, &model)?;
            } else {
                super::output::emit_model_to_stderr(false, &model)?;
            }
            return Ok(ExitCode::from(u8::try_from(error.exit_code()).unwrap_or(2)));
        }
    };
    super::output::initialize(super::output::RendererOptions { quiet: cli.quiet });
    nemo_config::initialize().context("chargement des valeurs par défaut de Nemo")?;
    if let Command::Storage(args) = &cli.command {
        let mut roots = args.roots.clone();
        if let Some(vault) = &cli.vault {
            roots.push(vault.clone());
        }
        let executable_directory = std::env::current_exe()
            .ok()
            .and_then(|path| path.parent().map(std::path::Path::to_path_buf))
            .unwrap_or_default();
        let input = nemo_app::StorageInput {
            executable_directory,
            home_directory: None,
            search_roots: roots.clone(),
            redact_paths: args.redact_paths,
        };
        let report = load_or_refresh_storage_report(&input, &roots, args.refresh);
        emit_storage_report(cli.json, &report)?;
        return Ok(ExitCode::SUCCESS);
    }
    // Une ancienne forme nomme sa remplaçante sans rien lire ni migrer.
    if let Some(error) = super::moved::of(&cli.command) {
        return Err(error);
    }
    run_retired_settings_migrations();
    // `doctor` doit rester utilisable avant l'initialisation du premier vault.
    // Une erreur de résolution du chemin ne doit donc pas empêcher les contrôles
    // système issus de `nemo-deps` ; elle sera ajoutée au rapport de diagnostic.
    let (vault_path, vault_resolution_error) = match resolve_vault_path(cli.vault.clone()) {
        Ok(path) => (path, None),
        // Diagnostiquer et réparer un `defaults.toml` invalide doit rester possible.
        Err(error) if runs_without_preferences(&cli.command) => (None, Some(error)),
        Err(error) => return Err(error),
    };
    if let Command::Clean(args) = &cli.command {
        clean::run(args, cli.yes, cli.json, vault_path.as_deref())?;
        return Ok(ExitCode::SUCCESS);
    }
    // Doctor doit pouvoir s'exécuter même si le chemin du vault est invalide ou
    // inaccessible. Ses journaux restent dans le répertoire utilisateur, sans
    // dépendre du vault ni y créer de fichiers.
    let log_vault_path =
        if matches!(&cli.command, Command::Doctor(_)) { None } else { vault_path.as_deref() };
    // Les journaux techniques sont un confort de diagnostic : un répertoire de logs
    // inaccessible ne doit pas empêcher la commande de s'exécuter.
    if let Err(error) = super::logging::initialize(&cli, log_vault_path) {
        crate::nemo_eprintln!(
            "Avertissement : journaux techniques désactivés ({}).",
            super::error_text(&error)
        );
    }
    // Un arrêt brutal laisse des temporaires dans les dossiers de l'utilisateur (configuration,
    // données, travail) : la commande suivante retire ceux dont l'auteur est mort.
    let swept = nemo_config::sweep_user_leftovers();
    if swept.removed > 0 {
        tracing::info!(
            target: "nemo::config",
            removed = swept.removed,
            bytes = swept.bytes,
            "restes d'un arrêt brutal retirés des dossiers de l'utilisateur"
        );
    }
    super::shutdown::install(cli.json, cli.no_interactive);
    super::notifications::install(
        !cli.json
            && !cli.no_interactive
            && std::io::stdin().is_terminal()
            && std::io::stderr().is_terminal(),
    );
    if !matches!(&cli.command, Command::Upgrade) {
        super::update::notify_if_available(cli.json)?;
    }
    // Premier lancement : l'accueil est proposé avant la commande ; s'il est suivi,
    // Nemo propose ensuite de relancer la commande d'origine, telle quelle. La
    // proposition ne fait jamais échouer la commande.
    let original_args = super::child::current_nemo_args();
    if let super::onboarding::OfferOutcome::Exit(code) =
        super::onboarding::offer_onboarding(&super::onboarding::OfferContext {
            command: &command_name,
            json: cli.json,
            no_interactive: cli.no_interactive,
            yes: cli.yes,
            vault_path: vault_path.as_deref(),
            postpone_hours: super::onboarding::configured_postpone_hours,
            original_args: &original_args,
            run_command: &super::onboarding::run_original_command,
        })
    {
        return Ok(code);
    }

    // Snapshot only the options used by domain dispatchers before moving `cli.command`.
    let dispatch_options =
        DispatchOptions { json: cli.json, no_interactive: cli.no_interactive, yes: cli.yes };

    match cli.command {
        Command::Setup(args) => {
            run_setup(args, cli.no_interactive, cli.json, vault_path)?;
        }
        Command::Guide(args) => {
            super::onboarding::run_guide(args, cli.json, cli.no_interactive)?;
        }
        Command::Onboarding(args) => {
            // Terminé ou en pause (Échap) : le code de sortie est 0 dans les deux cas.
            // Ctrl+C sort en erreur, avec la note qui dit comment reprendre.
            if let Err(error) = super::onboarding::run_onboarding(
                args,
                cli.json,
                cli.no_interactive,
                vault_path.as_deref(),
            ) {
                // La note n'a de sens que si une étape était en cours.
                if super::onboarding::interrupted_in_step(&error) {
                    emit_presentation(false, &super::onboarding::resume_note())?;
                }
                return Err(error);
            }
        }
        Command::Upgrade => return super::update::upgrade(cli.json),
        Command::Discover(args) => {
            let discovery = discover_cli_tree(args.command.as_deref());
            let model = discovery_presentation_model(&discovery);
            emit_presentation(cli.json, &model)?;
        }
        Command::Open { target } => {
            let (path, resource_id) = resolve_open_target(&target, vault_path.as_deref())?;
            let opened_path = open_in_system_app(&path)?;
            emit_outcome(
                cli.json,
                "Ouverture",
                nemo_core::PresentationBadge::success("OUVERT"),
                vec![format!(
                    "{} est ouvert avec l'application du système.",
                    opened_path.readable()
                )],
                &serde_json::json!({
                    "status": "opened",
                    "resource": resource_id,
                    "path": opened_path.readable(),
                }),
            )?;
        }
        Command::Restore(args) => {
            // `nemo backup list` n'affiche que des références : une référence (UUID ou
            // préfixe) est résolue dans le catalogue du vault, sans ouvrir sa base.
            let mut backup_path = args.backup_path.clone();
            if let (Some(reference), Some(root)) = (backup_reference(&backup_path), &vault_path) {
                backup_path = NemoApp::resolve_backup_path_at(root, reference)
                    .map_err(|error| open_vault_error(root, error))?;
            }
            if !backup_path.exists() {
                bail!(
                    "`{}` n'est ni un dossier de sauvegarde ni une référence connue ; `nemo backup list` montre les sauvegardes du vault",
                    args.backup_path.readable()
                );
            }
            let restore_input = RestoreBackupInput {
                backup_path,
                destination: args.destination.clone(),
                dry_run: args.dry_run,
            };
            let report = run_with_cli_operation_events("backup.restore", cli.json, |_progress| {
                NemoApp::restore_backup_use_case(&restore_input).map(|result| result.data)
            })?;
            emit_restore_report(cli.json, &report)?;
        }
        Command::History(args) => {
            let vault_path = vault_path.context(
                "impossible de déterminer le répertoire utilisateur ; passe --vault PATH",
            )?;
            let app = open_vault(&vault_path)?;
            if let Some(command) = args.command {
                return history::run(
                    app.vault().root(),
                    command,
                    cli.json,
                    cli.no_interactive,
                    cli.yes,
                );
            }
            if args.git_args.is_empty() {
                bail!(
                    "utilise `nemo history status|log|diff|checkpoint|sync|restore` ou `nemo history -- <arguments Git>`"
                );
            }
            if cli.json {
                bail!(
                    "--json n'est pas compatible avec `nemo history --` : la sortie de Git est relayée sans modification"
                );
            }
            return run_git_history(app.vault().root(), &args.git_args);
        }
        Command::Init(args) => {
            let path = vault_path.clone().context(
                "impossible de déterminer le répertoire utilisateur ; passe --vault PATH",
            )?;
            let app = NemoApp::initialize(&path, args.timezone.as_deref()).map_err(|error| {
                let adopt = error.is_vault_already_initialized().then(|| {
                    let absolute = readable_canonical_path(&path)
                        .unwrap_or_else(|_| path.clone())
                        .readable()
                        .to_string();
                    format!(
                        " ; pour l'utiliser, exécute `{}` ou `{}`",
                        crate::cli::hints::setup_vault(&absolute),
                        crate::cli::hints::config_defaults_set_vault_path(&absolute)
                    )
                });
                anyhow::Error::new(error).context(format!(
                    "initialisation de {}{}",
                    path.readable(),
                    adopt.unwrap_or_default()
                ))
            })?;
            let absolute_path = readable_canonical_path(&path)
                .with_context(|| format!("résolution du chemin du vault {}", path.readable()))?;
            let defaults_path = defaults_config_path()?;
            let mut defaults = load_defaults(&defaults_path)?;
            defaults.set("vault.path", &absolute_path.to_string_lossy())?;
            save_defaults(&defaults_path, &defaults)?;
            let vault = app.vault().display_root().readable();
            let database = app.vault().readable_path(&app.vault().database_path()).readable();
            emit_outcome(
                cli.json,
                "Vault initialisé",
                nemo_core::PresentationBadge::success("INITIALISÉ"),
                vec![
                    format!("Vault : {vault}"),
                    format!("Base de données : {database}"),
                    format!("Fuseau horaire : {}", app.config().timezone),
                ],
                &serde_json::json!({
                    "status": "initialized",
                    "vault": vault,
                    "timezone": app.config().timezone,
                    "database": database,
                }),
            )?;
        }
        Command::Doctor(args) => {
            doctor::run(args, cli.json, vault_path.as_deref(), vault_resolution_error.as_ref())?;
        }
        Command::Storage(_) => unreachable!(),
        Command::Deps(args) => {
            return super::dependency_commands::run(
                args.command,
                cli.json,
                cli.no_interactive,
                cli.yes,
            );
        }
        Command::Questions { command: QuestionsCommand::New(args) } if args.example => {
            if args.input.is_some() || args.course.is_some() {
                bail!("--example ne s'utilise pas avec --input ou --course");
            }
            emit_question_examples(cli.json)?;
        }
        Command::Questions { command: QuestionsCommand::Revise(args) } if args.example => {
            if args.input.is_some() || args.reference.is_some() || args.course.is_some() {
                bail!("--example ne s'utilise pas avec une référence, --input ou --course");
            }
            emit_question_examples(cli.json)?;
        }
        // Le profil ASR d'un cours vit dans le vault : routé avec les commandes du vault.
        Command::Config { command: ConfigCommand::Asr { command } }
            if !matches!(command, AsrConfigCommand::CourseProfile { .. }) =>
        {
            run_asr_config(command, cli.json)?;
        }
        Command::Config { command: ConfigCommand::Audio { command } } => {
            run_audio_config(command, cli.json)?;
        }
        Command::Config {
            command: ConfigCommand::Pdf { command: PdfConfigCommand::Theme { command } },
        } => {
            run_pdf_theme_command(command, cli.json)?;
        }
        Command::Config { command: ConfigCommand::Providers { command } } => {
            run_provider_config(command, cli.json, cli.no_interactive, cli.yes)?;
        }
        Command::Config { command: ConfigCommand::Defaults { command } } => {
            run_defaults_config(command, cli.json)?;
        }
        // Routée par `moved::of` avant ce `match` ; gardée ici par exhaustivité.
        Command::Pdf(moved) => return Err(super::moved::pdf(&moved.args)),
        // Usage et cooldowns sont communs à tous les vaults : aucun vault requis.
        Command::Ai { command: command @ (AiCommand::Usage(_) | AiCommand::Cooldowns { .. }) } => {
            ai::run_global(command, cli.json, vault_path.as_deref())?;
        }
        // Le catalogue de sauvegardes ne dépend pas de la base : il reste consultable quand
        // elle manque ou est abîmée, c'est lui qui désigne la sauvegarde à restaurer.
        Command::Backup(args)
            if matches!(
                args.command,
                Some(
                    BackupCommand::List
                        | BackupCommand::Verify { .. }
                        | BackupCommand::Prune { .. }
                        | BackupCommand::Remove { .. }
                )
            ) =>
        {
            let root = vault_path.context(
                "impossible de déterminer le répertoire utilisateur ; passe --vault PATH",
            )?;
            operations::run_backup_catalog(&root, &dispatch_options, args)?;
        }
        command => {
            let vault_path = vault_path.context(
                "impossible de déterminer le répertoire utilisateur ; passe --vault PATH",
            )?;
            let app = open_vault(&vault_path)?;
            match command {
                Command::Config { command: ConfigCommand::Show } => emit(cli.json, app.config())?,
                command => dispatch_vault_command(app, &dispatch_options, command)?,
            }
        }
    }
    Ok(ExitCode::SUCCESS)
}

#[derive(Debug, Clone, Copy)]
struct DispatchOptions {
    json: bool,
    no_interactive: bool,
    yes: bool,
}

fn dispatch_vault_command(app: NemoApp, cli: &DispatchOptions, command: Command) -> Result<()> {
    type Dispatcher = fn(&NemoApp, &DispatchOptions, Command) -> Result<Option<Command>>;
    const DISPATCHERS: [Dispatcher; 13] = [
        academic::dispatch,
        resources::dispatch,
        ai::dispatch,
        audio::dispatch,
        pdf::dispatch,
        compaction::dispatch,
        digest::dispatch,
        topics::dispatch,
        questions::dispatch,
        transcript::dispatch,
        exchange::dispatch,
        operations::dispatch,
        quiz::dispatch_stats_and_iterations,
    ];
    // Le contexte suit la dernière commande terminée avec succès sur un objet
    // désigné explicitement ; la cible est lue avant que la commande soit consommée.
    let context_targets = context_target::explicit_context_targets(&command)
        .iter()
        .map(|target| app.pin_context_target(target))
        .collect::<Vec<_>>();
    let manages_context = matches!(command, Command::Year { .. } | Command::Context { .. });
    // Les commandes qui normalisent des transcriptions (préparation du Digest,
    // compaction, suggestion de topics) retirent les hésitations réglées par
    // l'utilisateur ; les autres n'ont pas besoin de lire les defaults.
    if matches!(command, Command::Compact { .. } | Command::Digest { .. } | Command::Topics { .. })
    {
        let defaults = load_defaults(&defaults_config_path()?)?;
        app.set_spoken_hesitations(&resolve_spoken_hesitations(&defaults)?);
    }
    let context_before = app.current_context().ok();
    install_context_breadcrumb(&app, cli);
    let mut command = command;
    for dispatch in DISPATCHERS {
        match dispatch(&app, cli, command)? {
            Some(unrouted) => command = unrouted,
            None => {
                finish_context(&app, cli, &context_targets, context_before, manages_context);
                return Ok(());
            }
        }
    }
    // `quiz` (dont `quiz web`, qui remet l'application au serveur) ne désigne
    // pas d'objet de contexte : il passe en dernier.
    if quiz::dispatch(app, cli, command)?.is_some() {
        bail!("commande interne non routée");
    }
    Ok(())
}

/// Annonce, au début de toute commande qui s'appuie sur le contexte, où l'on
/// se situe : « Contexte : 2026-2027 › anglais › Séance du … ». L'annonce part
/// des résolveurs de l'application : aucune commande n'a à l'émettre elle-même.
fn install_context_breadcrumb(app: &NemoApp, cli: &DispatchOptions) {
    if cli.json {
        return;
    }
    app.set_context_observer(|notice| {
        let message = match notice.deduced {
            Some(reason) => format!("{} (déduit : {reason})", notice.path),
            None => notice.path.clone(),
        };
        let _shown = output::emit_notice_to_stderr(
            false,
            output::PresentationEventClass::Notification,
            &message,
            "Contexte",
            nemo_core::BadgeTone::Muted,
        );
    });
}

/// Fin d'une commande réussie : sélectionne sa cible explicite, sinon la cible
/// déduite au-delà du contexte, puis signale le nouveau contexte s'il a changé.
/// Un échec ne transforme pas l'opération en échec : il est seulement signalé.
fn finish_context(
    app: &NemoApp,
    cli: &DispatchOptions,
    targets: &[nemo_app::ContextTarget],
    before: Option<nemo_core::CurrentContext>,
    manages_context: bool,
) {
    let implicit = app.take_implicit_context_selection();
    let applied = match (targets, implicit) {
        ([], Some(selected)) => app.apply_context_selection(selected),
        ([], None) => Ok(()),
        (targets, _) => app.select_common_context_target(targets).map(drop),
    };
    if let Err(error) = applied {
        tracing::warn!(%error, ?targets, "contexte non mis à jour après la commande");
        if !cli.json {
            crate::nemo_eprintln!("Contexte non mis à jour : {error}");
        }
        return;
    }
    // `year` et `context` affichent eux-mêmes le contexte qu'ils posent.
    if cli.json || manages_context {
        return;
    }
    let Ok(after) = app.current_context() else {
        return;
    };
    if before == Some(after) {
        return;
    }
    if let Ok(path) = app.context_path(&after) {
        let _shown = output::emit_notice_to_stderr(
            false,
            output::PresentationEventClass::Notification,
            &path,
            "Contexte mis à jour",
            nemo_core::BadgeTone::Muted,
        );
    }
}

/// Migration lancée au démarrage : reçoit le dossier de configuration et rend
/// les notes à afficher.
type RetiredSettingsMigration = fn(&Path) -> Result<Vec<String>>;

/// Reprend une fois, avant toute commande, les réglages retirés : anciens profils
/// par fonctionnalité devenus défauts par capacité, ancien profil audio devenu
/// `audio.profile`. Un échec n'empêche pas la commande de s'exécuter ; un
/// `defaults.toml` illisible est signalé une seule fois, par la commande qui en a
/// besoin ou par `doctor`.
fn run_retired_settings_migrations() {
    let directory = match nemo_config::user_config_directory() {
        Ok(directory) => directory,
        Err(error) => {
            crate::nemo_eprintln!(
                "Avertissement : reprise des réglages retirés impossible ({}).",
                super::typed_error_text(&error)
            );
            return;
        }
    };
    let migrations: [(&str, RetiredSettingsMigration); 2] = [
        ("des profils par défaut", super::configuration::migrate_retired_provider_defaults),
        ("du profil audio", super::configuration::migrate_retired_audio_profile),
    ];
    for (what, migrate) in migrations {
        match migrate(&directory) {
            Ok(notes) => {
                for note in notes {
                    crate::nemo_eprintln!("{note}");
                }
            }
            Err(error) if super::configuration::user_defaults_file_error(&error).is_some() => {}
            Err(error) => {
                crate::nemo_eprintln!(
                    "Avertissement : migration {what} impossible ({}).",
                    super::error_text(&error)
                );
            }
        }
    }
}

/// Commandes qui s'exécutent quand `defaults.toml` est illisible : elles
/// diagnostiquent, réparent ou n'en lisent rien. Les autres échouent avec le
/// message du chargeur, qui dit comment réparer le fichier, plutôt que de
/// retomber sur les valeurs livrées (un autre vault pourrait être ouvert). Le
/// `match` est exhaustif : une nouvelle commande doit choisir.
fn runs_without_preferences(command: &Command) -> bool {
    match command {
        Command::Doctor(_)
        | Command::Storage(_)
        | Command::Upgrade
        | Command::Guide(_)
        | Command::Discover(_) => true,
        Command::Config { command: ConfigCommand::Defaults { command } } => {
            matches!(command, DefaultsCommand::List | DefaultsCommand::Reset { .. })
        }
        Command::Onboarding(_)
        | Command::Setup(_)
        | Command::Init(_)
        | Command::Deps(_)
        | Command::Clean(_)
        | Command::Config { .. }
        | Command::Year { .. }
        | Command::Course { .. }
        | Command::Session { .. }
        | Command::Context { .. }
        | Command::Today
        | Command::Ingest { .. }
        | Command::Doc { .. }
        | Command::Audio { .. }
        | Command::Transcribe(_)
        | Command::Transcript { .. }
        | Command::Extract(_)
        | Command::Compact { .. }
        | Command::Digest { .. }
        | Command::Review(_)
        | Command::Runs { .. }
        | Command::Topics { .. }
        | Command::Questions { .. }
        | Command::Iter { .. }
        | Command::Quiz(_)
        | Command::Stats(_)
        | Command::Ai { .. }
        | Command::Search(_)
        | Command::Index { .. }
        | Command::Open { .. }
        | Command::Build { .. }
        | Command::Pdf(_)
        | Command::Jobs { .. }
        | Command::Backup(_)
        | Command::Restore(_)
        | Command::Export(_)
        | Command::Import(_)
        | Command::History(_) => false,
    }
}

fn emit_storage_report(json: bool, report: &nemo_app::StorageReport) -> Result<()> {
    let mut model = PresentationModel::with_title("Occupation de Nemo");
    model = model.with_data(serde_json::to_value(report)?);
    model.add_paragraph(format!(
        "Taille apparente : {} ; taille allouée : {} ; {}. {}.",
        nemo_app::human_bytes(report.total.apparent_bytes),
        report
            .total
            .allocated_bytes
            .map_or_else(|| "indisponible".to_owned(), nemo_app::human_bytes),
        super::handlers::count_noun(report.total.files, "fichier", "fichiers"),
        if report.cached { "Mesures reprises du cache récent" } else { "Mesures recalculées" },
    ));
    let mut table = PresentationTable::new([
        "Catégorie",
        "État",
        "Taille apparente",
        "Alloué",
        "Espace libre",
        "Chemin",
    ]);
    for location in &report.locations {
        let usage = location.usage.unwrap_or_default();
        table.add_row([
            storage_kind_label(&location.kind).to_owned(),
            storage_status_label(&location.status).to_owned(),
            if location.usage.is_some() {
                nemo_app::human_bytes(usage.apparent_bytes)
            } else {
                "—".to_owned()
            },
            usage.allocated_bytes.map_or_else(|| "—".to_owned(), nemo_app::human_bytes),
            location.free_bytes.map_or_else(|| "—".to_owned(), nemo_app::human_bytes),
            location.path.clone(),
        ]);
    }
    for vault in &report.vaults {
        table.add_row([
            "vault Nemo".to_owned(),
            "présent".to_owned(),
            nemo_app::human_bytes(vault.usage.apparent_bytes),
            vault.usage.allocated_bytes.map_or_else(|| "—".to_owned(), nemo_app::human_bytes),
            vault.free_bytes.map_or_else(|| "—".to_owned(), nemo_app::human_bytes),
            vault.path.clone(),
        ]);
    }
    model.add_table(table);
    for vault in &report.vaults {
        model.add_heading(format!("Vault {}", vault.path));
        let mut categories = PresentationTable::new([
            "Catégorie",
            "Taille apparente",
            "Alloué",
            "Pourquoi conservé",
            "Pour libérer l’espace",
        ]);
        for category in &vault.categories {
            categories.add_row([
                storage_kind_label(&category.kind).to_owned(),
                nemo_app::human_bytes(category.usage.apparent_bytes),
                category
                    .usage
                    .allocated_bytes
                    .map_or_else(|| "—".to_owned(), nemo_app::human_bytes),
                category.retained_because.clone(),
                category.release_command.clone().unwrap_or_else(|| "à examiner".to_owned()),
            ]);
        }
        model.add_table(categories);
    }
    if report.search_inaccessible_entries > 0 || report.search_skipped_symlinks > 0 {
        model.add_paragraph(format!(
            "Recherche : {}, {} ignorés.",
            super::handlers::count_noun(
                report.search_inaccessible_entries,
                "entrée inaccessible",
                "entrées inaccessibles",
            ),
            super::handlers::count_noun(
                report.search_skipped_symlinks,
                "lien symbolique ignoré",
                "liens symboliques ignorés",
            ),
        ));
    }
    for warning in &report.warnings {
        model.add_paragraph(format!("Avertissement : {warning}"));
    }
    super::output::emit_model(json, &model)
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
struct StorageReportCache {
    version: u32,
    created_at: chrono::DateTime<chrono::Utc>,
    roots: Vec<String>,
    report: nemo_app::StorageReport,
}

fn load_or_refresh_storage_report(
    input: &nemo_app::StorageInput,
    explicit_roots: &[std::path::PathBuf],
    refresh: bool,
) -> nemo_app::StorageReport {
    let cache_path =
        nemo_config::user_cache_directory().ok().map(|path| path.join("storage-report-v1.json"));
    load_storage_report(input, explicit_roots, cache_path.as_deref(), refresh)
}

fn load_storage_report(
    input: &nemo_app::StorageInput,
    explicit_roots: &[std::path::PathBuf],
    cache_path: Option<&std::path::Path>,
    refresh: bool,
) -> nemo_app::StorageReport {
    const CACHE_VERSION: u32 = 1;
    const CACHE_MAX_AGE: chrono::Duration = chrono::Duration::minutes(10);
    const CACHE_MAX_BYTES: u64 = 32 * 1024 * 1024;

    let mut roots = vec![input.executable_directory.clone()];
    let home = nemo_config::user_home_directory().ok();
    if let Some(home) = &home {
        roots.extend([home.join(".cache/huggingface"), home.join(".ollama/models")]);
    }
    for directory in [
        nemo_config::user_config_directory(),
        nemo_config::user_data_directory(),
        nemo_config::user_cache_directory(),
        nemo_config::user_resources_directory(),
    ]
    .into_iter()
    .flatten()
    {
        roots.push(directory);
    }
    if let Some(home) = home {
        roots.push(home);
    }
    roots.extend(explicit_roots.iter().cloned());
    let mut roots: Vec<_> = roots
        .into_iter()
        .map(|path| {
            if std::fs::symlink_metadata(&path)
                .is_ok_and(|metadata| metadata.file_type().is_symlink())
            {
                path
            } else {
                std::fs::canonicalize(&path).unwrap_or(path)
            }
        })
        .collect();
    roots.sort();
    roots.dedup();
    let root_key: Vec<_> = roots.iter().map(|path| path.readable().to_string()).collect();

    if !refresh
        && let Some(path) = cache_path
        && let Ok(Some(bytes)) = nemo_fs::read_bounded(path, CACHE_MAX_BYTES)
        && let Ok(mut cache) = serde_json::from_slice::<StorageReportCache>(&bytes)
        && cache.version == CACHE_VERSION
        && cache.roots == root_key
        && cache.created_at <= chrono::Utc::now()
        && chrono::Utc::now() - cache.created_at <= CACHE_MAX_AGE
    {
        cache.report.cached = true;
        if input.redact_paths {
            redact_storage_report(&mut cache.report);
        }
        return cache.report;
    }

    let mut unredacted_input = input.clone();
    unredacted_input.redact_paths = false;
    let mut report = nemo_app::inspect_storage(&unredacted_input);
    if let Some(path) = cache_path
        && let Some(parent) = path.parent()
        && nemo_fs::create_dir_all_private(parent).is_ok()
        && let Ok(bytes) = serde_json::to_vec(&StorageReportCache {
            version: CACHE_VERSION,
            created_at: chrono::Utc::now(),
            roots: root_key,
            report: report.clone(),
        })
        && u64::try_from(bytes.len()).is_ok_and(|size| size <= CACHE_MAX_BYTES)
    {
        let _ = nemo_fs::write_atomic(path, &bytes, nemo_fs::Mode::Private);
    }
    if input.redact_paths {
        redact_storage_report(&mut report);
    }
    report
}

fn redact_storage_report(report: &mut nemo_app::StorageReport) {
    for location in &mut report.locations {
        location.path = "<chemin masqué>".to_owned();
    }
    for vault in &mut report.vaults {
        vault.path = "<chemin masqué>".to_owned();
    }
    if !report.warnings.is_empty() {
        report.warnings = vec!["une ou plusieurs localisations Nemo sont indisponibles".to_owned()];
    }
}

fn storage_kind_label(kind: &str) -> &str {
    match kind {
        "database" => "base",
        "ai-runs" => "runs IA",
        "originals" => "originaux",
        "extracted" => "extraits",
        "derived" => "dérivés",
        "work" => "travail en cours",
        "backups" => "sauvegardes",
        "logs" => "journaux",
        "other" => "autres fichiers",
        "configuration" => "configuration Nemo",
        "data" => "données Nemo",
        "cache" => "cache Nemo",
        "resources" => "ressources gérées",
        "huggingface-cache" => "cache Hugging Face",
        "ollama-models" => "modèles Ollama",
        other => other,
    }
}

fn storage_status_label(status: &str) -> &str {
    match status {
        "present" => "présent",
        "missing" => "absent",
        "symlink" => "lien symbolique ignoré",
        "inaccessible" => "inaccessible",
        other => other,
    }
}

/// Ouvre le vault d'une commande. La commande `nemo init` n'est proposée que si le
/// vault n'existe pas encore ; sinon le message dit la vraie cause (base illisible,
/// absente, trop récente, droits), avec la commande qui la résout.
pub(crate) fn open_vault(vault_path: &Path) -> Result<NemoApp> {
    NemoApp::open(vault_path).map_err(|error| open_vault_error(vault_path, error))
}

/// Une référence de sauvegarde (UUID ou préfixe hexadécimal d'au moins 8 caractères),
/// et non un chemin : elle ne contient aucun séparateur et ne désigne aucun fichier.
fn backup_reference(argument: &Path) -> Option<&str> {
    let text = argument.to_str()?;
    let looks_like_reference = (8..=36).contains(&text.len())
        && text.bytes().all(|byte| byte.is_ascii_hexdigit() || byte == b'-');
    (looks_like_reference && !argument.exists()).then_some(text)
}

fn open_vault_error(vault_path: &Path, error: nemo_app::AppError) -> anyhow::Error {
    // Une sauvegarde illisible n'est pas un vault qui ne s'ouvre pas : son message
    // se suffit.
    if matches!(error, nemo_app::AppError::Backup(_)) {
        return anyhow::Error::new(error);
    }
    {
        let shown = vault_path.readable();
        let uninitialized = matches!(
            std::fs::symlink_metadata(vault_path.join("nemo-vault.toml")),
            Err(source) if source.kind() == std::io::ErrorKind::NotFound
        );
        let context = if uninitialized {
            format!(
                "ouverture du vault {shown} ; exécute `{}`",
                crate::cli::hints::init(&shown, None)
            )
        } else {
            format!("ouverture du vault {shown}")
        };
        anyhow::Error::new(error).context(context)
    }
}

#[cfg(test)]
mod storage_report_cache_tests {
    use super::load_storage_report;
    use nemo_app::StorageInput;
    use std::fs;
    use tempfile::tempdir;

    #[test]
    fn reuses_recent_measurements_until_refresh_and_redacts_cached_paths()
    -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempdir()?;
        let home = directory.path().join("home");
        fs::create_dir(&home)?;
        let search_root = directory.path().join("search");
        let vault = search_root.join("vault");
        fs::create_dir_all(vault.join(".nemo"))?;
        fs::write(vault.join("nemo-vault.toml"), b"signature")?;
        let cache_path = directory.path().join("cache/storage-report.json");
        let input = StorageInput {
            executable_directory: directory.path().join("bin"),
            home_directory: Some(home),
            search_roots: vec![search_root.clone()],
            redact_paths: false,
        };

        let first = load_storage_report(&input, &input.search_roots, Some(&cache_path), true);
        assert!(!first.cached);
        assert_eq!(first.vaults.len(), 1);
        fs::write(vault.join("new.txt"), b"new")?;

        let cached = load_storage_report(&input, &input.search_roots, Some(&cache_path), false);
        assert!(cached.cached);
        assert_eq!(cached.vaults[0].usage.files, 1);

        let mut redacted_input = input.clone();
        redacted_input.redact_paths = true;
        let redacted =
            load_storage_report(&redacted_input, &input.search_roots, Some(&cache_path), false);
        assert!(redacted.cached);
        assert_eq!(redacted.vaults[0].path, "<chemin masqué>");

        let refreshed = load_storage_report(&input, &input.search_roots, Some(&cache_path), true);
        assert!(!refreshed.cached);
        assert_eq!(refreshed.vaults[0].usage.files, 2);
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn does_not_reuse_a_symlink_root_cache_for_its_target() -> Result<(), Box<dyn std::error::Error>>
    {
        use std::os::unix::fs::symlink;

        let directory = tempdir()?;
        let home = directory.path().join("home");
        fs::create_dir(&home)?;
        let actual = directory.path().join("actual");
        let vault = actual.join("vault");
        fs::create_dir_all(vault.join(".nemo"))?;
        fs::write(vault.join("nemo-vault.toml"), b"signature")?;
        let link = directory.path().join("link");
        symlink(&actual, &link)?;
        let cache_path = directory.path().join("cache/storage-report.json");
        let symlink_input = StorageInput {
            executable_directory: directory.path().join("bin"),
            home_directory: Some(home),
            search_roots: vec![link.clone()],
            redact_paths: false,
        };
        let symlink_report = load_storage_report(
            &symlink_input,
            &symlink_input.search_roots,
            Some(&cache_path),
            true,
        );
        assert!(symlink_report.vaults.is_empty());

        let target_input = StorageInput { search_roots: vec![actual], ..symlink_input };
        let target_report = load_storage_report(
            &target_input,
            &target_input.search_roots,
            Some(&cache_path),
            false,
        );
        assert!(!target_report.cached);
        assert_eq!(target_report.vaults.len(), 1);
        Ok(())
    }

    #[test]
    fn refuses_an_oversized_cache_and_rebuilds_it() -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempdir()?;
        let home = directory.path().join("home");
        fs::create_dir(&home)?;
        let cache_path = directory.path().join("cache/storage-report.json");
        fs::create_dir_all(cache_path.parent().ok_or("dossier cache absent")?)?;
        fs::write(&cache_path, vec![b'x'; 32 * 1024 * 1024 + 1])?;
        let input = StorageInput {
            executable_directory: directory.path().to_path_buf(),
            home_directory: Some(home),
            search_roots: Vec::new(),
            redact_paths: false,
        };

        let report = load_storage_report(&input, &[], Some(&cache_path), false);
        assert!(!report.cached);
        let rebuilt = fs::metadata(cache_path)?.len();
        assert!(rebuilt < 1024 * 1024, "cache rebuilt unexpectedly large: {rebuilt} bytes");
        Ok(())
    }
}
