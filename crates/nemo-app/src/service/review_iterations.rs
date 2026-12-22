//! Cycle de revue itérative générique : lecture, choix, corrections, suspension et confirmation.

use super::*;

/// Retrouve un élément par sa référence complète ou courte ; l'erreur liste les références valides.
fn find_review_item_index(
    iteration: &ReviewIteration,
    reference: &str,
) -> Result<usize, CoreError> {
    iteration
        .items
        .iter()
        .position(|item| {
            item.item_ref == reference
                || nemo_domain::short_ref_from_str(&item.item_ref).as_deref() == Some(reference)
        })
        .ok_or_else(|| {
            let valid = iteration
                .items
                .iter()
                .take(8)
                .map(|item| {
                    nemo_domain::short_ref_from_str(&item.item_ref)
                        .unwrap_or_else(|| item.item_ref.clone())
                })
                .collect::<Vec<_>>()
                .join(", ");
            let more = if iteration.items.len() > 8 { ", …" } else { "" };
            CoreError::NotFound {
                entity: "élément de revue",
                reference: format!(
                    "{reference} (références valides : {valid}{more} ; `nemo iter` affiche la référence de chaque élément)"
                ),
            }
        })
}

/// Refus de démarrer une revue quand une itération est déjà ouverte : une seule à la fois
/// dans le vault. Même message quel que soit le type de revue ; l'état est dit en français
/// et la commande proposée correspond à cet état.
pub(super) fn review_iteration_already_open(current: &ReviewIteration) -> CoreError {
    let (state, way_out) = match current.state {
        ReviewIterationState::Suspended => (
            "en pause",
            "reprends-la avec `nemo iter resume`, ou annule-la avec `nemo iter cancel`",
        ),
        ReviewIterationState::AwaitingConfirmation => (
            "en attente de confirmation",
            "valide-la avec `nemo iter confirm --yes`, ou annule-la avec `nemo iter cancel`",
        ),
        _ => (
            "en cours",
            "réponds aux éléments restants (`nemo iter show` les liste, `nemo iter choose` ou `nemo iter all` répondent), puis valide avec `nemo iter confirm --yes`, ou annule-la avec `nemo iter cancel`",
        ),
    };
    CoreError::Conflict(format!(
        "une revue ({}) est déjà {state} ; {way_out} avant d'en démarrer une autre",
        current.id.short_ref()
    ))
}

impl NemoApp {
    /// Cas d'usage typé de choix provisoire sur un élément d'une itération de revue.
    #[tracing::instrument(skip_all, fields(operation = "topics.choose_review_item"))]
    pub fn choose_review_item_use_case(
        &self,
        input: &crate::ChooseReviewItemInput,
    ) -> Result<ApplicationResult<ReviewIteration>, AppError> {
        self.choose_review_iteration_item(
            &input.item_reference,
            &input.option_key,
            input.payload.clone(),
        )
        .map(ApplicationResult::ok)
    }

    /// Cas d'usage typé de réponse libre sur un élément d'une itération de revue.
    #[tracing::instrument(skip_all, fields(operation = "topics.respond_review_item"))]
    pub fn respond_review_item_use_case(
        &self,
        input: &crate::RespondReviewItemInput,
    ) -> Result<ApplicationResult<ReviewIteration>, AppError> {
        self.respond_review_iteration_item(&input.item_reference, &input.response)
            .map(ApplicationResult::ok)
    }

    /// Cas d'usage typé de correction structurée d'un élément de revue.
    #[tracing::instrument(skip_all, fields(operation = "topics.correct_review_item"))]
    pub fn correct_review_item_use_case(
        &self,
        input: &crate::CorrectReviewItemInput,
    ) -> Result<ApplicationResult<ReviewIteration>, AppError> {
        self.correct_review_iteration_item(
            &input.item_reference,
            input.content.as_deref(),
            input.latex.as_deref(),
            input.explanation.as_deref(),
        )
        .map(ApplicationResult::ok)
    }

    /// Cas d'usage typé d'application du même choix à tous les éléments.
    #[tracing::instrument(skip_all, fields(operation = "topics.choose_all_review_items"))]
    pub fn choose_all_review_items_use_case(
        &self,
        input: &crate::ChooseAllReviewItemsInput,
    ) -> Result<ApplicationResult<ReviewIteration>, AppError> {
        self.choose_all_review_iteration_items(&input.option_key).map(ApplicationResult::ok)
    }

