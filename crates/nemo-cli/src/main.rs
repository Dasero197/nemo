use std::{
    fmt::Write as FmtWrite,
    fs::{self, OpenOptions},
    io::{self, IsTerminal, Write},
    path::{Path, PathBuf},
    process::ExitCode,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use anyhow::{bail, Context, Result};
use chrono::NaiveDate;
use clap::{Args, Parser, Subcommand};
use nemo_app::{JobState, NemoApp, TranscriptionOutcome, short_ref_from_str};
use nemo_core::{ExecutionProgress, SelectedReference, TranscriptionOptions};
use serde::Serialize;
use tracing_subscriber::EnvFilter;

#[derive(Debug, Parser)]
#[command(name = "nemo", version, about = "Assistant académique local-first", long_about = None)]
struct Cli {
    /// Chemin du vault Nemo (défaut : répertoire de données utilisateur).
    #[arg(long, global = true, env = "NEMO_VAULT")]
    vault: Option<PathBuf>,
    /// Produit une sortie JSON destinée aux scripts.
    #[arg(long, global = true)]
    json: bool,
    /// Réduit les messages non essentiels.
    #[arg(long, global = true)]
    quiet: bool,
    /// Interdit les questions interactives ; les paramètres requis doivent être fournis.
    #[arg(long, global = true)]
    no_interactive: bool,
    /// Autorise les opérations explicitement destructrices (aucune dans cet incrément).
    #[arg(long, global = true)]
    yes: bool,
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Initialise un nouveau vault.
    Init(InitArgs),
    /// Diagnostique l'environnement et le vault.
    Doctor(DoctorArgs),
    /// Configuration du vault (lecture seule dans le socle initial).
    Config {
        #[command(subcommand)]
        command: ConfigCommand,
    },
    /// Gestion des années académiques.
    Year {
        #[command(subcommand)]
        command: YearCommand,
    },
    /// Gestion des cours/matières.
    Course {
        #[command(subcommand)]
        command: CourseCommand,
    },
    /// Gestion des séances (occurrences de cours).
    Session {
        #[command(subcommand)]
        command: SessionCommand,
    },
    /// Import de fichiers sources dans la bibliothèque d'un cours.
    Ingest {
        #[command(subcommand)]
        command: IngestCommand,
    },
    /// Gestion des ressources et de leurs associations aux séances.
    Doc {
        #[command(subcommand)]
        command: DocCommand,
    },
    /// Sélectionne le cours ou la séance courante.
    Use { reference: String },
    /// Recherche dans les notes et contenus textuels indexés.
    Find(FindArgs),
    /// Maintenance de l'index de recherche local.
    Index {
        #[command(subcommand)]
        command: IndexCommand,
    },
    /// Inspecte et prépare les ressources audio locales.
    Audio {
        #[command(subcommand)]
        command: AudioCommand,
    },
    /// Transcrit une ressource audio importée avec le moteur Whisper local.
    Transcribe(TranscribeArgs),
    /// Consulte et corrige les transcriptions sans modifier les runs bruts.
    Transcript {
        #[command(subcommand)]
        command: TranscriptCommand,
    },
    /// Consulte et pilote les traitements enregistrés.
    Jobs {
        #[command(subcommand)]
        command: JobsCommand,
    },
    /// Vue locale de la journée.
    Today,
    /// Affiche le contexte courant et son état.
    Status(StatusArgs),
}

#[derive(Debug, Args)]
struct InitArgs {
    /// Fuseau horaire IANA (défaut : Africa/Porto-Novo).
    #[arg(long)]
    timezone: Option<String>,
}

#[derive(Debug, Args)]
struct DoctorArgs {
    /// Ajoute les diagnostics non bloquants des outils spécialisés.
    #[arg(long)]
    full: bool,
}

#[derive(Debug, Args)]
struct StatusArgs {
    /// Filtre les informations sur un cours.
    #[arg(long)]
    course: Option<String>,
}

#[derive(Debug, Args)]
struct FindArgs {
    /// Termes à rechercher (tous les termes doivent correspondre).
    query: String,
    /// Nombre maximal de résultats (1 à 100).
    #[arg(long, default_value_t = 10)]
    limit: usize,
}

#[derive(Debug, Subcommand)]
enum IndexCommand {
    /// Reconstruit l'index FTS5 depuis ses documents canoniques.
    Rebuild,
}

#[derive(Debug, Args)]
struct JobsListArgs {
    /// Filtre les jobs par état.
    #[arg(long)]
    state: Option<JobState>,
    /// Nombre maximal de jobs (1 à 100).
    #[arg(long, default_value_t = 20)]
    limit: usize,
}

#[derive(Debug, Subcommand)]
enum AudioCommand {
    /// Liste les périphériques d'entrée audio locaux.
    Devices,
    /// Inspecte les flux et métadonnées audio d'une ressource importée.
    Inspect { reference: String },
    /// Prépare une dérivation WAV PCM 16 kHz mono pour l'ASR sans modifier l'original.
    Normalize { reference: String },
}

#[derive(Debug, Args)]
struct TranscribeArgs {
    /// Référence de la ressource audio importée.
    reference: String,
    /// Fichier modèle GGML (ou variable NEMO_WHISPER_MODEL).
    #[arg(long, env = "NEMO_WHISPER_MODEL")]
    model: Option<PathBuf>,
    /// Langue parlée : auto, fr, en, pt, etc.
    #[arg(long, default_value = "auto")]
    language: String,
    /// Nombre de threads CPU (1 à 64).
    #[arg(long, default_value_t = 4)]
    threads: usize,
    /// Contexte initial facultatif transmis à Whisper (400 caractères max après composition).
    #[arg(long)]
    prompt: Option<String>,
    /// Fichier UTF-8 contenant un terme du lexique par ligne.
    #[arg(long)]
    lexicon: Option<PathBuf>,
}

#[derive(Debug, Args)]
struct TranscriptEditArgs {
    /// Référence du job parent (visible avec `nemo jobs show`).
    job_reference: String,
    /// Référence courte ou complète du run Whisper à corriger.
    run_reference: String,
    /// Exécutable de l'éditeur ; sinon VISUAL puis EDITOR sont consultés.
    #[arg(long)]
    editor: Option<PathBuf>,
}

#[derive(Debug, Clone, Copy, clap::ValueEnum)]
enum TranscriptFormat {
    /// Texte lisible avec horodatages.
    Text,
    /// Sous-titres SubRip.
    Srt,
    /// Sous-titres WebVTT.
    Vtt,
    /// Objet JSON complet (brouillon courant et métadonnées de provenance).
    Json,
}

impl TranscriptFormat {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Srt => "srt",
            Self::Vtt => "vtt",
            Self::Json => "json",
        }
    }
}

#[derive(Debug, Args)]
struct TranscriptShowArgs {
    /// Référence du job parent (visible avec `nemo jobs show`).
    job_reference: String,
    /// Référence courte ou complète du run Whisper.
    run_reference: String,
    /// Format d'affichage ou d'export.
    #[arg(long, value_enum, default_value = "text")]
    format: TranscriptFormat,
    /// Exporte vers un nouveau fichier ; un fichier existant n'est jamais écrasé.
    #[arg(long)]
    output: Option<PathBuf>,
}

