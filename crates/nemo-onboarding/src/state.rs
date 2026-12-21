//! État de l'accueil, gardé dans la configuration utilisateur, et règle de
//! proposition au premier lancement.

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::OnboardingStep;

/// Nom du fichier d'état, dans le dossier de configuration de Nemo.
pub const ONBOARDING_STATE_FILE: &str = "onboarding.toml";

/// Nom du fichier de verrou de l'accueil, à côté de [`ONBOARDING_STATE_FILE`] : le
/// verrou porte sur ce fichier dédié, jamais sur l'état lui-même.
pub const ONBOARDING_LOCK_FILE: &str = "onboarding.lock";
/// Version du format de `onboarding.toml` que cette version de Nemo écrit et lit.
pub const SCHEMA_VERSION: u32 = 1;
/// Taille maximale lue : le fichier ne contient que quelques lignes.
pub const MAX_STATE_BYTES: u64 = 64 * 1024;

#[derive(Debug, Error)]
pub enum StateError {
    /// Le détail tient sur une ligne : il se cite tel quel dans un avertissement.
    #[error("état de l'accueil illisible : {0}")]
    Invalid(String),
}

impl StateError {
    /// Une seule ligne : l'extrait de source et le repère de l'analyseur en sont retirés.
    fn one_line(message: &str) -> Self {
        Self::Invalid(message.split_whitespace().collect::<Vec<_>>().join(" "))
    }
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
    /// Lit le contenu de `onboarding.toml`. La lecture du fichier, bornée à
    /// [`MAX_STATE_BYTES`], appartient à l'appelant : cette crate n'accède jamais
    /// au disque.
    pub fn parse(text: &str) -> Result<Self, StateError> {
        let state: Self =
            toml::from_str(text).map_err(|error| StateError::one_line(error.message()))?;
        if state.schema_version != SCHEMA_VERSION {
            return Err(StateError::Invalid(format!(
                "version {} inconnue (attendue : {SCHEMA_VERSION})",
                state.schema_version
            )));
        }
        Ok(state)
    }

    /// Version de format annoncée par le texte, lue sans exiger le reste : permet de
    /// reconnaître un fichier écrit par une version plus récente de Nemo, dont les
    /// champs ne sont pas connus. `None` si le texte n'est pas du TOML ou n'a pas de
    /// `schema_version` entier.
    #[must_use]
    pub fn parse_schema_version(text: &str) -> Option<u32> {
        #[derive(Deserialize)]
        struct Header {
            schema_version: u32,
        }
        toml::from_str::<Header>(text).ok().map(|header| header.schema_version)
    }

    /// Contenu de `onboarding.toml` pour cet état.
    pub fn to_toml(&self) -> Result<String, StateError> {
        toml::to_string(self).map_err(|error| StateError::one_line(&error.to_string()))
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

    /// Repousse la proposition de `delay` ; l'étape d'un accueil interrompu est
    /// gardée, pour le reprendre là plus tard. Le délai vient de la configuration
    /// (`onboarding.postpone_hours`) : ce crate n'en fixe aucun.
    pub fn postpone(&mut self, now: DateTime<Utc>, delay: Duration) {
        self.status = OnboardingStatus::Postponed;
        self.postponed_until = Some(now + delay);
    }

    /// Étape où reprendre un accueil commencé : en cours, repoussé ou refusé par
    /// « Ne plus demander », qui garde la progression. `None` si rien n'a été
    /// commencé.
    #[must_use]
    pub fn resume_step(&self) -> Option<OnboardingStep> {
        match self.status {
            OnboardingStatus::InProgress => Some(self.step.unwrap_or(OnboardingStep::Guide)),
            OnboardingStatus::Postponed | OnboardingStatus::Dismissed => self.step,
            OnboardingStatus::NotStarted | OnboardingStatus::Completed => None,
        }
    }

    /// « Ne plus demander » : la proposition ne revient plus, mais l'étape et les
    /// téléchargements sont gardés pour un `nemo onboarding` explicite.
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
    /// `--json`, `--no-interactive`, une intégration continue (`CI`) ou
    /// `NEMO_NO_ONBOARDING=1`.
    pub automated: bool,
    /// `--yes` : l'accord est donné d'avance, la proposition est sautée et rien n'est
    /// enregistré. `--quiet` n'a pas d'équivalent ici : il règle l'affichage, pas les
    /// questions.
    pub assume_yes: bool,
    /// Un accueil tourne déjà : un autre terminal, ou ce processus, tient le verrou
    /// de l'accueil. Le fichier d'état dit alors « en cours » sans que personne ne
    /// l'ait abandonné : le proposer (« Reprendre l'accueil ? ») serait faux.
    pub onboarding_running: bool,
    /// Nom de la commande de premier niveau (`ingest`, `config`…).
    pub command: &'a str,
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
///
/// Seul l'état de l'accueil compte, jamais l'ancienneté de l'installation : un
/// utilisateur qui a configuré Nemo avant l'arrivée de l'accueil le voit une fois,
/// comme un nouveau venu.
#[must_use]
pub fn first_run_offer(
    state: Option<&OnboardingState>,
    context: &LaunchContext<'_>,
) -> FirstRunOffer {
    if !context.terminal
        || context.automated
        || context.assume_yes
        || context.onboarding_running
        || QUIET_COMMANDS.contains(&context.command)
    {
        return FirstRunOffer::Skip;
    }
    let Some(state) = state else {
        return FirstRunOffer::Offer;
    };
    match state.status {
        OnboardingStatus::Completed | OnboardingStatus::Dismissed => FirstRunOffer::Skip,
        OnboardingStatus::Postponed
            if state.postponed_until.is_some_and(|until| context.now < until) =>
        {
            FirstRunOffer::Skip
        }
        _ => state.resume_step().map_or(FirstRunOffer::Offer, FirstRunOffer::Resume),
    }
}
