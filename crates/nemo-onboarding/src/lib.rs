//! Parcours d'accueil de Nemo.
//!
//! Cette crate décrit le parcours sans rien exécuter : les pages du guide
//! ([`guide_pages`]), les étapes de la configuration guidée ([`OnboardingStep`]),
//! l'état qui permet de reprendre après une interruption ([`OnboardingState`]),
//! la règle qui décide de proposer l'accueil au premier lancement
//! ([`first_run_offer`]) et la commande finale de téléchargements, écrite pour le
//! shell de l'utilisateur ([`render_final_command`]).
//!
//! Chaque commande citée existe telle quelle dans Nemo : l'accueil n'enchaîne que
//! des commandes qu'un utilisateur peut aussi lancer à la main.
#![forbid(unsafe_code)]

mod final_command;
mod guide;
mod state;
mod steps;

pub use final_command::{Shell, quote_argument, render_final_command};
pub use guide::{GuideBlock, GuidePage, guide_pages};
pub use state::{
    FirstRunOffer, LaunchContext, MAX_STATE_BYTES, ONBOARDING_STATE_FILE, OnboardingState,
    OnboardingStatus, StateError, first_run_offer,
};
pub use steps::OnboardingStep;

#[cfg(test)]
mod tests;
