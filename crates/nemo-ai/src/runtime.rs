//! Gestionnaire runtime partagé : quotas RPM/TPM et journaliers, concurrence,
//! cooldowns et réservations persistées.
//!
//! Les limites sont explicites et configurées par profil : Nemo ne déduit jamais
//! les quotas commerciaux d'un fournisseur. Une limite non renseignée reste
//! inconnue et n'est pas appliquée.
//!
//! L'état est conservé dans une base SQLite (`ai/runtime.sqlite3` du répertoire de
//! données utilisateur pour le gestionnaire global). Chaque réservation est prise
//! dans une transaction `BEGIN IMMEDIATE` : plusieurs processus Nemo et plusieurs
//! Vaults utilisant le même compte partagent donc les mêmes compteurs. Une
//! réservation reste « active » le temps de l'appel ; si le processus s'arrête
//! brutalement, son bail expire et la place de concurrence est récupérée, tandis
//! que ses tokens restent comptés dans les fenêtres (l'appel a pu être facturé).

mod ledger;
mod providers;
mod windows;

pub(crate) use ledger::RuntimePermit;
pub use ledger::{CooldownEntry, CooldownMode, PRIMARY_COOLDOWN_WAIT, ProviderRuntimeManager};
pub use providers::{ManagedProvider, QuotaManagedProvider};

#[cfg(test)]
mod tests;
