//! État de l'accueil, gardé dans la configuration utilisateur, et règle de
//! proposition au premier lancement.

use std::{
    fs,
    io::{self, Write},
    path::Path,
};

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::OnboardingStep;

/// Nom du fichier d'état, dans le dossier de configuration de Nemo.
pub const ONBOARDING_STATE_FILE: &str = "onboarding.toml";
const SCHEMA_VERSION: u32 = 1;
/// Taille maximale lue : le fichier ne contient que quelques lignes.
const MAX_STATE_BYTES: u64 = 64 * 1024;
/// « Plus tard » : l'accueil est reproposé le lendemain.
const POSTPONE_HOURS: i64 = 24;

#[derive(Debug, Error)]
pub enum StateError {
    #[error("lecture de l'état de l'accueil : {0}")]
    Io(#[from] io::Error),
    #[error("état de l'accueil illisible : {0}")]
    Invalid(String),
}

/// Où en est l'accueil.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OnboardingStatus {
    #[default]
    NotStarted,
    /// Commencé puis interrompu : il reprend à `step`.
    InProgress,
    /// « Plus tard » : reproposé après `postponed_until`.
    Postponed,
    /// « Ne plus demander ».
    Dismissed,
    Completed,
}

/// État persistant de l'accueil (`onboarding.toml`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OnboardingState {
    pub schema_version: u32,
    #[serde(default)]
    pub status: OnboardingStatus,
    /// Prochaine étape à faire quand l'accueil a été interrompu.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<OnboardingStep>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub postponed_until: Option<DateTime<Utc>>,
    /// Téléchargements choisis pendant l'accueil, chacun une commande Nemo
    /// (arguments après `nemo`) ; gardés pour la commande finale après une reprise.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub downloads: Vec<Vec<String>>,
}

impl Default for OnboardingState {
    fn default() -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            status: OnboardingStatus::NotStarted,
            step: None,
            postponed_until: None,
            downloads: Vec::new(),
        }
    }
}

impl OnboardingState {
    /// Lit l'état ; `None` si l'accueil n'a jamais été proposé.
    pub fn load(path: &Path) -> Result<Option<Self>, StateError> {
        let metadata = match fs::metadata(path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        if metadata.len() > MAX_STATE_BYTES {
            return Err(StateError::Invalid("fichier trop volumineux".to_owned()));
        }
        let text = fs::read_to_string(path)?;
        let state: Self =
            toml::from_str(&text).map_err(|error| StateError::Invalid(error.to_string()))?;
        if state.schema_version != SCHEMA_VERSION {
            return Err(StateError::Invalid(format!(
                "version {} inconnue (attendue : {SCHEMA_VERSION})",
                state.schema_version
            )));
        }
        Ok(Some(state))
    }

    /// Écrit l'état d'un bloc : un fichier temporaire, puis un renommage.
    pub fn save(&self, path: &Path) -> Result<(), StateError> {
        let text = toml::to_string(self).map_err(|error| StateError::Invalid(error.to_string()))?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let temporary = path.with_extension("toml.tmp");
        {
            let mut file = fs::File::create(&temporary)?;
            file.write_all(text.as_bytes())?;
            file.sync_all()?;
        }
        fs::rename(&temporary, path)?;
        Ok(())
    }

    /// Note qu'une étape est terminée : la reprise commencera à la suivante.
    pub fn complete_step(&mut self, step: OnboardingStep) {
        match step.next() {
            Some(next) => {
                self.status = OnboardingStatus::InProgress;
                self.step = Some(next);
            }
            None => self.finish(),
        }
    }

    pub fn finish(&mut self) {
        self.status = OnboardingStatus::Completed;
        self.step = None;
        self.postponed_until = None;
    }

    /// Repousse la proposition ; l'étape d'un accueil interrompu est gardée, pour
    /// le reprendre là plus tard.
    pub fn postpone(&mut self, now: DateTime<Utc>) {
        self.status = OnboardingStatus::Postponed;
        self.postponed_until = Some(now + Duration::hours(POSTPONE_HOURS));
    }

    /// Étape où reprendre un accueil commencé, en cours ou repoussé.
    #[must_use]
    pub fn resume_step(&self) -> Option<OnboardingStep> {
        match self.status {
            OnboardingStatus::InProgress => Some(self.step.unwrap_or(OnboardingStep::Guide)),
            OnboardingStatus::Postponed => self.step,
            _ => None,
        }
    }

    /// L'accueil n'a jamais commencé : une installation déjà configurée n'en a
    /// pas besoin.
    #[must_use]
    pub fn never_started(&self) -> bool {
        matches!(self.status, OnboardingStatus::NotStarted | OnboardingStatus::Postponed)
            && self.step.is_none()
    }

    pub fn dismiss(&mut self) {
        self.status = OnboardingStatus::Dismissed;
        self.postponed_until = None;
    }
}

/// Ce que Nemo sait du lancement en cours.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchContext<'a> {
    /// Entrée et sortie sont un terminal.
    pub terminal: bool,
    /// `--json`, `--no-interactive`, ou une intégration continue (`CI`).
    pub automated: bool,
    /// Nom de la commande de premier niveau (`ingest`, `config`…).
    pub command: &'a str,
    /// Un vault ou un fournisseur est déjà configuré : l'utilisateur connaît Nemo.
    pub already_configured: bool,
    pub now: DateTime<Utc>,
}

/// Décision au lancement d'une commande.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FirstRunOffer {
    /// Proposer l'accueil : Oui, Plus tard, Ne plus demander.
    Offer,
    /// Proposer de reprendre l'accueil interrompu à cette étape.
    Resume(OnboardingStep),
    /// Ne rien proposer.
    Skip,
}

/// Commandes qui ne déclenchent jamais la proposition : l'accueil lui-même, le
/// diagnostic, la découverte des commandes, l'aide et la mise à jour.
const QUIET_COMMANDS: [&str; 8] =
    ["setup", "init", "onboarding", "guide", "doctor", "discover", "upgrade", "help"];

/// Décide s'il faut proposer l'accueil avant la commande lancée.
#[must_use]
pub fn first_run_offer(
    state: Option<&OnboardingState>,
    context: &LaunchContext<'_>,
) -> FirstRunOffer {
    if !context.terminal || context.automated || QUIET_COMMANDS.contains(&context.command) {
        return FirstRunOffer::Skip;
    }
    let Some(state) = state else {
        return if context.already_configured { FirstRunOffer::Skip } else { FirstRunOffer::Offer };
    };
    match state.status {
        OnboardingStatus::Completed | OnboardingStatus::Dismissed => FirstRunOffer::Skip,
        OnboardingStatus::Postponed
            if state.postponed_until.is_some_and(|until| context.now < until) =>
        {
            FirstRunOffer::Skip
        }
        _ => match state.resume_step() {
            Some(step) => FirstRunOffer::Resume(step),
            // Repoussé sans avoir commencé, puis configuré à la main entre-temps.
            None if context.already_configured => FirstRunOffer::Skip,
            None => FirstRunOffer::Offer,
        },
    }
}
