//! Parcours du plan : repli ordonné, prérequis et compte rendu des tentatives.

use super::*;

impl<'a> Installer<'a> {
    /// Exécute les étapes du plan dans l'ordre (prérequis d'abord).
    pub fn execute(
        &self,
        plan: &InstallPlan,
        observer: &mut dyn InstallObserver,
        cancel: &dyn Cancellation,
    ) -> InstallReport {
        let mut run = Run {
            observer,
            cancel,
            elevation_accepted: plan.needs_elevation(),
            refreshed: HashSet::new(),
            failed: HashSet::new(),
            report: InstallReport::default(),
        };
        for node in plan.manual() {
            if let Decision::Manual { guidance } = &node.decision {
                run.report.manual.push(ManualReport {
                    id: node.id,
                    name: node.name,
                    guidance: guidance.clone(),
                });
            }
        }
        self.execute_nodes(plan, &mut run, 0);
        run.report
    }

    fn execute_nodes(&self, plan: &InstallPlan, run: &mut Run<'_>, depth: usize) {
        for node in plan.steps() {
            if run.report.step(node.id).is_some() {
                continue;
            }
            let (outcome, attempts) = if run.cancel.is_cancelled() {
                (StepOutcome::Skipped { reason: "exécution annulée".to_owned() }, Vec::new())
            } else {
                self.install_node(node, run, depth)
            };
            if matches!(outcome, StepOutcome::Failed { .. } | StepOutcome::Skipped { .. }) {
                run.failed.insert(node.id);
            }
            run.observer
                .on_event(&InstallEvent::Finished { id: node.id, outcome: outcome.clone() });
            run.report.steps.push(StepReport { id: node.id, name: node.name, outcome, attempts });
        }
    }