#[derive(Debug, Subcommand)]
enum TranscriptCommand {
    /// Affiche ou exporte la dernière version approuvée (ou le brut si aucune révision n'existe).
    Show(TranscriptShowArgs),
    /// Ouvre les textes des segments dans un éditeur et crée une révision approuvée.
    Edit(TranscriptEditArgs),
}

#[derive(Debug, Subcommand)]
enum JobsCommand {
    /// Liste les jobs récents.
    List(JobsListArgs),
    /// Affiche un job et son historique de tentatives.
    Show { reference: String },
    /// Remet en file un job échoué ou interrompu.
    Retry { reference: String },
    /// Annule un job en attente ou en cours.
    Cancel { reference: String },
}

#[derive(Debug, Subcommand)]
enum ConfigCommand {
    Show,
}

#[derive(Debug, Subcommand)]
enum YearCommand {
    /// Crée une année académique.
    New {
        label: String,
        #[arg(long)]
        start: Option<NaiveDate>,
        #[arg(long)]
        end: Option<NaiveDate>,
        #[arg(long)]
        timezone: Option<String>,
    },
    /// Liste les années académiques.
    List,
    /// Active une année.
    Use { reference: String },
    /// Affiche une année.
    Show { reference: String },
}

#[derive(Debug, Subcommand)]
enum CourseCommand {
    /// Crée un cours dans l'année active ou avec --year.
    New {
        name: String,
        #[arg(long)]
        year: Option<String>,
    },
    /// Liste les cours.
    List {
        #[arg(long)]
        year: Option<String>,
    },
    /// Affiche un cours.
    Show { reference: String },
    /// Renomme un cours sans changer son identifiant.
    Rename { reference: String, name: String },
    /// Archive un cours sans supprimer son historique.
    Archive { reference: String },
}

#[derive(Debug, Subcommand)]
enum SessionCommand {
    /// Crée une séance pour un cours.
    New {
        #[arg(long)]
        course: String,
        #[arg(long)]
        date: Option<NaiveDate>,
        #[arg(long)]
        title: Option<String>,
    },
    /// Liste les séances du cours courant ou de --course.
    List {
        #[arg(long)]
        course: Option<String>,
    },
    /// Affiche une séance.
    Show { reference: String },
    /// Renomme une séance.
    Rename { reference: String, title: String },
    /// Archive une séance.
    Archive { reference: String },
}

#[derive(Debug, Args)]
struct IngestAddArgs {
    /// Fichier source à importer ; l'original n'est jamais modifié.
    path: PathBuf,
    /// Provenance intellectuelle : professor_lecture, professor_material, exercise, personal_note, external_reference, other.
    #[arg(long)]
    source: String,
    /// Cours propriétaire ; facultatif si --session est fourni.
    #[arg(long)]
    course: Option<String>,
    /// Séance cible ; permet de déduire le cours propriétaire.
    #[arg(long, value_name = "SESSION")]
    session: Option<String>,
}

#[derive(Debug, Args)]
struct IngestRecordArgs {
    /// Séance cible obligatoire ; le contexte courant n'est jamais utilisé implicitement.
    #[arg(long, value_name = "SESSION")]
    session: String,
    /// Provenance intellectuelle ; demandée interactivement si elle est absente.
    #[arg(long)]
    source: Option<String>,
    /// Identifiant exact d'un périphérique listé par `nemo audio devices`.
    #[arg(long)]
    device: Option<String>,
}

#[derive(Debug, Args)]
struct IngestRecoverArgs {
    /// Filtre les captures sur une séance.
    #[arg(long, value_name = "SESSION")]
    session: Option<String>,
    /// Importe explicitement une capture par son identifiant exact.
    #[arg(long, value_name = "CAPTURE_ID")]
    import: Option<String>,
}

#[derive(Debug, Subcommand)]
enum IngestCommand {
    /// Importe un fichier et calcule signature, SHA-256 et taille.
    Add(IngestAddArgs),
    /// Enregistre le microphone dans une séance avec contrôles interactifs p/r/s.
    Record(IngestRecordArgs),
    /// Liste les captures récupérables ; l'import nécessite une sélection explicite.
    Recover(IngestRecoverArgs),
}

#[derive(Debug, Args)]
struct DocListArgs {
    /// Limite la liste à un cours.
    #[arg(long)]
    course: Option<String>,
    /// Limite la liste aux ressources d'une séance.
    #[arg(long)]
    session: Option<String>,
}

#[derive(Debug, Subcommand)]
enum DocCommand {
    /// Ajoute un support (alias de ingest add).
    Add(IngestAddArgs),
    /// Liste les ressources.
    List(DocListArgs),
    /// Affiche les métadonnées d'une ressource.
    Show { reference: String },
    /// Lie une ressource à une ou plusieurs séances du même cours.
    Link { resource: String, sessions: Vec<String> },
    /// Retire une association sans supprimer le fichier.
    Unlink { resource: String, session: String },
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("erreur: {error:#}");
            ExitCode::from(2)
        }
    }
}

