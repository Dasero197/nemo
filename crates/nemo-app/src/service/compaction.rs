//! Compaction des sources du paquet Digest.
//!
//! Trois modes nommés : `normalisation` (déterministe, sans IA, appliquée par
//! défaut à la préparation), `nettoyage` et `condensation` (IA, explicites,
//! persistées par extrait et adressées par l'empreinte du texte source). La
//! préparation choisit pour chaque extrait la compaction à utiliser et trace
//! son mode, sa version et l'empreinte de la source.

use super::*;

mod checks;
mod mode;
mod normalisation;
mod record;
mod run;
mod select;
mod strategy;

pub(crate) use normalisation::shipped_hesitation_words as shipped_spoken_hesitations;

pub use checks::CompactionChecks;
pub use mode::{CompactionMode, CompactionSelection};
pub use record::{ChunkCompaction, CompactionRecord};
pub use run::{
    CompactionRejection, SourceCompactionEntry, SourceCompactionOutcome, SourceCompactionStatus,
};
pub use select::UnusableCompaction;
pub(crate) use select::apply_compaction;

impl NemoApp {
    /// Règle les hésitations retirées des transcriptions d'oral : la valeur de
    /// `transcript.hesitations`, mots séparés par des virgules. Une valeur invalide est
    /// ignorée (la liste précédente reste) ; la CLI ne transmet que des valeurs validées.
    pub fn set_spoken_hesitations(&self, setting: &str) {
        if nemo_config::parse_word_list(
            setting,
            nemo_config::MAX_WORD_LIST_WORDS,
            nemo_config::MAX_WORD_LIST_WORD_CHARS,
        )
        .is_err()
        {
            return;
        }
        if let Ok(mut slot) = self.spoken_hesitations.write() {
            *slot = normalisation::hesitation_words(setting);
        }
    }

    /// Hésitations retirées des transcriptions d'oral à la normalisation.
    pub(crate) fn spoken_hesitations(&self) -> Vec<String> {
        self.spoken_hesitations.read().map(|words| words.clone()).unwrap_or_default()
    }
}