    fn install_node(
        &self,
        node: &PlanNode,
        run: &mut Run<'_>,
        depth: usize,
    ) -> (StepOutcome, Vec<AttemptReport>) {
        let Decision::Install { candidate, fallbacks } = &node.decision else {
            return (
                StepOutcome::Skipped { reason: "aucune installation prévue".to_owned() },
                Vec::new(),
            );
        };
        let Some(spec) = find(node.id) else {
            return (
                StepOutcome::Failed {
                    kind: ErrorKind::InvalidCatalog,
                    message: format!("{} absent du catalogue", node.id.as_str()),
                },
                Vec::new(),
            );
        };
        if let ResourceState::Present { detail, .. } = self.inspector.refresh(node.id) {
            return (StepOutcome::AlreadyPresent { detail }, Vec::new());
        }
        let order =
            std::iter::once(*candidate).chain(fallbacks.iter().copied()).collect::<Vec<_>>();
        let mut attempts = Vec::new();
        let mut last_error: Option<DepsError> = None;
        // Procédure manuelle prévue en dernier recours : affichée quand un arrêt
        // de sécurité empêche les replis automatiques. Elle n'exécute rien.
        let guidance = order.iter().find_map(|index| match spec.candidates.get(*index)?.source {
            Source::Guided(guidance) => Some(guidance.message),
            _ => None,
        });
        for (position, index) in order.into_iter().enumerate() {
            let (Some(report), Some(declared)) = (
                node.candidates.iter().find(|report| report.index == index),
                spec.candidates.get(index),
            ) else {
                continue;
            };
            let missing = self.missing_prerequisites(&declared.prerequisites(), run);
            if position == 0 {
                if let Some(failed) = missing.iter().find(|id| run.failed.contains(id)) {
                    let error = DepsError::new(
                        ErrorKind::MissingPrerequisite,
                        format!("le prérequis {} n'a pas pu être installé", failed.display_name()),
                    );
                    attempts.push(attempt_report(report, Some(&error)));
                    last_error = Some(error);
                    continue;
                }
            } else {
                let failure = last_error.clone().unwrap_or_else(|| {
                    DepsError::new(
                        ErrorKind::NoCandidate,
                        "la méthode précédente n'est pas utilisable",
                    )
                });
                if !failure.kind.allows_fallback() {
                    break;
                }
                // Les droits demandés par les prérequis d'un repli comptent aussi.
                let prerequisites_elevate =
                    !missing.is_empty() && self.prerequisites_need_elevation(&missing);
                let new_privileges =
                    (report.elevation || prerequisites_elevate) && !run.elevation_accepted;
                if new_privileges || !missing.is_empty() {
                    let request = FallbackRequest {
                        id: node.id,
                        failure: &failure,
                        candidate: report,
                        new_privileges,
                        new_prerequisites: missing.clone(),
                    };
                    if !run.observer.confirm_fallback(&request) {
                        break;
                    }
                    if new_privileges {
                        run.elevation_accepted = true;
                    }
                }
                if !missing.is_empty() {
                    if let Err(error) = self.install_prerequisites(&missing, run, depth) {
                        attempts.push(attempt_report(report, Some(&error)));
                        last_error = Some(error);
                        continue;
                    }
                }
            }

            run.observer.on_event(&InstallEvent::Attempt {
                id: node.id,
                method: report.method,
                description: report.description.clone(),
            });
            match self.install_candidate(node.id, declared.source, run) {
                Ok(outcome) => {
                    attempts.push(attempt_report(report, None));
                    return (outcome, attempts);
                }
                Err(error) => {
                    run.observer.on_event(&InstallEvent::AttemptFailed {
                        id: node.id,
                        kind: error.kind,
                        message: error.message.clone(),
                    });
                    attempts.push(attempt_report(report, Some(&error)));
                    let stop = !error.kind.allows_fallback();
                    last_error = Some(error);
                    if stop {
                        break;
                    }
                }
            }
        }
        let error = last_error.unwrap_or_else(|| {
            DepsError::new(
                ErrorKind::NoCandidate,
                format!("aucune méthode utilisable pour {}", node.name),
            )
        });
        let message = match guidance {
            Some(guidance)
                if !error.kind.allows_fallback() && error.kind != ErrorKind::Cancelled =>
            {
                format!("{} ; installation manuelle possible : {guidance}", error.message)
            }
            _ => error.message,
        };
        (StepOutcome::Failed { kind: error.kind, message }, attempts)
    }

    pub(super) fn missing_prerequisites(
        &self,
        prerequisites: &[ResourceId],
        run: &Run<'_>,
    ) -> Vec<ResourceId> {
        prerequisites
            .iter()
            .copied()
            .filter(|id| {
                let installed_now = run.report.step(*id).is_some_and(|step| {
                    matches!(
                        step.outcome,
                        StepOutcome::Installed { .. }
                            | StepOutcome::AlreadyPresent { .. }
                            | StepOutcome::RestartRequired { .. }
                    )
                });
                !installed_now && !self.inspector.inspect(*id).is_present()
            })
            .collect()
    }

    /// Les prérequis à installer passent-ils par des droits administrateur ?
    /// Un plan impossible à calculer est traité comme tel, pour demander.
    fn prerequisites_need_elevation(&self, missing: &[ResourceId]) -> bool {
        let roots = missing
            .iter()
            .map(|id| Root { id: *id, importance: crate::model::Importance::Required })
            .collect::<Vec<_>>();
        plan(&roots, self.inspector).map_or(true, |subplan| subplan.needs_elevation())
    }