fn run() -> Result<()> {
    let cli = Cli::parse();
    // Réservés aux commandes interactives/destructrices des prochains incréments.
    let _reserved_cli_flags = (cli.no_interactive, cli.yes);
    let filter = if cli.quiet { "warn" } else { "info" };
    let _subscriber_result = tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(filter)),
        )
        .with_target(false)
        .try_init();

    let vault_path = cli
        .vault
        .clone()
        .or_else(default_vault_path)
        .context("impossible de déterminer le répertoire utilisateur ; passe --vault PATH")?;

    match cli.command {
        Command::Init(args) => {
            let path = vault_path;
            let app = NemoApp::initialize(&path, args.timezone.as_deref())
                .with_context(|| format!("initialisation de {}", path.display()))?;
            emit(
                cli.json,
                &serde_json::json!({
                    "status": "initialized",
                    "vault": app.vault().root().display().to_string(),
                    "timezone": app.config().timezone,
                    "database": app.vault().database_path().display().to_string(),
                }),
            )?;
        }
        Command::Doctor(args) => {
            let app = NemoApp::open(&vault_path).with_context(|| {
                format!(
                    "ouverture du vault {}; exécute `nemo init` si nécessaire",
                    vault_path.display()
                )
            })?;
            let report = app.doctor(args.full);
            if cli.json {
                emit(cli.json, &report)?;
            } else {
                println!(
                    "Nemo {} — doctor {}",
                    report.version,
                    if report.full { "--full" } else { "" }
                );
                for check in &report.checks {
                    let marker = match check.status {
                        nemo_app::CheckStatus::Ok => "OK",
                        nemo_app::CheckStatus::OptionalMissing => "OPTIONNEL",
                        nemo_app::CheckStatus::Warning => "ATTENTION",
                        nemo_app::CheckStatus::Error => "ERREUR",
                    };
                    println!("[{marker}] {}: {}", check.name, check.detail);
                }
            }
            if report.has_errors() {
                anyhow::bail!("doctor a détecté au moins une erreur bloquante");
            }
        }
        command => {
            let app = NemoApp::open(&vault_path).with_context(|| {
                format!(
                    "ouverture du vault {}; exécute `nemo init --vault {}`",
                    vault_path.display(),
                    vault_path.display()
                )
            })?;
            match command {
                Command::Config { command: ConfigCommand::Show } => emit(cli.json, app.config())?,
                Command::Year { command } => match command {
                    YearCommand::New { label, start, end, timezone } => {
                        let year = app.create_year(&label, start, end, timezone.as_deref())?;
                        emit(cli.json, &year)?;
                    }
                    YearCommand::List => emit(cli.json, &app.list_years()?)?,
                    YearCommand::Use { reference } => emit(cli.json, &app.use_year(&reference)?)?,
                    YearCommand::Show { reference } => emit(cli.json, &app.show_year(&reference)?)?,
                },
                Command::Course { command } => match command {
                    CourseCommand::New { name, year } => {
                        emit(cli.json, &app.create_course(&name, year.as_deref())?)?
                    }
                    CourseCommand::List { year } => {
                        emit(cli.json, &app.list_courses(year.as_deref())?)?
                    }
                    CourseCommand::Show { reference } => {
                        emit(cli.json, &app.show_course(&reference)?)?
                    }
                    CourseCommand::Rename { reference, name } => {
                        emit(cli.json, &app.rename_course(&reference, &name)?)?
                    }
                    CourseCommand::Archive { reference } => {
                        emit(cli.json, &app.archive_course(&reference)?)?
                    }
                },
                Command::Session { command } => match command {
                    SessionCommand::New { course, date, title } => {
                        emit(cli.json, &app.create_session(&course, date, title)?)?
                    }
                    SessionCommand::List { course } => {
                        emit(cli.json, &app.list_sessions(course.as_deref())?)?
                    }
                    SessionCommand::Show { reference } => {
                        emit(cli.json, &app.show_session(&reference)?)?
                    }
                    SessionCommand::Rename { reference, title } => {
                        emit(cli.json, &app.rename_session(&reference, &title)?)?
                    }
                    SessionCommand::Archive { reference } => {
                        emit(cli.json, &app.archive_session(&reference)?)?
                    }
                },
                Command::Ingest { command: IngestCommand::Add(args) } => {
                    let result = app.ingest_add(
                        &args.path,
                        &args.source,
                        args.course.as_deref(),
                        args.session.as_deref(),
                    )?;
                    emit(cli.json, &result)?;
                }
                Command::Ingest { command: IngestCommand::Record(args) } => {
                    if cli.json || cli.no_interactive || !io::stdin().is_terminal() || !io::stdout().is_terminal() {
                        anyhow::bail!(
                            "`nemo ingest record` exige un terminal interactif ; --json et --no-interactive sont refusés car aucune durée bornée n'est fournie"
                        );
                    }
                    let source_kind = match args.source.as_deref() {
                        Some(source) => validate_ingest_source(source)?,
                        None => prompt_ingest_source()?,
                    };
                    let session = app.show_session(&args.session)?;
                    let course = app.show_course(&session.course_id.short_ref())?;
                    let devices = app.list_audio_input_devices()?;
                    if devices.is_empty() {
                        anyhow::bail!("aucun périphérique d'entrée audio détecté ; vérifie `nemo audio devices`");
                    }
                    let selected_device = match args.device.as_deref() {
                        Some(device_id) => devices.iter().find(|device| device.id.as_deref() == Some(device_id))
                            .ok_or_else(|| anyhow::anyhow!("périphérique d'entrée `{device_id}` introuvable ; exécute `nemo audio devices`"))?,
                        None => match devices.iter().find(|device| device.is_default) {
                            Some(device) => device,
                            None => {
                                println!("Aucun périphérique par défaut. Choisis une entrée :");
                                for (index, device) in devices.iter().enumerate() {
                                    println!("  {}. {} [{}]", index + 1, device.name, device.id.as_deref().unwrap_or("identifiant indisponible"));
                                }
                                print!("Numéro du périphérique > ");
                                io::stdout().flush()?;
                                let mut selection = String::new();
                                if io::stdin().read_line(&mut selection)? == 0 {
                                    anyhow::bail!("sélection du périphérique annulée");
                                }
                                let index = selection.trim().parse::<usize>()
                                    .ok().and_then(|value| value.checked_sub(1))
                                    .filter(|index| *index < devices.len())
                                    .ok_or_else(|| anyhow::anyhow!("numéro de périphérique invalide"))?;
                                let device = &devices[index];
                                if device.id.is_none() {
                                    anyhow::bail!("le périphérique choisi ne fournit pas d'identifiant stable ; sélectionne-le via un backend qui expose un ID ou indique --device");
                                }
                                device
                            }
                        },
                    };
                    if selected_device.default_config.is_none() {
                        anyhow::bail!("configuration d'entrée indisponible pour `{}` : {}", selected_device.name, selected_device.configuration_error.as_deref().unwrap_or("raison inconnue"));
                    }
                    println!("Préparation de la capture NEMO");
                    println!("  Cours       : {}", course.name);
                    println!("  Séance      : {} ({})", session.title, session.id.short_ref());
                    println!("  Périphérique: {}", selected_device.name);
                    if let Some(config) = &selected_device.default_config {
                        println!("  Audio       : {} Hz · {} canal(aux) · {}", config.sample_rate_hz, config.channels, config.sample_format);
                    } else {
                        println!("  Configuration indisponible : {}", selected_device.configuration_error.as_deref().unwrap_or("raison inconnue"));
                    }
                    println!("  Source      : {source_kind}");
                    println!("Rappel : assure-toi d'avoir l'autorisation nécessaire avant d'enregistrer les participants.");
                    print!("Appuie sur Entrée pour démarrer la capture ; Ctrl+C pour annuler > ");
                    io::stdout().flush()?;
                    let mut confirmation = String::new();
                    if io::stdin().read_line(&mut confirmation)? == 0 {
                        anyhow::bail!("démarrage annulé avant l'ouverture du microphone");
                    }
                    let selected_device_id = args.device.as_deref().or(selected_device.id.as_deref());
                    let (started, mut capture) = app.begin_audio_capture(
                        &args.session,
                        &source_kind,
                        selected_device_id,
                    )?;
                    println!("Capture NEMO prête");
                    println!("  Cours       : {}", started.course_name);
                    println!("  Séance      : {} ({})", started.session_title, started.session_reference);
                    println!("  Source      : {}", started.source_kind);
                    println!("  Périphérique: {}", started.device.name);
                    println!("  Job / run   : {} / {}", started.job_reference, started.run_id);
                    println!("  Manifeste   : {}", started.manifest_path);
                    println!("Contrôles : p + Entrée = pause ; r + Entrée = reprise ; s + Entrée = arrêt.");

                    let mut paused = false;
                    let mut active_elapsed = Duration::ZERO;
                    let mut active_since = Some(Instant::now());
                    loop {
                        let elapsed = active_elapsed
                            + active_since.map(|started| started.elapsed()).unwrap_or_default();
                        let seconds = elapsed.as_secs();
                        print!(
                            "[{} · {:02}:{:02}] Commande (p/r/s) > ",
                            if paused { "pause" } else { "capture" },
                            seconds / 60,
                            seconds % 60,
                        );
                        io::stdout().flush()?;
                        let mut line = String::new();
                        let bytes_read = io::stdin().read_line(&mut line)?;
                        if bytes_read == 0 {
                            println!("Fin de l'entrée standard : arrêt normal de la capture.");
                            break;
                        }
                        match line.trim().to_ascii_lowercase().as_str() {
                            "p" if !paused => {
                                app.pause_audio_capture(&mut capture)?;
                                if let Some(started) = active_since.take() {
                                    active_elapsed += started.elapsed();
                                }
                                paused = true;
                                println!("Capture en pause.");
                            }
                            "p" => println!("La capture est déjà en pause."),
                            "r" if paused => {
                                app.resume_audio_capture(&mut capture)?;
                                active_since = Some(Instant::now());
                                paused = false;
                                println!("Capture reprise.");
                            }
                            "r" => println!("La capture est déjà active."),
                            "s" => break,
                            "" => continue,
                            _ => println!("Commande inconnue. Utilise p, r ou s."),
                        }
                        let frames = app.audio_capture_frames_written(&capture)?;
                        let elapsed = active_elapsed
                            + active_since.map(|started| started.elapsed()).unwrap_or_default();
                        println!("Temps actif : {} s · frames PCM écrites : {frames}", elapsed.as_secs());
                    }
                    let outcome = app.stop_audio_capture(capture)?;
                    println!("Capture importée avec succès.");
                    println!("  Ressource : {}", outcome.ingest.material.id.short_ref());
                    println!("  Durée     : {} ms", outcome.audio.duration_ms);
                    println!("  SHA-256   : {}", outcome.ingest.material.sha256);
                    println!("  Stockage  : {}", outcome.ingest.material.stored_path);
                }
                Command::Ingest { command: IngestCommand::Recover(args) } => {
                    if let Some(capture_id) = args.import.as_deref() {
                        if let Some(session_reference) = args.session.as_deref() {
                            let scoped = app.list_audio_capture_recoveries(Some(session_reference))?;
                            if !scoped.candidates.iter().any(|candidate| candidate.capture_id == capture_id) {
                                anyhow::bail!("la capture `{capture_id}` n'appartient pas à la séance `{session_reference}` ou n'est pas récupérable");
                            }
                        }
                        let outcome = app.recover_audio_capture(capture_id)?;
                        if cli.json {
                            emit(true, &outcome)?;
                        } else {
                            print_recovery_outcome(&outcome);
                        }
                    } else {
                        let report = app.list_audio_capture_recoveries(args.session.as_deref())?;
                        if cli.json {
                            emit(true, &report)?;
                        } else {
                            print_recovery_report(&report);
                            if !cli.no_interactive && io::stdin().is_terminal() && io::stdout().is_terminal() && report.candidates.iter().any(|candidate| candidate.recoverable) {
                                println!("Pour importer une capture, saisis son identifiant exact ; Entrée seule conserve les artefacts.");
                                print!("Identifiant de capture > ");
                                io::stdout().flush()?;
                                let mut selected = String::new();
                                io::stdin().read_line(&mut selected)?;
                                let selected = selected.trim();
                                if !selected.is_empty() {
                                    if let Some(session_reference) = args.session.as_deref() {
                                        let scoped = app.list_audio_capture_recoveries(Some(session_reference))?;
                                        if !scoped.candidates.iter().any(|candidate| candidate.capture_id == selected && candidate.recoverable) {
                                            anyhow::bail!("la capture `{selected}` n'est pas récupérable dans la séance `{session_reference}`");
                                        }
                                    }
                                    let outcome = app.recover_audio_capture(selected)?;
                                    print_recovery_outcome(&outcome);
                                }
                            }
                        }
                    }
                }
                Command::Doc { command } => match command {
                    DocCommand::Add(args) => {
                        let result = app.ingest_add(
                            &args.path,
                            &args.source,
                            args.course.as_deref(),
                            args.session.as_deref(),
                        )?;
                        emit(cli.json, &result)?;
                    }
                    DocCommand::List(args) => {
                        emit(
                            cli.json,
                            &app.list_materials(args.course.as_deref(), args.session.as_deref())?,
                        )?;
                    }
                    DocCommand::Show { reference } => {
                        emit(cli.json, &app.show_material(&reference)?)?
                    }
                    DocCommand::Link { resource, sessions } => {
                        if sessions.is_empty() {
                            anyhow::bail!(
                                "indique au moins une séance : nemo doc link <ressource> <séance>..."
                            );
                        }
                        let linked = app.link_material(&resource, &sessions)?;
                        emit(
                            cli.json,
                            &serde_json::json!({"new_links": linked, "requested_sessions": sessions.len()}),
                        )?;
                    }
                    DocCommand::Unlink { resource, session } => {
                        app.unlink_material(&resource, &session)?;
                        emit(
                            cli.json,
                            &serde_json::json!({"status":"unlinked", "resource":resource, "session":session}),
                        )?;
                    }
                },
                Command::Use { reference } => {
                    let selected = app.use_reference(&reference)?;
                    let result = match selected {
                        SelectedReference::Course(id) => {
                            serde_json::json!({"type":"course", "id":id})
                        }
                        SelectedReference::Session(id) => {
                            serde_json::json!({"type":"session", "id":id})
                        }
                    };
                    emit(cli.json, &result)?;
                }
                Command::Find(args) => emit(cli.json, &app.find(&args.query, args.limit)?)?,
                Command::Index { command: IndexCommand::Rebuild } => {
                    let indexed = app.rebuild_search_index()?;
                    emit(cli.json, &serde_json::json!({"status":"rebuilt", "documents":indexed}))?;
                }
                Command::Audio { command } => match command {
                    AudioCommand::Devices => {
                        let devices = app.list_audio_input_devices()?;
                        if cli.json {
                            emit(true, &devices)?;
                        } else if devices.is_empty() {
                            println!("Aucun périphérique d'entrée audio détecté.");
                        } else {
                            for (index, device) in devices.iter().enumerate() {
                                let default_marker = if device.is_default {
                                    " [par défaut]"
                                } else {
                                    ""
                                };
                                println!("{}. {}{}", index + 1, device.name, default_marker);
                                match device.id.as_deref() {
                                    Some(id) => println!("   ID : {id}"),
                                    None => println!(
                                        "   ID : indisponible (sélection persistante impossible)"
                                    ),
                                }
                                if let Some(config) = &device.default_config {
                                    println!(
                                        "   Configuration : {} Hz · {} canal(aux) · {}",
                                        config.sample_rate_hz, config.channels, config.sample_format
                                    );
                                } else if let Some(error) = &device.configuration_error {
                                    println!("   Configuration par défaut indisponible : {error}");
                                }
                            }
                        }
                    }
                    AudioCommand::Inspect { reference } => {
                        let started_at = Instant::now();
                        let stderr_is_terminal = io::stderr().is_terminal();
                        let mut tick = 0_usize;
                        let mut report = |event: ExecutionProgress| {
                            render_progress_event(event, started_at, &mut tick, cli.json, stderr_is_terminal);
                        };
                        let result = app.inspect_audio_with_progress(&reference, &mut report);
                        finish_progress_line(stderr_is_terminal, cli.json);
                        emit(cli.json, &result?)?;
                    }
                    AudioCommand::Normalize { reference } => {
                        let started_at = Instant::now();
                        let stderr_is_terminal = io::stderr().is_terminal();
                        let mut tick = 0_usize;
                        let mut report = |event: ExecutionProgress| {
                            render_progress_event(event, started_at, &mut tick, cli.json, stderr_is_terminal);
                        };
                        let result = app.normalize_audio_with_progress(&reference, &mut report);
                        finish_progress_line(stderr_is_terminal, cli.json);
                        emit(cli.json, &result?)?;
                    }
                },
                Command::Transcribe(args) => {
                    let model = args.model.context(
                        "modèle Whisper absent ; passe --model PATH ou définis NEMO_WHISPER_MODEL",
                    )?;
                    let lexicon_terms = match args.lexicon.as_deref() {
                        Some(path) => read_lexicon_file(path)?,
                        None => Vec::new(),
                    };
                    let options = TranscriptionOptions {
                        language: args.language,
                        threads: args.threads,
                        initial_prompt: args.prompt,
                        lexicon_terms,
                    };
                    let started_at = Instant::now();
                    let stderr_is_terminal = io::stderr().is_terminal();
                    let mut tick = 0_usize;
                    let mut report = |event: ExecutionProgress| {
                        render_progress_event(event, started_at, &mut tick, cli.json, stderr_is_terminal);
                    };
                    let result = app.transcribe_audio_with_progress(
                        &args.reference,
                        &model,
                        options,
                        &mut report,
                    );
                    finish_progress_line(stderr_is_terminal, cli.json);
                    let outcome = result?;
                    if cli.json {
                        emit(true, &outcome)?;
                    } else {
                        print_transcription_summary(&outcome);
                    }
                }
                Command::Transcript { command: TranscriptCommand::Show(args) } => {
                    let draft = app.load_transcription_edit_draft(
                        &args.job_reference,
                        &args.run_reference,
                    )?;
                    // --json est le mode d'automatisation global et prend priorité sur --format.
                    let format = if cli.json { TranscriptFormat::Json } else { args.format };
                    let rendered = render_transcript(&draft, format)?;
                    if let Some(path) = args.output.as_deref() {
                        write_new_export(path, rendered.as_bytes())?;
                        if cli.json {
                            emit(true, &serde_json::json!({
                                "status": "exported",
                                "path": path.display().to_string(),
                                "format": format.as_str(),
                                "segments": draft.segments.len(),
                                "run_reference": draft.run_reference,
                            }))?;
                        } else {
                            println!("Transcription exportée : {}", path.display());
                            println!("Format : {} · segments : {}", format.as_str(), draft.segments.len());
                        }
                    } else if cli.json {
                        emit(true, &draft)?;
                    } else {
                        print!("{rendered}");
                    }
                }
                Command::Transcript { command: TranscriptCommand::Edit(args) } => {
                    if cli.no_interactive || !io::stdin().is_terminal() {
                        bail!("la correction par éditeur nécessite un terminal interactif ; retire --no-interactive");
                    }
                    let draft = app.load_transcription_edit_draft(
                        &args.job_reference,
                        &args.run_reference,
                    )?;
                    let editor_command = if let Some(editor_path) = args.editor {
                        Some((editor_path.to_string_lossy().into_owned(), Vec::<String>::new()))
                    } else {
                        std::env::var("VISUAL")
                            .or_else(|_| std::env::var("EDITOR"))
                            .ok()
                            .map(|configured| {
                                let mut words = configured.split_whitespace();
                                let program = words.next().unwrap_or_default().to_owned();
                                let arguments = words.map(str::to_owned).collect::<Vec<_>>();
                                (program, arguments)
                            })
                    }.filter(|(program, _)| !program.is_empty())
                        .context("éditeur absent ; passe --editor PATH ou définis VISUAL/EDITOR")?;
                    let nonce = SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .context("horloge système invalide")?
                        .as_nanos();
                    let temp_path = std::env::temp_dir().join(format!(
                        "nemo-transcript-edit-{}-{nonce}.json",
                        std::process::id(),
                    ));
                    let edit_result = (|| -> Result<_> {
                        let mut open_options = OpenOptions::new();
                        open_options.write(true).create_new(true);
                        #[cfg(unix)]
                        {
                            use std::os::unix::fs::OpenOptionsExt;
                            open_options.mode(0o600);
                        }
                        let mut file = open_options
                            .open(&temp_path)
                            .with_context(|| format!("création du fichier temporaire {}", temp_path.display()))?;
                        serde_json::to_writer_pretty(&mut file, &draft.segments)?;
                        file.write_all(b"\n")?;
                        file.sync_all()?;
                        drop(file);
                        let status = std::process::Command::new(&editor_command.0)
                            .args(&editor_command.1)
                            .arg(&temp_path)
                            .status()
                            .with_context(|| format!("lancement de l'éditeur {}", editor_command.0))?;
                        if !status.success() {
                            bail!("l'éditeur s'est terminé avec le statut {status}");
                        }
                        let edited: Vec<nemo_app::TranscriptionSegmentEdit> =
                            serde_json::from_slice(&fs::read(&temp_path)?)
                                .context("le fichier édité doit rester un tableau JSON de segments")?;
                        Ok(app.save_transcription_revision(&draft, edited)?)
                    })();
                    let _remove_temp_file = fs::remove_file(&temp_path);
                    emit(cli.json, &edit_result?)?;
                }
                Command::Jobs { command } => match command {
                    JobsCommand::List(args) => {
                        emit(cli.json, &app.list_processing_jobs(args.state, args.limit)?)?;
                    }
                    JobsCommand::Show { reference } => {
                        emit(cli.json, &app.show_processing_job(&reference)?)?;
                    }
                    JobsCommand::Retry { reference } => {
                        emit(cli.json, &app.retry_processing_job(&reference)?)?;
                    }
                    JobsCommand::Cancel { reference } => {
                        emit(cli.json, &app.cancel_processing_job(&reference)?)?;
                    }
                },
                Command::Today => emit(cli.json, &app.today()?)?,
                Command::Status(args) => {
                    let today = app.today()?;
                    let result = if let Some(reference) = args.course {
                        let course = app.show_course(&reference)?;
                        serde_json::json!({"date":today.date, "context":today.current_context, "active_year":today.active_year, "course":course})
                    } else {
                        serde_json::to_value(today)?
                    };
                    emit(cli.json, &result)?;
                }
                Command::Init(_) | Command::Doctor(_) => {
                    anyhow::bail!("commande interne non routée")
                }
            }
        }
    }
    Ok(())
}


