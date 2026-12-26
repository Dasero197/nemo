//! Installation de la copie épinglée de Nemo, même quand une copie du système
//! ou une copie gérée altérée est déjà présente.

use super::*;
use crate::catalog::direct_download;

impl<'a> Installer<'a> {
    /// Installe dans le magasin le téléchargement épinglé du catalogue pour la
    /// cible courante, sans tenir compte d'une ressource déjà présente :
    /// `execute` laisse en place toute ressource qui répond, alors qu'il faut
    /// pouvoir remplacer une copie gérée altérée ou ajouter la copie épinglée à
    /// côté d'un exécutable du système. L'empreinte est vérifiée avant
    /// publication, l'exécutable publié est contrôlé, et la copie précédente
    /// n'est retirée qu'ensuite.
    pub fn install_pinned(
        &self,
        id: ResourceId,
        observer: &mut dyn InstallObserver,
        cancel: &dyn Cancellation,
    ) -> StepReport {
        let target = self.inspector.environment().target;
        let source = direct_download(id, target).map(Source::Download);
        self.install_pinned_source(id, source, observer, cancel)
    }

    pub(super) fn install_pinned_source(
        &self,
        id: ResourceId,
        source: Option<Source>,
        observer: &mut dyn InstallObserver,
        cancel: &dyn Cancellation,
    ) -> StepReport {
        let mut run = Run {
            observer,
            cancel,
            elevation_accepted: false,
            refreshed: HashSet::new(),
            failed: HashSet::new(),
            report: InstallReport::default(),
        };
        let outcome = if run.cancel.is_cancelled() {
            StepOutcome::Skipped { reason: "exécution annulée".to_owned() }
        } else {
            self.install_pinned_one(id, source, &mut run).unwrap_or_else(|error| {
                run.observer.on_event(&InstallEvent::AttemptFailed {
                    id,
                    kind: error.kind,
                    message: error.message.clone(),
                });
                StepOutcome::Failed { kind: error.kind, message: error.message }
            })
        };
        run.observer.on_event(&InstallEvent::Finished { id, outcome: outcome.clone() });
        StepReport { id, name: id.display_name(), outcome, attempts: Vec::new() }
    }

    fn install_pinned_one(
        &self,
        id: ResourceId,
        source: Option<Source>,
        run: &mut Run<'_>,
    ) -> Result<StepOutcome> {
        let source = source.ok_or_else(|| {
            DepsError::new(
                ErrorKind::NoCandidate,
                format!(
                    "aucun téléchargement épinglé de {} pour {}",
                    id.display_name(),
                    self.inspector.environment().target
                ),
            )
        })?;
        run.observer.on_event(&InstallEvent::Attempt {
            id,
            method: source.kind_label(),
            description: source.describe(),
        });
        self.install_candidate(id, source, run)
    }
}
