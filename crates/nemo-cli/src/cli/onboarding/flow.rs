//! `nemo onboarding` : le guide, chaque section de `nemo setup`, puis la commande
//! finale des téléchargements. L'état est enregistré après chaque étape : une
//! interruption (Ctrl+C, Échap) reprend à l'étape interrompue.
use super::*;

use nemo_onboarding::{OnboardingState, OnboardingStatus, OnboardingStep, guide_pages};

pub(crate) fn run_onboarding(
    args: OnboardingArgs,
    json: bool,
    no_interactive: bool,
    vault_path: Option<&Path>,
) -> Result<()> {
    if !can_ask(json, no_interactive) {
        bail!(
            "l'accueil pose des questions : lance `nemo onboarding` dans un terminal ; sans terminal, `nemo guide` affiche le guide et `nemo setup` accepte ses options"
        );
    }
    let path = state_path()?;
    let mut state = if args.restart {
        OnboardingState::default()
    } else {
        match OnboardingState::load(&path) {
            Ok(state) => state.unwrap_or_default(),
            Err(error) => {
                crate::nemo_eprintln!(
                    "Avertissement : état de l'accueil illisible ({error}) ; l'accueil recommence au guide."
                );
                OnboardingState::default()
            }
        }
    };
    if state.status == OnboardingStatus::Completed
        && !prompt_yes_no("Tu as déjà suivi l'accueil. Le recommencer depuis le guide ?")?
    {
        return Ok(());
    }
    // Un accueil interrompu, même repoussé par « Plus tard », reprend à son étape.
    let start = match state.resume_step() {
        Some(step) => step,
        None => {
            state = OnboardingState::default();
            OnboardingStep::Guide
        }
    };
    state.status = OnboardingStatus::InProgress;
    state.step = Some(start);
    state.save(&path)?;
    emit_presentation(false, &overview(start))?;

    let mut session =
        SetupSession::new(nemo_config::user_config_directory()?, vault_path.map(Path::to_path_buf));
    session.downloads = state.downloads.clone();
    for step in OnboardingStep::ALL.into_iter().filter(|step| *step >= start) {
        let badge = format!("Étape {}/{}", step.number(), OnboardingStep::ALL.len());
        run_step(step, &badge, &mut session).with_context(|| {
            format!(
                "accueil interrompu à l'étape « {} » ; `nemo onboarding` le reprend là",
                step.title()
            )
        })?;
        state.downloads = session.downloads.clone();
        state.complete_step(step);
        state.save(&path)?;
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
    emit_presentation(false, &done)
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
            super::guide::read_guide(&guide_pages())?;
        }
        None => {
            let downloads = final_downloads(&session.downloads)?;
            offer_downloads(&downloads)?;
        }
    }
    Ok(())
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
