//! Capture audio, contrôle de session et récupération des captures.

use super::*;

/// Taille maximale d'un manifeste de capture relu depuis le vault.
const MAX_CAPTURE_MANIFEST_BYTES: u64 = 16 * 1024 * 1024;

mod manifest;
mod recover;
mod recovery_scan;
mod session;