    /// Cas d'usage typé de réouverture d'une itération en récapitulatif.
    #[tracing::instrument(skip_all, fields(operation = "topics.reopen_review_iteration"))]
    pub fn reopen_review_iteration_use_case(
        &self,
        input: &crate::ReopenReviewIterationInput,
    ) -> Result<ApplicationResult<ReviewIteration>, AppError> {
        self.reopen_review_iteration(input.item_reference.as_deref()).map(ApplicationResult::ok)
    }

    /// Cas d'usage typé de suspension de l'itération courante.
    #[tracing::instrument(skip_all, fields(operation = "topics.suspend_review_iteration"))]
    pub fn suspend_review_iteration_use_case(
        &self,
    ) -> Result<ApplicationResult<ReviewIteration>, AppError> {
        self.suspend_review_iteration().map(ApplicationResult::ok)
    }

    /// Cas d'usage typé de reprise de l'itération suspendue.
    #[tracing::instrument(skip_all, fields(operation = "topics.resume_review_iteration"))]
    pub fn resume_review_iteration_use_case(
        &self,
    ) -> Result<ApplicationResult<ReviewIteration>, AppError> {
        self.resume_review_iteration().map(ApplicationResult::ok)
    }

    /// Cas d'usage typé d'annulation de l'itération ouverte.
    #[tracing::instrument(skip_all, fields(operation = "topics.cancel_review_iteration"))]
    pub fn cancel_review_iteration_use_case(
        &self,
    ) -> Result<ApplicationResult<ReviewIteration>, AppError> {
        self.cancel_review_iteration().map(ApplicationResult::ok)
    }

    /// Cas d'usage typé de confirmation du récapitulatif et délégation des actions métier.
    #[tracing::instrument(skip_all, fields(operation = "topics.confirm_review_iteration"))]
    pub fn confirm_review_iteration_use_case(
        &self,
    ) -> Result<ApplicationResult<ReviewIteration>, AppError> {
        self.confirm_review_iteration().map(ApplicationResult::ok)
    }

    /// Confirme une itération uniquement après une réponse typée de l'interface hôte.
    /// Une annulation ou une absence de réponse laisse le récapitulatif en attente sans appliquer
    /// les décisions métier.
    #[tracing::instrument(skip_all, fields(operation = "review.confirm_interactive"))]
    pub fn confirm_review_iteration_with_interaction_use_case(
        &self,
        context: &mut crate::OperationContext<'_>,
    ) -> Result<ApplicationResult<Option<ReviewIteration>>, AppError> {
        let request = nemo_core::InteractionRequest {
            id: format!("review-confirm:{}", Uuid::now_v7()),
            kind: nemo_core::InteractionKind::Confirmation,
            prompt: "Appliquer définitivement toutes les décisions de ce récapitulatif ?"
                .to_owned(),
            options: vec!["Confirmer".to_owned(), "Annuler".to_owned()],
        };

        let confirmed = matches!(
            context.request_interaction(request),
            Some(nemo_core::OperationAction::Confirm { accepted: true, .. })
        );
        if confirmed {
            self.confirm_review_iteration().map(Some).map(ApplicationResult::ok)
        } else {
            Ok(ApplicationResult::ok(None))
        }
    }

    /// Retourne l'itération unique actuellement ouverte, quel que soit son état.
    pub fn current_review_iteration(&self) -> Result<Option<ReviewIteration>, AppError> {
        Ok(self.repository.current_review_iteration()?)
    }

    /// Cas d'usage typé de lecture de l'itération courante.
    #[tracing::instrument(skip_all, fields(operation = "review.current"))]
    pub fn current_review_iteration_use_case(
        &self,
        _input: &crate::CurrentReviewIterationInput,
    ) -> Result<ApplicationResult<Option<ReviewIteration>>, AppError> {
        self.current_review_iteration().map(ApplicationResult::ok)
    }

    /// Consulte les itérations récentes, y compris leurs réponses et corrections humaines.
    pub fn review_iteration_history(&self, limit: usize) -> Result<Vec<ReviewIteration>, AppError> {
        if !(1..=100).contains(&limit) {
            return Err(CoreError::Conflict(
                "la limite de l'historique doit être comprise entre 1 et 100".to_owned(),
            )
            .into());
        }
        Ok(self.repository.list_review_iterations(limit)?)
    }