fn validate_ingest_source(value: &str) -> Result<String> {
    let source = value.trim().to_ascii_lowercase();
    match source.as_str() {
        "professor_lecture" | "professor_material" | "exercise" | "personal_note"
        | "external_reference" | "other" => Ok(source),
        _ => bail!("source invalide `{value}` ; valeurs : professor_lecture, professor_material, exercise, personal_note, external_reference, other"),
    }
}

fn prompt_ingest_source() -> Result<String> {
    loop {
        println!("Provenance de la ressource :");
        println!("  professor_lecture · professor_material · exercise");
        println!("  personal_note · external_reference · other");
        print!("Source > ");
        io::stdout().flush()?;
        let mut source = String::new();
        if io::stdin().read_line(&mut source)? == 0 {
            bail!("saisie de la provenance annulée");
        }
        match validate_ingest_source(&source) {
            Ok(source) => return Ok(source),
            Err(error) => eprintln!("{error}"),
        }
    }
}

fn print_recovery_report(report: &nemo_app::AudioCaptureRecoveryReport) {
    if report.candidates.is_empty() {
        println!("Aucune capture récupérable détectée.");
    }
    for candidate in &report.candidates {
        println!("Capture : {}", candidate.capture_id);
        println!("  État manifeste : {} · artefact : {}", candidate.manifest_state, candidate.artifact_kind);
        println!("  Séance         : {} ({})", candidate.session_title, candidate.session_id);
        println!("  Démarrée       : {} · périphérique : {}", candidate.started_at, candidate.device_name);
        println!("  Audio          : {} Hz · {} canal(aux) · {} frames · {} ms", candidate.sample_rate_hz, candidate.channels, candidate.frames_recoverable, candidate.duration_ms);
        println!("  Taille         : {} octets · job {} ({})", candidate.size_bytes, candidate.job_reference, candidate.job_state.as_deref().unwrap_or("introuvable"));
        println!("  Import         : {}", if candidate.recoverable { "possible après confirmation explicite" } else { "indisponible" });
        if let Some(warning) = &candidate.warning {
            println!("  Attention      : {warning}");
        }
    }
    for issue in &report.issues {
        eprintln!("Capture {} : {}", issue.capture_id, issue.message);
    }
}

