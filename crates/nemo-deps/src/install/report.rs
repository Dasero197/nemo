//! Événements, observateur et bilans d'une exécution de plan.

use super::*;

/// Événement d'exécution, destiné à l'affichage.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case", tag = "event")]
pub enum InstallEvent {
    /// Début d'une tentative pour une ressource.
    Attempt { id: ResourceId, method: &'static str, description: String },
    /// Commande externe lancée.
    Command { id: ResourceId, command: String },
    /// Progression d'un téléchargement.
    Download { id: ResourceId, received: u64, total: Option<u64> },
    /// Nouvel essai après une erreur temporaire.
    Retrying { id: ResourceId, attempt: u32, delay_ms: u64, reason: String },
    /// Échec d'une tentative.
    AttemptFailed { id: ResourceId, kind: ErrorKind, message: String },
    /// Fin du traitement d'une ressource.
    Finished { id: ResourceId, outcome: StepOutcome },
}

/// Demande de confirmation avant un repli qui change les conditions
/// acceptées : nouveaux droits ou nouveaux prérequis.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FallbackRequest<'a> {
    pub id: ResourceId,
    pub failure: &'a DepsError,
    pub candidate: &'a CandidateReport,
    pub new_privileges: bool,
    pub new_prerequisites: Vec<ResourceId>,
}

/// Interface entre l'exécuteur et son appelant (affichage, confirmation).
pub trait InstallObserver {
    fn on_event(&mut self, event: &InstallEvent);

    /// Appelé seulement si le repli demande de nouveaux droits ou de
    /// nouveaux prérequis. Renvoyer `false` arrête les replis.
    fn confirm_fallback(&mut self, request: &FallbackRequest<'_>) -> bool;
}

/// Observateur silencieux qui accepte tous les replis (`--yes`).
#[derive(Debug, Clone, Copy, Default)]
pub struct AcceptAll;

impl InstallObserver for AcceptAll {
    fn on_event(&mut self, _event: &InstallEvent) {}

    fn confirm_fallback(&mut self, _request: &FallbackRequest<'_>) -> bool {
        true
    }
}

/// Résultat pour une ressource.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case", tag = "outcome")]
pub enum StepOutcome {
    /// Installée et vérifiée.
    Installed { method: &'static str, detail: String },
    /// Devenue présente entre-temps (par exemple installée avec une autre
    /// ressource du même paquet).
    AlreadyPresent { detail: String },
    /// Le gestionnaire a réussi mais l'exécutable n'est visible que dans un
    /// nouveau terminal (PATH mis à jour par l'installateur Windows).
    RestartRequired { method: &'static str },
    /// Toutes les méthodes ont échoué.
    Failed { kind: ErrorKind, message: String },
    /// Non tentée : un prérequis a échoué ou l'exécution a été arrêtée.
    Skipped { reason: String },
}

/// Tentative effectuée.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AttemptReport {
    pub candidate: usize,
    pub method: &'static str,
    pub description: String,
    pub error: Option<String>,
}

/// Bilan d'une ressource.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StepReport {
    pub id: ResourceId,
    pub name: &'static str,
    pub outcome: StepOutcome,
    pub attempts: Vec<AttemptReport>,
}

/// Ressource laissée à une action humaine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ManualReport {
    pub id: ResourceId,
    pub name: &'static str,
    pub guidance: String,
}

/// Bilan d'exécution.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
pub struct InstallReport {
    pub steps: Vec<StepReport>,
    pub manual: Vec<ManualReport>,
}

impl InstallReport {
    /// Étapes qui n'ont pas abouti.
    pub fn failures(&self) -> impl Iterator<Item = &StepReport> {
        self.steps.iter().filter(|step| {
            matches!(step.outcome, StepOutcome::Failed { .. } | StepOutcome::Skipped { .. })
        })
    }

    #[must_use]
    pub fn step(&self, id: ResourceId) -> Option<&StepReport> {
        self.steps.iter().find(|step| step.id == id)
    }
}
