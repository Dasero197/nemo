//! `nemo onboarding` : le guide, chaque section de `nemo setup`, puis la commande
//! finale des téléchargements. L'état est enregistré après chaque étape : une
//! interruption (Ctrl+C) ou une pause (Échap) reprend à l'étape interrompue.
use super::*;

use nemo_onboarding::{OnboardingState, OnboardingStatus, OnboardingStep, guide_pages};

/// `--restart` : un état valide est remplacé ; un état plus récent ou illisible est
/// d'abord mis de côté, pour ne jamais perdre ses octets.
pub(super) fn restart_state(store: &OnboardingStore) -> Result<Option<OnboardingState>> {
    match store.load() {
        LoadOutcome::Absent | LoadOutcome::Valid(_) => {}
        LoadOutcome::Newer(_) => {
            return settle(
                store.set_aside(Utc::now(), "venait d'une version plus récente de Nemo"),
            );
        }
        LoadOutcome::Unreadable { .. } => {
            return settle(store.set_aside(Utc::now(), "était illisible"));
        }
    }
    Ok(Some(OnboardingState::default()))
}

/// Reprise : l'état enregistré, ou un état neuf quand il n'y en a pas ou qu'il a été
/// mis de côté. `None` quand l'accueil ne doit pas continuer (état plus récent).
pub(super) fn resume_state(store: &OnboardingStore) -> Result<Option<OnboardingState>> {
    match store.resolve(Utc::now()) {
        Resolved::Valid(state) => Ok(Some(state)),
        Resolved::Newer(_) => {
            let mut note = PresentationModel::new();
            note.add_paragraph(
                "Cet état vient d'une version plus récente de Nemo : mets Nemo à jour, ou `nemo onboarding --restart` pour recommencer.",
            );
            emit_presentation(false, &note)?;
            Ok(None)
        }
        other => settle(other),
    }
}

/// Ce qui suit un fichier d'état absent, mis de côté ou bloqué.
fn settle(resolved: Resolved) -> Result<Option<OnboardingState>> {
    match resolved {
        Resolved::Absent => Ok(Some(OnboardingState::default())),
        Resolved::SetAside { notice } => {
            crate::nemo_eprintln!("Avertissement : {notice}");
            Ok(Some(OnboardingState::default()))
        }
        Resolved::Stuck { notice } => bail!("{notice}"),
        Resolved::Valid(state) => Ok(Some(state)),
        Resolved::Newer(_) => Ok(None),
    }
}

/// Comment l'accueil s'est arrêté sans erreur.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum OnboardingOutcome {
    /// Toutes les étapes ont été faites, ou il n'y avait rien à faire.
    Completed,
    /// Échap : l'accueil est en pause avant cette étape, que `nemo onboarding` reprend.
    Paused(OnboardingStep),
    /// Une étape a échoué : l'état dit « en cours » à cette étape, que `nemo onboarding`
    /// reprend. `cause` est la chaîne d'erreurs aplatie, non expurgée.
    Failed { step: OnboardingStep, cause: String },
}

impl OnboardingOutcome {
    /// La ligne qui dit où l'accueil s'est arrêté après une erreur.
    pub(crate) fn failure_line(step: OnboardingStep, cause: &str) -> String {
        format!(
            "L'accueil s'est arrêté à l'étape « {} » : {}. `nemo onboarding` le reprend là.",
            step.title(),
            one_line(&nemo_core::redact_secrets(cause)).trim_end_matches('.')
        )
    }
}

pub(crate) fn run_onboarding(
    args: OnboardingArgs,
    json: bool,
    no_interactive: bool,
    vault_path: Option<&Path>,
) -> Result<OnboardingOutcome> {
    if !can_ask(json, no_interactive) {
        bail!("{}", cannot_ask_message(json, no_interactive));
    }
    let store = OnboardingStore::open()?;
    let guard = lock_or_refuse(&store)?;
    failed_into_error(run_onboarding_locked(args, vault_path, &store, guard)?)
}