fn print_recovery_outcome(outcome: &nemo_app::AudioCaptureRecoveryOutcome) {
    println!("Capture récupérée et importée.");
    println!("  Capture   : {}", outcome.capture_id);
    println!("  Origine   : {}", if outcome.recovered_from_partial { "partial" } else { "ready" });
    println!("  Frames    : {} · durée : {} ms", outcome.frames_recovered, outcome.duration_ms);
    println!("  Ressource : {}", outcome.ingest.material.id.short_ref());
    println!("  Stockage  : {}", outcome.ingest.material.stored_path);
}

fn render_progress_event(
    event: ExecutionProgress,
    started_at: Instant,
    tick: &mut usize,
    json: bool,
    stderr_is_terminal: bool,
) {
    let elapsed = started_at.elapsed();
    let elapsed_ms = elapsed.as_millis();
    if json {
        let value = serde_json::json!({
            "type": "progress",
            "elapsed_ms": elapsed_ms,
            "percent": event.percent,
            "message": event.message,
        });
        eprintln!("{}", value);
        return;
    }

    if stderr_is_terminal {
        const SPINNER: [&str; 4] = ["|", "/", "-", "\\"];
        let symbol = SPINNER[*tick % SPINNER.len()];
        *tick = tick.wrapping_add(1);
        let seconds = elapsed.as_secs();
        let elapsed_label = format!("{:02}:{:02}", seconds / 60, seconds % 60);
        match event.percent {
            Some(percent) => eprint!(
                "\r\x1b[2K{symbol} {} [{percent:3}%] · {elapsed_label}",
                event.message
            ),
            None => eprint!("\r\x1b[2K{symbol} {} · {elapsed_label}", event.message),
        }
        let _flush_result = io::stderr().flush();
    } else {
        let seconds = elapsed.as_secs();
        match event.percent {
            Some(percent) => eprintln!(
                "[{:02}:{:02}] {} [{percent:3}%]",
                seconds / 60,
                seconds % 60,
                event.message
            ),
            None => eprintln!("[{:02}:{:02}] {}", seconds / 60, seconds % 60, event.message),
        }
    }
}

