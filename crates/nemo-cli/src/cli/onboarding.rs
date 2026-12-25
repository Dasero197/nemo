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
mod store;

use store::{LoadOutcome, OnboardingStore, Resolved, one_line};

pub(crate) use first_run::{
    OfferContext, OfferOutcome, configured_postpone_hours, offer_onboarding, run_original_command,
};
use flow::run_onboarding_locked;
pub(crate) use flow::{OnboardingOutcome, interrupted_in_step, run_onboarding};
pub(crate) use guide::run_guide;

/// Variable qui désactive la proposition de l'accueil (scripts, commandes lancées
/// par l'accueil lui-même).
pub(crate) const NO_ONBOARDING_ENV: &str = "NEMO_NO_ONBOARDING";

/// La note qui dit comment reprendre un accueil interrompu par Ctrl+C. Elle s'écrit
/// une fois, au niveau le plus extérieur (la commande `nemo onboarding` ou la
/// proposition), jamais dans le déroulé de l'accueil.
pub(crate) fn resume_note() -> PresentationModel {
    let mut note = PresentationModel::new();
    note.add_paragraph("Accueil interrompu : `nemo onboarding` le reprend là.");
    note
}
