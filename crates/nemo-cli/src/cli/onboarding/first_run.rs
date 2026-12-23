//! Proposition de l'accueil avant une commande, tant qu'il n'a jamais été lancé.
use super::*;

use super::super::prompter::{Prompter, Terminal};
use super::super::shell::{ShellKind, render_nemo_os};

use std::ffi::OsString;

use nemo_shutdown::process::ChildOutcome;

use nemo_onboarding::{FirstRunOffer, LaunchContext, OnboardingStep, first_run_offer};

/// Tout ce que la proposition sait de la commande qui la déclenche. Un champ
/// de plus ici vaut mieux qu'un paramètre de plus aux fonctions de l'offre.
pub(crate) struct OfferContext<'a> {
    /// Nom de la commande demandée (`vault`, `courses`…).
    pub(crate) command: &'a str,
    pub(crate) json: bool,
    pub(crate) no_interactive: bool,
    /// `--yes` : l'accord est donné d'avance, la proposition est sautée. `--quiet`
    /// n'entre pas ici : c'est une règle d'affichage, jamais une condition des commandes.
    pub(crate) yes: bool,
    pub(crate) vault_path: Option<&'a Path>,
    /// Délai de « Plus tard », en heures (`onboarding.postpone_hours`). Une fonction,
    /// pas une valeur : la lire ouvre `defaults.toml`, ce que seule une proposition
    /// réellement posée a besoin de faire.
    pub(crate) postpone_hours: fn() -> u32,
    /// Les arguments de la commande demandée, tels que le système les a donnés (sans le
    /// nom du programme). C'est ce qui est relancé après l'accueil, jamais un texte réécrit.
    pub(crate) original_args: &'a [OsString],
    /// Relance Nemo avec ces arguments, au premier plan (un faux dans les tests).
    pub(crate) run_command: &'a dyn Fn(&[OsString]) -> Result<ChildOutcome>,
}

/// Code de sortie quand l'utilisateur renonce à lancer sa commande après l'accueil
/// (`EX_TEMPFAIL` de sysexits) : une chaîne `nemo a && nemo b` s'arrête là.
pub(crate) const COMMAND_NOT_RUN_EXIT: u8 = 75;

/// Relance la commande d'origine avec l'exécutable en cours.
pub(crate) fn run_original_command(arguments: &[OsString]) -> Result<ChildOutcome> {
    super::super::child::run_current_nemo(arguments, "commande d'origine")
}

/// Clé du délai de « Plus tard ».
const POSTPONE_HOURS_KEY: &str = "onboarding.postpone_hours";

/// Délai effectif de « Plus tard », en heures : le default de l'utilisateur, sinon la
/// valeur livrée. Un `defaults.toml` illisible ou une valeur hors bornes ne bloque
/// jamais la proposition : la valeur livrée s'applique.
pub(crate) fn configured_postpone_hours() -> u32 {
    match super::super::defaults_config_path() {
        Ok(path) => postpone_hours_in(&path),
        Err(error) => {
            tracing::warn!(error = %crate::cli::support::error_text(&error), "dossier de configuration introuvable ; délai de « Plus tard » livré");
            postpone_hours_from(None)
        }
    }
}

/// Le délai lu dans le `defaults.toml` donné.
fn postpone_hours_in(path: &Path) -> u32 {
    match super::super::load_defaults(path) {
        Ok(defaults) => postpone_hours_from(Some(&defaults.values)),
        Err(error) => {
            tracing::warn!(error = %crate::cli::support::error_text(&error), "defaults.toml illisible ; délai de « Plus tard » livré");
            postpone_hours_from(None)
        }
    }
}

/// Choisit le délai : la valeur de l'utilisateur si elle est dans les bornes, sinon
/// la valeur livrée.
fn postpone_hours_from(values: Option<&std::collections::BTreeMap<String, String>>) -> u32 {
    let Some(spec) = nemo_config::key_spec(POSTPONE_HOURS_KEY) else {
        return 1;
    };
    let valid = |value: &str| -> Option<u32> {
        spec.rule.accepts(value).then(|| value.trim().parse::<u32>().ok()).flatten()
    };
    values
        .and_then(|values| values.get(POSTPONE_HOURS_KEY))
        .and_then(|value| valid(value))
        .or_else(|| {
            nemo_config::defaults().user_defaults.get(POSTPONE_HOURS_KEY).and_then(|v| valid(v))
        })
        // La valeur livrée est validée au chargement (`nemo-config`) : ce repli
        // n'est jamais pris.
        .unwrap_or(1)
}

/// Ce que l'offre demande à l'écran en plus d'un [`Prompter`] : afficher une
/// page et dire un avertissement. Le choix de la touche passe par
/// [`Prompter::choice`], il n'y a pas de seconde voie.
pub(super) trait OfferUi: Prompter {
    fn show(&mut self, model: &PresentationModel) -> Result<()>;
    /// Une ligne d'avertissement ou d'erreur, sur la sortie d'erreur.
    fn warn(&mut self, line: &str);
}

impl OfferUi for Terminal {
    fn show(&mut self, model: &PresentationModel) -> Result<()> {
        emit_presentation(false, model)
    }

    fn warn(&mut self, line: &str) {
        crate::nemo_eprintln!("{line}");
    }
}

/// Ce que la proposition décide pour la commande demandée. Ce n'est pas un
/// `Result` : la proposition est facultative, elle ne peut pas faire échouer la
/// commande de l'utilisateur.
#[derive(Debug, PartialEq)]
pub(crate) enum OfferOutcome {
    /// La commande demandée s'exécute.
    RunCommand,
    /// La commande ne s'exécute pas : le processus sort avec ce code.
    Exit(ExitCode),
}

/// Pourquoi la proposition s'est arrêtée ; chaque cause a son avertissement.
#[derive(Debug)]
enum OfferFailure {
    /// L'écran n'a pas pu afficher une page ou lire le choix.
    Screen(anyhow::Error),
    /// Le choix n'a pas pu être écrit sur le disque.
    Save(anyhow::Error),
    /// Le verrou de l'accueil n'a pas pu être pris.
    Lock(anyhow::Error),
    /// L'accueil suivi après un « Oui » a échoué.
    Launch(anyhow::Error),
    /// La question « Ta commande » ou la relance de la commande a échoué.
    Relaunch(anyhow::Error),
}

impl std::fmt::Display for OfferFailure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (Self::Screen(error)
        | Self::Save(error)
        | Self::Lock(error)
        | Self::Launch(error)
        | Self::Relaunch(error)) = self;
        formatter.write_str(&crate::cli::support::error_text(error))
    }
}

impl std::error::Error for OfferFailure {}

/// Propose l'accueil si `nemo_onboarding::first_run_offer` le demande. Quand
/// l'accueil est suivi, Nemo propose ensuite de relancer la commande d'origine et
/// sort avec le code de la commande relancée, 75 (« Pas maintenant »), 130 (Ctrl+C)
/// ou 2 (relance impossible). Aucune autre erreur ne sort d'ici : un échec de la
/// proposition s'écrit en une ligne et la commande part.
pub(crate) fn offer_onboarding(context: &OfferContext<'_>) -> OfferOutcome {
    let terminal = super::super::output::is_interactive_terminal();
    // Rien à lire ni à proposer hors d'un terminal ni avec `--yes` : la plupart des
    // appels s'arrêtent ici, sans ouvrir l'état de l'accueil.
    if should_skip(terminal, automated_environment(), context) {
        return OfferOutcome::RunCommand;
    }
    let installed = || existing_installation(context.vault_path);
    // L'offre tient déjà le verrou quand l'utilisateur dit oui : elle le passe à
    // l'accueil, qui ne peut pas le reprendre lui-même depuis ce processus.
    let launch = |guard| {
        let store = OnboardingStore::open()?;
        run_onboarding_locked(OnboardingArgs { restart: false }, context.vault_path, &store, guard)
    };
    offer_with(context, &mut Terminal, OnboardingStore::open(), &installed, &launch)
}