fn finish_progress_line(stderr_is_terminal: bool, json: bool) {
    if stderr_is_terminal && !json {
        eprintln!();
    }
}

fn render_transcript(
    draft: &nemo_app::TranscriptionEditDraft,
    format: TranscriptFormat,
) -> Result<String> {
    let mut output = String::new();
    match format {
        TranscriptFormat::Json => return Ok(serde_json::to_string_pretty(draft)? + "\n"),
        TranscriptFormat::Text => {
            writeln!(&mut output, "TRANSCRIPTION NEMO")?;
            writeln!(&mut output, "Ressource : {}", draft.material_id)?;
            writeln!(
                &mut output,
                "Job / run : {} / {}",
                draft.job_reference,
                draft.run_reference,
            )?;
            writeln!(
                &mut output,
                "Langue : {}\n",
                draft.detected_language.as_deref().unwrap_or("inconnue"),
            )?;
            if draft.segments.is_empty() {
                writeln!(&mut output, "Aucun segment vocal détecté.")?;
            }
            for segment in &draft.segments {
                let speaker = segment
                    .speaker_label
                    .as_deref()
                    .map(clean_transcript_field)
                    .filter(|value| !value.is_empty())
                    .map(|value| format!("[{value}] "))
                    .unwrap_or_default();
                let text = clean_transcript_field(&segment.text);
                writeln!(
                    &mut output,
                    "[{} → {}] {}{}",
                    format_transcript_timestamp(segment.start_ms, '.'),
                    format_transcript_timestamp(segment.end_ms, '.'),
                    speaker,
                    text,
                )?;
            }
        }
        TranscriptFormat::Srt => {
            for (index, segment) in draft.segments.iter().enumerate() {
                let speaker = segment
                    .speaker_label
                    .as_deref()
                    .map(clean_transcript_field)
                    .filter(|value| !value.is_empty())
                    .map(|value| format!("[{value}] "))
                    .unwrap_or_default();
                writeln!(&mut output, "{}", index + 1)?;
                writeln!(
                    &mut output,
                    "{} --> {}",
                    format_transcript_timestamp(segment.start_ms, ','),
                    format_transcript_timestamp(segment.end_ms, ','),
                )?;
                writeln!(&mut output, "{}{}\n", speaker, clean_transcript_field(&segment.text))?;
            }
        }
        TranscriptFormat::Vtt => {
            output.push_str("WEBVTT\n\n");
            for segment in &draft.segments {
                let speaker = segment
                    .speaker_label
                    .as_deref()
                    .map(clean_transcript_field)
                    .filter(|value| !value.is_empty())
                    .map(|value| format!("[{value}] "))
                    .unwrap_or_default();
                writeln!(
                    &mut output,
                    "{} --> {}",
                    format_transcript_timestamp(segment.start_ms, '.'),
                    format_transcript_timestamp(segment.end_ms, '.'),
                )?;
                writeln!(&mut output, "{}{}\n", speaker, clean_transcript_field(&segment.text))?;
            }
        }
    }
    Ok(output)
}

fn format_transcript_timestamp(milliseconds: u64, decimal_separator: char) -> String {
    let hours = milliseconds / 3_600_000;
    let minutes = (milliseconds / 60_000) % 60;
    let seconds = (milliseconds / 1_000) % 60;
    let millis = milliseconds % 1_000;
    format!("{hours:02}:{minutes:02}:{seconds:02}{decimal_separator}{millis:03}")
}

fn clean_transcript_field(value: &str) -> String {
    value.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn write_new_export(path: &Path, contents: &[u8]) -> Result<()> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)
        .with_context(|| format!("création du fichier d'export {} (un fichier existant ne sera pas écrasé)", path.display()))?;
    if let Err(error) = file.write_all(contents).and_then(|()| file.sync_all()) {
        drop(file);
        let _remove_incomplete_export = fs::remove_file(path);
        return Err(error).with_context(|| format!("écriture de l'export {}", path.display()));
    }
    Ok(())
}

