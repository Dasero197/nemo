//! Parcours d'accueil de Nemo.
//!
//! Cette crate décrit le parcours sans rien exécuter : les pages du guide
//! ([`guide_pages`]), les étapes de la configuration guidée ([`OnboardingStep`]),
//! l'état qui permet de reprendre après une interruption ([`OnboardingState`]),
//! la règle qui décide de proposer l'accueil au premier lancement
//! ([`first_run_offer`]) et les téléchargements retenus, en listes d'arguments
//! (`OnboardingState::downloads`) : `nemo-cli` les écrit pour chaque shell.
//!
//! Chaque commande citée existe telle quelle dans Nemo : l'accueil n'enchaîne que
//! des commandes qu'un utilisateur peut aussi lancer à la main.
#![forbid(unsafe_code)]

mod guide;
mod state;
mod steps;

pub use guide::{GuideBlock, GuidePage, guide_pages};
pub use state::{
    FirstRunOffer, LaunchContext, MAX_STATE_BYTES, ONBOARDING_LOCK_FILE, ONBOARDING_STATE_FILE,
    OnboardingState, OnboardingStatus, SCHEMA_VERSION, StateError, first_run_offer,
};
pub use steps::OnboardingStep;

#[cfg(test)]
mod tests;