/// Pourquoi l'accueil ne peut pas poser ses questions : une option qui les coupe
/// se retire, l'absence de terminal se règle en ouvrant un terminal.
fn cannot_ask_message(json: bool, no_interactive: bool) -> String {
    let option = match (json, no_interactive) {
        (true, true) => Some("`--json` et `--no-interactive`"),
        (true, false) => Some("`--json`"),
        (false, true) => Some("`--no-interactive`"),
        (false, false) => None,
    };
    let remedy = match option {
        Some(option) => format!("retire {option} pour que `nemo onboarding` puisse t'interroger"),
        None => "lance `nemo onboarding` dans un terminal".to_owned(),
    };
    format!(
        "l'accueil pose des questions : {remedy} ; sans questions, `nemo guide` affiche le guide et `nemo setup --section vault` ou `nemo setup --section ai --provider <type> --model <modèle>` configurent sans terminal"
    )
}

/// `nemo onboarding` seul n'a pas de commande à proposer ensuite : l'échec d'une étape
/// sort en erreur (code 2), comme celui de toute commande.
fn failed_into_error(outcome: OnboardingOutcome) -> Result<OnboardingOutcome> {
    match outcome {
        OnboardingOutcome::Failed { step, cause } => Err(anyhow::anyhow!(cause).context(format!(
            "accueil interrompu à l'étape « {} » ; `nemo onboarding` le reprend là",
            step.title()
        ))),
        outcome => Ok(outcome),
    }
}

/// Le verrou de l'accueil, ou le refus de le lancer une seconde fois.
fn lock_or_refuse(store: &OnboardingStore) -> Result<nemo_fs::lock::LockGuard> {
    store.try_lock()?.ok_or_else(|| {
        anyhow::anyhow!(
            "L'accueil est déjà en cours dans un autre terminal : termine-le là-bas, ou ferme-le pour le reprendre ici."
        )
    })
}

/// Le corps de l'accueil, sous le verrou `guard` : il le garde jusqu'à la fin, y
/// compris sur une erreur, de sorte que l'état n'est lu ni écrit par deux terminaux
/// à la fois. La proposition au premier lancement a déjà pris ce verrou pendant sa
/// question et le passe ici : le reprendre depuis ce processus échouerait.
pub(super) fn run_onboarding_locked(
    args: OnboardingArgs,
    vault_path: Option<&Path>,
    store: &OnboardingStore,
    guard: nemo_fs::lock::LockGuard,
) -> Result<OnboardingOutcome> {
    let _guard = guard;
    let loaded = if args.restart { restart_state(store)? } else { resume_state(store)? };
    let Some(mut state) = loaded else {
        return Ok(OnboardingOutcome::Completed);
    };
    if state.status == OnboardingStatus::Completed {
        let answer = prompt_yes_no("Tu as déjà suivi l'accueil. Le recommencer depuis le guide ?");
        if !restart_wanted(answer)? {
            return Ok(OnboardingOutcome::Completed);
        }
    }
    // Un accueil interrompu, repoussé ou refusé par « Ne plus demander » reprend à son étape.
    let start = start_step(&mut state);
    store.save(&state)?;
    emit_presentation(false, &overview(start))?;

    let mut session =
        SetupSession::new(nemo_config::user_config_directory()?, vault_path.map(Path::to_path_buf));
    session.downloads.clone_from(&state.downloads);
    let outcome = run_steps(&mut state, store, start, &mut |step, state| {
        let badge = format!("Étape {}/{}", step.number(), OnboardingStep::ALL.len());
        run_step(step, &badge, &mut session)?;
        carry_downloads(state, &session);
        Ok(())
    })?;
    if !matches!(outcome, OnboardingOutcome::Completed) {
        return Ok(outcome);
    }

    crate::nemo_println!();
    let mut done = PresentationModel::with_title("Accueil terminé")
        .with_badge(PresentationBadge::success("OK"));
    if !session.recap.is_empty() {
        let mut group = KeyValueGroup::new();
        for (function, choice) in &session.recap {
            group.add(function.clone(), choice.clone());
        }
        done.add_key_values(group);
    }
    done.add_list(PresentationList::bullet([
        "Pour commencer : `nemo session new --title \"Séance 1\"`, puis `nemo doc add cours.pdf --source professor_material` (`nemo guide quotidien` montre les autres commandes).",
        "Dans le doute : `nemo guide`, `nemo doctor` ou `nemo <commande> --help`.",
        "Chaque réglage se modifie plus tard avec `nemo setup --section <section>`.",
    ]));
    emit_presentation(false, &done)?;
    Ok(OnboardingOutcome::Completed)
}

