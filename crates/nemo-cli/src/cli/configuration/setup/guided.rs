//! `nemo setup` guidé : une section par fonction de Nemo.
//!
//! Chaque section pose quelques questions, applique les choix avec le code des
//! commandes `nemo config …` qu'un utilisateur lancerait à la main, puis rappelle
//! ces commandes. Rien n'est téléchargé pendant les sections : les
//! téléchargements choisis forment une commande finale, lancée ou copiée à la fin.
use super::*;
use crate::cli::prompter::{Prompter, Terminal};
use nemo_fs::ReadablePath;

mod ai;
pub(super) use ai::validation_message;
mod downloads;
mod features;

pub(crate) use downloads::{DownloadsOutcome, final_downloads, offer_downloads, show_downloads};

use nemo_core::presentation::{PresentationPanel, PresentationSection};

/// Ce que la configuration guidée accumule d'une section à l'autre.
pub(crate) struct SetupSession {
    pub(crate) config_directory: PathBuf,
    /// Vault choisi, sinon celui que Nemo ouvrirait sans `--vault`.
    pub(crate) vault_path: Option<PathBuf>,
    /// Fuseau imposé par `--timezone` pour un nouveau vault.
    pub(crate) timezone: Option<String>,
    /// `--skip-provider` : la section IA est sautée.
    pub(crate) skip_provider: bool,
    /// Téléchargements choisis, chacun une commande Nemo (arguments après `nemo`).
    pub(crate) downloads: Vec<Vec<String>>,
    /// Récapitulatif : fonction et réglage retenu.
    pub(crate) recap: Vec<(String, String)>,
}

impl SetupSession {
    pub(crate) fn new(config_directory: PathBuf, vault_path: Option<PathBuf>) -> Self {
        Self {
            config_directory,
            vault_path,
            timezone: None,
            skip_provider: false,
            downloads: Vec::new(),
            recap: Vec::new(),
        }
    }

    /// Ajoute un téléchargement à la commande finale, une seule fois. Les
    /// commandes du catalogue qui téléchargent ont toutes leurs valeurs.
    fn add_download(&mut self, command: &crate::cli::hints::NemoCommand) {
        if let Some(arguments) = command.arguments()
            && !self.downloads.contains(&arguments)
        {
            self.downloads.push(arguments);
        }
    }

    fn note(&mut self, function: &str, choice: impl Into<String>) {
        let choice = choice.into();
        match self.recap.iter_mut().find(|(key, _)| key == function) {
            Some(entry) => entry.1 = choice,
            None => self.recap.push((function.to_owned(), choice)),
        }
    }

    fn defaults_path(&self) -> PathBuf {
        self.config_directory.join("defaults.toml")
    }

    /// Vault configuré, s'il existe déjà.
    fn open_vault(&self) -> Result<Option<NemoApp>> {
        match self.vault_path.as_deref() {
            Some(path) if vault_config_file_exists(path)? => NemoApp::open(path)
                .map(Some)
                .with_context(|| format!("ouverture du vault {}", path.readable())),
            _ => Ok(None),
        }
    }
}

pub(crate) fn setup_section_title(section: SetupSectionArg) -> &'static str {
    match section {
        SetupSectionArg::Vault => "Le vault",
        SetupSectionArg::Ai => "L'IA",
        SetupSectionArg::Transcription => "La transcription",
        SetupSectionArg::Audio => "L'audio",
        SetupSectionArg::Documents => "Les documents",
        SetupSectionArg::FirstCourse => "Ton premier cours",
    }
}

/// Commandes manuelles d'une section, pour un usage sans terminal.
pub(super) fn section_commands_hint(section: SetupSectionArg) -> &'static str {
    match section {
        SetupSectionArg::Vault => "`nemo init --vault PATH --timezone FUSEAU`",
        SetupSectionArg::Ai => {
            "`nemo config providers connections add`, puis `nemo config providers add`"
        }
        SetupSectionArg::Transcription => {
            "`nemo config asr engine set`, `nemo config asr local set-model` et `nemo config asr set-language`"
        }
        SetupSectionArg::Audio => "`nemo config audio voice-enhancement set`",
        SetupSectionArg::Documents => "`nemo deps tools install tesseract typst`",
        SetupSectionArg::FirstCourse => "`nemo year new` et `nemo course new`",
    }
}

