//! `nemo setup` guidé : une section par fonction de Nemo.
//!
//! Chaque section pose quelques questions, applique les choix avec le code des
//! commandes `nemo config …` qu'un utilisateur lancerait à la main, puis rappelle
//! ces commandes. Rien n'est téléchargé pendant les sections : les
//! téléchargements choisis forment une commande finale, lancée ou copiée à la fin.
use super::*;

mod ai;
mod downloads;
mod features;

pub(crate) use downloads::{final_downloads, offer_downloads};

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

    /// Ajoute un téléchargement à la commande finale, une seule fois.
    fn add_download(&mut self, arguments: &[&str]) {
        let command: Vec<String> =
            arguments.iter().map(|argument| (*argument).to_owned()).collect();
        if !self.downloads.contains(&command) {
            self.downloads.push(command);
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
                .with_context(|| format!("ouverture du vault {}", path.display())),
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
        run_setup_section(*section, &badge, &mut session)?;
    }
    finish_guided_setup(&session, system_checks)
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
        SetupSectionArg::Vault => vault_section(session, badge),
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
    let mut model =
        PresentationModel::with_title(format!("{} : c'est réglé", setup_section_title(section)))
            .with_badge(PresentationBadge::success("OK"));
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

/// Cite un argument affiché dans une commande quand il contient des espaces.
fn shown_argument(value: &str) -> String {
    if value.is_empty()
        || value.chars().any(|character| character.is_whitespace() || "\"'$`\\".contains(character))
    {
        format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\""))
    } else {
        value.to_owned()
    }
}

fn vault_section(session: &mut SetupSession, badge: &str) -> Result<()> {
    let mut page = section_page(SetupSectionArg::Vault, badge);
    page.add_paragraph(
        "Le vault est le dossier où Nemo garde tout : sa base de données, les fichiers importés et les résultats. Un seul vault suffit pour toutes tes années.",
    );
    page.add_paragraph("Choisis un disque avec de la place : l'audio pèse vite.");
    emit_presentation(false, &page)?;

    let fallback = session.vault_path.as_ref().map(|path| path.display().to_string());
    let entered = match fallback.as_deref() {
        Some(value) => prompt_line_default("Emplacement du vault", value)?,
        None => prompt_required_line("Emplacement du vault")?,
    };
    let vault_path = PathBuf::from(entered.trim());
    let has_config = vault_config_file_exists(&vault_path)?;
    if has_config && session.timezone.is_some() {
        bail!(
            "le fuseau d'un vault existant est conservé ; `setup --timezone` ne modifie que les nouveaux vaults"
        );
    }
    let timezone = if has_config {
        None
    } else if let Some(timezone) = session.timezone.as_deref() {
        validate_setup_timezone(timezone)?;
        Some(timezone.trim().to_owned())
    } else {
        crate::nemo_println!(
            "Le fuseau sert à dater tes séances et à savoir quel jour on est. Il reste propre à ce vault."
        );
        Some(prompt_timezone(nemo_app::default_timezone())?)
    };
    let allow_non_empty_directory = !has_config
        && directory_has_entries(&vault_path)?
        && prompt_yes_no(
            "Ce dossier contient déjà des fichiers, mais pas de vault Nemo. Y ajouter la structure Nemo, sans rien supprimer ?",
        )?;

    let app = ensure_setup_vault(
        &vault_path,
        timezone.as_deref().unwrap_or(nemo_app::default_timezone()),
        allow_non_empty_directory,
    )?;
    let absolute = vault_path
        .canonicalize()
        .with_context(|| format!("résolution du chemin du vault {}", vault_path.display()))?;
    let defaults_path = session.defaults_path();
    let mut defaults = load_defaults(&defaults_path)?;
    defaults.set("vault.path", &absolute.to_string_lossy())?;
    save_defaults(&defaults_path, &defaults)?;
    session.vault_path = Some(absolute.clone());
    session.note("Vault", absolute.display().to_string());

    let commands = if has_config {
        Vec::new()
    } else {
        vec![format!(
            "nemo init --vault {} --timezone {}",
            shown_argument(&absolute.display().to_string()),
            app.config().timezone
        )]
    };
    emit_section_done(
        SetupSectionArg::Vault,
        &[
            ("Vault", absolute.display().to_string()),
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
            report.checks.extend(system_checks()?);
            emit_doctor_report(false, &report)?;
        }
    } else {
        offer_downloads(&downloads)?;
    }
    let mut help = PresentationModel::new();
    help.add_paragraph(
        "Dans le doute : `nemo guide` pour relire le guide, `nemo doctor` pour voir ce qui manque, `nemo <commande> --help` pour une commande.",
    );
    emit_presentation(false, &help)
}
