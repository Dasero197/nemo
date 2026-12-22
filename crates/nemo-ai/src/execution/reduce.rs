//! Réduction hiérarchique des résultats partiels.
use super::*;

impl AiExecutionEngine {
    pub(super) fn reduce_results(
        &self,
        run: Run<'_>,
        mut children: Vec<AiStageResult>,
        input_budget: u32,
        output_budget: u32,
        reused: &mut u64,
    ) -> Result<(AiStageResult, u32), AiError> {
        let Run { checkpoints, operation_id, profile, provider, strategy, events, .. } = run;
        let budgets =
            profile.token_budgets().map_err(|error| AiError::Configuration(error.to_string()))?;
        let mut max_children = usize::try_from(budgets.reduce_max_children).unwrap_or(usize::MAX);
        let shrink_percent = profile.model_contract.output_estimation.reduce_group_shrink_percent;
        let mut level = 0_u32;

        while children.len() > 1 {
            level = level.saturating_add(1);
            let stage = format!("reduce-{level:04}");
            events.emit(event(
                operation_id,
                AiEventKind::StageStarted,
                Some(&stage),
                None,
                profile,
                None,
            ));

            // Une reprise repart du fan-in déjà retenu pour ce niveau : elle ne
            // rejoue pas l'échelle de troncatures qui l'avait fait baisser.
            if let Some(saved) =
                checkpoints.load_reduce_fan_in(operation_id, &stage, strategy.semantic_version())?
            {
                max_children = max_children.min(saved.max(2));
            }

            // Si une sortie Reduce reste tronquée après toutes les escalades de
            // tokens, on replanifie tout le niveau avec un fan-in plus faible.
            // Les checkpoints déjà réussis restent immuables et sont réutilisés
            // lorsque le nouveau regroupement conserve exactement leurs entrées.
            loop {
                let groups = self.pack_reduce_level(
                    profile,
                    strategy,
                    &children,
                    input_budget,
                    output_budget,
                    max_children,
                )?;
                events.emit(progress_event(
                    operation_id,
                    AiEventKind::Progress,
                    &stage,
                    &0,
                    &groups.len(),
                    profile,
                ));
                if groups.len() >= children.len() {
                    return Err(AiError::CannotReduce(format!(
                        "aucun regroupement ne réduit le nombre de résultats au niveau {level}"
                    )));
                }

                let mut next = Vec::with_capacity(groups.len());
                let mut replan_with = None;
                for group in &groups {
                    if group.len() == 1 && strategy.passthrough_single_reduce_child() {
                        next.push(group[0].clone());
                        events.emit(progress_event(
                            operation_id,
                            AiEventKind::Progress,
                            &stage,
                            &next.len(),
                            &groups.len(),
                            profile,
                        ));
                        continue;
                    }
                    let unit_id =
                        content_unit_id(&stage, group.iter().map(|child| child.id.as_str()))?;
                    let template = strategy.build_reduce(group)?;
                    let request = template.into_request(profile, output_budget);
                    let input_fingerprint = fingerprint(&(strategy.semantic_version(), group))?;
                    let request_fp = request_fingerprint(&request, profile, provider, strategy)?;
                    let output = if let Some(checkpoint) = checkpoints.load(
                        operation_id,
                        &stage,
                        &unit_id,
                        &input_fingerprint,
                        strategy.semantic_version(),
                        &request_fp,
                    )? {
                        *reused = reused.saturating_add(1);
                        run.note_served(&checkpoint.provider_profile_id);
                        events.emit(event(
                            operation_id,
                            AiEventKind::CheckpointReused,
                            Some(&stage),
                            Some(&unit_id),
                            profile,
                            None,
                        ));
                        checkpoint.result
                    } else {
                        match self.call_and_checkpoint(
                            run,
                            CallSpec {
                                stage: &stage,
                                unit_id: &unit_id,
                                input_fingerprint: &input_fingerprint,
                                request_fingerprint: &request_fp,
                                request,
                                input: AiStageInput::Reduce(group),
                            },
                        ) {
                            Ok(output) => output,
                            Err(AiError::Provider(error)) if is_output_truncation(&error) => {
                                if let Some(next_max_children) =
                                    shrink_reduce_fan_in(max_children, group.len(), shrink_percent)
                                {
                                    replan_with = Some(next_max_children);
                                    tracing::warn!(
                                        operation_id,
                                        stage,
                                        unit_id,
                                        failed_group_children = group.len(),
                                        previous_max_children = max_children,
                                        next_max_children,
                                        shrink_percent,
                                        "réponse Reduce toujours tronquée ; replanification avec des groupes plus petits"
                                    );
                                    let message = format!(
                                        "reduce_group_shrunk:max_children={next_max_children}"
                                    );
                                    events.emit(event(
                                        operation_id,
                                        AiEventKind::Progress,
                                        Some(&stage),
                                        Some(&unit_id),
                                        profile,
                                        Some(&message),
                                    ));
                                    break;
                                }
                                return Err(AiError::Provider(error));
                            }
                            Err(error) => return Err(error),
                        }
                    };
                    next.push(AiStageResult { id: unit_id, value: output });
                    events.emit(progress_event(
                        operation_id,
                        AiEventKind::Progress,
                        &stage,
                        &next.len(),
                        &groups.len(),
                        profile,
                    ));
                }

                if let Some(next_max_children) = replan_with {
                    max_children = next_max_children;
                    // Écriture au mieux : sans elle, la reprise rejoue la troncature.
                    if let Err(error) = checkpoints.save_reduce_fan_in(
                        operation_id,
                        &stage,
                        strategy.semantic_version(),
                        max_children,
                    ) {
                        tracing::warn!(%error, "fan-in Reduce non enregistré");
                    }
                    continue;
                }

                children = next;
                events.emit(event(
                    operation_id,
                    AiEventKind::StageCompleted,
                    Some(&stage),
                    None,
                    profile,
                    None,
                ));
                break;
            }
        }
        let root = children
            .into_iter()
            .next()
            .ok_or_else(|| AiError::CannotReduce("aucun résultat Map".to_owned()))?;
        Ok((root, level))
    }
}