/// L'étape de départ : un accueil interrompu, repoussé ou refusé reprend à son
/// étape ; un accueil terminé (ou jamais commencé) repart du guide avec un état
/// neuf. L'état est marqué « en cours » à cette étape.
fn start_step(state: &mut OnboardingState) -> OnboardingStep {
    let start = state.resume_step().unwrap_or_else(|| {
        *state = OnboardingState::default();
        OnboardingStep::Guide
    });
    state.status = OnboardingStatus::InProgress;
    state.step = Some(start);
    start
}

/// Les téléchargements choisis pendant la session rejoignent l'état enregistré.
fn carry_downloads(state: &mut OnboardingState, session: &SetupSession) {
    state.downloads.clone_from(&session.downloads);
}

/// La réponse à « Le recommencer ? » : Échap vaut « Non » (rien n'est recommencé ni
/// écrit) ; Ctrl+C et les autres erreurs sortent telles quelles, sans marque d'étape.
fn restart_wanted(answer: Result<bool>) -> Result<bool> {
    match answer {
        Err(error) if is_cancelled(&error) => Ok(false),
        other => other,
    }
}

/// Enchaîne les étapes à partir de `start`, en enregistrant l'état après chacune.
/// `run` fait une étape ; il est remplaçable pour que la pause se teste sans terminal.
///
/// - Échap (`SelectionCancelled`, même sous un contexte) met l'accueil en pause : une
///   note, `Paused(étape)`, pas d'erreur. L'état dit déjà « en cours à cette étape ».
/// - Ctrl+C sort en erreur, sans note ni message, marquée [`InterruptedInStep`] : la
///   note de reprise s'écrit une fois, par l'appelant le plus extérieur, et seulement
///   quand une étape était en cours.
/// - Toute autre erreur est rendue en `Failed` : l'appelant dit à quelle étape l'accueil
///   s'est arrêté et ce qu'il fait ensuite.
fn run_steps(
    state: &mut OnboardingState,
    store: &OnboardingStore,
    start: OnboardingStep,
    run: &mut dyn FnMut(OnboardingStep, &mut OnboardingState) -> Result<()>,
) -> Result<OnboardingOutcome> {
    for step in OnboardingStep::ALL.into_iter().filter(|step| *step >= start) {
        match run(step, state) {
            Ok(()) => {}
            Err(error) if is_cancelled(&error) => {
                emit_presentation(false, &pause_note(step))?;
                return Ok(OnboardingOutcome::Paused(step));
            }
            Err(error) if interruption_exit_code(&error).is_some() => {
                return Err(anyhow::Error::new(InterruptedInStep(error)));
            }
            Err(error) => {
                return Ok(OnboardingOutcome::Failed {
                    step,
                    cause: crate::cli::support::error_text(&error),
                });
            }
        }
        state.complete_step(step);
        store.save(state)?;
    }
    Ok(OnboardingOutcome::Completed)
}

/// Ctrl+C reçu pendant une étape : il y a un accueil en cours à reprendre. Ctrl+C
/// à une question posée avant la première étape (« Le recommencer ? ») n'en porte
/// pas la marque. Le code de sortie 130 se lit toujours dans la chaîne.
#[derive(Debug)]
struct InterruptedInStep(anyhow::Error);

