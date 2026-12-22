//! Reprise d'une opération IA : récupération locale des réponses déjà obtenues.
use std::fs;

use chrono::Utc;
use serde_json::Value;

use super::*;
use crate::AiStorageError;

impl AiOperationStore {
    pub(super) fn recover_unindexed_latest_raw_response(
        &self,
        record: &mut AiOperationRecord,
    ) -> Result<(), AiStorageError> {
        let Some(attempt) = record.attempts.last() else {
            return Ok(());
        };
        let attempt_number = attempt.number;
        let attempt_dir =
            self.operation_dir(&record.operation_id).join(format!("attempt-{attempt_number}"));
        Self::ensure_real_directory_if_present(&attempt_dir, "le dossier de tentative IA")?;
        let raw_path = attempt_dir.join("raw-response.json");
        let metadata = match fs::symlink_metadata(&raw_path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => {
                return Err(AiStorageError::Persistence(format!(
                    "inspection d'une réponse brute IA orpheline : {error}"
                )));
            }
        };
        if metadata.file_type().is_symlink() || !metadata.is_file() {
            return Err(AiStorageError::Conflict(
                "la réponse brute IA de la dernière tentative doit être un fichier régulier"
                    .to_owned(),
            ));
        }
        if metadata.len() > MAX_RAW_RESPONSE_BYTES {
            return Err(AiStorageError::Persistence(
                "la réponse brute IA de la dernière tentative dépasse la taille maximale"
                    .to_owned(),
            ));
        }
        let bytes =
            nemo_fs::read_bounded_required(&raw_path, MAX_RAW_RESPONSE_BYTES).map_err(|error| {
                AiStorageError::Persistence(format!(
                    "lecture de la réponse brute IA de la dernière tentative : {error}"
                ))
            })?;
        let _: Value = serde_json::from_slice(&bytes).map_err(|error| {
            AiStorageError::Persistence(format!(
                "réponse brute IA de la dernière tentative invalide : {error}"
            ))
        })?;
        let relative = raw_path
            .strip_prefix(&self.vault)
            .unwrap_or(&raw_path)
            .to_string_lossy()
            .replace('\\', "/");
        let latest_attempt_already_indexed = record.raw_response_path.as_deref()
            == Some(relative.as_str())
            && record.attempts.last().and_then(|attempt| attempt.raw_response_path.as_deref())
                == Some(relative.as_str());
        if latest_attempt_already_indexed {
            return Ok(());
        }
        record.raw_response_path = Some(relative.clone());
        if let Some(attempt) = record.attempts.last_mut() {
            attempt.raw_response_path = Some(relative);
            attempt.completed_at.get_or_insert_with(Utc::now);
        }
        if record.state == AiOperationState::Generating {
            record.state = record.state.transition_to(AiOperationState::Generated)?;
        }
        record.updated_at = Utc::now();
        self.write_json(&self.record_path(&record.operation_id), record)?;
        Ok(())
    }

