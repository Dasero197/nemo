//! Inspection, normalisation, lecture et transcription audio.

use super::*;

/// Âge à partir duquel un reste de travail audio sans verrou (laissé par la 0.5.2,
/// qui n'en posait pas) est tenu pour abandonné : trois fois le délai de
/// normalisation, plus une heure, pour ne jamais retirer le travail d'une
/// normalisation lente encore en cours.
pub(super) fn legacy_scratch_min_age() -> std::time::Duration {
    std::time::Duration::from_secs(
        nemo_config::defaults()
            .audio
            .normalization_timeout_seconds
            .saturating_mul(3)
            .saturating_add(3600),
    )
}

mod inspect;
mod model_fingerprint;
mod normalize;
mod preflight;
mod quarantine;
mod recover;
mod revision;
mod transcribe;