pub(super) fn run_guided_setup(
    args: SetupArgs,
    default_path: Option<PathBuf>,
    config_directory: &Path,
    system_checks: SystemChecks,
) -> Result<()> {
    let sections = ordered_sections(&args.sections);
    let mut session = SetupSession::new(config_directory.to_path_buf(), default_path);
    session.timezone = args.timezone;
    session.skip_provider = args.skip_provider;

    let mut intro =
        PresentationModel::with_title("Configuration de Nemo").with_badge(PresentationBadge::info(
            format!("{} section{}", sections.len(), if sections.len() > 1 { "s" } else { "" }),
        ));
    intro.add_paragraph(
        "Chaque section configure une fonction, puis rappelle les commandes qui font la même chose à la main. Rien n'est téléchargé pendant les sections : à la fin, tu lances les téléchargements ou tu copies la commande.",
    );
    intro.add_list(PresentationList::numbered(
        sections.iter().map(|section| setup_section_title(*section)),
    ));
    emit_presentation(false, &intro)?;

    for (index, section) in sections.iter().enumerate() {
        let badge = format!("Section {}/{}", index + 1, sections.len());
        // En mode ligne, Ctrl+C est un signal : l'avis passe par le hook de sortie.
        let _advice = crate::cli::interactions::advise_on_interrupt(cancelled_message(
            *section, index, false,
        ));
        match run_setup_section(*section, &badge, &mut session) {
            Ok(()) => {}
            // Échap laisse la question sans réponse : les sections déjà réglées restent
            // enregistrées, et la section interrompue se reprend seule.
            Err(error) if crate::cli::interactions::is_cancelled(&error) => {
                crate::nemo_println!(
                    "{}",
                    cancelled_message(*section, index, !session.downloads.is_empty())
                );
                // Les choix déjà faits ne se perdent pas : leur commande est montrée.
                if !session.downloads.is_empty() {
                    let downloads = downloads::final_downloads(&session.downloads)?;
                    show_downloads(&downloads, session.vault_path.as_deref())?;
                }
                return Ok(());
            }
            Err(error) => {
                // Ctrl+C sur un choix à touches : même avis que sur une saisie en mode ligne.
                if crate::cli::shutdown::interruption_exit_code(&error).is_some() {
                    crate::nemo_eprintln!("{}", cancelled_message(*section, index, false));
                }
                return Err(with_section_context(*section, error));
            }
        }
    }
    finish_after_escape(finish_guided_setup(&session, system_checks))
}

/// Échap sur la dernière question (« Téléchargements ») : les réglages sont déjà
/// enregistrés et la commande est affichée, ce n'est pas un échec.
fn finish_after_escape(result: Result<()>) -> Result<()> {
    match result {
        Err(error) if crate::cli::interactions::is_cancelled(&error) => {
            crate::nemo_println!(
                "Configuration enregistrée. La commande ci-dessus lance les téléchargements quand tu veux ; `nemo doctor` vérifie ensuite l'installation."
            );
            Ok(())
        }
        other => other,
    }
}

/// Nomme la section et la commande qui la reprend sur une erreur qui n'est pas Échap
/// (fin de saisie en mode ligne, disque, réseau) : sans cela, l'erreur seule ne dit
/// pas où le setup s'est arrêté. Ctrl+C et un tube fermé passent tels quels : le
/// binaire les reconnaît dans la chaîne d'erreurs (code 130, sortie silencieuse).
fn with_section_context(section: SetupSectionArg, error: anyhow::Error) -> anyhow::Error {
    if crate::cli::shutdown::interruption_exit_code(&error).is_some()
        || crate::cli::shutdown::is_broken_pipe(&error)
    {
        return error;
    }
    let name = clap::ValueEnum::to_possible_value(&section)
        .map_or_else(String::new, |value| value.get_name().to_owned());
    let cause = crate::cli::support::error_text(&error);
    anyhow::anyhow!(
        "Section « {} » interrompue : {}. `{}` la reprend.",
        setup_section_title(section),
        cause.trim_end_matches('.'),
        crate::cli::hints::setup_section(&name)
    )
}

/// Ce que dit le setup guidé quand Échap interrompt la section `section`, la
/// `index`-ième du parcours. `downloads_queued` : des téléchargements déjà choisis
/// restent à lancer.
fn cancelled_message(section: SetupSectionArg, index: usize, downloads_queued: bool) -> String {
    let name = clap::ValueEnum::to_possible_value(&section)
        .map_or_else(String::new, |value| value.get_name().to_owned());
    let done = if index == 0 {
        "Aucune section n'a été réglée.".to_owned()
    } else {
        "Les sections précédentes sont enregistrées.".to_owned()
    };
    let queued = if downloads_queued {
        " Les téléchargements déjà choisis ne sont pas lancés : la commande ci-dessous les lance."
    } else {
        ""
    };
    format!(
        "Configuration interrompue dans la section « {} ». {done} `{}` la reprend.{queued}",
        setup_section_title(section),
        crate::cli::hints::setup_section(&name)
    )
}