/// Vrai quand rien n'est à lire ni à proposer : hors terminal, en mode automatique
/// (`--json`, `--no-interactive`, environnement `CI`) ou avec `--yes`.
fn should_skip(terminal: bool, automated_environment: bool, context: &OfferContext<'_>) -> bool {
    !terminal || context.json || context.no_interactive || automated_environment || context.yes
}

/// La ligne qui dit l'échec : une seule, la cause aplatie.
fn failure_line(failure: &OfferFailure) -> String {
    let cause = one_line(&nemo_core::redact_secrets(&failure.to_string()));
    match failure {
        OfferFailure::Screen(_) => format!(
            "Avertissement : l'accueil n'a pas pu s'afficher ({cause}) ; ta commande continue."
        ),
        OfferFailure::Lock(_) => format!(
            "Avertissement : l'accueil n'a pas pu vérifier qu'il ne tourne pas déjà ({cause}) ; ta commande continue. `NEMO_NO_ONBOARDING=1` le désactive."
        ),
        OfferFailure::Save(_) => format!(
            "Avertissement : ton choix n'a pas pu être enregistré ({cause}) ; l'accueil sera reproposé. `NEMO_NO_ONBOARDING=1` le désactive."
        ),
        OfferFailure::Launch(_) | OfferFailure::Relaunch(_) => format!("erreur: {cause}"),
    }
}

/// [`try_offer`] et ce qu'on fait de ses échecs, sur un écran et un état qu'on peut
/// remplacer. `store` est le résultat de l'ouverture : sans dossier de configuration,
/// la proposition est passée sans rien dire, la commande signalera elle-même ce
/// dossier.
fn offer_with(
    context: &OfferContext<'_>,
    ui: &mut dyn OfferUi,
    store: Result<OnboardingStore>,
    existing_installation: &dyn Fn() -> bool,
    launch: &dyn Fn(nemo_fs::lock::LockGuard) -> Result<OnboardingOutcome>,
) -> OfferOutcome {
    let store = match store {
        Ok(store) => store,
        Err(error) => {
            tracing::warn!(error = %crate::cli::support::error_text(&error), "état de l'accueil inaccessible");
            return OfferOutcome::RunCommand;
        }
    };
    let failure = match try_offer(context, ui, &store, existing_installation, launch) {
        Ok(outcome) => return outcome,
        Err(failure) => failure,
    };
    let (OfferFailure::Screen(error)
    | OfferFailure::Save(error)
    | OfferFailure::Lock(error)
    | OfferFailure::Launch(error)
    | OfferFailure::Relaunch(error)) = &failure;
    // Ctrl+C interrompt la commande comme partout ailleurs ; ce n'est pas un échec
    // de la proposition, et jamais un simple Échap.
    if let Some(code) = interruption_exit_code(error) {
        // Seul un accueil lancé par le « Oui » se reprend avec `nemo onboarding`.
        if matches!(failure, OfferFailure::Launch(_)) {
            ui.show(&super::resume_note()).ok();
        }
        return OfferOutcome::Exit(code);
    }
    match failure {
        // Le « Oui » a été dit : la commande n'est plus lancée, l'échec se dit comme
        // celui de n'importe quelle commande.
        OfferFailure::Launch(_) | OfferFailure::Relaunch(_) => {
            ui.warn(&failure_line(&failure));
            return OfferOutcome::Exit(ExitCode::from(2));
        }
        OfferFailure::Screen(_) | OfferFailure::Save(_) | OfferFailure::Lock(_) => {
            ui.warn(&failure_line(&failure));
        }
    }
    OfferOutcome::RunCommand
}

/// Le corps de la proposition, sur un écran et un état qu'on peut remplacer.
/// `existing_installation` dit si Nemo servait déjà avant l'accueil ; `launch`
/// suit l'accueil quand l'utilisateur le choisit.
fn try_offer(
    context: &OfferContext<'_>,
    ui: &mut dyn OfferUi,
    store: &OnboardingStore,
    existing_installation: &dyn Fn() -> bool,
    launch: &dyn Fn(nemo_fs::lock::LockGuard) -> Result<OnboardingOutcome>,
) -> Result<OfferOutcome, OfferFailure> {
    let OfferContext { command, .. } = *context;
    // Le verrou d'abord, avant de lire (ou de mettre de côté) l'état : tenu ailleurs,
    // un accueil tourne dans un autre terminal, ou dans le processus qui a lancé cette
    // commande (téléchargements enchaînés) ; le fichier dit « en cours », ce qui ne veut
    // pas dire « abandonné ». La garde reste tenue pendant la question : deux terminaux
    // lancés ensemble ne se la posent pas tous les deux.
    //
    // Mais pas avant de savoir qu'une proposition est possible : un coup d'œil en lecture
    // seule écarte d'abord l'accueil terminé ou refusé, un état plus récent et les
    // commandes silencieuses, sans créer ni dossier ni fichier de verrou (un dossier de
    // configuration en lecture seule ne doit pas valoir un avertissement à chaque commande).
    // Un état illisible passe : le mettre de côté demande le verrou.
    let preview = match store.load() {
        store::LoadOutcome::Absent => Some(None),
        store::LoadOutcome::Valid(state) => Some(Some(state)),
        store::LoadOutcome::Newer(_) => return Ok(OfferOutcome::RunCommand),
        store::LoadOutcome::Unreadable { .. } => None,
    };
    if let Some(state) = &preview {
        let probe = LaunchContext {
            terminal: true,
            automated: false,
            assume_yes: context.yes,
            onboarding_running: false,
            command,
            now: Utc::now(),
        };
        if matches!(first_run_offer(state.as_ref(), &probe), FirstRunOffer::Skip) {
            return Ok(OfferOutcome::RunCommand);
        }
    }
    let guard = store.try_lock().map_err(OfferFailure::Lock)?;
    let onboarding_running = guard.is_none();
    let state = if onboarding_running {
        None
    } else {
        match store.resolve(Utc::now()) {
            Resolved::Absent => None,
            Resolved::Valid(state) => Some(state),
            // Écrit par une version plus récente : on n'y touche pas, la commande part.
            Resolved::Newer(_) => return Ok(OfferOutcome::RunCommand),
            // Mis de côté : l'accueil compte comme jamais lancé, il sera reproposé à la
            // prochaine commande ; pas de question dans la même exécution que l'avertissement.
            Resolved::SetAside { notice } => {
                ui.warn(&format!("Avertissement : {notice}"));
                return Ok(OfferOutcome::RunCommand);
            }
            Resolved::Stuck { notice } => {
                ui.warn(&format!("Avertissement : {notice} L'accueil est ignoré cette fois."));
                return Ok(OfferOutcome::RunCommand);
            }
        }
    };
    // `offer_onboarding` a déjà écarté les cas sans terminal ou automatisés ; `yes` est
    // repassé pour que la décision reste celle de `first_run_offer`.
    let launch_context = LaunchContext {
        terminal: true,
        automated: false,
        assume_yes: context.yes,
        onboarding_running,
        command,
        now: Utc::now(),
    };
    let offer = first_run_offer(state.as_ref(), &launch_context);
    let mut model = match offer {
        FirstRunOffer::Skip => return Ok(OfferOutcome::RunCommand),
        // Nemo déjà configuré avant l'arrivée de l'accueil : même proposition, présentée
        // comme une nouveauté qui garde les réglages existants.
        FirstRunOffer::Offer if existing_installation() => {
            let mut model = PresentationModel::with_title("Nemo a maintenant un accueil")
                .with_badge(PresentationBadge::info("Nouveau"));
            model.add_paragraph(
                "L'accueil présente Nemo en quelques pages courtes, puis revoit avec toi chaque fonction : vault, IA, transcription, audio, documents et premier cours.",
            );
            model.add_paragraph(
                "Ta configuration actuelle est gardée : chaque étape montre ce qui est déjà réglé et propose de le garder.",
            );
            model
        }
        FirstRunOffer::Offer => {
            let mut model = PresentationModel::with_title("Bienvenue dans Nemo")
                .with_badge(PresentationBadge::info("Premier lancement"));
            model.add_paragraph(
                "L'accueil te présente Nemo en quelques pages courtes, puis règle avec toi chaque fonction : vault, IA, transcription, audio, documents et premier cours.",
            );
            model.add_paragraph(
                "Tu peux l'interrompre à tout moment : il reprendra là où tu t'es arrêté.",
            );
            model
        }
        FirstRunOffer::Resume(step) => {
            let mut model = PresentationModel::with_title("Reprendre l'accueil ?").with_badge(
                PresentationBadge::info(format!(
                    "Étape {}/{}",
                    step.number(),
                    OnboardingStep::ALL.len()
                )),
            );
            model.add_paragraph(format!(
                "Ton accueil s'est arrêté avant l'étape « {} ».",
                step.title()
            ));
            model
        }
    };
    let postpone_hours = (context.postpone_hours)();
    model.add_paragraph(format!(
        "Si tu commences maintenant, ta commande attend la fin de l'accueil : Nemo te proposera ensuite de la lancer. « Plus tard » la lance tout de suite et repropose l'accueil dans {postpone_hours} h ; `nemo onboarding` le lance quand tu veux.",
    ));
    ui.show(&model).map_err(OfferFailure::Screen)?;
    let choices = [
        if matches!(offer, FirstRunOffer::Resume(_)) {
            "Oui, reprendre l'accueil"
        } else {
            "Oui, commencer l'accueil"
        }
        .to_owned(),
        "Plus tard : lancer ma commande".to_owned(),
        "Ne plus demander".to_owned(),
    ];
    let selected = match ui.choice("Accueil", &choices) {
        Ok(selected) => selected,
        // Échap laisse la question sans réponse : la commande demandée s'exécute, et
        // l'accueil sera proposé à la prochaine.
        Err(error) if is_cancelled(&error) => {
            return Ok(OfferOutcome::RunCommand);
        }
        Err(error) => return Err(OfferFailure::Screen(error)),
    };
    let mut state = state.unwrap_or_default();
    match selected {
        0 => {
            let guard = guard.ok_or_else(|| {
                OfferFailure::Lock(anyhow::anyhow!("le verrou de l'accueil n'est pas tenu"))
            })?;
            // Terminé, en pause (Échap) ou en échec, la commande demandée ne part pas
            // d'elle-même : elle a été résolue avant l'accueil (vault, réglages). Nemo
            // propose de la relancer telle quelle, dans un nouveau processus.
            if let OnboardingOutcome::Failed { step, cause } =
                launch(guard).map_err(OfferFailure::Launch)?
            {
                ui.warn(&OnboardingOutcome::failure_line(step, &cause));
            }
            offer_original_command(context, ui)
        }
        1 => {
            state.postpone(Utc::now(), chrono::Duration::hours(i64::from(postpone_hours)));
            store.save(&state).map_err(OfferFailure::Save)?;
            Ok(OfferOutcome::RunCommand)
        }
        _ => {
            state.dismiss();
            store.save(&state).map_err(OfferFailure::Save)?;
            let mut note = PresentationModel::new();
            note.add_paragraph(
                "C'est noté. L'accueil reste disponible avec `nemo onboarding`, le guide avec `nemo guide`.",
            );
            ui.show(&note).map_err(OfferFailure::Screen)?;
            Ok(OfferOutcome::RunCommand)
        }
    }
}