    /// Détermine comment reprendre un appel stable trouvé dans un état non terminal
    /// après une interruption (crash, arrêt du processus).
    ///
    /// - un résultat déjà validé est renvoyé tel quel (l'opération passe à `Completed`) ;
    /// - une réponse brute de la dernière tentative, pas encore évaluée avec échec,
    ///   est renvoyée pour une évaluation locale, sans rappeler le fournisseur ;
    /// - sinon la tentative interrompue est close et l'appel passe en `RetryPending`,
    ///   seul cas où un nouvel appel fournisseur est nécessaire.
    pub fn prepare_resume(&mut self, operation_id: &str) -> Result<AiResumePoint, AiStorageError> {
        let mut record = self.load(operation_id)?;
        match record.state {
            AiOperationState::Completed | AiOperationState::Validated => {
                let validated =
                    read_optional_json(record.validated_result_path.as_deref(), &self.vault)?
                        .ok_or_else(|| {
                            AiStorageError::Conflict(
                                "opération IA validée sans résultat validé lisible".to_owned(),
                            )
                        })?;
                if record.state == AiOperationState::Validated {
                    self.mark_state(operation_id, AiOperationState::Completed)?;
                }
                return Ok(AiResumePoint::Validated(validated));
            }
            AiOperationState::RepairPending => {
                return Err(AiStorageError::Conflict(
                    "l'appel IA attend une correction manuelle ; la reprise automatique est refusée"
                        .to_owned(),
                ));
            }
            _ => {}
        }

        self.recover_unindexed_latest_raw_response(&mut record)?;
        let latest_attempt = record.attempts.last();
        let latest_raw = latest_attempt.and_then(|attempt| attempt.raw_response_path.clone());
        let latest_already_rejected = latest_attempt.is_some_and(|attempt| {
            record.evaluations.iter().any(|evaluation| {
                evaluation.source_attempt == Some(attempt.number)
                    && evaluation.error.is_some()
                    && evaluation.completed_at.is_some()
                    && !matches!(
                        evaluation.error.as_ref().map(|error| error.kind.as_str()),
                        Some("interrupted")
                    )
            })
        });

        if let Some(raw_path) = latest_raw.filter(|_| !latest_already_rejected) {
            self.prepare_local_retry(operation_id)?;
            let raw = read_optional_json(Some(&raw_path), &self.vault)?.ok_or_else(|| {
                AiStorageError::Conflict("réponse brute IA indexée mais introuvable".to_owned())
            })?;
            return Ok(AiResumePoint::RawResponse(raw));
        }

        if !matches!(record.state, AiOperationState::Interrupted | AiOperationState::RetryPending) {
            self.record_error(
                operation_id,
                AiOperationState::Interrupted,
                AiOperationError {
                    step: "resume".to_owned(),
                    kind: "interrupted".to_owned(),
                    message: "tentative interrompue avant toute réponse fournisseur persistée"
                        .to_owned(),
                    fields: Vec::new(),
                },
            )?;
        }
        self.mark_state(operation_id, AiOperationState::RetryPending)?;
        Ok(AiResumePoint::NoResponse)
    }

    /// Prépare une reprise purement locale. Cette méthode ne démarre jamais de tentative
    /// fournisseur et refuse les opérations qui n'ont conservé ni réponse ni correction.
    pub fn prepare_local_retry(
        &mut self,
        operation_id: &str,
    ) -> Result<AiOperationRecord, AiStorageError> {
        let mut record = self.load(operation_id)?;
        if record.state == AiOperationState::Completed {
            return Ok(record);
        }
        self.recover_unindexed_latest_raw_response(&mut record)?;
        let has_raw_response =
            read_optional_json(record.raw_response_path.as_deref(), &self.vault)?.is_some();
        let has_parsed_result =
            read_optional_json(record.parsed_result_path.as_deref(), &self.vault)?.is_some();
        let has_correction =
            read_optional_json(record.correction_path.as_deref(), &self.vault)?.is_some();
        if !has_raw_response && !has_parsed_result && !has_correction {
            return Err(AiStorageError::Conflict(
                "aucune réponse brute, aucun résultat parsé et aucune correction disponibles : une reprise locale sans appel IA est impossible".to_owned(),
            )
            );
        }

        if matches!(
            record.state,
            AiOperationState::Generating
                | AiOperationState::Parsing
                | AiOperationState::Validating
                | AiOperationState::Interrupted
        ) {
            record.state = record.state.transition_to(AiOperationState::Interrupted)?;
            record.updated_at = Utc::now();
            let interrupted_error = AiOperationError {
                step: "local_recovery".to_owned(),
                kind: "interrupted".to_owned(),
                message: "traitement interrompu avant sa clôture".to_owned(),
                fields: Vec::new(),
            };
            let mut evaluation_recorded = false;
            if let Some(evaluation) = record.evaluations.last_mut()
                && evaluation.completed_at.is_none()
            {
                evaluation.completed_at = Some(record.updated_at);
                evaluation.error = Some(interrupted_error.clone());
                evaluation_recorded = true;
            }
            if !evaluation_recorded
                && let Some(attempt) = record.attempts.last_mut()
                && attempt.completed_at.is_none()
            {
                attempt.completed_at = Some(record.updated_at);
                attempt.error.get_or_insert(interrupted_error);
            }
            self.write_json(&self.record_path(operation_id), &record)?;
        }

        if record.state != AiOperationState::RetryPending {
            record.state = record.state.transition_to(AiOperationState::RetryPending)?;
            record.updated_at = Utc::now();
            self.write_json(&self.record_path(operation_id), &record)?;
        }
        Ok(record)
    }
}