    /// Cas d'usage typé de consultation de l'historique des itérations.
    #[tracing::instrument(skip_all, fields(operation = "review.history"))]
    pub fn review_iteration_history_use_case(
        &self,
        input: &crate::ListReviewIterationHistoryInput,
    ) -> Result<ApplicationResult<Vec<ReviewIteration>>, AppError> {
        self.review_iteration_history(input.limit).map(ApplicationResult::ok)
    }

    /// Enregistre le choix courant sans appliquer encore l'action métier.
    pub fn choose_review_iteration_item(
        &self,
        item_reference: &str,
        option_key: &str,
        payload: Option<serde_json::Value>,
    ) -> Result<ReviewIteration, AppError> {
        let mut iteration =
            self.repository.current_review_iteration()?.ok_or_else(|| CoreError::NotFound {
                entity: "itération de revue courante",
                reference: "aucune".to_owned(),
            })?;
        let item_ref =
            iteration.items[find_review_item_index(&iteration, item_reference)?].item_ref.clone();
        iteration.choose(&item_ref, option_key, payload)?;
        Ok(self.repository.save_review_iteration(&iteration)?)
    }

    /// Enregistre une réponse libre dans l'itération sans la confondre avec une mutation métier.
    pub fn respond_review_iteration_item(
        &self,
        item_reference: &str,
        response: &str,
    ) -> Result<ReviewIteration, AppError> {
        let response = response.trim();
        if response.is_empty()
            || response.chars().count() > 8_000
            || response
                .chars()
                .any(|character| character.is_control() && !matches!(character, '\n' | '\r' | '\t'))
        {
            return Err(CoreError::Conflict(
                "la réponse doit contenir entre 1 et 8000 caractères".to_owned(),
            )
            .into());
        }
        self.choose_review_iteration_item(
            item_reference,
            "respond",
            Some(serde_json::json!({"text": response})),
        )
    }

    /// Enregistre une correction structurée ; son application reste différée jusqu'à confirmation.
    pub fn correct_review_iteration_item(
        &self,
        item_reference: &str,
        content: Option<&str>,
        latex: Option<&str>,
        explanation: Option<&str>,
    ) -> Result<ReviewIteration, AppError> {
        if content.is_none() && latex.is_none() && explanation.is_none() {
            return Err(
                CoreError::Conflict("indique au moins un champ à corriger".to_owned()).into()
            );
        }
        let mut payload = serde_json::Map::new();
        for (name, value, maximum) in [
            ("content", content, MAX_DIGEST_REVIEW_CONTENT_CHARS),
            ("latex", latex, 20_000),
            ("explanation", explanation, 20_000),
        ] {
            if let Some(value) = value {
                let value = value.trim();
                if value.is_empty()
                    || value.chars().count() > maximum
                    || value.chars().any(|character| {
                        character.is_control() && !matches!(character, '\n' | '\r' | '\t')
                    })
                {
                    return Err(CoreError::Conflict(format!(
                        "le champ `{name}` doit contenir entre 1 et {maximum} caractères"
                    ))
                    .into());
                }
                payload.insert(name.to_owned(), serde_json::Value::String(value.to_owned()));
            }
        }
        self.choose_review_iteration_item(
            item_reference,
            "correct",
            Some(serde_json::Value::Object(payload)),
        )
    }

    /// Applique le même choix provisoire à tous les éléments, puis demande une confirmation globale.
    pub fn choose_all_review_iteration_items(
        &self,
        option_key: &str,
    ) -> Result<ReviewIteration, AppError> {
        let mut iteration =
            self.repository.current_review_iteration()?.ok_or_else(|| CoreError::NotFound {
                entity: "itération de revue courante",
                reference: "aucune".to_owned(),
            })?;
        if iteration.state == ReviewIterationState::AwaitingConfirmation {
            iteration.reopen_for_revision(None)?;
        } else if iteration.state == ReviewIterationState::Suspended {
            iteration.resume()?;
            if iteration.state == ReviewIterationState::AwaitingConfirmation {
                iteration.reopen_for_revision(None)?;
            }
        }
        iteration.choose_all(option_key)?;
        Ok(self.repository.save_review_iteration(&iteration)?)
    }

    /// Rouvre le récapitulatif en conservant le dernier choix de chaque élément.
    pub fn reopen_review_iteration(
        &self,
        item_reference: Option<&str>,
    ) -> Result<ReviewIteration, AppError> {
        let mut iteration =
            self.repository.current_review_iteration()?.ok_or_else(|| CoreError::NotFound {
                entity: "itération de revue courante",
                reference: "aucune".to_owned(),
            })?;
        let cursor = item_reference
            .map(|reference| find_review_item_index(&iteration, reference))
            .transpose()?;
        iteration.reopen_for_revision(cursor)?;
        Ok(self.repository.save_review_iteration(&iteration)?)
    }