/// Sections demandées, dans l'ordre du parcours ; toutes sans `--section`.
fn ordered_sections(requested: &[SetupSectionArg]) -> Vec<SetupSectionArg> {
    SetupSectionArg::ALL
        .into_iter()
        .filter(|section| requested.is_empty() || requested.contains(section))
        .collect()
}

/// Configure une section ; `badge` situe la section dans le parcours en cours.
pub(crate) fn run_setup_section(
    section: SetupSectionArg,
    badge: &str,
    session: &mut SetupSession,
) -> Result<()> {
    crate::nemo_println!();
    match section {
        SetupSectionArg::Vault => vault_section(&mut Terminal, session, badge),
        SetupSectionArg::Ai if session.skip_provider => Ok(()),
        SetupSectionArg::Ai => ai::ai_section(session, badge),
        SetupSectionArg::Transcription => features::transcription_section(session, badge),
        SetupSectionArg::Audio => features::audio_section(session, badge),
        SetupSectionArg::Documents => features::documents_section(session, badge),
        SetupSectionArg::FirstCourse => features::first_course_section(session, badge),
    }
}

/// Page d'ouverture d'une section.
fn section_page(section: SetupSectionArg, badge: &str) -> PresentationModel {
    PresentationModel::with_title(setup_section_title(section))
        .with_badge(PresentationBadge::info(badge.to_owned()))
}

/// Bilan d'une section : réglages retenus, puis commandes équivalentes.
fn emit_section_done(
    section: SetupSectionArg,
    rows: &[(&str, String)],
    commands: &[String],
    notes: &[String],
) -> Result<()> {
    emit_section_outcome(section, true, rows, commands, notes)
}

/// [`emit_section_done`], avec `complete` à `false` quand il reste une chose à faire
/// avant que la fonction marche : la page le dit par un avertissement, pas par OK.
fn emit_section_outcome(
    section: SetupSectionArg,
    complete: bool,
    rows: &[(&str, String)],
    commands: &[String],
    notes: &[String],
) -> Result<()> {
    let (title, badge) = if complete {
        (
            format!("{} : c'est réglé", setup_section_title(section)),
            PresentationBadge::success("OK"),
        )
    } else {
        (
            format!("{} : à terminer", setup_section_title(section)),
            PresentationBadge::warning("Attention"),
        )
    };
    let mut model = PresentationModel::with_title(title).with_badge(badge);
    if !rows.is_empty() {
        let mut group = KeyValueGroup::new();
        for (key, value) in rows {
            group.add(*key, value.clone());
        }
        model.add_key_values(group);
    }
    for note in notes {
        model.add_paragraph(note.clone());
    }
    if !commands.is_empty() {
        let mut panel = PresentationPanel::new("À la main, la même chose");
        panel.add_section(PresentationSection::List(PresentationList::bullet(
            commands.iter().map(|command| format!("`{command}`")),
        )));
        model.add_panel(panel);
    }
    emit_presentation(false, &model)
}

pub(crate) fn vault_section(
    ui: &mut dyn Prompter,
    session: &mut SetupSession,
    badge: &str,
) -> Result<()> {
    let mut page = section_page(SetupSectionArg::Vault, badge);
    page.add_paragraph(
        "Le vault est le dossier où Nemo garde tout : sa base de données, les fichiers importés et les résultats. Un seul vault suffit pour toutes tes années.",
    );
    page.add_paragraph("Choisis un disque avec de la place : l'audio pèse vite.");
    emit_presentation(false, &page)?;

    if let Some(timezone) = session.timezone.as_deref() {
        validate_setup_timezone(timezone)?;
    }
    let VaultChoice { path: vault_path, has_config, allow_non_empty: allow_non_empty_directory } =
        choose_vault(
            ui,
            "Emplacement du vault",
            session.vault_path.as_deref(),
            session.timezone.is_some(),
        )?;
    let timezone = if has_config {
        None
    } else if let Some(timezone) = session.timezone.as_deref() {
        Some(timezone.trim().to_owned())
    } else {
        crate::nemo_println!(
            "Le fuseau sert à dater tes séances et à savoir quel jour on est. Il reste propre à ce vault."
        );
        Some(prompt_timezone(ui, nemo_app::default_timezone())?)
    };

    let app = ensure_setup_vault(
        &vault_path,
        timezone.as_deref().unwrap_or(nemo_app::default_timezone()),
        allow_non_empty_directory,
    )?;
    let absolute = readable_canonical_path(&vault_path)
        .with_context(|| format!("résolution du chemin du vault {}", vault_path.readable()))?;
    let defaults_path = session.defaults_path();
    let mut defaults = load_defaults(&defaults_path)?;
    defaults.set("vault.path", &absolute.to_string_lossy())?;
    save_defaults(&defaults_path, &defaults)?;
    session.vault_path = Some(absolute.clone());
    session.note("Vault", absolute.readable());

    let commands = if has_config {
        Vec::new()
    } else {
        vec![
            crate::cli::hints::init(&absolute.readable(), Some(&app.config().timezone)).to_string(),
        ]
    };
    emit_section_done(
        SetupSectionArg::Vault,
        &[
            ("Vault", absolute.readable()),
            ("État", if has_config { "existant, conservé" } else { "créé" }.to_owned()),
            ("Fuseau", app.config().timezone.clone()),
        ],
        &commands,
        &[],
    )
}