    /// Installe les prérequis d'un repli via un sous-plan.
    fn install_prerequisites(
        &self,
        missing: &[ResourceId],
        run: &mut Run<'_>,
        depth: usize,
    ) -> Result<()> {
        if depth >= MAX_FALLBACK_DEPTH {
            return Err(DepsError::new(
                ErrorKind::MissingPrerequisite,
                "prérequis de repli trop profondément imbriqués",
            ));
        }
        let roots = missing
            .iter()
            .map(|id| Root { id: *id, importance: crate::model::Importance::Required })
            .collect::<Vec<_>>();
        let subplan = plan(&roots, self.inspector)?;
        if let Some(blocked) = subplan.manual().next() {
            return Err(DepsError::new(
                ErrorKind::MissingPrerequisite,
                format!("le prérequis {} demande une installation manuelle", blocked.name),
            ));
        }
        self.execute_nodes(&subplan, run, depth.saturating_add(1));
        match missing.iter().find(|id| run.failed.contains(id)) {
            Some(failed) => Err(DepsError::new(
                ErrorKind::MissingPrerequisite,
                format!("le prérequis {} n'a pas pu être installé", failed.display_name()),
            )),
            None => Ok(()),
        }
    }

    pub(super) fn install_candidate(
        &self,
        id: ResourceId,
        source: Source,
        run: &mut Run<'_>,
    ) -> Result<StepOutcome> {
        let method = source.kind_label();
        match source {
            Source::Package { manager, packages } => {
                self.install_package(id, manager, packages, run)?;
                match self.inspector.refresh(id) {
                    ResourceState::Present { detail, .. } => {
                        Ok(StepOutcome::Installed { method, detail })
                    }
                    // Les paquets WinGet portables ajoutent un lien ou leur
                    // dossier au PATH, visible seulement dans un nouveau
                    // terminal ; ceux qui ne touchent pas au PATH sont trouvés
                    // par leur dossier d'installation déclaré au catalogue.
                    _ if manager.os() == Os::Windows => Ok(StepOutcome::RestartRequired { method }),
                    ResourceState::Unhealthy { reason, .. } => {
                        Err(DepsError::new(ErrorKind::VerificationFailed, reason))
                    }
                    ResourceState::Missing => Err(DepsError::new(
                        ErrorKind::VerificationFailed,
                        format!(
                            "{} reste introuvable après l'installation de {}",
                            id.display_name(),
                            source.describe()
                        ),
                    )),
                }
            }
            Source::GithubRelease(release) => {
                self.install_managed(id, method, run, |installer, lock, run| {
                    installer.github_release(id, &release, lock, run)
                })
            }
            Source::Download(download) => {
                self.install_managed(id, method, run, |installer, lock, run| {
                    installer.direct_download(id, &download, lock, run)
                })
            }
            Source::Build(build) => {
                self.install_managed(id, method, run, |installer, lock, run| {
                    installer.source_build(id, &build, lock, run)
                })
            }
            Source::Guided(guidance) => {
                Err(DepsError::new(ErrorKind::ManualActionRequired, guidance.message))
            }
        }
    }
}

/// Prérequis déclarés par le candidat du catalogue qui porte cette source.
pub(super) fn source_prerequisites(id: ResourceId, source: Source) -> Vec<ResourceId> {
    find(id)
        .into_iter()
        .flat_map(|spec| spec.candidates.iter())
        .find(|candidate| candidate.source == source)
        .map(|candidate| candidate.prerequisites())
        .unwrap_or_default()
}

pub(super) fn retry_event<'o>(
    id: ResourceId,
    observer: &'o mut dyn InstallObserver,
) -> impl FnMut(u32, &DepsError, Duration) + 'o {
    move |attempt, error, delay| {
        observer.on_event(&InstallEvent::Retrying {
            id,
            attempt,
            delay_ms: millis(delay),
            reason: error.message.clone(),
        });
    }
}

pub(super) fn millis(delay: Duration) -> u64 {
    u64::try_from(delay.as_millis()).unwrap_or(u64::MAX)
}

fn attempt_report(report: &CandidateReport, error: Option<&DepsError>) -> AttemptReport {
    AttemptReport {
        candidate: report.index,
        method: report.method,
        description: report.description.clone(),
        error: error.map(|error| error.message.clone()),
    }
}