    /// Suspend l'itération sans perdre le curseur ou les choix provisoires.
    pub fn suspend_review_iteration(&self) -> Result<ReviewIteration, AppError> {
        let mut iteration =
            self.repository.current_review_iteration()?.ok_or_else(|| CoreError::NotFound {
                entity: "itération de revue courante",
                reference: "aucune".to_owned(),
            })?;
        iteration.suspend()?;
        Ok(self.repository.save_review_iteration(&iteration)?)
    }

    /// Reprend l'unique itération suspendue à la position mémorisée.
    pub fn resume_review_iteration(&self) -> Result<ReviewIteration, AppError> {
        let mut iteration =
            self.repository.current_review_iteration()?.ok_or_else(|| CoreError::NotFound {
                entity: "itération de revue courante",
                reference: "aucune".to_owned(),
            })?;
        iteration.resume()?;
        Ok(self.repository.save_review_iteration(&iteration)?)
    }

    /// Annule l'itération ouverte ; les éléments métier restent inchangés.
    pub fn cancel_review_iteration(&self) -> Result<ReviewIteration, AppError> {
        let mut iteration =
            self.repository.current_review_iteration()?.ok_or_else(|| CoreError::NotFound {
                entity: "itération de revue courante",
                reference: "aucune".to_owned(),
            })?;
        iteration.cancel()?;
        Ok(self.repository.save_review_iteration(&iteration)?)
    }

    /// Confirme le récapitulatif et délègue les actions au bon adaptateur métier.
    /// Les réponses libres restent dans l'historique générique de l'itération.
    pub fn confirm_review_iteration(&self) -> Result<ReviewIteration, AppError> {
        let mut iteration =
            self.repository.current_review_iteration()?.ok_or_else(|| CoreError::NotFound {
                entity: "itération de revue courante",
                reference: "aucune".to_owned(),
            })?;
        if iteration.state == ReviewIterationState::Suspended {
            iteration.resume()?;
        }
        if iteration.state != ReviewIterationState::AwaitingConfirmation {
            return Err(CoreError::Conflict(
                "le récapitulatif doit être complet avant confirmation".to_owned(),
            )
            .into());
        }
        match iteration.kind.as_str() {
            "topic_suggestions" => self.apply_topic_suggestion_iteration(&iteration)?,
            "digest_items" => self.apply_digest_review_iteration(&iteration)?,
            "question_versions" => self.apply_question_version_review_iteration(&iteration)?,
            other => {
                return Err(CoreError::Conflict(format!(
                    "aucun adaptateur de finalisation pour l'itération `{other}`"
                ))
                .into());
            }
        }
        iteration.complete()?;
        Ok(self.repository.save_review_iteration(&iteration)?)
    }
}

#[cfg(test)]
mod already_open_tests {
    use super::*;

    fn iteration_in(
        state: ReviewIterationState,
    ) -> Result<ReviewIteration, Box<dyn std::error::Error>> {
        let options = vec![
            ReviewOption::new("approve", "Approuver", None, true)?,
            ReviewOption::new("reject", "Rejeter", None, false)?,
        ];
        let item = ReviewIterationItem::new(
            "a",
            "question",
            "Titre",
            "Résumé",
            serde_json::Value::Null,
            options,
        )?;
        let mut iteration =
            ReviewIteration::new("question_drafts", "course", "c", "Revue", vec![item])?;
        iteration.state = state;
        Ok(iteration)
    }

    #[test]
    fn message_is_french_tutoiement_and_names_the_command_for_the_state()
    -> Result<(), Box<dyn std::error::Error>> {
        for (state, label, command) in [
            (ReviewIterationState::Suspended, "en pause", "nemo iter resume"),
            (ReviewIterationState::InProgress, "en cours", "nemo iter show"),
            (
                ReviewIterationState::AwaitingConfirmation,
                "en attente de confirmation",
                "nemo iter confirm --yes",
            ),
        ] {
            let text = review_iteration_already_open(&iteration_in(state)?).to_string();
            assert!(text.contains(label) && text.contains(command), "{text}");
            assert!(text.contains("nemo iter cancel") && !text.contains("reprenez"), "{text}");
            assert!(!text.contains("suspended") && !text.contains("in_progress"), "{text}");
        }
        Ok(())
    }
}
