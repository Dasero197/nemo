//! Accueil : `nemo guide`, `nemo onboarding` et la proposition au premier lancement.
//!
//! Le contenu (pages, étapes, état de reprise, commande finale) vient de
//! `nemo-onboarding` ; ce module pose les questions et enchaîne les commandes
//! existantes : le guide est `nemo guide`, chaque étape de configuration une
//! section de `nemo setup`, et les téléchargements des commandes `nemo deps`.
use super::*;

mod first_run;
mod flow;
mod guide;

pub(crate) use first_run::offer_onboarding;
pub(crate) use flow::run_onboarding;
pub(crate) use guide::run_guide;

/// Variable qui désactive la proposition de l'accueil (scripts, commandes lancées
/// par l'accueil lui-même).
pub(crate) const NO_ONBOARDING_ENV: &str = "NEMO_NO_ONBOARDING";

fn state_path() -> Result<PathBuf> {
    Ok(nemo_config::user_config_directory()?.join(nemo_onboarding::ONBOARDING_STATE_FILE))
}
