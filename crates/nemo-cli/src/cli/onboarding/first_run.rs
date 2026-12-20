//! Proposition de l'accueil avant une commande, tant qu'il n'a jamais été lancé.
use super::*;

use nemo_onboarding::{
    FirstRunOffer, LaunchContext, OnboardingState, OnboardingStep, first_run_offer,
};

/// Propose l'accueil si `nemo_onboarding::first_run_offer` le demande ; retourne
/// `true` quand l'accueil a été suivi : la commande d'origine n'est alors pas lancée.
pub(crate) fn offer_onboarding(
    command: &str,
    json: bool,
    no_interactive: bool,
    vault_path: Option<&Path>,
) -> Result<bool> {
    let terminal = super::super::output::is_interactive_terminal();
    let automated = json || no_interactive || automated_environment();
    // Rien à lire ni à proposer hors d'un terminal : la plupart des appels s'arrêtent ici.
    if !terminal || automated {
        return Ok(false);
    }
    let path = state_path()?;
    let state = match OnboardingState::load(&path) {
        Ok(state) => state,
        Err(error) => {
            crate::nemo_eprintln!(
                "Avertissement : état de l'accueil illisible ({error}) ; `nemo onboarding --restart` le recrée."
            );
            return Ok(false);
        }
    };
    let context = LaunchContext { terminal, automated, command, now: Utc::now() };
    let offer = first_run_offer(state.as_ref(), &context);
    let mut model = match offer {
        FirstRunOffer::Skip => return Ok(false),
        // Nemo déjà configuré avant l'arrivée de l'accueil : même proposition, présentée
        // comme une nouveauté qui garde les réglages existants.
        FirstRunOffer::Offer if existing_installation(vault_path) => {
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
    model.add_paragraph(
        "Si tu commences maintenant, ta commande ne s'exécute pas : relance-la après l'accueil. « Plus tard » la lance tout de suite et repropose l'accueil dans 24 h ; `nemo onboarding` le lance quand tu veux.",
    );
    emit_presentation(false, &model)?;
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
    let selected = match prompt_function_key_choice("Accueil", &choices) {
        Ok(selected) => selected,
        // Échap laisse la question sans réponse : la commande demandée s'exécute, et
        // l'accueil sera proposé à la prochaine.
        Err(error) if error.is::<SelectionCancelled>() => return Ok(false),
        Err(error) => return Err(error),
    };
    let mut state = state.unwrap_or_default();
    match selected {
        0 => {
            run_onboarding(OnboardingArgs { restart: false }, json, no_interactive, vault_path)?;
            Ok(true)
        }
        1 => {
            state.postpone(Utc::now());
            state.save(&path)?;
            Ok(false)
        }
        _ => {
            state.dismiss();
            state.save(&path)?;
            let mut note = PresentationModel::new();
            note.add_paragraph(
                "C'est noté. L'accueil reste disponible avec `nemo onboarding`, le guide avec `nemo guide`.",
            );
            emit_presentation(false, &note)?;
            Ok(false)
        }
    }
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
