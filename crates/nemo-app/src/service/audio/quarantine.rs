//! Réconciliation des segments mis en quarantaine d'une transcription.

use super::*;

impl NemoApp {
    /// Réévalue une quarantaine éditée et intègre uniquement les corrections valides.
    /// Cette opération ne crée aucune révision approuvée : l'appelant doit ensuite
    /// demander explicitement `save_transcription_revision_use_case`.
    pub fn reconcile_transcription_quarantine(
        &self,
        draft: &crate::TranscriptionEditDraft,
        main_segments: Vec<crate::TranscriptionSegmentEdit>,
        mut quarantine: serde_json::Value,
    ) -> Result<crate::TranscriptionQuarantineReconciliationOutcome, AppError> {
        let current =
            self.load_transcription_edit_draft(&draft.job_reference, &draft.run_reference)?;
        ensure_transcription_edit_draft_is_current(draft, &current)?;

        if quarantine.get("schema_version").and_then(serde_json::Value::as_u64) != Some(1)
            || quarantine.get("artifact_kind").and_then(serde_json::Value::as_str)
                != Some("transcription_quarantine")
        {
            return Err(CoreError::Conflict(
                "document de quarantaine absent, invalide ou de version non prise en charge"
                    .to_owned(),
            )
            .into());
        }
        if !quarantine.is_object() {
            return Err(CoreError::Conflict(
                "la racine du document de quarantaine doit être un objet".to_owned(),
            )
            .into());
        }
        let mut resolved = quarantine
            .get("resolved_entries")
            .and_then(serde_json::Value::as_array)
            .cloned()
            .unwrap_or_default();
        let entries = quarantine
            .get_mut("entries")
            .and_then(serde_json::Value::as_array_mut)
            .ok_or_else(|| {
                CoreError::Conflict(
                    "le document de quarantaine doit contenir un tableau `entries`".to_owned(),
                )
            })?;
        if entries.len() > 250_000 {
            return Err(CoreError::Conflict(
                "le document de quarantaine contient trop d'entrées".to_owned(),
            )
            .into());
        }
        let source_entries = std::mem::take(entries);

        let mut accepted = main_segments;
        let mut remaining = Vec::with_capacity(source_entries.len());
        let mut imported_count = 0_usize;
        let mut discarded_count = 0_usize;
        let mut automatic_repairs = Vec::new();

        for mut entry in source_entries {
            if entry.get("decision").and_then(serde_json::Value::as_str) == Some("discard") {
                discarded_count = discarded_count.saturating_add(1);
                let mut record = entry;
                if let Some(object) = record.as_object_mut() {
                    object.insert(
                        "status".to_owned(),
                        serde_json::Value::String("discarded".to_owned()),
                    );
                }
                resolved.push(record);
                continue;
            }

            let candidate = entry
                .get("correction")
                .cloned()
                .ok_or_else(|| CoreError::Conflict("correction absente".to_owned()))
                .and_then(|value| {
                    serde_json::from_value::<crate::TranscriptionSegmentEdit>(value).map_err(
                        |error| CoreError::Conflict(format!("correction invalide : {error}")),
                    )
                });
            let validation_error = match candidate {
                Err(error) => Some(error.to_string()),
                Ok(mut candidate) => {
                    let source_segment_index = entry
                        .get("source_segment_index")
                        .and_then(serde_json::Value::as_u64)
                        .and_then(|value| usize::try_from(value).ok())
                        .unwrap_or(0);
                    let mut candidate_repairs = Vec::new();
                    let duration_error = if let Some(duration) = draft.audio_duration_ms {
                        if candidate.start_ms >= duration {
                            Some(format!("le début corrigé est hors de l'audio ({duration} ms)"))
                        } else if candidate.end_ms > duration {
                            let overshoot = candidate.end_ms.saturating_sub(duration);
                            if overshoot <= 1 {
                                let original_end = candidate.end_ms;
                                candidate.end_ms = duration;
                                candidate_repairs.push(TranscriptionAutomaticRepair {
                                    source_segment_index,
                                    field: "end_ms".to_owned(),
                                    original_value_ms: original_end,
                                    repaired_value_ms: duration,
                                    reason: "dépassement d'au plus 1 ms, compatible avec un arrondi de conversion ; borne ajustée à la durée audio exacte".to_owned(),
                                });
                                None
                            } else {
                                Some(format!(
                                    "le segment corrigé dépasse la durée audio ({duration} ms) de {overshoot} ms"
                                ))
                            }
                        } else {
                            None
                        }
                    } else {
                        None
                    };
                    let canonical = TranscriptionSegment {
                        start_ms: candidate.start_ms,
                        end_ms: candidate.end_ms,
                        text: candidate.text.clone(),
                        speaker_label: candidate.speaker_label.clone(),
                        confidence: candidate.confidence,
                    };
                    let single = TranscriptionOutput {
                        detected_language: None,
                        diagnostics: Vec::new(),
                        segments: vec![canonical],
                    };
                    let single_error = single.validate().err().map(|error| error.to_string());
                    if let Some(error) = single_error.or(duration_error) {
                        Some(error)
                    } else {
                        let mut proposed = accepted.clone();
                        proposed.push(candidate.clone());
                        // L'ordre est recalculé par timestamp avant la validation globale.
                        proposed.sort_by_key(|segment| segment.start_ms);
                        let canonical_segments = proposed
                            .iter()
                            .map(|segment| TranscriptionSegment {
                                start_ms: segment.start_ms,
                                end_ms: segment.end_ms,
                                text: segment.text.clone(),
                                speaker_label: segment.speaker_label.clone(),
                                confidence: segment.confidence,
                            })
                            .collect();
                        let whole = TranscriptionOutput {
                            detected_language: draft.detected_language.clone(),
                            diagnostics: Vec::new(),
                            segments: canonical_segments,
                        };
                        match whole.validate() {
                            Ok(()) => {
                                accepted = proposed;
                                imported_count = imported_count.saturating_add(1);
                                automatic_repairs.extend(candidate_repairs.iter().cloned());
                                if let Some(object) = entry.as_object_mut() {
                                    object.insert(
                                        "status".to_owned(),
                                        serde_json::Value::String("reintegrated".to_owned()),
                                    );
                                    object.insert(
                                        "correction".to_owned(),
                                        serde_json::to_value(&candidate)
                                            .unwrap_or(serde_json::Value::Null),
                                    );
                                    if !candidate_repairs.is_empty() {
                                        object.insert(
                                            "automatic_repairs".to_owned(),
                                            serde_json::to_value(&candidate_repairs)
                                                .unwrap_or(serde_json::Value::Array(Vec::new())),
                                        );
                                    }
                                }
                                resolved.push(entry.clone());
                                None
                            }
                            Err(error) => Some(error.to_string()),
                        }
                    }
                }
            };

            if let Some(message) = validation_error {
                if let Some(object) = entry.as_object_mut() {
                    object.insert(
                        "status".to_owned(),
                        serde_json::Value::String("needs_correction".to_owned()),
                    );
                    object.insert(
                        "validation_issues".to_owned(),
                        serde_json::Value::Array(vec![serde_json::Value::String(message)]),
                    );
                }
                remaining.push(entry);
            }
        }

        accepted.sort_by_key(|segment| segment.start_ms);
        let remaining_count = remaining.len();
        if let Some(object) = quarantine.as_object_mut() {
            object.insert("entries".to_owned(), serde_json::Value::Array(remaining));
            object.insert("resolved_entries".to_owned(), serde_json::Value::Array(resolved));
            object.insert(
                "status".to_owned(),
                serde_json::Value::String(if remaining_count == 0 {
                    "reconciled".to_owned()
                } else {
                    "pending_review".to_owned()
                }),
            );
        }

        Ok(crate::TranscriptionQuarantineReconciliationOutcome {
            segments: accepted,
            quarantine,
            imported_count,
            discarded_count,
            remaining_count,
            automatic_repairs,
        })
    }

    /// Cas d'usage typé de réconciliation d'une quarantaine éditée.
    #[tracing::instrument(skip_all, fields(operation = "audio.reconcile_transcription_quarantine"))]
    pub fn reconcile_transcription_quarantine_use_case(
        &self,
        input: &crate::ReconcileTranscriptionQuarantineInput,
    ) -> Result<ApplicationResult<crate::TranscriptionQuarantineReconciliationOutcome>, AppError>
    {
        self.reconcile_transcription_quarantine(
            &input.draft,
            input.main_segments.clone(),
            input.quarantine.clone(),
        )
        .map(ApplicationResult::ok)
    }
}