impl std::fmt::Display for InterruptedInStep {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("accueil interrompu")
    }
}

impl std::error::Error for InterruptedInStep {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(self.0.as_ref())
    }
}

/// Vrai quand `error` est un Ctrl+C survenu pendant une étape de l'accueil.
pub(crate) fn interrupted_in_step(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| cause.is::<InterruptedInStep>())
}

/// La note de pause : où l'accueil s'est arrêté, et la commande qui le reprend.
fn pause_note(step: OnboardingStep) -> PresentationModel {
    let mut note = PresentationModel::new();
    note.add_paragraph(format!(
        "Accueil en pause avant « {} » : `nemo onboarding` le reprend là.",
        step.title()
    ));
    note
}

fn run_step(step: OnboardingStep, badge: &str, session: &mut SetupSession) -> Result<()> {
    match setup_section(step) {
        Some(section) => run_setup_section(section, badge, session)?,
        None if step == OnboardingStep::Guide => {
            crate::nemo_println!();
            let mut intro = PresentationModel::with_title(step.title())
                .with_badge(PresentationBadge::info(badge.to_owned()));
            intro.add_paragraph(
                "Quelques pages courtes : ce qu'est le vault, comment Nemo range tes cours, ce que fait chaque fonction et les commandes à retenir. `nemo guide` les réaffiche quand tu veux.",
            );
            emit_presentation(false, &intro)?;
            // « Quitter le guide » passe à l'étape suivante ; Échap met l'accueil en pause.
            guide_step(super::guide::read_guide(&guide_pages())?)?;
        }
        None => {
            let downloads = final_downloads(&session.downloads)?;
            downloads_step(offer_downloads(&downloads, session.vault_path.as_deref())?)?;
        }
    }
    Ok(())
}

/// Une commande de téléchargement qui a échoué laisse l'étape à refaire : sans
/// erreur, l'accueil se dirait terminé alors qu'il manque des fichiers.
fn downloads_step(outcome: DownloadsOutcome) -> Result<()> {
    match outcome {
        DownloadsOutcome::Failed(command) => Err(anyhow::anyhow!(
            "`{command}` a échoué ; corrige le problème indiqué, puis `nemo onboarding` reprend ici"
        )),
        DownloadsOutcome::Succeeded | DownloadsOutcome::Declined => Ok(()),
    }
}

/// Ce que la sortie du guide fait à l'étape : lu ou quitté, elle est faite ; Échap
/// la laisse en cours (pause).
fn guide_step(exit: super::guide::GuideExit) -> Result<()> {
    use super::guide::GuideExit;
    match exit {
        GuideExit::Finished | GuideExit::Left => Ok(()),
        GuideExit::Escaped => Err(SelectionCancelled.into()),
    }
}

/// Section de `nemo setup` qui réalise une étape de configuration.
fn setup_section(step: OnboardingStep) -> Option<SetupSectionArg> {
    match step {
        OnboardingStep::Vault => Some(SetupSectionArg::Vault),
        OnboardingStep::Ai => Some(SetupSectionArg::Ai),
        OnboardingStep::Transcription => Some(SetupSectionArg::Transcription),
        OnboardingStep::Audio => Some(SetupSectionArg::Audio),
        OnboardingStep::Documents => Some(SetupSectionArg::Documents),
        OnboardingStep::FirstCourse => Some(SetupSectionArg::FirstCourse),
        OnboardingStep::Guide | OnboardingStep::Downloads => None,
    }
}