fn print_transcription_summary(outcome: &TranscriptionOutcome) {
    let language = outcome.transcription.detected_language.as_deref().unwrap_or("inconnue");
    println!("Transcription terminée.");
    println!("Ressource : {}", outcome.material_id.short_ref());
    println!("Job : {} ({})", outcome.job.id.short_ref(), outcome.job.state);
    println!("Run : {} ({})", outcome.run.id.short_ref(), outcome.run.state);
    println!("Langue détectée : {language}");
    println!("Segments : {}", outcome.transcription.segments.len());
    println!("Durée audio : {} ms", outcome.audio_duration_ms);
    println!("Transcript : {}", outcome.transcript_path);
    println!("JSON Whisper brut : {}", outcome.raw_output_path);
}

fn emit<T: Serialize>(json: bool, value: &T) -> Result<()> {
    let mut value = serde_json::to_value(value)?;
    add_short_references(&mut value);
    if json {
        println!("{}", serde_json::to_string_pretty(&value)?);
    } else {
        match value {
            serde_json::Value::Array(items) => {
                for item in items {
                    println!("- {}", human_summary(&item));
                }
            }
            serde_json::Value::Object(fields) => {
                for (key, field) in fields {
                    println!("{key}: {}", human_value(&field));
                }
            }
            scalar => println!("{}", human_value(&scalar)),
        }
    }
    Ok(())
}

fn add_short_references(value: &mut serde_json::Value) {
    match value {
        serde_json::Value::Array(items) => {
            for item in items {
                add_short_references(item);
            }
        }
        serde_json::Value::Object(fields) => {
            if let Some(serde_json::Value::String(id)) = fields.get("id") {
                if let Some(reference) = short_ref_from_str(id) {
                    fields.insert("ref".to_owned(), serde_json::Value::String(reference));
                }
            }
            for child in fields.values_mut() {
                add_short_references(child);
            }
        }
        _ => {}
    }
}

fn human_summary(value: &serde_json::Value) -> String {
    let Some(fields) = value.as_object() else {
        return human_value(value);
    };
    let label = ["name", "title", "label"]
        .iter()
        .find_map(|key| fields.get(*key).and_then(serde_json::Value::as_str));
    let reference = fields.get("ref").and_then(serde_json::Value::as_str);
    let date = fields.get("session_date").and_then(serde_json::Value::as_str);
    let status = fields.get("status").and_then(serde_json::Value::as_str);
    let mut parts = Vec::new();
    if let Some(label) = label {
        parts.push(label.to_owned());
    }
    if let Some(date) = date {
        parts.push(date.to_owned());
    }
    if let Some(reference) = reference {
        parts.push(format!("ref={reference}"));
    }
    if let Some(status) = status {
        parts.push(format!("status={status}"));
    }
    if parts.is_empty() { human_value(value) } else { parts.join(" — ") }
}

fn human_value(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::String(text) => text.clone(),
        serde_json::Value::Null => "—".to_owned(),
        serde_json::Value::Object(_) | serde_json::Value::Array(_) => {
            match serde_json::to_string(value) {
                Ok(serialized) => serialized,
                Err(_) => "<valeur non sérialisable>".to_owned(),
            }
        }
        scalar => scalar.to_string(),
    }
}

fn default_vault_path() -> Option<PathBuf> {
    directories::ProjectDirs::from("org", "Nemo", "Nemo")
        .map(|directories| directories.data_dir().join("vault"))
}

const MAX_LEXICON_FILE_BYTES: u64 = 16 * 1024;
const MAX_LEXICON_TERMS: usize = 32;
const MAX_LEXICON_TERM_CHARS: usize = 64;

/// Charge un lexique UTF-8 sans suivre les liens symboliques et avec des bornes strictes.
fn read_lexicon_file(path: &Path) -> Result<Vec<String>> {
    let metadata = fs::symlink_metadata(path)
        .with_context(|| format!("lecture des métadonnées du lexique {}", path.display()))?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        bail!("le lexique doit être un fichier régulier, pas un lien symbolique : {}", path.display());
    }
    if metadata.len() > MAX_LEXICON_FILE_BYTES {
        bail!("le lexique dépasse la limite de {MAX_LEXICON_FILE_BYTES} octets");
    }
    let content = fs::read_to_string(path)
        .with_context(|| format!("lecture UTF-8 du lexique {}", path.display()))?;
    parse_lexicon_contents(&content)
        .with_context(|| format!("validation du lexique {}", path.display()))
}

fn parse_lexicon_contents(content: &str) -> Result<Vec<String>> {
    if content.len() as u64 > MAX_LEXICON_FILE_BYTES {
        bail!("le lexique dépasse la limite de {MAX_LEXICON_FILE_BYTES} octets");
    }
    let mut terms = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for (index, line) in content.lines().enumerate() {
        let term = line.split_whitespace().collect::<Vec<_>>().join(" ");
        if term.is_empty() {
            continue;
        }
        if term.chars().any(char::is_control) {
            bail!("caractère de contrôle interdit à la ligne {}", index + 1);
        }
        if term.chars().count() > MAX_LEXICON_TERM_CHARS {
            bail!("le terme à la ligne {} dépasse {MAX_LEXICON_TERM_CHARS} caractères", index + 1);
        }
        if !seen.insert(term.to_lowercase()) {
            continue;
        }
        if terms.len() >= MAX_LEXICON_TERMS {
            bail!("le lexique dépasse {MAX_LEXICON_TERMS} termes distincts");
        }
        terms.push(term);
    }
    if terms.is_empty() {
        bail!("le lexique ne contient aucun terme");
    }
    Ok(terms)
}


#[cfg(test)]
mod tests {
    use clap::Parser;

    use super::Cli;

    #[test]
    fn lexicon_parser_trims_empty_lines_and_deduplicates_case_insensitively() -> Result<(), Box<dyn std::error::Error>> {
        let terms = super::parse_lexicon_contents("\n  QoS  \nVoIP\nqos\nMikroTik\n")?;
        assert_eq!(terms, vec!["QoS", "VoIP", "MikroTik"]);
        Ok(())
    }

    #[test]
    fn lexicon_parser_rejects_empty_oversized_and_controlled_entries() {
        assert!(super::parse_lexicon_contents("  \n\t\n").is_err());
        assert!(super::parse_lexicon_contents(&"x".repeat(65)).is_err());
        assert!(super::parse_lexicon_contents("terme\u{0000}invalide").is_err());
        let too_many = (0..33).map(|index| format!("term-{index}\n")).collect::<String>();
        assert!(super::parse_lexicon_contents(&too_many).is_err());
    }

