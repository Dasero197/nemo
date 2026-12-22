//! Itérations de revue des éléments d'un digest : démarrage et application à la confirmation.

use super::*;

/// Marche à suivre quand l'état d'un élément a changé hors de l'itération en cours.
const DIGEST_ITERATION_WAY_OUT: &str = "reporte-le avec `nemo iter revise` puis `nemo iter choose <élément> defer`, ou abandonne la revue avec `nemo iter cancel`";

impl NemoApp {
    /// Cas d'usage typé de démarrage d'une itération de revue pour les éléments d'un Digest.
    #[tracing::instrument(skip_all, fields(operation = "topics.start_digest_review_iteration"))]
    pub fn start_digest_review_iteration_use_case(
        &self,
        input: &crate::StartDigestReviewIterationInput,
    ) -> Result<ApplicationResult<ReviewIteration>, AppError> {
        self.start_digest_review_iteration(&input.run_reference).map(ApplicationResult::ok)
    }

    /// Démarre une revue itérative générique des éléments d'un digest en attente.
    /// Les choix et corrections sont provisoires jusqu'au récapitulatif confirmé.
    pub fn start_digest_review_iteration(
        &self,
        run_reference: &str,
    ) -> Result<ReviewIteration, AppError> {
        if let Some(current) = self.repository.current_review_iteration()? {
            return Err(super::review_iterations::review_iteration_already_open(&current).into());
        }
        self.resolve_digest_run_location_for_write(run_reference)?;
        let review = self.load_digest_review(run_reference)?;
        let options = vec![
            ReviewOption::new("approve", "Approuver", Some("Valider le contenu actuellement affiché".to_owned()), true)?,
            ReviewOption::new("reject", "Rejeter", Some("Écarter cet élément avec un motif conservé".to_owned()), false)?,
            ReviewOption::new("correct", "Corriger", Some("Saisir une correction humaine ; la correction sera approuvée à la confirmation".to_owned()), false)?,
            ReviewOption::new("defer", "Reporter", Some("Laisser cet élément en attente pour une prochaine revue".to_owned()), false)?,
            ReviewOption::new("respond", "Donner un avis", Some("Conserver un commentaire sans modifier le digest".to_owned()), false)?,
        ];
        let mut items = Vec::new();
        for reviewed in review
            .items
            .iter()
            .filter(|item| !matches!(item.review_state.as_str(), "approved" | "rejected"))
        {
            let kind = serde_json::to_value(reviewed.item.kind).map_err(|error| {
                CoreError::Persistence(format!("sérialisation du type de digest : {error}"))
            })?;
            let kind_label =
                super::digest_review_support::digest_item_kind_label(reviewed.item.kind);
            let origin_type = reviewed.item.effective_origin_type();
            let origin_label = super::digest_origin_label(origin_type);
            let derived_from_item_ids = reviewed
                .item
                .origin
                .as_ref()
                .map(|origin| origin.derived_from_item_ids.as_slice())
                .unwrap_or_default();
            let excerpt = reviewed
                .item
                .content
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .chars()
                .take(220)
                .collect::<String>();
            let summary = format!(
                "{} · {} · {} preuve(s) · {}",
                kind_label,
                origin_label,
                reviewed.item.evidence.len(),
                excerpt
            );
            let details = serde_json::json!({
                "digest_item_id": reviewed.item.id,
                "kind": kind,
                "subtype": reviewed.item.subtype,
                "origin": {
                    "type": origin_type,
                    "derived_from_item_ids": derived_from_item_ids,
                },
                "content": reviewed.item.content,
                "latex": reviewed.item.latex,
                "explanation": reviewed.item.explanation,
                "purposes": reviewed.item.purposes,
                "importance": reviewed.item.importance,
                "presentation": reviewed.item.presentation,
                "topic_ids": reviewed.item.topic_ids,
                "evidence": reviewed.item.evidence,
                "review_state": reviewed.review_state,
                "review_reason": reviewed.review_reason,
            });
            items.push(ReviewIterationItem::new(
                reviewed.item.id.clone(),
                "digest_item",
                format!("{} — {}", kind_label, reviewed.item.id),
                summary,
                details,
                options.clone(),
            )?);
        }
        if items.is_empty() {
            return Err(CoreError::Conflict(
                "ce digest ne contient aucun élément en attente de revue".to_owned(),
            )
            .into());
        }
        let iteration = ReviewIteration::new(
            "digest_items",
            "digest_run",
            review.run_reference.clone(),
            format!("Revue du digest {} — {}", review.run_reference, review.session_title),
            items,
        )?;
        self.repository.create_review_iteration(&iteration)?;
        Ok(iteration)
    }