/// Fin du setup guidé : récapitulatif, puis téléchargements ou diagnostic.
fn finish_guided_setup(session: &SetupSession, system_checks: SystemChecks) -> Result<()> {
    crate::nemo_println!();
    let mut recap = PresentationModel::with_title("Configuration terminée")
        .with_badge(PresentationBadge::success("OK"));
    if session.recap.is_empty() {
        recap.add_paragraph("Aucun réglage modifié.");
    } else {
        let mut group = KeyValueGroup::new();
        for (function, choice) in &session.recap {
            group.add(function.clone(), choice.clone());
        }
        recap.add_key_values(group);
    }
    emit_presentation(false, &recap)?;

    let downloads = downloads::final_downloads(&session.downloads)?;
    if downloads.is_empty() {
        // Rien à télécharger : le diagnostic se lance tout de suite.
        if let Some(app) = session.open_vault()? {
            let mut report = app.doctor_use_case(&DoctorInput { full: false }).data;
            report.checks.extend(system_checks());
            emit_doctor_report(false, &report)?;
        }
    } else {
        offer_downloads(&downloads, session.vault_path.as_deref())?;
    }
    let mut help = PresentationModel::new();
    help.add_paragraph(
        "Dans le doute : `nemo guide` pour relire le guide, `nemo doctor` pour voir ce qui manque, `nemo <commande> --help` pour une commande.",
    );
    emit_presentation(false, &help)
}

#[cfg(test)]
mod tests {
    use super::{
        SetupSectionArg, cancelled_message, finish_after_escape, setup_section_title,
        with_section_context,
    };
    use crate::cli::interactions::SelectionCancelled;

    #[test]
    fn escape_message_names_the_interrupted_section_and_how_to_resume() {
        let first = cancelled_message(SetupSectionArg::Vault, 0, false);
        assert!(first.contains("nemo setup --section vault"), "{first}");
        assert!(first.contains("Aucune section n'a été réglée"), "{first}");
        let later = cancelled_message(SetupSectionArg::Audio, 2, true);
        assert!(later.contains("nemo setup --section audio"), "{later}");
        assert!(later.contains("précédentes sont enregistrées"), "{later}");
        assert!(later.contains("téléchargements déjà choisis"), "{later}");
        assert!(!first.contains("téléchargements"), "{first}");
    }

    #[test]
    fn escape_at_the_final_downloads_question_is_a_clean_end() {
        assert!(finish_after_escape(Err(SelectionCancelled.into())).is_ok());
        let failure = finish_after_escape(Err(anyhow::anyhow!("disque plein")));
        assert!(failure.is_err_and(|error| error.to_string() == "disque plein"));
        assert!(finish_after_escape(Ok(())).is_ok());
    }

    #[test]
    fn ctrl_c_and_closed_pipe_keep_their_exit_behaviour() {
        let interrupted =
            with_section_context(SetupSectionArg::Documents, nemo_shutdown::Interrupted.into());
        assert!(crate::cli::shutdown::interruption_exit_code(&interrupted).is_some());
        let closed = with_section_context(
            SetupSectionArg::Documents,
            anyhow::Error::new(std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                crate::cli::output::OutputClosed,
            )),
        );
        assert!(crate::cli::shutdown::is_broken_pipe(&closed));
    }

    #[test]
    fn end_of_input_error_names_the_section_and_how_to_resume() {
        let error = with_section_context(
            SetupSectionArg::Documents,
            anyhow::anyhow!("saisie interrompue : la question n'a pas reçu de réponse"),
        );
        let title = setup_section_title(SetupSectionArg::Documents);
        assert_eq!(
            format!("{error:#}"),
            format!(
                "Section « {title} » interrompue : saisie interrompue : la question n'a pas reçu de réponse. `nemo setup --section documents` la reprend."
            )
        );
    }
}