/// Les étapes du parcours, celles déjà faites marquées.
fn overview(start: OnboardingStep) -> PresentationModel {
    let resuming = start != OnboardingStep::Guide;
    let mut model = PresentationModel::with_title("Accueil de Nemo")
        .with_badge(PresentationBadge::info(if resuming { "Reprise" } else { "Début" }));
    model.add_paragraph(if resuming {
        "L'accueil reprend là où tu t'es arrêté."
    } else {
        "Le guide d'abord, puis un réglage par fonction. Rien n'est téléchargé avant la dernière étape ; tu peux t'arrêter à tout moment et reprendre plus tard."
    });
    model.add_list(PresentationList::numbered(OnboardingStep::ALL.into_iter().map(|step| {
        if step < start { format!("{} (fait)", step.title()) } else { step.title().to_owned() }
    })));
    model
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_refusal_names_the_option_to_drop_or_the_terminal_to_open() {
        let json = cannot_ask_message(true, false);
        assert!(json.contains("retire `--json`"), "{json}");
        let quiet = cannot_ask_message(false, true);
        assert!(quiet.contains("retire `--no-interactive`"), "{quiet}");
        let both = cannot_ask_message(true, true);
        assert!(both.contains("`--json` et `--no-interactive`"), "{both}");
        let pipe = cannot_ask_message(false, false);
        assert!(pipe.contains("dans un terminal") && !pipe.contains("retire"), "{pipe}");
        for message in [json, quiet, pipe] {
            assert!(message.contains("nemo guide") && message.contains("nemo setup --section"));
        }
    }

    #[test]
    fn a_second_onboarding_is_refused_while_the_first_holds_the_lock() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let store = OnboardingStore::at(directory.path().join("onboarding.toml"));
        let first = lock_or_refuse(&store)?;
        let Err(refused) = lock_or_refuse(&store) else {
            bail!("le second accueil aurait dû être refusé");
        };
        assert!(refused.to_string().contains("déjà en cours dans un autre terminal"), "{refused}");
        // L'erreur d'un accueil ne garde pas le verrou : la garde tombe avec lui.
        drop(first);
        assert!(lock_or_refuse(&store).is_ok());
        Ok(())
    }

    fn state_at(store: &OnboardingStore, step: OnboardingStep) -> Result<OnboardingState> {
        let state = OnboardingState {
            status: OnboardingStatus::InProgress,
            step: Some(step),
            ..OnboardingState::default()
        };
        store.save(&state)?;
        Ok(state)
    }

    fn saved(store: &OnboardingStore) -> Result<OnboardingState> {
        match store.load() {
            LoadOutcome::Valid(state) => Ok(state),
            _ => bail!("l'état aurait dû être enregistré"),
        }
    }

    #[test]
    fn escape_in_a_step_pauses_and_keeps_the_progress() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let store = OnboardingStore::at(directory.path().join("onboarding.toml"));
        let mut state = state_at(&store, OnboardingStep::Guide)?;
        let outcome = run_steps(&mut state, &store, OnboardingStep::Guide, &mut |step, _| {
            if step == OnboardingStep::Vault {
                // Sous un contexte : la chaîne est parcourue.
                return Err(anyhow::Error::from(SelectionCancelled).context("section"));
            }
            Ok(())
        })?;
        assert_eq!(outcome, OnboardingOutcome::Paused(OnboardingStep::Vault));
        let on_disk = saved(&store)?;
        assert_eq!(on_disk.status, OnboardingStatus::InProgress);
        assert_eq!(on_disk.step, Some(OnboardingStep::Vault));
        Ok(())
    }

    #[test]
    fn escape_on_the_guide_pauses_without_advancing() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let store = OnboardingStore::at(directory.path().join("onboarding.toml"));
        let mut state = state_at(&store, OnboardingStep::Guide)?;
        let outcome = run_steps(&mut state, &store, OnboardingStep::Guide, &mut |_, _| {
            Err(SelectionCancelled.into())
        })?;
        assert_eq!(outcome, OnboardingOutcome::Paused(OnboardingStep::Guide));
        assert_eq!(saved(&store)?.step, Some(OnboardingStep::Guide));
        Ok(())
    }

    #[test]
    fn leaving_the_guide_goes_on_but_escape_pauses() {
        use super::super::guide::GuideExit;
        assert!(guide_step(GuideExit::Finished).is_ok());
        assert!(guide_step(GuideExit::Left).is_ok());
        assert!(guide_step(GuideExit::Escaped).is_err_and(|error| is_cancelled(&error)));
    }

    #[test]
    fn escape_at_the_restart_question_means_no() -> Result<()> {
        assert!(!restart_wanted(Err(SelectionCancelled.into()))?);
        assert!(!restart_wanted(Err(anyhow::Error::from(SelectionCancelled).context("x")))?);
        assert!(restart_wanted(Ok(true))?);
        assert!(!restart_wanted(Ok(false))?);
        Ok(())
    }

    #[test]
    fn other_errors_at_the_restart_question_propagate_unmarked() {
        let Err(interrupted) = restart_wanted(Err(nemo_shutdown::Interrupted.into())) else {
            panic!("Ctrl+C aurait dû sortir en erreur");
        };
        assert!(interruption_exit_code(&interrupted).is_some());
        assert!(!interrupted_in_step(&interrupted));
        let Err(broken) = restart_wanted(Err(anyhow::anyhow!("terminal fermé"))) else {
            panic!("l'échec aurait dû sortir en erreur");
        };
        assert!(broken.to_string().contains("terminal fermé"));
    }

    #[test]
    fn finishing_every_step_completes() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let store = OnboardingStore::at(directory.path().join("onboarding.toml"));
        let mut state = state_at(&store, OnboardingStep::Guide)?;
        let mut count = 0;
        let outcome = run_steps(&mut state, &store, OnboardingStep::Guide, &mut |_, _| {
            count += 1;
            Ok(())
        })?;
        assert_eq!(outcome, OnboardingOutcome::Completed);
        assert_eq!(count, OnboardingStep::ALL.len());
        assert_eq!(saved(&store)?.status, OnboardingStatus::Completed);
        Ok(())
    }

    #[test]
    fn ctrl_c_stays_an_error_marked_as_in_a_step() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let store = OnboardingStore::at(directory.path().join("onboarding.toml"));
        let mut state = state_at(&store, OnboardingStep::Guide)?;
        let Err(error) = run_steps(&mut state, &store, OnboardingStep::Guide, &mut |_, _| {
            Err(nemo_shutdown::Interrupted.into())
        }) else {
            bail!("Ctrl+C aurait dû sortir en erreur");
        };
        assert!(interruption_exit_code(&error).is_some());
        assert!(interrupted_in_step(&error));
        assert_eq!(format!("{error:#}"), "accueil interrompu: interrompu");
        Ok(())
    }

    #[test]
    fn another_error_is_an_outcome_that_names_the_step_and_the_command() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let store = OnboardingStore::at(directory.path().join("onboarding.toml"));
        let mut state = state_at(&store, OnboardingStep::Guide)?;
        let outcome = run_steps(&mut state, &store, OnboardingStep::Guide, &mut |_, _| {
            Err(anyhow::anyhow!("disque plein"))
        })?;
        let OnboardingOutcome::Failed { step, cause } = outcome else {
            bail!("l'échec aurait dû sortir en `Failed`");
        };
        assert_eq!(step, OnboardingStep::Guide);
        assert_eq!(cause, "disque plein");
        let line = OnboardingOutcome::failure_line(step, &cause);
        assert_eq!(
            line,
            format!(
                "L'accueil s'est arrêté à l'étape « {} » : disque plein. `nemo onboarding` le reprend là.",
                OnboardingStep::Guide.title()
            )
        );
        Ok(())
    }

    #[test]
    fn nemo_onboarding_alone_turns_a_failed_step_into_an_error() {
        let error = failed_into_error(OnboardingOutcome::Failed {
            step: OnboardingStep::Guide,
            cause: "disque plein".into(),
        })
        .err();
        let text = error.map(|error| format!("{error:#}")).unwrap_or_default();
        let expected =
            format!("accueil interrompu à l'étape « {} »", OnboardingStep::Guide.title());
        assert!(text.contains(&expected), "{text}");
        assert!(text.contains("`nemo onboarding` le reprend là"), "{text}");
        assert!(text.contains("disque plein"), "{text}");
        assert!(failed_into_error(OnboardingOutcome::Completed).is_ok());
    }

    #[test]
    fn the_pause_note_names_the_step_and_the_command() -> Result<()> {
        let mut out = Vec::new();
        super::super::super::output::render_model_to(
            &mut out,
            false,
            &pause_note(OnboardingStep::Vault),
            false,
        )?;
        let text = String::from_utf8(out)?;
        let expected = format!(
            "Accueil en pause avant « {} » : `nemo onboarding` le reprend là.",
            OnboardingStep::Vault.title()
        );
        assert!(text.contains(&expected), "{text}");
        Ok(())
    }

    #[test]
    fn a_finished_onboarding_restarts_at_the_guide_with_a_fresh_state() {
        let mut state = OnboardingState {
            status: OnboardingStatus::Completed,
            step: Some(OnboardingStep::Downloads),
            downloads: vec![vec!["deps".to_owned()]],
            ..OnboardingState::default()
        };
        assert_eq!(start_step(&mut state), OnboardingStep::Guide);
        assert_eq!(state.status, OnboardingStatus::InProgress);
        assert_eq!(state.step, Some(OnboardingStep::Guide));
        assert!(state.downloads.is_empty());
    }

    #[test]
    fn a_paused_onboarding_resumes_at_its_step_and_keeps_its_downloads() {
        let mut state = OnboardingState {
            status: OnboardingStatus::InProgress,
            step: Some(OnboardingStep::Downloads),
            downloads: vec![vec!["deps".to_owned()]],
            ..OnboardingState::default()
        };
        assert_eq!(start_step(&mut state), OnboardingStep::Downloads);
        assert_eq!(state.downloads.len(), 1);
        let mut dismissed = OnboardingState {
            status: OnboardingStatus::Dismissed,
            step: Some(OnboardingStep::Audio),
            ..OnboardingState::default()
        };
        assert_eq!(start_step(&mut dismissed), OnboardingStep::Audio);
        assert_eq!(dismissed.status, OnboardingStatus::InProgress);
    }

    #[test]
    fn the_session_downloads_are_persisted_into_the_state() {
        let mut session = SetupSession::new(PathBuf::from("/nonexistent"), None);
        session.downloads = vec![vec!["deps".to_owned(), "asr-models".to_owned()]];
        let mut state = OnboardingState::default();
        carry_downloads(&mut state, &session);
        assert_eq!(state.downloads, session.downloads);
    }

    #[test]
    fn a_failed_download_leaves_the_downloads_step_to_redo() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let store = OnboardingStore::at(directory.path().join("onboarding.toml"));
        let mut state = state_at(&store, OnboardingStep::Downloads)?;
        let outcome = run_steps(&mut state, &store, OnboardingStep::Downloads, &mut |_, _| {
            downloads_step(DownloadsOutcome::Failed("nemo deps asr-models".to_owned()))
        })?;
        let OnboardingOutcome::Failed { step, cause } = outcome else {
            bail!("l'échec aurait dû sortir en `Failed`");
        };
        assert_eq!(step, OnboardingStep::Downloads);
        assert!(cause.contains("nemo deps asr-models"), "{cause}");
        let on_disk = saved(&store)?;
        assert_eq!(on_disk.status, OnboardingStatus::InProgress);
        assert_eq!(on_disk.step, Some(OnboardingStep::Downloads));
        assert!(downloads_step(DownloadsOutcome::Succeeded).is_ok());
        assert!(downloads_step(DownloadsOutcome::Declined).is_ok());
        Ok(())
    }
}