/// La page « Ta commande » : relancer la commande d'origine, ou y renoncer (code 75).
/// Échap vaut « Pas maintenant » ; Ctrl+C sort avec 130.
fn offer_original_command(
    context: &OfferContext<'_>,
    ui: &mut dyn OfferUi,
) -> Result<OfferOutcome, OfferFailure> {
    let rendered = render_nemo_os(context.original_args, ShellKind::for_hints());
    let mut page = PresentationModel::with_title("Ta commande");
    page.add_paragraph(format!(
        "Tu avais lancé `{rendered}`. Nemo peut la relancer telle quelle, avec les mêmes arguments."
    ));
    ui.show(&page).map_err(OfferFailure::Relaunch)?;
    let choices = ["Lancer maintenant".to_owned(), "Pas maintenant".to_owned()];
    let run_now = match ui.choice("Ta commande", &choices) {
        Ok(selected) => selected == 0,
        Err(error) if is_cancelled(&error) => false,
        Err(error) => return Err(OfferFailure::Relaunch(error)),
    };
    if !run_now {
        let mut note = PresentationModel::new();
        // Une ligne qui contient `<argument>` ne s'exécute pas : on ne la fait pas relancer.
        let again = if rendered.contains("<argument>") {
            "ta commande".to_owned()
        } else {
            format!("`{rendered}`")
        };
        note.add_paragraph(format!(
            "Ta commande n'a pas été lancée : relance {again} quand tu veux."
        ));
        ui.show(&note).map_err(OfferFailure::Relaunch)?;
        return Ok(OfferOutcome::Exit(ExitCode::from(COMMAND_NOT_RUN_EXIT)));
    }
    let outcome = (context.run_command)(context.original_args).map_err(OfferFailure::Relaunch)?;
    Ok(OfferOutcome::Exit(match outcome {
        ChildOutcome::Success => ExitCode::SUCCESS,
        ChildOutcome::Failed(code) => ExitCode::from(u8::try_from(code).unwrap_or(1)),
        ChildOutcome::Interrupted => ExitCode::from(130),
    }))
}

/// Intégration continue, ou proposition désactivée par `NEMO_NO_ONBOARDING`.
fn automated_environment() -> bool {
    let set = |name: &str| {
        std::env::var_os(name).is_some_and(|value| {
            let value = value.to_string_lossy().to_ascii_lowercase();
            !value.is_empty() && value != "0" && value != "false"
        })
    };
    set("CI") || set(NO_ONBOARDING_ENV)
}

/// Un vault ou un fournisseur existe déjà : Nemo servait avant l'accueil. Ne change
/// que le texte de la proposition, jamais la décision de la faire.
fn existing_installation(vault_path: Option<&Path>) -> bool {
    if vault_path.is_some_and(|path| vault_config_file_exists(path).unwrap_or(false)) {
        return true;
    }
    nemo_config::user_config_directory()
        .ok()
        .map(|directory| provider_config_store_in(&directory))
        .and_then(|store| load_provider_registry(&store).ok())
        .is_some_and(|registry| !registry.providers.is_empty())
}

#[cfg(test)]
impl<R: std::io::BufRead, W: std::io::Write> OfferUi for super::super::prompter::Script<R, W> {
    fn show(&mut self, model: &PresentationModel) -> Result<()> {
        super::super::output::render_model_to(&mut self.output, false, model, false)
    }

    fn warn(&mut self, _line: &str) {}
}

