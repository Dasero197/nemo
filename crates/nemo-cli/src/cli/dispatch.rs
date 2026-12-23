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
            if matches!(args.command, Some(BackupCommand::List | BackupCommand::Verify { .. })) =>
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
        Command::Doctor(_) | Command::Upgrade | Command::Guide(_) | Command::Discover(_) => true,
        Command::Config { command: ConfigCommand::Defaults { command } } => {
            matches!(command, DefaultsCommand::List | DefaultsCommand::Reset { .. })
        }
        Command::Onboarding(_)
        | Command::Setup(_)
        | Command::Init(_)
        | Command::Deps(_)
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