    pub(super) fn apply_digest_review_iteration(
        &self,
        iteration: &ReviewIteration,
    ) -> Result<(), AppError> {
        let location = self.resolve_digest_run_location_for_write(&iteration.scope_ref)?;
        let latest = self.load_latest_digest_review_snapshot(
            &location.run_directory,
            &location.run_id.to_string(),
            &location.digest_sha256,
            &location.digest,
        )?;
        let mut states =
            latest.as_ref().map(|loaded| loaded.snapshot.items.clone()).unwrap_or_default();
        let mut changed = false;
        for review_item in &iteration.items {
            let selected = review_item.selected_option.as_deref().ok_or_else(|| {
                CoreError::Conflict(format!(
                    "l'élément `{}` n'a pas de décision",
                    review_item.title
                ))
            })?;
            if matches!(selected, "defer" | "respond") {
                continue;
            }
            let digest_item = location
                .digest
                .items
                .iter()
                .find(|item| item.id == review_item.item_ref)
                .ok_or_else(|| CoreError::NotFound {
                    entity: "élément de digest",
                    reference: review_item.item_ref.clone(),
                })?;
            let index = states.iter().position(|state| state.item_id == digest_item.id);
            let default_state = match digest_item.review_state {
                nemo_domain::digest::DigestReviewState::NeedsReview => "needs_review",
                nemo_domain::digest::DigestReviewState::Unsupported => "unsupported",
            };
            let mut state = index.map(|value| states[value].clone()).unwrap_or_else(|| {
                StoredDigestReviewItem {
                    item_id: digest_item.id.clone(),
                    review_state: default_state.to_owned(),
                    content_override: None,
                    latex_override: None,
                    explanation_override: None,
                    reason: None,
                    last_action: "pending".to_owned(),
                    updated_at: Utc::now().to_rfc3339(),
                }
            });
            let payload =
                review_item.selection_payload.as_ref().and_then(serde_json::Value::as_object);
            match selected {
                "approve" => {
                    if state.review_state == "approved" {
                        continue;
                    }
                    if state.review_state == "rejected" {
                        return Err(CoreError::Conflict(format!(
                            "l'élément `{}` a déjà été rejeté hors de cette itération ; {DIGEST_ITERATION_WAY_OUT}",
                            digest_item.id
                        ))
                        .into());
                    }
                    state.review_state = "approved".to_owned();
                    state.reason = None;
                    state.last_action = "approve".to_owned();
                }
                "reject" => {
                    if state.review_state == "rejected" {
                        continue;
                    }
                    if state.review_state == "approved" {
                        return Err(CoreError::Conflict(format!(
                            "l'élément `{}` a déjà été approuvé hors de cette itération ; {DIGEST_ITERATION_WAY_OUT}",
                            digest_item.id
                        ))
                        .into());
                    }
                    let reason = payload
                        .and_then(|value| value.get("reason"))
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or(DEFAULT_DIGEST_REVIEW_REJECTION_REASON)
                        .trim();
                    validate_digest_review_reason(reason)?;
                    state.review_state = "rejected".to_owned();
                    state.reason = Some(reason.to_owned());
                    state.last_action = "reject".to_owned();
                }
                "correct" => {
                    let content = payload
                        .and_then(|value| value.get("content"))
                        .and_then(serde_json::Value::as_str)
                        .map(str::trim);
                    let latex = payload
                        .and_then(|value| value.get("latex"))
                        .and_then(serde_json::Value::as_str)
                        .map(str::trim);
                    let explanation = payload
                        .and_then(|value| value.get("explanation"))
                        .and_then(serde_json::Value::as_str)
                        .map(str::trim);
                    validate_digest_correction_fields(content, latex, explanation)?;
                    if state.review_state == "approved" {
                        let unchanged = content
                            .is_none_or(|value| state.content_override.as_deref() == Some(value))
                            && latex
                                .is_none_or(|value| state.latex_override.as_deref() == Some(value))
                            && explanation.is_none_or(|value| {
                                state.explanation_override.as_deref() == Some(value)
                            });
                        if unchanged {
                            continue;
                        }
                        return Err(CoreError::Conflict(format!(
                            "l'élément `{}` a déjà été corrigé et approuvé avec un autre contenu ; {DIGEST_ITERATION_WAY_OUT}",
                            digest_item.id
                        ))
                        .into());
                    }
                    if state.review_state == "rejected" {
                        return Err(CoreError::Conflict(format!(
                            "l'élément `{}` a déjà été rejeté hors de cette itération et ne peut plus être corrigé ; {DIGEST_ITERATION_WAY_OUT}",
                            digest_item.id
                        ))
                        .into());
                    }
                    if let Some(value) = content {
                        state.content_override = Some(value.to_owned());
                    }
                    if let Some(value) = latex {
                        state.latex_override = Some(value.to_owned());
                    }
                    if let Some(value) = explanation {
                        state.explanation_override = Some(value.to_owned());
                    }
                    state.review_state = "approved".to_owned();
                    state.reason = None;
                    state.last_action = "correct_and_approve".to_owned();
                }
                other => {
                    return Err(CoreError::Conflict(format!(
                        "choix non pris en charge par l'adaptateur digest : {other}"
                    ))
                    .into());
                }
            }
            state.updated_at = Utc::now().to_rfc3339();
            if let Some(index) = index {
                states[index] = state;
            } else {
                states.push(state);
            }
            changed = true;
        }
        if changed {
            states.sort_by(|left, right| left.item_id.cmp(&right.item_id));
            self.persist_digest_review_snapshot(&location, latest, states)?;
        }
        Ok(())
    }
}