    #[test]
    fn ingest_record_and_recover_parse_explicit_contract_options() -> Result<(), Box<dyn std::error::Error>> {
        let record = Cli::try_parse_from([
            "nemo", "ingest", "record", "--session", "01a1b163fd385b85",
            "--source", "professor_lecture", "--device", "alsa:default",
        ])?;
        assert!(matches!(record.command, super::Command::Ingest {
            command: super::IngestCommand::Record(super::IngestRecordArgs { source: Some(_), .. })
        }));
        let record_without_source = Cli::try_parse_from([
            "nemo", "ingest", "record", "--session", "01a1b163fd385b85",
        ])?;
        assert!(matches!(record_without_source.command, super::Command::Ingest {
            command: super::IngestCommand::Record(super::IngestRecordArgs { source: None, .. })
        }));

        let recover = Cli::try_parse_from([
            "nemo", "ingest", "recover", "--session", "01a1b163fd385b85",
        ])?;
        assert!(matches!(recover.command, super::Command::Ingest {
            command: super::IngestCommand::Recover(super::IngestRecoverArgs { import: None, .. })
        }));

        let import = Cli::try_parse_from([
            "nemo", "--json", "ingest", "recover", "--import", "capture-uuid",
        ])?;
        assert!(import.json);
        assert!(matches!(import.command, super::Command::Ingest {
            command: super::IngestCommand::Recover(super::IngestRecoverArgs { import: Some(_), .. })
        }));
        Ok(())
    }

    #[test]
    fn ingest_record_source_validation_uses_known_provenance_values() {
        assert!(matches!(
            super::validate_ingest_source("  PROFESSOR_LECTURE "),
            Ok(source) if source == "professor_lecture"
        ));
        assert!(super::validate_ingest_source("audio_recording").is_err());
    }

    #[test]
    fn transcript_show_parses_format_and_output_options() -> Result<(), Box<dyn std::error::Error>> {
        let parsed = Cli::try_parse_from([
            "nemo", "transcript", "show", "job-ref", "run-ref",
            "--format", "srt", "--output", "/tmp/course.srt",
        ])?;
        let super::Command::Transcript { command: super::TranscriptCommand::Show(args) } = parsed.command else {
            return Err("commande transcript show attendue".into());
        };
        assert!(matches!(args.format, super::TranscriptFormat::Srt));
        assert_eq!(args.output, Some(std::path::PathBuf::from("/tmp/course.srt")));
        Ok(())
    }

    #[test]
    fn transcript_export_formats_preserve_timestamps_and_clean_segment_lines() {
        let draft = nemo_app::TranscriptionEditDraft {
            job_reference: "job-ref".to_owned(),
            run_reference: "run-ref".to_owned(),
            run_id: "run-id".to_owned(),
            material_id: "material-id".to_owned(),
            transcript_path: "derived/transcripts/run/transcript.json".to_owned(),
            transcript_sha256: "a".repeat(64),
            parent_revision_id: None,
            detected_language: Some("fr".to_owned()),
            segments: vec![nemo_app::TranscriptionSegmentEdit {
                start_ms: 1_250,
                end_ms: 2_480,
                text: "Bonjour\n tout le monde".to_owned(),
                speaker_label: Some("Professeur".to_owned()),
                confidence: Some(0.9),
            }],
        };
        let srt = match super::render_transcript(&draft, super::TranscriptFormat::Srt) {
            Ok(value) => value,
            Err(error) => panic!("format SRT valide attendu : {error}"),
        };
        assert!(srt.contains("00:00:01,250 --> 00:00:02,480"));
        assert!(srt.contains("[Professeur] Bonjour tout le monde"));

        let vtt = match super::render_transcript(&draft, super::TranscriptFormat::Vtt) {
            Ok(value) => value,
            Err(error) => panic!("format VTT valide attendu : {error}"),
        };
        assert!(vtt.starts_with("WEBVTT\n\n"));
        assert!(vtt.contains("00:00:01.250 --> 00:00:02.480"));

        let text = match super::render_transcript(&draft, super::TranscriptFormat::Text) {
            Ok(value) => value,
            Err(error) => panic!("format texte valide attendu : {error}"),
        };
        assert!(text.contains("Langue : fr"));
        assert!(text.contains("[00:00:01.250 → 00:00:02.480] [Professeur] Bonjour tout le monde"));
    }

    #[test]
    fn transcript_export_refuses_to_overwrite_an_existing_file() -> Result<(), Box<dyn std::error::Error>> {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos();
        let directory = std::env::temp_dir().join(format!("nemo-transcript-export-test-{nonce}"));
        std::fs::create_dir(&directory)?;
        let path = directory.join("transcript.txt");
        super::write_new_export(&path, b"premier export")?;
        let second = super::write_new_export(&path, b"ne doit pas remplacer le premier");
        assert!(second.is_err());
        assert_eq!(std::fs::read(&path)?, b"premier export");
        std::fs::remove_dir_all(directory)?;
        Ok(())
    }

    #[test]
    fn jobs_subcommands_parse_contract_options() -> Result<(), Box<dyn std::error::Error>> {
        let list = Cli::try_parse_from([
            "nemo",
            "--vault",
            "/tmp/nemo-vault",
            "jobs",
            "list",
            "--state",
            "failed",
            "--limit",
            "10",
        ])?;
        assert!(matches!(list.command, super::Command::Jobs { command: super::JobsCommand::List(_) }));

        let retry = Cli::try_parse_from([
            "nemo",
            "jobs",
            "retry",
            "01a1b163fd385b85",
        ])?;
        assert!(matches!(retry.command, super::Command::Jobs { command: super::JobsCommand::Retry { .. } }));

        let devices = Cli::try_parse_from(["nemo", "audio", "devices"])?;
        assert!(matches!(
            devices.command,
            super::Command::Audio {
                command: super::AudioCommand::Devices
            }
        ));

        let json_devices = Cli::try_parse_from(["nemo", "--json", "audio", "devices"])?;
        assert!(json_devices.json);
        assert!(matches!(
            json_devices.command,
            super::Command::Audio {
                command: super::AudioCommand::Devices
            }
        ));

        let inspect = Cli::try_parse_from(["nemo", "audio", "inspect", "01a1b163fd385b85"])?;
        assert!(matches!(inspect.command, super::Command::Audio { command: super::AudioCommand::Inspect { .. } }));

        let normalize = Cli::try_parse_from(["nemo", "audio", "normalize", "01a1b163fd385b85"])?;
        assert!(matches!(normalize.command, super::Command::Audio { command: super::AudioCommand::Normalize { .. } }));

        let transcribe = Cli::try_parse_from([
            "nemo",
            "transcribe",
            "01a1b163fd385b85",
            "--model",
            "/models/ggml-small-q5_1.bin",
            "--language",
            "fr",
            "--threads",
            "4",
            "--prompt",
            "Cours de sécurité réseau",
            "--lexicon",
            "/tmp/nemo-lexicon.txt",
        ])?;
        let super::Command::Transcribe(args) = transcribe.command else {
            return Err("commande transcribe attendue".into());
        };
        assert_eq!(args.prompt.as_deref(), Some("Cours de sécurité réseau"));
        assert_eq!(args.lexicon, Some(std::path::PathBuf::from("/tmp/nemo-lexicon.txt")));

        let edit = Cli::try_parse_from([
            "nemo",
            "transcript",
            "edit",
            "01a1b163fd385b85",
            "01a1b163fd385b86",
            "--editor",
            "/usr/bin/nano",
        ])?;
        let super::Command::Transcript { command: super::TranscriptCommand::Edit(args) } = edit.command else {
            return Err("commande transcript edit attendue".into());
        };
        assert_eq!(args.job_reference, "01a1b163fd385b85");
        assert_eq!(args.run_reference, "01a1b163fd385b86");
        assert_eq!(args.editor, Some(std::path::PathBuf::from("/usr/bin/nano")));
        Ok(())
    }
}
