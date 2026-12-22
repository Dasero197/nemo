//! Mise à jour des ressources installées par Nemo dans son magasin.

use super::executor::{retry_event, source_prerequisites};
use super::*;

impl<'a> Installer<'a> {
    /// Met à jour les ressources installées par Nemo dans son magasin : la
    /// version que le catalogue installerait aujourd'hui (dernière release,
    /// tag ou commit épinglé) remplace la version en place si elle diffère.
    /// Les paquets du système ne sont jamais touchés.
    pub fn upgrade(
        &self,
        ids: &[ResourceId],
        observer: &mut dyn InstallObserver,
        cancel: &dyn Cancellation,
    ) -> InstallReport {
        let mut run = Run {
            observer,
            cancel,
            elevation_accepted: false,
            refreshed: HashSet::new(),
            failed: HashSet::new(),
            report: InstallReport::default(),
        };
        for id in ids {
            let outcome = if run.cancel.is_cancelled() {
                StepOutcome::Skipped { reason: "exécution annulée".to_owned() }
            } else {
                self.upgrade_one(*id, &mut run).unwrap_or_else(|error| StepOutcome::Failed {
                    kind: error.kind,
                    message: error.message,
                })
            };
            run.observer.on_event(&InstallEvent::Finished { id: *id, outcome: outcome.clone() });
            run.report.steps.push(StepReport {
                id: *id,
                name: id.display_name(),
                outcome,
                attempts: Vec::new(),
            });
        }
        run.report
    }

    fn upgrade_one(&self, id: ResourceId, run: &mut Run<'_>) -> Result<StepOutcome> {
        let Some(installed) = self.store.current(&resource_key(id))? else {
            return Ok(StepOutcome::Skipped {
                reason: "pas installée par Nemo : son gestionnaire de paquets la met à jour"
                    .to_owned(),
            });
        };
        let target = self.inspector.environment().target;
        let source = find(id)
            .into_iter()
            .flat_map(|spec| spec.candidates.iter())
            .filter(|candidate| candidate.target.matches(target))
            .map(|candidate| candidate.source)
            .find(|source| {
                matches!(source, Source::GithubRelease(_) | Source::Download(_) | Source::Build(_))
            })
            .ok_or_else(|| {
                DepsError::new(
                    ErrorKind::NoCandidate,
                    format!("aucune source gérée par Nemo pour {} sur {target}", id.display_name()),
                )
            })?;
        let available = match source {
            Source::GithubRelease(release) => {
                let asset = self.retry.run(run.cancel, retry_event(id, run.observer), || {
                    self.github.resolve(self.http, &release)
                })?;
                asset.version().to_owned()
            }
            Source::Download(download) => download.version.to_owned(),
            Source::Build(build) => build.version.to_owned(),
            Source::Package { .. } | Source::Guided(_) => String::new(),
        };
        let available = available.trim_start_matches('v').to_owned();
        if available == installed.version {
            return Ok(StepOutcome::AlreadyPresent {
                detail: format!("déjà à jour ({available})"),
            });
        }
        if let Source::Build(build) = source {
            let missing = self.missing_prerequisites(&source_prerequisites(id, source), run);
            if !missing.is_empty() {
                let names =
                    missing.iter().map(|id| id.display_name()).collect::<Vec<_>>().join(", ");
                return Err(DepsError::new(
                    ErrorKind::MissingPrerequisite,
                    format!(
                        "la compilation de {} {} demande d'abord : {names} ; installe-les avec le gestionnaire de paquets de ton système (`nemo deps list` dit comment), puis relance `nemo deps tools upgrade`",
                        id.display_name(),
                        build.version
                    ),
                ));
            }
        }
        run.observer.on_event(&InstallEvent::Attempt {
            id,
            method: source.kind_label(),
            description: format!("{} → {available}", installed.version),
        });
        let outcome = self.install_candidate(id, source, run)?;
        Ok(match outcome {
            StepOutcome::Installed { method, detail } => StepOutcome::Installed {
                method,
                detail: format!("{detail} (remplace {})", installed.version),
            },
            other => other,
        })
    }
}