#[cfg(test)]
mod tests {
    use super::super::super::prompter::Script;
    use super::*;
    use nemo_onboarding::OnboardingState;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// Un écran qui rejoue le script mais dont la sélection échoue comme demandé.
    struct FailingChoice<'a> {
        script: Script<std::io::Cursor<&'a [u8]>, Vec<u8>>,
        error: Option<anyhow::Error>,
    }

    impl Prompter for FailingChoice<'_> {
        fn line(&mut self, prompt: &str) -> Result<String> {
            self.script.line(prompt)
        }
        fn masked(&mut self, prompt: &str) -> Result<String> {
            self.script.masked(prompt)
        }
        fn notice(&mut self, text: &str) -> Result<()> {
            self.script.notice(text)
        }
        fn yes_no(&mut self, prompt: &str) -> Result<bool> {
            self.script.yes_no(prompt)
        }
        fn choice(&mut self, _prompt: &str, _options: &[String]) -> Result<usize> {
            Err(self.error.take().unwrap_or_else(|| anyhow::anyhow!("déjà consommé")))
        }
    }

    impl OfferUi for FailingChoice<'_> {
        fn show(&mut self, model: &PresentationModel) -> Result<()> {
            self.script.show(model)
        }

        fn warn(&mut self, _line: &str) {}
    }

    fn context() -> OfferContext<'static> {
        OfferContext {
            command: "courses",
            json: false,
            no_interactive: false,
            yes: false,
            vault_path: None,
            postpone_hours: || 24,
            original_args: &[],
            run_command: &|_| Ok(ChildOutcome::Success),
        }
    }

    fn store_in(directory: &tempfile::TempDir) -> OnboardingStore {
        OnboardingStore::at(directory.path().join("onboarding.toml"))
    }

    fn saved(store: &OnboardingStore) -> Option<OnboardingState> {
        match store.load() {
            store::LoadOutcome::Valid(state) => Some(state),
            _ => None,
        }
    }

    #[test]
    fn a_first_launch_shows_the_page_and_the_three_choices() -> TestResult {
        let directory = tempfile::tempdir()?;
        let store = store_in(&directory);
        let mut ui = Script::new("2\n");
        assert_eq!(
            try_offer(&context(), &mut ui, &store, &|| false, &|_| Ok(
                OnboardingOutcome::Completed
            ))?,
            OfferOutcome::RunCommand
        );
        let shown = ui.shown();
        for expected in [
            "Bienvenue dans Nemo",
            "Oui, commencer l'accueil",
            "Plus tard : lancer ma commande",
            "Ne plus demander",
        ] {
            assert!(shown.contains(expected), "{expected} absent de {shown}");
        }
        Ok(())
    }

    #[test]
    fn an_interrupted_onboarding_offers_to_resume() -> TestResult {
        let directory = tempfile::tempdir()?;
        let store = store_in(&directory);
        let mut state = OnboardingState::default();
        state.complete_step(OnboardingStep::Guide);
        store.save(&state)?;
        let mut ui = Script::new("2\n");
        assert_eq!(
            try_offer(&context(), &mut ui, &store, &|| false, &|_| Ok(
                OnboardingOutcome::Completed
            ))?,
            OfferOutcome::RunCommand
        );
        let shown = ui.shown();
        for expected in ["Reprendre l'accueil ?", "Oui, reprendre l'accueil"] {
            assert!(shown.contains(expected), "{expected} absent de {shown}");
        }
        assert!(!shown.contains("Oui, commencer l'accueil"), "{shown}");
        Ok(())
    }

    #[test]
    fn choosing_yes_follows_the_onboarding_then_offers_the_command() -> TestResult {
        let directory = tempfile::tempdir()?;
        let store = store_in(&directory);
        let launched = std::cell::Cell::new(false);
        let mut ui = Script::new("1\n1\n");
        let launch = |_guard| {
            launched.set(true);
            Ok(OnboardingOutcome::Completed)
        };
        assert_eq!(
            try_offer(&context(), &mut ui, &store, &|| false, &launch)?,
            OfferOutcome::Exit(ExitCode::SUCCESS)
        );
        assert!(launched.get());
        assert_eq!(store.load(), store::LoadOutcome::Absent);
        Ok(())
    }

    #[test]
    fn a_paused_onboarding_still_offers_the_command() -> TestResult {
        let directory = tempfile::tempdir()?;
        let store = store_in(&directory);
        let mut ui = Script::new("1\n1\n");
        let launch = |_guard| Ok(OnboardingOutcome::Paused(OnboardingStep::Vault));
        assert_eq!(
            try_offer(&context(), &mut ui, &store, &|| false, &launch)?,
            OfferOutcome::Exit(ExitCode::SUCCESS)
        );
        Ok(())
    }

    #[test]
    fn should_skip_covers_every_reason_to_stay_silent() {
        assert!(!should_skip(true, false, &context()));
        assert!(should_skip(false, false, &context()));
        assert!(should_skip(true, true, &context()));
        assert!(should_skip(true, false, &OfferContext { yes: true, ..context() }));
        assert!(should_skip(true, false, &OfferContext { json: true, ..context() }));
        assert!(should_skip(true, false, &OfferContext { no_interactive: true, ..context() }));
    }

    #[test]
    fn yes_runs_the_command_without_asking_or_saving() -> TestResult {
        let directory = tempfile::tempdir()?;
        let store = store_in(&directory);
        let launched = std::cell::Cell::new(false);
        let launch = |_guard| {
            launched.set(true);
            Ok(OnboardingOutcome::Completed)
        };
        let mut ui = Script::new("");
        let with_yes = OfferContext { yes: true, ..context() };
        assert_eq!(
            try_offer(&with_yes, &mut ui, &store, &|| false, &launch)?,
            OfferOutcome::RunCommand
        );
        assert!(ui.shown().is_empty(), "{}", ui.shown());
        assert!(!launched.get());
        assert_eq!(store.load(), store::LoadOutcome::Absent);
        assert!(!directory.path().join("onboarding.toml").exists());
        // Sans `--yes`, la même commande propose bien l'accueil : `--quiet` n'a pas de
        // champ ici, il ne change donc rien à la proposition.
        let mut asking = Script::new("2\n");
        try_offer(&context(), &mut asking, &store, &|| false, &|_| {
            Ok(OnboardingOutcome::Completed)
        })?;
        assert!(asking.shown().contains("Bienvenue dans Nemo"));
        Ok(())
    }

    #[test]
    fn later_postpones_and_saves() -> TestResult {
        let directory = tempfile::tempdir()?;
        let store = store_in(&directory);
        let mut ui = Script::new("2\n");
        assert_eq!(
            try_offer(&context(), &mut ui, &store, &|| false, &|_| Ok(
                OnboardingOutcome::Completed
            ))?,
            OfferOutcome::RunCommand
        );
        let mut expected = OnboardingState::default();
        expected.postpone(Utc::now(), chrono::Duration::hours(24));
        let state = saved(&store).ok_or("état non enregistré")?;
        assert_eq!(state.status, expected.status);
        assert!(!ui.shown().contains("C'est noté"));
        Ok(())
    }

    /// Le délai annoncé et le délai appliqué sont celui de la configuration.
    #[test]
    fn the_configured_delay_is_told_and_applied() -> TestResult {
        let directory = tempfile::tempdir()?;
        let store = store_in(&directory);
        let mut ui = Script::new("2\n");
        let context = OfferContext { postpone_hours: || 72, ..context() };
        let before = Utc::now();
        try_offer(&context, &mut ui, &store, &|| false, &|_| Ok(OnboardingOutcome::Completed))?;
        assert!(ui.shown().contains("repropose l'accueil dans 72 h"), "{}", ui.shown());
        assert!(!ui.shown().contains("24 h"));
        let until = saved(&store).and_then(|state| state.postponed_until).ok_or("délai")?;
        assert!(until >= before + chrono::Duration::hours(72));
        assert!(until <= Utc::now() + chrono::Duration::hours(72));
        Ok(())
    }

    fn values(value: &str) -> std::collections::BTreeMap<String, String> {
        [(POSTPONE_HOURS_KEY.to_owned(), value.to_owned())].into()
    }

    #[test]
    fn the_user_delay_wins_and_invalid_values_fall_back_to_the_shipped_one() {
        assert_eq!(postpone_hours_from(Some(&values("72"))), 72);
        assert_eq!(postpone_hours_from(Some(&values("0"))), 24);
        assert_eq!(postpone_hours_from(Some(&values("abc"))), 24);
        assert_eq!(postpone_hours_from(Some(&values("100000"))), 24);
        assert_eq!(postpone_hours_from(Some(&std::collections::BTreeMap::new())), 24);
        assert_eq!(postpone_hours_from(None), 24);
    }

    #[test]
    fn the_delay_is_read_from_the_defaults_file_and_falls_back_when_unreadable() -> TestResult {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("defaults.toml");
        assert_eq!(postpone_hours_in(&path), 24, "fichier absent");
        std::fs::write(
            &path,
            "schema_version = 2\n[values]\n\"onboarding.postpone_hours\" = \"72\"\n",
        )?;
        assert_eq!(postpone_hours_in(&path), 72);
        std::fs::write(&path, "ceci n'est pas du toml [")?;
        assert_eq!(postpone_hours_in(&path), 24, "fichier illisible");
        std::fs::write(
            &path,
            "schema_version = 2\n[values]\n\"onboarding.postpone_hours\" = \"0\"\n",
        )?;
        assert_eq!(postpone_hours_in(&path), 24, "valeur refusée");
        Ok(())
    }

    #[test]
    fn never_ask_again_dismisses_saves_and_says_where_to_find_the_guide() -> TestResult {
        let directory = tempfile::tempdir()?;
        let store = store_in(&directory);
        let mut ui = Script::new("3\n");
        assert_eq!(
            try_offer(&context(), &mut ui, &store, &|| false, &|_| Ok(
                OnboardingOutcome::Completed
            ))?,
            OfferOutcome::RunCommand
        );
        let mut expected = OnboardingState::default();
        expected.dismiss();
        assert_eq!(saved(&store).ok_or("état non enregistré")?.status, expected.status);
        assert!(ui.shown().contains("C'est noté"));
        Ok(())
    }

    #[test]
    fn an_existing_installation_gets_the_keep_your_settings_wording() -> TestResult {
        let directory = tempfile::tempdir()?;
        let mut ui = Script::new("2\n");
        try_offer(&context(), &mut ui, &store_in(&directory), &|| true, &|_| {
            Ok(OnboardingOutcome::Completed)
        })?;
        let shown = ui.shown();
        assert!(shown.contains("Nemo a maintenant un accueil"), "{shown}");
        assert!(!shown.contains("Bienvenue dans Nemo"), "{shown}");
        Ok(())
    }

    #[test]
    fn a_dismissed_offer_asks_nothing() -> TestResult {
        let directory = tempfile::tempdir()?;
        let store = store_in(&directory);
        let mut state = OnboardingState::default();
        state.dismiss();
        store.save(&state)?;
        let mut ui = Script::new("");
        assert_eq!(
            try_offer(&context(), &mut ui, &store, &|| false, &|_| Ok(
                OnboardingOutcome::Completed
            ))?,
            OfferOutcome::RunCommand
        );
        assert_eq!(ui.shown(), "");
        Ok(())
    }

    #[test]
    fn escape_leaves_the_question_unanswered_and_saves_nothing() -> TestResult {
        let directory = tempfile::tempdir()?;
        let store = store_in(&directory);
        let mut ui = FailingChoice {
            script: Script::new(""),
            error: Some(super::super::super::interactions::SelectionCancelled.into()),
        };
        assert_eq!(
            try_offer(&context(), &mut ui, &store, &|| false, &|_| Ok(
                OnboardingOutcome::Completed
            ))?,
            OfferOutcome::RunCommand
        );
        assert_eq!(store.load(), store::LoadOutcome::Absent);
        Ok(())
    }

    /// Un magasin lisible (aucun fichier) mais dont le dossier refuse toute écriture ;
    /// `None` si les droits ne l'empêchent pas (exécution en administrateur).
    #[cfg(unix)]
    fn unwritable_store(directory: &tempfile::TempDir) -> Result<Option<OnboardingStore>> {
        use std::os::unix::fs::PermissionsExt;
        let folder = directory.path().join("config");
        std::fs::create_dir(&folder)?;
        // Le verrou existe déjà (un fichier qu'on peut ouvrir dans un dossier fermé) :
        // seule l'écriture de l'état échoue.
        std::fs::write(folder.join("onboarding.lock"), "")?;
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o555))?;
        if std::fs::write(folder.join("sonde"), "x").is_ok() {
            return Ok(None);
        }
        Ok(Some(OnboardingStore::at(folder.join("onboarding.toml"))))
    }

    /// Un écran dont l'affichage échoue.
    struct FailingShow(Script<std::io::Cursor<&'static [u8]>, Vec<u8>>);

    impl Prompter for FailingShow {
        fn line(&mut self, prompt: &str) -> Result<String> {
            self.0.line(prompt)
        }
        fn masked(&mut self, prompt: &str) -> Result<String> {
            self.0.masked(prompt)
        }
        fn notice(&mut self, text: &str) -> Result<()> {
            self.0.notice(text)
        }
        fn yes_no(&mut self, prompt: &str) -> Result<bool> {
            self.0.yes_no(prompt)
        }
        fn choice(&mut self, prompt: &str, options: &[String]) -> Result<usize> {
            self.0.choice(prompt, options)
        }
    }

    impl OfferUi for FailingShow {
        fn show(&mut self, _model: &PresentationModel) -> Result<()> {
            Err(anyhow::anyhow!("écran fermé\nsur deux lignes"))
        }

        fn warn(&mut self, _line: &str) {}
    }

    /// Enveloppe un écran et garde chaque ligne d'avertissement dite.
    struct Recording<'a> {
        inner: &'a mut dyn OfferUi,
        warnings: Vec<String>,
    }

    impl Prompter for Recording<'_> {
        fn line(&mut self, prompt: &str) -> Result<String> {
            self.inner.line(prompt)
        }
        fn masked(&mut self, prompt: &str) -> Result<String> {
            self.inner.masked(prompt)
        }
        fn notice(&mut self, text: &str) -> Result<()> {
            self.inner.notice(text)
        }
        fn yes_no(&mut self, prompt: &str) -> Result<bool> {
            self.inner.yes_no(prompt)
        }
        fn choice(&mut self, prompt: &str, options: &[String]) -> Result<usize> {
            self.inner.choice(prompt, options)
        }
    }

    impl OfferUi for Recording<'_> {
        fn show(&mut self, model: &PresentationModel) -> Result<()> {
            self.inner.show(model)
        }

        fn warn(&mut self, line: &str) {
            self.warnings.push(line.to_owned());
        }
    }

    /// Joue l'offre et rend ce qu'elle décide avec les lignes qu'elle a dites.
    fn warnings_of(
        ui: &mut dyn OfferUi,
        store: Result<OnboardingStore>,
        launch: &dyn Fn(nemo_fs::lock::LockGuard) -> Result<OnboardingOutcome>,
    ) -> (OfferOutcome, Vec<String>) {
        let mut recording = Recording { inner: ui, warnings: Vec::new() };
        let outcome = offer_with(&context(), &mut recording, store, &|| false, launch);
        (outcome, recording.warnings)
    }

    #[cfg(unix)]
    #[test]
    fn a_failed_save_says_exactly_one_warning_line() -> TestResult {
        for answer in ["2\n", "3\n"] {
            let directory = tempfile::tempdir()?;
            let Some(store) = unwritable_store(&directory)? else {
                return Ok(());
            };
            let (outcome, warnings) = warnings_of(&mut Script::new(answer), Ok(store), &|_| {
                Ok(OnboardingOutcome::Completed)
            });
            assert_eq!(outcome, OfferOutcome::RunCommand);
            assert_eq!(warnings.len(), 1, "{warnings:?}");
            assert!(
                warnings[0].starts_with("Avertissement : ton choix n'a pas pu"),
                "{warnings:?}"
            );
        }
        Ok(())
    }

    /// Un accueil tourne ailleurs : le verrou est tenu, la proposition se tait.
    #[test]
    fn a_held_lock_hides_the_offer_without_a_word_even_for_a_resumable_or_corrupt_state()
    -> TestResult {
        for content in
            [None, Some("status = \"in_progress\"\nschema_version = 1\n"), Some("pas du toml {")]
        {
            let directory = tempfile::tempdir()?;
            let store = store_in(&directory);
            if let Some(content) = content {
                std::fs::write(directory.path().join("onboarding.toml"), content)?;
            }
            let _held = store.try_lock()?.ok_or("verrou libre")?;
            let launched = std::cell::Cell::new(false);
            let launch = |_guard| {
                launched.set(true);
                Ok(OnboardingOutcome::Completed)
            };
            let mut ui = Script::new("");
            let (outcome, warnings) = warnings_of(&mut ui, Ok(store), &launch);
            assert_eq!(outcome, OfferOutcome::RunCommand);
            assert!(warnings.is_empty(), "{warnings:?}");
            assert!(ui.shown().is_empty(), "{}", ui.shown());
            assert!(!launched.get());
            // L'état est intact : rien n'est mis de côté ni écrit.
            let entries = std::fs::read_dir(directory.path())?.count();
            assert_eq!(entries, usize::from(content.is_some()) + 1);
        }
        Ok(())
    }

    /// Rien à proposer : ni dossier ni verrou créés, ni avertissement, même si le
    /// dossier de configuration refuse l'écriture.
    #[cfg(unix)]
    #[test]
    fn nothing_to_offer_touches_no_lock_even_in_an_unwritable_folder() -> TestResult {
        use std::os::unix::fs::PermissionsExt;
        let completed = "status = \"completed\"\nschema_version = 1\n";
        let dismissed = "status = \"dismissed\"\nschema_version = 1\n";
        for content in [completed, dismissed, "schema_version = 999\n"] {
            let directory = tempfile::tempdir()?;
            let folder = directory.path().join("config");
            std::fs::create_dir(&folder)?;
            std::fs::write(folder.join("onboarding.toml"), content)?;
            std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o555))?;
            if std::fs::write(folder.join("sonde"), "x").is_ok() {
                return Ok(());
            }
            let store = OnboardingStore::at(folder.join("onboarding.toml"));
            let mut ui = Script::new("");
            let (outcome, warnings) =
                warnings_of(&mut ui, Ok(store), &|_| Ok(OnboardingOutcome::Completed));
            assert_eq!(outcome, OfferOutcome::RunCommand);
            assert!(warnings.is_empty(), "{warnings:?}");
            assert!(ui.shown().is_empty());
            assert!(!folder.join("onboarding.lock").exists());
        }
        Ok(())
    }

    /// Une commande silencieuse ne prend pas non plus le verrou.
    #[test]
    fn a_quiet_command_takes_no_lock() -> TestResult {
        let directory = tempfile::tempdir()?;
        let store = store_in(&directory);
        let quiet = OfferContext { command: "onboarding", ..context() };
        let outcome = try_offer(&quiet, &mut Script::new(""), &store, &|| false, &|_| {
            Ok(OnboardingOutcome::Completed)
        })?;
        assert_eq!(outcome, OfferOutcome::RunCommand);
        assert!(!directory.path().join("onboarding.lock").exists());
        Ok(())
    }

    #[test]
    fn saying_yes_hands_the_held_lock_to_the_onboarding_and_frees_it_afterwards() -> TestResult {
        let directory = tempfile::tempdir()?;
        let store = store_in(&directory);
        let mut ui = Script::new("1\n2\n");
        let probe = store_in(&directory);
        let during = std::cell::Cell::new(None);
        let launch = |_guard| {
            during.set(Some(probe.try_lock()?.is_none()));
            Ok(OnboardingOutcome::Completed)
        };
        assert_eq!(
            try_offer(&context(), &mut ui, &store, &|| false, &launch)?,
            OfferOutcome::Exit(ExitCode::from(COMMAND_NOT_RUN_EXIT))
        );
        assert_eq!(during.get(), Some(true), "le verrou doit être tenu pendant l'accueil");
        assert!(store.try_lock()?.is_some(), "le verrou doit être libéré ensuite");
        Ok(())
    }

    #[test]
    fn answering_later_frees_the_lock_for_the_next_command() -> TestResult {
        let directory = tempfile::tempdir()?;
        let store = store_in(&directory);
        try_offer(&context(), &mut Script::new("2\n"), &store, &|| false, &|_| {
            Ok(OnboardingOutcome::Completed)
        })?;
        assert!(store.try_lock()?.is_some());
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn an_unusable_lock_says_one_warning_line_and_runs_the_command() -> TestResult {
        let directory = tempfile::tempdir()?;
        let target = directory.path().join("ailleurs");
        std::fs::write(&target, "")?;
        std::os::unix::fs::symlink(&target, directory.path().join("onboarding.lock"))?;
        let (outcome, warnings) =
            warnings_of(&mut Script::new("2\n"), Ok(store_in(&directory)), &|_| {
                Ok(OnboardingOutcome::Completed)
            });
        assert_eq!(outcome, OfferOutcome::RunCommand);
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].starts_with("Avertissement : l'accueil n'a pas pu vérifier"));
        Ok(())
    }

    #[test]
    fn a_failing_screen_says_exactly_one_warning_line() -> TestResult {
        let directory = tempfile::tempdir()?;
        let mut ui = FailingShow(Script::new("2\n"));
        let (outcome, warnings) =
            warnings_of(&mut ui, Ok(store_in(&directory)), &|_| Ok(OnboardingOutcome::Completed));
        assert_eq!(outcome, OfferOutcome::RunCommand);
        assert_eq!(
            warnings,
            [
                "Avertissement : l'accueil n'a pas pu s'afficher (écran fermé sur deux lignes) ; ta commande continue."
            ]
        );
        Ok(())
    }

    #[test]
    fn a_failed_onboarding_says_one_error_line_and_exits_2() -> TestResult {
        let directory = tempfile::tempdir()?;
        let launch = |_guard| Err(anyhow::anyhow!("étape en échec"));
        let (outcome, warnings) =
            warnings_of(&mut Script::new("1\n"), Ok(store_in(&directory)), &launch);
        assert_eq!(outcome, OfferOutcome::Exit(ExitCode::from(2)));
        assert_eq!(warnings, ["erreur: étape en échec"]);
        Ok(())
    }

    #[test]
    fn escape_ctrl_c_and_an_unreachable_folder_say_nothing() -> TestResult {
        let directory = tempfile::tempdir()?;
        let mut escape = FailingChoice {
            script: Script::new(""),
            error: Some(super::super::super::interactions::SelectionCancelled.into()),
        };
        let (outcome, warnings) = warnings_of(&mut escape, Ok(store_in(&directory)), &|_| {
            Ok(OnboardingOutcome::Completed)
        });
        assert_eq!(outcome, OfferOutcome::RunCommand);
        assert!(warnings.is_empty(), "{warnings:?}");

        let mut interrupt = FailingChoice {
            script: Script::new(""),
            error: Some(nemo_shutdown::Interrupted.into()),
        };
        let (outcome, warnings) = warnings_of(&mut interrupt, Ok(store_in(&directory)), &|_| {
            Ok(OnboardingOutcome::Completed)
        });
        assert_eq!(outcome, OfferOutcome::Exit(ExitCode::from(130)));
        assert!(warnings.is_empty(), "{warnings:?}");

        let (outcome, warnings) =
            warnings_of(&mut Script::new(""), Err(anyhow::anyhow!("pas de dossier")), &|_| {
                Ok(OnboardingOutcome::Completed)
            });
        assert_eq!(outcome, OfferOutcome::RunCommand);
        assert!(warnings.is_empty(), "{warnings:?}");
        Ok(())
    }

    #[test]
    fn a_quiet_offer_says_nothing() -> TestResult {
        let directory = tempfile::tempdir()?;
        let (outcome, warnings) =
            warnings_of(&mut Script::new("2\n"), Ok(store_in(&directory)), &|_| {
                Ok(OnboardingOutcome::Completed)
            });
        assert_eq!(outcome, OfferOutcome::RunCommand);
        assert!(warnings.is_empty(), "{warnings:?}");
        Ok(())
    }

    fn run_offer(ui: &mut dyn OfferUi, store: Result<OnboardingStore>) -> OfferOutcome {
        offer_with(&context(), ui, store, &|| false, &|_| Ok(OnboardingOutcome::Completed))
    }

    #[cfg(unix)]
    #[test]
    fn a_failed_save_after_later_still_runs_the_command() -> TestResult {
        let directory = tempfile::tempdir()?;
        let mut ui = Script::new("2\n");
        let Some(store) = unwritable_store(&directory)? else {
            return Ok(());
        };
        let failure = try_offer(&context(), &mut ui, &store, &|| false, &|_| {
            Ok(OnboardingOutcome::Completed)
        });
        assert!(matches!(failure, Err(OfferFailure::Save(_))));
        let mut ui = Script::new("2\n");
        assert_eq!(run_offer(&mut ui, Ok(store)), OfferOutcome::RunCommand);
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn a_failed_save_after_never_ask_again_says_nothing_was_noted() -> TestResult {
        let directory = tempfile::tempdir()?;
        let Some(store) = unwritable_store(&directory)? else {
            return Ok(());
        };
        let mut ui = Script::new("3\n");
        let failure = try_offer(&context(), &mut ui, &store, &|| false, &|_| {
            Ok(OnboardingOutcome::Completed)
        });
        assert!(matches!(failure, Err(OfferFailure::Save(_))));
        assert!(!ui.shown().contains("C'est noté"), "{}", ui.shown());
        let mut ui = Script::new("3\n");
        assert_eq!(run_offer(&mut ui, Ok(store)), OfferOutcome::RunCommand);
        Ok(())
    }

    #[test]
    fn a_failing_screen_runs_the_command() -> TestResult {
        let directory = tempfile::tempdir()?;
        let mut ui = FailingShow(Script::new("2\n"));
        let failure = try_offer(&context(), &mut ui, &store_in(&directory), &|| false, &|_| {
            Ok(OnboardingOutcome::Completed)
        });
        assert!(matches!(failure, Err(OfferFailure::Screen(_))));
        assert_eq!(run_offer(&mut ui, Ok(store_in(&directory))), OfferOutcome::RunCommand);
        Ok(())
    }

    #[test]
    fn a_choice_failure_other_than_escape_runs_the_command_without_saving() -> TestResult {
        let directory = tempfile::tempdir()?;
        let store = store_in(&directory);
        let mut ui = FailingChoice {
            script: Script::new(""),
            error: Some(anyhow::anyhow!("entrée fermée")),
        };
        assert_eq!(run_offer(&mut ui, Ok(store_in(&directory))), OfferOutcome::RunCommand);
        assert_eq!(store.load(), store::LoadOutcome::Absent);
        Ok(())
    }

    #[test]
    fn an_unreachable_state_folder_skips_the_offer_without_asking() {
        let mut ui = Script::new("");
        assert_eq!(
            run_offer(&mut ui, Err(anyhow::anyhow!("pas de dossier"))),
            OfferOutcome::RunCommand
        );
        assert_eq!(ui.shown(), "");
    }

    #[test]
    fn ctrl_c_at_the_offer_exits_130_and_is_not_an_escape() -> TestResult {
        let directory = tempfile::tempdir()?;
        let store = store_in(&directory);
        let mut ui = FailingChoice {
            script: Script::new(""),
            error: Some(nemo_shutdown::Interrupted.into()),
        };
        let failure = try_offer(&context(), &mut ui, &store, &|| false, &|_| {
            Ok(OnboardingOutcome::Completed)
        });
        assert!(
            matches!(&failure, Err(OfferFailure::Screen(error)) if error.is::<nemo_shutdown::Interrupted>())
        );
        let mut ui = FailingChoice {
            script: Script::new(""),
            error: Some(nemo_shutdown::Interrupted.into()),
        };
        assert_eq!(
            run_offer(&mut ui, Ok(store_in(&directory))),
            OfferOutcome::Exit(ExitCode::from(130))
        );
        assert_eq!(store.load(), store::LoadOutcome::Absent);
        Ok(())
    }

    #[test]
    fn ctrl_c_during_the_followed_onboarding_exits_130() -> TestResult {
        let directory = tempfile::tempdir()?;
        let store = store_in(&directory);
        let mut ui = Script::new("1\n");
        let launch =
            |_guard| Err(anyhow::Error::from(nemo_shutdown::Interrupted).context("accueil"));
        assert_eq!(
            offer_with(&context(), &mut ui, Ok(store), &|| false, &launch),
            OfferOutcome::Exit(ExitCode::from(130))
        );
        // La note de reprise s'écrit une fois, ici, pas dans le déroulé de l'accueil.
        assert_eq!(ui.shown().matches("`nemo onboarding` le reprend là").count(), 1);
        Ok(())
    }

    #[test]
    fn ctrl_c_at_the_offer_screen_adds_no_resume_note() -> TestResult {
        let directory = tempfile::tempdir()?;
        let mut ui = FailingChoice {
            script: Script::new(""),
            error: Some(nemo_shutdown::Interrupted.into()),
        };
        assert_eq!(
            run_offer(&mut ui, Ok(store_in(&directory))),
            OfferOutcome::Exit(ExitCode::from(130))
        );
        assert!(!ui.script.shown().contains("le reprend là"));
        Ok(())
    }

    /// Ce que [`command_page`] rend : décision, avertissements, écran, relances.
    type PageRun = (OfferOutcome, Vec<String>, String, Vec<Vec<OsString>>);

    /// Joue l'offre jusqu'à la page « Ta commande » avec `answers` ; rend la décision, les
    /// lignes d'avertissement, ce qui a été affiché et les relances demandées.
    fn command_page(
        answers: &str,
        launch_outcome: OnboardingOutcome,
        child: Result<ChildOutcome, &str>,
    ) -> Result<PageRun, Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let original = [OsString::from("--vault"), OsString::from("mon vault"), "courses".into()];
        let calls = std::cell::RefCell::new(Vec::new());
        let run = |arguments: &[OsString]| {
            calls.borrow_mut().push(arguments.to_vec());
            child.as_ref().map(|outcome| *outcome).map_err(|message| anyhow::anyhow!("{message}"))
        };
        let context = OfferContext { original_args: &original, run_command: &run, ..context() };
        let mut script = Script::new(answers);
        let mut recording = Recording { inner: &mut script, warnings: Vec::new() };
        let outcome =
            offer_with(&context, &mut recording, Ok(store_in(&directory)), &|| false, &|_| {
                Ok(launch_outcome.clone())
            });
        let warnings = recording.warnings;
        let shown = script.shown();
        Ok((outcome, warnings, shown, calls.into_inner()))
    }

    #[test]
    fn launching_the_command_reruns_the_exact_arguments_and_returns_the_child_code() -> TestResult {
        let (outcome, _, shown, calls) =
            command_page("1\n1\n", OnboardingOutcome::Completed, Ok(ChildOutcome::Success))?;
        assert_eq!(outcome, OfferOutcome::Exit(ExitCode::SUCCESS));
        assert_eq!(
            calls,
            vec![vec![
                OsString::from("--vault"),
                OsString::from("mon vault"),
                OsString::from("courses")
            ]]
        );
        assert!(shown.contains("Ta commande"), "{shown}");
        assert!(shown.contains("`nemo --vault 'mon vault' courses`"), "{shown}");
        let (outcome, ..) =
            command_page("1\n1\n", OnboardingOutcome::Completed, Ok(ChildOutcome::Failed(3)))?;
        assert_eq!(outcome, OfferOutcome::Exit(ExitCode::from(3)));
        for code in [256, -1] {
            let (outcome, ..) = command_page(
                "1\n1\n",
                OnboardingOutcome::Completed,
                Ok(ChildOutcome::Failed(code)),
            )?;
            assert_eq!(outcome, OfferOutcome::Exit(ExitCode::from(1)));
        }
        let (outcome, ..) =
            command_page("1\n1\n", OnboardingOutcome::Completed, Ok(ChildOutcome::Interrupted))?;
        assert_eq!(outcome, OfferOutcome::Exit(ExitCode::from(130)));
        Ok(())
    }

    #[test]
    fn not_now_and_escape_exit_75_and_never_run_the_command() -> TestResult {
        let (outcome, _, shown, calls) =
            command_page("1\n2\n", OnboardingOutcome::Completed, Ok(ChildOutcome::Success))?;
        assert_eq!(outcome, OfferOutcome::Exit(ExitCode::from(75)));
        assert!(calls.is_empty());
        assert!(
            shown.contains(
                "Ta commande n'a pas été lancée : relance `nemo --vault 'mon vault' courses` quand tu veux."
            ),
            "{shown}"
        );
        // Échap à la page « Ta commande » vaut « Pas maintenant ».
        let mut ui = FailingChoice {
            script: Script::new(""),
            error: Some(anyhow::Error::from(super::super::super::interactions::SelectionCancelled)),
        };
        let outcome = offer_original_command(&context(), &mut ui);
        assert_eq!(outcome.ok(), Some(OfferOutcome::Exit(ExitCode::from(75))));
        Ok(())
    }

    #[test]
    fn declining_never_tells_the_user_to_rerun_a_placeholder_command() {
        let original = [OsString::from("note"), OsString::from("a\u{7}b")];
        let context = OfferContext { original_args: &original, ..context() };
        let mut script = Script::new("2\n");
        let outcome = offer_original_command(&context, &mut script);
        assert_eq!(outcome.ok(), Some(OfferOutcome::Exit(ExitCode::from(75))));
        let shown = script.shown();
        assert!(shown.contains("relance ta commande quand tu veux."), "{shown}");
        assert!(!shown.contains("relance `"), "{shown}");
    }

    #[test]
    fn a_failed_onboarding_says_where_it_stopped_then_still_asks() -> TestResult {
        let failed =
            OnboardingOutcome::Failed { step: OnboardingStep::Vault, cause: "disque plein".into() };
        let (outcome, warnings, shown, calls) =
            command_page("1\n2\n", failed, Ok(ChildOutcome::Success))?;
        assert_eq!(outcome, OfferOutcome::Exit(ExitCode::from(75)));
        assert!(calls.is_empty());
        assert_eq!(
            warnings,
            vec![format!(
                "L'accueil s'est arrêté à l'étape « {} » : disque plein. `nemo onboarding` le reprend là.",
                OnboardingStep::Vault.title()
            )]
        );
        assert!(shown.contains("Ta commande"), "{shown}");
        Ok(())
    }

    #[test]
    fn an_interrupted_onboarding_exits_130_without_the_command_question() -> TestResult {
        let directory = tempfile::tempdir()?;
        let mut ui = Script::new("1\n");
        let launch = |_guard| Err(anyhow::Error::from(nemo_shutdown::Interrupted));
        assert_eq!(
            offer_with(&context(), &mut ui, Ok(store_in(&directory)), &|| false, &launch),
            OfferOutcome::Exit(ExitCode::from(130))
        );
        assert!(!ui.shown().contains("Ta commande"), "{}", ui.shown());
        Ok(())
    }

    #[test]
    fn ctrl_c_at_the_command_page_exits_130_without_a_resume_note() -> TestResult {
        let directory = tempfile::tempdir()?;
        let ui = FailingChoice { script: Script::new("1\n"), error: None };
        // Le premier choix passe par le script, le second échoue en Ctrl+C.
        struct Then<'a>(FailingChoice<'a>, bool);
        impl Prompter for Then<'_> {
            fn line(&mut self, p: &str) -> Result<String> {
                self.0.line(p)
            }
            fn masked(&mut self, p: &str) -> Result<String> {
                self.0.masked(p)
            }
            fn notice(&mut self, t: &str) -> Result<()> {
                self.0.notice(t)
            }
            fn yes_no(&mut self, p: &str) -> Result<bool> {
                self.0.yes_no(p)
            }
            fn choice(&mut self, p: &str, o: &[String]) -> Result<usize> {
                if std::mem::replace(&mut self.1, true) {
                    Err(nemo_shutdown::Interrupted.into())
                } else {
                    self.0.script.choice(p, o)
                }
            }
        }
        impl OfferUi for Then<'_> {
            fn show(&mut self, model: &PresentationModel) -> Result<()> {
                self.0.show(model)
            }
            fn warn(&mut self, _line: &str) {}
        }
        let mut then = Then(ui, false);
        let outcome =
            offer_with(&context(), &mut then, Ok(store_in(&directory)), &|| false, &|_| {
                Ok(OnboardingOutcome::Completed)
            });
        assert_eq!(outcome, OfferOutcome::Exit(ExitCode::from(130)));
        assert!(!then.0.script.shown().contains("Accueil interrompu"));
        Ok(())
    }

    #[test]
    fn a_relaunch_that_cannot_start_exits_2_with_the_cause() -> TestResult {
        let (outcome, warnings, ..) =
            command_page("1\n1\n", OnboardingOutcome::Completed, Err("exécutable introuvable"))?;
        assert_eq!(outcome, OfferOutcome::Exit(ExitCode::from(2)));
        assert_eq!(warnings, vec!["erreur: exécutable introuvable".to_owned()]);
        Ok(())
    }

    #[test]
    fn a_failed_onboarding_exits_2_like_a_failed_command() -> TestResult {
        let directory = tempfile::tempdir()?;
        let mut ui = Script::new("1\n");
        let launch = |_guard| Err(anyhow::anyhow!("étape en échec"));
        assert_eq!(
            offer_with(&context(), &mut ui, Ok(store_in(&directory)), &|| false, &launch),
            OfferOutcome::Exit(ExitCode::from(2))
        );
        Ok(())
    }

    #[test]
    fn escape_and_ctrl_c_are_different_keys_for_the_offer() {
        use super::super::super::interactions::SelectionCancelled;
        let escape = anyhow::Error::from(SelectionCancelled);
        let interrupt = anyhow::Error::from(nemo_shutdown::Interrupted);
        assert!(interruption_exit_code(&escape).is_none());
        assert!(interruption_exit_code(&interrupt).is_some());
        assert!(!interrupt.chain().any(|cause| cause.is::<SelectionCancelled>()));
    }

    #[test]
    fn each_failure_has_one_warning_line_naming_its_cause() {
        let screen = OfferFailure::Screen(anyhow::anyhow!("écran fermé\nsur deux lignes"));
        let save = OfferFailure::Save(anyhow::anyhow!("disque plein").context("écriture"));
        let screen = failure_line(&screen);
        let save = failure_line(&save);
        assert_eq!(
            screen,
            "Avertissement : l'accueil n'a pas pu s'afficher (écran fermé sur deux lignes) ; ta commande continue."
        );
        assert!(save.contains("écriture: disque plein"), "{save}");
        assert!(save.contains("`NEMO_NO_ONBOARDING=1`"), "{save}");
        assert!(!screen.contains('\n') && !save.contains('\n'));
    }
}
