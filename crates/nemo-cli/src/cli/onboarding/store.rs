//! Lecture et écriture de `onboarding.toml`, sur `nemo-fs`.
//!
//! `nemo-onboarding` ne fait que lire et écrire le texte de l'état ; l'accès au
//! disque se fait ici : lecture bornée qui refuse un lien symbolique, écriture
//! atomique en `0600`.
use super::*;

use anyhow::anyhow;
use nemo_onboarding::{MAX_STATE_BYTES, ONBOARDING_STATE_FILE, OnboardingState};

/// Fichier d'état de l'accueil.
pub(super) struct OnboardingStore {
    path: PathBuf,
}

impl OnboardingStore {
    /// Le fichier du dossier de configuration de l'utilisateur.
    pub(super) fn open() -> Result<Self> {
        Ok(Self::at(nemo_config::user_config_directory()?.join(ONBOARDING_STATE_FILE)))
    }

    pub(super) fn at(path: PathBuf) -> Self {
        Self { path }
    }

    /// L'état enregistré ; `None` si l'accueil n'a jamais été proposé.
    pub(super) fn load(&self) -> Result<Option<OnboardingState>> {
        let text = nemo_fs::read_bounded_to_string(&self.path, MAX_STATE_BYTES)
            .map_err(|error| anyhow!("lecture de l'état de l'accueil : {error}"))?;
        text.map(|text| OnboardingState::parse(&text).map_err(Into::into)).transpose()
    }

    /// Remplace l'état enregistré d'un bloc.
    pub(super) fn save(&self, state: &OnboardingState) -> Result<()> {
        let text = state.to_toml()?;
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent).with_context(|| {
                format!("création du dossier de configuration {}", parent.display())
            })?;
        }
        nemo_fs::write_atomic(&self.path, text.as_bytes(), nemo_fs::Mode::Private)
            .with_context(|| format!("écriture de l'état de l'accueil {}", self.path.display()))?;
        // Les versions précédentes écrivaient par un temporaire à nom fixe, laissé
        // en place quand l'écriture échouait.
        let _leftover = fs::remove_file(self.path.with_extension("toml.tmp"));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nemo_onboarding::{OnboardingStatus, OnboardingStep};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn the_state_round_trips_privately_and_drops_the_old_fixed_temporary() -> TestResult {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("nemo").join(ONBOARDING_STATE_FILE);
        let store = OnboardingStore::at(path.clone());
        assert!(store.load()?.is_none());

        let mut state = OnboardingState::default();
        state.complete_step(OnboardingStep::Ai);
        std::fs::create_dir_all(directory.path().join("nemo"))?;
        std::fs::write(path.with_extension("toml.tmp"), "moitié")?;
        store.save(&state)?;

        let loaded = store.load()?.ok_or("état absent")?;
        assert_eq!(loaded, state);
        assert_eq!(loaded.status, OnboardingStatus::InProgress);
        assert!(!path.with_extension("toml.tmp").exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&path)?.permissions().mode() & 0o777, 0o600);
        }
        Ok(())
    }

    #[test]
    fn an_oversized_state_is_refused_without_being_read_whole() -> TestResult {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join(ONBOARDING_STATE_FILE);
        let oversized = usize::try_from(MAX_STATE_BYTES)? + 1;
        std::fs::write(&path, "#".repeat(oversized))?;
        assert!(OnboardingStore::at(path).load().is_err());
        Ok(())
    }
}
