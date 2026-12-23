//! Cycle de vie des opérations IA : création, tentatives, validation, inspection et correction.
use nemo_fs::ReadablePath;
use std::{fs, path::Path};

use chrono::Utc;
use nemo_vault::Vault;
use serde::Serialize;
use serde_json::Value;
use uuid::Uuid;

use super::*;
use crate::AiStorageError;

impl AiOperationStore {
    pub fn open(vault: &Vault) -> Self {
        Self { vault: vault.root().to_path_buf() }
    }

    pub fn create(
        &self,
        operation_type: impl Into<String>,
        run_id: Option<&str>,
        provider: Option<&str>,
        model: Option<&str>,
    ) -> Result<AiOperationRecord, AiStorageError> {
        let operation_id = Uuid::now_v7().to_string();
        self.ensure_operation_storage_is_safe(&operation_id)?;
        let now = Utc::now();
        let record = AiOperationRecord {
            schema_version: AI_OPERATION_SCHEMA_VERSION,
            operation_id: operation_id.clone(),
            run_id: run_id.map(str::to_owned),
            execution_identity: None,
            operation_type: operation_type.into(),
            state: AiOperationState::Created,
            provider: provider.map(str::to_owned),
            provider_profile_id: None,
            model: model.map(str::to_owned),
            created_at: now,
            updated_at: now,
            raw_response_path: None,
            parsed_result_path: None,
            validated_result_path: None,
            correction_path: None,
            correction_paths: Vec::new(),
            attempts: Vec::new(),
            evaluations: Vec::new(),
        };
        nemo_fs::create_dir_all_private(self.operation_dir(&operation_id)).map_err(|error| {
            AiStorageError::Persistence(format!("création opération IA {}: {error}", operation_id))
        })?;
        self.write_json(&self.record_path(&operation_id), &record)?;
        tracing::info!(
            operation_id = %operation_id,
            operation_type = %record.operation_type,
            "opération IA créée"
        );
        Ok(record)
    }

    /// Crée ou retrouve le manifeste d'un appel fournisseur identifié de façon stable.
    /// La publication du dossier final est atomique : un autre processus voit soit
    /// le manifeste complet, soit aucun appel, jamais un dossier partiellement publié.
    pub fn create_execution_call(
        &self,
        identity: AiOperationIdentity,
        provider: Option<&str>,
        model: Option<&str>,
    ) -> Result<AiOperationRecord, AiStorageError> {
        let operation_id = identity.stable_operation_id()?;
        self.ensure_operation_storage_is_safe(&operation_id)?;

        match self.load(&operation_id) {
            Ok(existing) => {
                if existing.execution_identity.as_ref() != Some(&identity) {
                    return Err(AiStorageError::Conflict(
                        "collision d'identité pour un appel IA persistant".to_owned(),
                    ));
                }
                return Ok(existing);
            }
            Err(AiStorageError::NotFound { .. }) => {}
            Err(error) => return Err(error),
        }

        let operations_root = self.operations_root();
        nemo_fs::create_dir_all_private(&operations_root).map_err(|error| {
            AiStorageError::Persistence(format!("création du dossier des opérations IA : {error}"))
        })?;
        Self::ensure_real_directory_if_present(&operations_root, "le dossier des opérations IA")?;

        // Le staging est hors du dossier énuméré par list(), dans le même Vault
        // pour garantir un rename atomique sur le même système de fichiers.
        let ai_root = self.vault.join("ai");
        let staging_root = ai_root.join("operation-staging");
        Self::ensure_real_directory_if_present(&ai_root, "le dossier des données IA")?;
        nemo_fs::create_dir_all_private(&staging_root).map_err(|error| {
            AiStorageError::Persistence(format!("création du staging des opérations IA : {error}"))
        })?;
        Self::ensure_real_directory_if_present(&ai_root, "le dossier des données IA")?;
        Self::ensure_real_directory_if_present(&staging_root, "le staging des opérations IA")?;
        // Le staging vit dans un groupe verrouillé : si Nemo meurt avant la publication,
        // le balayage du vault retire le groupe (`Vault::sweep_crash_leftovers`). Le
        // dossier publié est un sous-dossier du groupe, le fichier de verrou reste derrière.
        let staging_group =
            nemo_fs::scratch::ScratchGroup::create(&staging_root).map_err(|error| {
                AiStorageError::Persistence(format!("création du staging d'un appel IA : {error}"))
            })?;
        let staging_dir = staging_group.path().join("operation");
        nemo_fs::create_dir_private(&staging_dir).map_err(|error| {
            AiStorageError::Persistence(format!("création du staging d'un appel IA : {error}"))
        })?;

        let now = Utc::now();
        let record = AiOperationRecord {
            schema_version: AI_OPERATION_SCHEMA_VERSION,
            operation_id: operation_id.clone(),
            run_id: Some(identity.run_id.clone()),
            execution_identity: Some(identity.clone()),
            operation_type: format!("{}:{}", identity.operation_type, identity.stage),
            state: AiOperationState::Created,
            provider: provider.map(str::to_owned),
            provider_profile_id: None,
            model: model.map(str::to_owned),
            created_at: now,
            updated_at: now,
            raw_response_path: None,
            parsed_result_path: None,
            validated_result_path: None,
            correction_path: None,
            correction_paths: Vec::new(),
            attempts: Vec::new(),
            evaluations: Vec::new(),
        };
        if let Err(error) = self.write_json(&staging_dir.join("operation.json"), &record) {
            let _cleanup = fs::remove_dir_all(&staging_dir);
            return Err(error);
        }

        let final_dir = self.operation_dir(&operation_id);
        match fs::rename(&staging_dir, &final_dir) {
            Ok(()) => {
                for directory_path in [&staging_root, &operations_root] {
                    if let Ok(directory) = fs::File::open(directory_path) {
                        let _ = directory.sync_all();
                    }
                }
                Ok(record)
            }
            Err(error) => {
                let _cleanup = fs::remove_dir_all(&staging_dir);
                // Un autre processus peut avoir publié exactement le même appel
                // entre notre lecture initiale et le rename atomique.
                if let Ok(existing) = self.load(&operation_id) {
                    if existing.execution_identity.as_ref() != Some(&identity) {
                        return Err(AiStorageError::Conflict(
                            "collision d'identité pour un appel IA persistant".to_owned(),
                        ));
                    }
                    return Ok(existing);
                }
                Err(AiStorageError::Persistence(format!(
                    "publication atomique d'un appel IA : {error}"
                )))
            }
        }
    }

    pub fn persist_raw_response(
        &mut self,
        operation_id: &str,
        raw_response: &[u8],
        provider: Option<&str>,
        model: Option<&str>,
    ) -> Result<AiOperationRecord, AiStorageError> {
        self.persist_served_response(operation_id, raw_response, provider, None, model)
    }

    /// Persiste la réponse brute avec la route qui l'a réellement produite
    /// (type de fournisseur, profil et modèle), y compris après un fallback.
    pub fn persist_served_response(
        &mut self,
        operation_id: &str,
        raw_response: &[u8],
        provider: Option<&str>,
        provider_profile_id: Option<&str>,
        model: Option<&str>,
    ) -> Result<AiOperationRecord, AiStorageError> {
        if u64::try_from(raw_response.len()).unwrap_or(u64::MAX) > MAX_RAW_RESPONSE_BYTES {
            return Err(AiStorageError::Conflict(format!(
                "réponse brute IA trop volumineuse (maximum : {} octets)",
                MAX_RAW_RESPONSE_BYTES
            )));
        }
        let _: Value = serde_json::from_slice(raw_response).map_err(|error| {
            AiStorageError::Persistence(format!("réponse brute IA invalide : {error}"))
        })?;
        let mut record = self.load(operation_id)?;
        let attempt = record.attempts.last().ok_or_else(|| {
            AiStorageError::Conflict(
                "aucune tentative IA active pour conserver la réponse brute".to_owned(),
            )
        })?;
        if attempt.completed_at.is_some() {
            return Err(AiStorageError::Conflict("la tentative IA est déjà terminée".to_owned()));
        }
        let next_state = record.state.transition_to(AiOperationState::Generated)?;
        nemo_fs::create_dir_all_private(self.operation_dir(operation_id)).map_err(|error| {
            AiStorageError::Persistence(format!("dossier réponse brute: {error}"))
        })?;
        let attempt_number = attempt.number;
        let attempt_dir =
            self.operation_dir(operation_id).join(format!("attempt-{attempt_number}"));
        Self::ensure_real_directory_if_present(&attempt_dir, "le dossier de tentative IA")?;
        nemo_fs::create_dir_all_private(&attempt_dir).map_err(|error| {
            AiStorageError::Persistence(format!("dossier tentative IA: {error}"))
        })?;
        Self::ensure_real_directory_if_present(&attempt_dir, "le dossier de tentative IA")?;
        let raw_path = attempt_dir.join("raw-response.json");
        if let Ok(metadata) = fs::symlink_metadata(&raw_path)
            && metadata.len() > MAX_RAW_RESPONSE_BYTES
        {
            return Err(AiStorageError::Persistence(
                "la réponse brute IA existante dépasse la taille maximale".to_owned(),
            ));
        }
        self.write_bytes_immutable(&raw_path, raw_response)?;
        let relative = raw_path.strip_prefix(&self.vault).unwrap_or(&raw_path);
        let relative = relative.to_string_lossy().replace('\\', "/");
        record.raw_response_path = Some(relative.clone());
        record.provider = provider.map(str::to_owned).or(record.provider.clone());
        record.provider_profile_id =
            provider_profile_id.map(str::to_owned).or(record.provider_profile_id.clone());
        record.model = model.map(str::to_owned).or(record.model.clone());
        record.state = next_state;
        record.updated_at = Utc::now();
        if let Some(attempt) = record.attempts.last_mut() {
            attempt.completed_at = Some(record.updated_at);
            attempt.provider = record.provider.clone();
            attempt.provider_profile_id = record.provider_profile_id.clone();
            attempt.model = record.model.clone();
            attempt.raw_response_path = Some(relative);
        }
        self.write_json(&self.record_path(operation_id), &record)?;
        tracing::info!(
            operation_id = %operation_id,
            attempt = attempt_number,
            "réponse IA brute conservée"
        );
        Ok(record)
    }

    pub fn start_attempt(
        &mut self,
        operation_id: &str,
        provider: Option<&str>,
        model: Option<&str>,
    ) -> Result<AiOperationRecord, AiStorageError> {
        let mut record = self.load(operation_id)?;
        if record.state != AiOperationState::Generating {
            return Err(AiStorageError::Conflict(format!(
                "impossible de démarrer une tentative IA depuis l'état « {} »",
                record.state.label()
            )));
        }
        let number = u32::try_from(record.attempts.len())
            .ok()
            .and_then(|count| count.checked_add(1))
            .ok_or_else(|| {
                AiStorageError::Conflict("nombre maximal de tentatives IA atteint".to_owned())
            })?;
        let now = Utc::now();
        let attempt = AiOperationAttempt {
            number,
            started_at: now,
            completed_at: None,
            provider: provider.map(str::to_owned),
            provider_profile_id: None,
            model: model.map(str::to_owned),
            raw_response_path: None,
            intermediate_paths: Vec::new(),
            error: None,
        };
        record.provider = provider.map(str::to_owned).or(record.provider);
        record.model = model.map(str::to_owned).or(record.model);
        record.attempts.push(attempt);
        record.updated_at = now;
        self.write_json(&self.record_path(operation_id), &record)?;
        Ok(record)
    }

    /// Persiste un artefact JSON intermédiaire immuable dans la tentative active
    /// et ajoute son chemin au manifeste de l'opération.
    ///
    /// Le nom est volontairement limité à un identifiant de fichier simple :
    /// aucun sous-répertoire ni chemin fourni par l'appelant n'est accepté.
    pub fn persist_intermediate_json<T: Serialize>(
        &mut self,
        operation_id: &str,
        name: &str,
        value: &T,
    ) -> Result<AiOperationRecord, AiStorageError> {
        if !is_valid_intermediate_artifact_name(name) {
            return Err(AiStorageError::Conflict(
                "nom d'artefact intermédiaire IA invalide".to_owned(),
            ));
        }

        let mut record = self.load(operation_id)?;
        if record.state != AiOperationState::Generating {
            return Err(AiStorageError::Conflict(format!(
                "impossible de conserver un artefact intermédiaire IA depuis l'état « {} »",
                record.state.label()
            )));
        }
        let active_attempt =
            record.attempts.last().filter(|attempt| attempt.completed_at.is_none()).ok_or_else(
                || {
                    AiStorageError::Conflict(
                        "aucune tentative IA active pour conserver un artefact intermédiaire"
                            .to_owned(),
                    )
                },
            )?;
        let attempt_number = active_attempt.number;
        let attempt_dir =
            self.operation_dir(operation_id).join(format!("attempt-{attempt_number}"));
        Self::ensure_real_directory_if_present(&attempt_dir, "le dossier de tentative IA")?;
        let path = attempt_dir.join(format!("{name}.json"));
        let relative = path
            .strip_prefix(&self.vault)
            .map_err(|_| {
                AiStorageError::Conflict(
                    "chemin d'artefact intermédiaire IA hors du coffre".to_owned(),
                )
            })?
            .to_string_lossy()
            .replace('\\', "/");
        let active_attempt = record.attempts.last().ok_or_else(|| {
            AiStorageError::Conflict(
                "l'opération IA ne contient aucune tentative enregistrée".to_owned(),
            )
        })?;
        if active_attempt.intermediate_paths.len() >= MAX_INTERMEDIATE_ARTIFACTS_PER_ATTEMPT
            && !active_attempt.intermediate_paths.contains(&relative)
        {
            return Err(AiStorageError::Conflict(format!(
                "nombre maximal d'artefacts intermédiaires atteint pour la tentative {attempt_number}"
            )));
        }
        let serialized = serde_json::to_vec_pretty(value).map_err(|error| {
            AiStorageError::Persistence(format!(
                "sérialisation de l'artefact intermédiaire IA : {error}"
            ))
        })?;
        if u64::try_from(serialized.len()).unwrap_or(u64::MAX) > MAX_INTERMEDIATE_ARTIFACT_BYTES {
            return Err(AiStorageError::Conflict(format!(
                "artefact intermédiaire IA trop volumineux (maximum : {} octets)",
                MAX_INTERMEDIATE_ARTIFACT_BYTES
            )));
        }

        match fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_file() => {
                return Err(AiStorageError::Conflict(
                    "un artefact intermédiaire IA existant doit être un fichier régulier"
                        .to_owned(),
                ));
            }
            Ok(_) => {
                let existing =
                    nemo_fs::read_bounded_required(&path, MAX_INTERMEDIATE_ARTIFACT_BYTES)
                        .map_err(|error| {
                            AiStorageError::Persistence(format!(
                                "lecture de l'artefact intermédiaire IA {} : {error}",
                                path.readable()
                            ))
                        })?;
                if existing != serialized {
                    return Err(AiStorageError::Conflict(format!(
                        "l'artefact intermédiaire IA `{name}` de la tentative {attempt_number} existe déjà avec un contenu différent"
                    )));
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                self.write_json(&path, value)?;
            }
            Err(error) => {
                return Err(AiStorageError::Persistence(format!(
                    "inspection de l'artefact intermédiaire IA {} : {error}",
                    path.readable()
                )));
            }
        }

        let attempt = record.attempts.last_mut().ok_or_else(|| {
            AiStorageError::Conflict(
                "l'opération IA ne contient aucune tentative enregistrée".to_owned(),
            )
        })?;
        if !attempt.intermediate_paths.contains(&relative) {
            if attempt.intermediate_paths.len() >= MAX_INTERMEDIATE_ARTIFACTS_PER_ATTEMPT {
                return Err(AiStorageError::Conflict(format!(
                    "nombre maximal d'artefacts intermédiaires atteint pour la tentative {attempt_number}"
                )));
            }
            attempt.intermediate_paths.push(relative);
        }
        record.updated_at = Utc::now();
        self.write_json(&self.record_path(operation_id), &record)?;
        tracing::debug!(
            operation_id = %operation_id,
            attempt = attempt_number,
            artifact = name,
            "artefact intermédiaire IA conservé"
        );
        Ok(record)
    }

    /// Ouvre une passe locale de parsing/validation si aucune n'est déjà active.
    /// L'évaluation est inscrite au manifeste dès l'entrée en Parsing afin que les
    /// erreurs survenant avant la production d'un JSON parsé restent historisées.
    pub(super) fn ensure_active_evaluation(
        &self,
        record: &mut AiOperationRecord,
    ) -> Result<(), AiStorageError> {
        if record.evaluations.last().is_some_and(|evaluation| evaluation.completed_at.is_none()) {
            return Ok(());
        }

        let mut number = match record.evaluations.last() {
            Some(evaluation) => evaluation.number.checked_add(1).ok_or_else(|| {
                AiStorageError::Conflict("nombre maximal d'évaluations IA atteint".to_owned())
            })?,
            None => 1,
        };
        let evaluations_root = self.operation_dir(&record.operation_id).join("evaluations");
        Self::ensure_real_directory_if_present(&evaluations_root, "le dossier des évaluations IA")?;
        nemo_fs::create_dir_all_private(&evaluations_root).map_err(|error| {
            AiStorageError::Persistence(format!("création du dossier des évaluations IA: {error}"))
        })?;
        Self::ensure_real_directory_if_present(&evaluations_root, "le dossier des évaluations IA")?;

        loop {
            let candidate = evaluations_root.join(format!("evaluation-{number:06}"));
            match fs::symlink_metadata(&candidate) {
                Ok(metadata) => {
                    if metadata.file_type().is_symlink() || !metadata.is_dir() {
                        return Err(AiStorageError::Conflict(
                            "un dossier d'évaluation IA existant doit être un répertoire réel"
                                .to_owned(),
                        ));
                    }
                    number = number.checked_add(1).ok_or_else(|| {
                        AiStorageError::Conflict(
                            "nombre maximal d'évaluations IA atteint".to_owned(),
                        )
                    })?;
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => break,
                Err(error) => {
                    return Err(AiStorageError::Persistence(format!(
                        "inspection du dossier d'évaluation IA : {error}"
                    )));
                }
            }
        }

        let evaluation_dir = evaluations_root.join(format!("evaluation-{number:06}"));
        nemo_fs::create_dir_private(&evaluation_dir).map_err(|error| {
            AiStorageError::Persistence(format!("création du dossier d'évaluation IA: {error}"))
        })?;
        Self::ensure_real_directory_if_present(&evaluation_dir, "le dossier d'évaluation IA")?;
        let now = Utc::now();
        record.evaluations.push(AiOperationEvaluation {
            number,
            created_at: now,
            completed_at: None,
            source_attempt: record.response_attempt().map(|attempt| attempt.number),
            parsed_result_path: None,
            validated_result_path: None,
            error: None,
        });
        Ok(())
    }

    pub(super) fn read_intermediate_artifact(
        &self,
        operation_id: &str,
        attempt_number: u32,
        relative_path: &str,
    ) -> Result<AiOperationIntermediateArtifact, AiStorageError> {
        Self::validate_operation_id(operation_id)?;
        let prefix = format!("operations/{operation_id}/attempt-{attempt_number}/");
        let filename = relative_path.strip_prefix(&prefix).ok_or_else(|| {
            AiStorageError::Conflict(
                "chemin d'artefact intermédiaire IA hors de sa tentative".to_owned(),
            )
        })?;
        let Some(name) = filename.strip_suffix(".json") else {
            return Err(AiStorageError::Conflict(
                "extension d'artefact intermédiaire IA invalide".to_owned(),
            ));
        };
        if !is_valid_intermediate_artifact_name(name) {
            return Err(AiStorageError::Conflict(
                "nom d'artefact intermédiaire IA invalide".to_owned(),
            ));
        }
        let attempt_dir =
            self.operation_dir(operation_id).join(format!("attempt-{attempt_number}"));
        Self::ensure_real_directory_if_present(&attempt_dir, "le dossier de tentative IA")?;
        let path = attempt_dir.join(filename);
        let metadata = fs::symlink_metadata(&path).map_err(|error| {
            AiStorageError::Persistence(format!(
                "lecture de l'artefact intermédiaire IA {} : {error}",
                path.readable()
            ))
        })?;
        if metadata.file_type().is_symlink() || !metadata.is_file() {
            return Err(AiStorageError::Conflict(
                "un artefact intermédiaire IA doit être un fichier régulier".to_owned(),
            ));
        }
        if metadata.len() > MAX_INTERMEDIATE_ARTIFACT_BYTES {
            return Err(AiStorageError::Persistence(format!(
                "artefact intermédiaire IA trop volumineux : {} octets",
                metadata.len()
            )));
        }
        let bytes = nemo_fs::read_bounded_required(&path, MAX_INTERMEDIATE_ARTIFACT_BYTES)
            .map_err(|error| {
                AiStorageError::Persistence(format!(
                    "lecture de l'artefact intermédiaire IA {} : {error}",
                    path.readable()
                ))
            })?;
        let value = serde_json::from_slice(&bytes).map_err(|error| {
            AiStorageError::Persistence(format!(
                "désérialisation de l'artefact intermédiaire IA {} : {error}",
                path.readable()
            ))
        })?;
        Ok(AiOperationIntermediateArtifact {
            attempt: attempt_number,
            path: relative_path.to_owned(),
            value,
        })
    }

    pub(super) fn load(&self, operation_id: &str) -> Result<AiOperationRecord, AiStorageError> {
        self.ensure_operation_storage_is_safe(operation_id)?;
        let path = self.record_path(operation_id);
        let metadata = fs::symlink_metadata(&path).map_err(|error| AiStorageError::NotFound {
            entity: "opération IA",
            reference: format!("{operation_id}: {error}"),
        })?;
        if metadata.len() > MAX_OPERATION_ARTIFACT_BYTES {
            return Err(AiStorageError::Persistence(
                "manifeste d'opération IA trop volumineux".to_owned(),
            ));
        }
        let bytes = nemo_fs::read_bounded_required(&path, MAX_OPERATION_ARTIFACT_BYTES).map_err(
            |error| AiStorageError::NotFound {
                entity: "opération IA",
                reference: format!("{operation_id}: {error}"),
            },
        )?;
        let mut record: AiOperationRecord = serde_json::from_slice(&bytes).map_err(|error| {
            AiStorageError::Persistence(format!("lecture opération IA {operation_id}: {error}"))
        })?;
        if record.operation_id != operation_id {
            return Err(AiStorageError::Persistence(
                "l'identifiant du manifeste ne correspond pas à son dossier".to_owned(),
            ));
        }
        if record.schema_version > AI_OPERATION_SCHEMA_VERSION {
            return Err(AiStorageError::Persistence(format!(
                "version de schéma {} non prise en charge pour l'opération IA {operation_id}",
                record.schema_version
            )));
        }
        if record.schema_version < AI_OPERATION_SCHEMA_VERSION {
            if let Some(correction_path) = record.correction_path.as_ref()
                && !record.correction_paths.contains(correction_path)
            {
                record.correction_paths.push(correction_path.clone());
            }
            if record.evaluations.is_empty() && record.parsed_result_path.is_some() {
                let evaluation_is_closed = record.validated_result_path.is_some()
                    || matches!(
                        record.state,
                        AiOperationState::Validated
                            | AiOperationState::Completed
                            | AiOperationState::ValidationFailed
                            | AiOperationState::RepairPending
                            | AiOperationState::RetryPending
                            | AiOperationState::Failed
                            | AiOperationState::Interrupted
                    );
                let evaluation_error = if matches!(
                    record.state,
                    AiOperationState::ValidationFailed
                        | AiOperationState::Interrupted
                        | AiOperationState::Failed
                ) {
                    record.attempts.last().and_then(|attempt| attempt.error.clone())
                } else {
                    None
                };
                record.evaluations.push(AiOperationEvaluation {
                    number: 1,
                    created_at: record.created_at,
                    completed_at: evaluation_is_closed.then_some(record.updated_at),
                    source_attempt: record.response_attempt().map(|attempt| attempt.number),
                    parsed_result_path: record.parsed_result_path.clone(),
                    validated_result_path: record.validated_result_path.clone(),
                    error: evaluation_error,
                });
            }
            record.schema_version = AI_OPERATION_SCHEMA_VERSION;
            record.updated_at = Utc::now();
            self.write_json(&path, &record)?;
        }
        Ok(record)
    }

    pub fn inspect(&self, operation_id: &str) -> Result<AiOperationInspection, AiStorageError> {
        let record = self.load(operation_id)?;
        let mut intermediate_results = Vec::new();
        for attempt in &record.attempts {
            for path in &attempt.intermediate_paths {
                intermediate_results.push(self.read_intermediate_artifact(
                    &record.operation_id,
                    attempt.number,
                    path,
                )?);
            }
        }
        let mut correction_history = Vec::with_capacity(record.correction_paths.len());
        for (index, path) in record.correction_paths.iter().enumerate() {
            let value = read_optional_json(Some(path), &self.vault)?.ok_or_else(|| {
                AiStorageError::Persistence(format!("correction IA versionnée absente : {path}"))
            })?;
            correction_history.push(AiOperationCorrectionArtifact {
                version: u32::try_from(index + 1).unwrap_or(u32::MAX),
                path: path.clone(),
                value,
            });
        }
        let mut evaluation_results = Vec::with_capacity(record.evaluations.len());
        for evaluation in &record.evaluations {
            evaluation_results.push(AiOperationEvaluationInspection {
                evaluation: evaluation.clone(),
                parsed_result: read_optional_json(
                    evaluation.parsed_result_path.as_deref(),
                    &self.vault,
                )?,
                validated_result: read_optional_json(
                    evaluation.validated_result_path.as_deref(),
                    &self.vault,
                )?,
            });
        }
        Ok(AiOperationInspection {
            raw_response: read_optional_json(record.raw_response_path.as_deref(), &self.vault)?,
            parsed_result: read_optional_json(record.parsed_result_path.as_deref(), &self.vault)?,
            validated_result: read_optional_json(
                record.validated_result_path.as_deref(),
                &self.vault,
            )?,
            correction: read_optional_json(record.correction_path.as_deref(), &self.vault)?,
            intermediate_results,
            evaluation_results,
            correction_history,
            record,
        })
    }

    /// Reconnaît les anciens dossiers créés uniquement pour héberger des
    /// checkpoints sous `operations/<run-id>/checkpoints`. Ce ne sont pas des
    /// opérations persistées : ils ne possèdent aucun manifeste et ne doivent
    /// donc pas être interprétés comme des opérations corrompues.
    pub(super) fn is_legacy_checkpoint_container(
        &self,
        operation_dir: &Path,
    ) -> Result<bool, AiStorageError> {
        let manifest = operation_dir.join("operation.json");
        match fs::symlink_metadata(&manifest) {
            Ok(_) => return Ok(false),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(AiStorageError::Persistence(format!(
                    "inspection du manifeste d'opération IA: {error}"
                )));
            }
        }

        let mut entries = fs::read_dir(operation_dir).map_err(|error| {
            AiStorageError::Persistence(format!(
                "inspection d'un ancien dossier de checkpoints IA: {error}"
            ))
        })?;
        let Some(entry) = entries.next() else {
            return Ok(false);
        };
        let entry = entry.map_err(|error| {
            AiStorageError::Persistence(format!(
                "inspection d'un ancien dossier de checkpoints IA: {error}"
            ))
        })?;
        if entry.file_name() != std::ffi::OsStr::new("checkpoints") {
            return Ok(false);
        }
        if let Some(extra) = entries.next() {
            extra.map_err(|error| {
                AiStorageError::Persistence(format!(
                    "inspection d'un ancien dossier de checkpoints IA: {error}"
                ))
            })?;
            return Ok(false);
        }
        let metadata = entry.file_type().map_err(|error| {
            AiStorageError::Persistence(format!(
                "inspection du dossier historique de checkpoints IA: {error}"
            ))
        })?;
        if metadata.is_symlink() {
            return Err(AiStorageError::Conflict(
                "un lien symbolique est interdit dans les anciens checkpoints IA".to_owned(),
            ));
        }
        Ok(metadata.is_dir())
    }

    pub fn list(&self) -> Result<Vec<AiOperationRecord>, AiStorageError> {
        let root = self.operations_root();
        let root_type = match fs::symlink_metadata(&root) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => {
                return Err(AiStorageError::Persistence(format!(
                    "inspection du dossier opérations IA: {error}"
                )));
            }
        };
        if !root_type.is_dir() || root_type.file_type().is_symlink() {
            return Err(AiStorageError::Conflict(
                "le dossier des opérations IA doit être un répertoire réel".to_owned(),
            ));
        }
        let mut records = Vec::new();
        for entry in fs::read_dir(root)
            .map_err(|error| AiStorageError::Persistence(format!("liste opérations IA: {error}")))?
        {
            let entry = entry.map_err(|error| {
                AiStorageError::Persistence(format!("entrée opération IA: {error}"))
            })?;
            let entry_type = entry.file_type().map_err(|error| {
                AiStorageError::Persistence(format!("inspection d'une opération IA: {error}"))
            })?;
            if entry_type.is_symlink() {
                return Err(AiStorageError::Conflict(
                    "un lien symbolique est interdit dans les opérations IA".to_owned(),
                ));
            }
            if entry_type.is_dir() {
                let name = entry.file_name();
                let name = name.to_str().ok_or_else(|| {
                    AiStorageError::Persistence("identifiant d'opération IA non UTF-8".to_owned())
                })?;
                if self.is_legacy_checkpoint_container(&entry.path())? {
                    continue;
                }
                records.push(self.load(name)?);
            }
        }
        records.sort_by_key(|left| std::cmp::Reverse(left.updated_at));
        Ok(records)
    }

    pub fn mark_state(
        &mut self,
        operation_id: &str,
        state: AiOperationState,
    ) -> Result<AiOperationRecord, AiStorageError> {
        let mut record = self.load(operation_id)?;
        record.state = record.state.transition_to(state)?;
        if state == AiOperationState::Parsing {
            self.ensure_active_evaluation(&mut record)?;
        }
        record.updated_at = Utc::now();
        if state == AiOperationState::Completed
            && let Some(evaluation) = record.evaluations.last_mut()
            && evaluation.completed_at.is_none()
        {
            evaluation.completed_at = Some(record.updated_at);
        }
        self.write_json(&self.record_path(operation_id), &record)?;
        Ok(record)
    }

    pub fn persist_parsed(
        &mut self,
        operation_id: &str,
        parsed: &Value,
    ) -> Result<AiOperationRecord, AiStorageError> {
        let mut record = self.load(operation_id)?;
        let next_state = record.state.transition_to(AiOperationState::Parsing)?;
        self.ensure_active_evaluation(&mut record)?;
        let evaluation = record.evaluations.last().ok_or_else(|| {
            AiStorageError::Conflict(
                "aucune évaluation locale active pour conserver le résultat parsé".to_owned(),
            )
        })?;
        if evaluation.parsed_result_path.is_some() || evaluation.completed_at.is_some() {
            return Err(AiStorageError::Conflict(
                "la dernière évaluation IA possède déjà un résultat parsé ou est terminée"
                    .to_owned(),
            ));
        }
        let number = evaluation.number;
        let evaluation_dir = self
            .operation_dir(operation_id)
            .join("evaluations")
            .join(format!("evaluation-{number:06}"));
        Self::ensure_real_directory_if_present(&evaluation_dir, "le dossier d'évaluation IA")?;
        let path = evaluation_dir.join("parsed-result.json");
        self.write_json_immutable(&path, parsed)?;
        let relative =
            path.strip_prefix(&self.vault).unwrap_or(&path).to_string_lossy().replace('\\', "/");
        let now = Utc::now();
        if let Some(evaluation) = record.evaluations.last_mut() {
            evaluation.parsed_result_path = Some(relative.clone());
        }
        // Ces pointeurs racine restent disponibles pour les lecteurs historiques.
        record.parsed_result_path = Some(relative);
        record.state = next_state;
        record.updated_at = now;
        self.write_json(&self.record_path(operation_id), &record)?;
        Ok(record)
    }

    pub fn persist_validated(
        &mut self,
        operation_id: &str,
        validated: &Value,
    ) -> Result<AiOperationRecord, AiStorageError> {
        let mut record = self.load(operation_id)?;
        let next_state = record.state.transition_to(AiOperationState::Validated)?;
        let evaluation = record.evaluations.last().ok_or_else(|| {
            AiStorageError::Conflict(
                "aucune évaluation locale active pour conserver le résultat validé".to_owned(),
            )
        })?;
        if evaluation.completed_at.is_some() || evaluation.parsed_result_path.is_none() {
            return Err(AiStorageError::Conflict(
                "la dernière évaluation IA est déjà terminée ou ne possède aucun résultat parsé"
                    .to_owned(),
            ));
        }
        let number = evaluation.number;
        let evaluation_dir = self
            .operation_dir(operation_id)
            .join("evaluations")
            .join(format!("evaluation-{number:06}"));
        Self::ensure_real_directory_if_present(&evaluation_dir, "le dossier d'évaluation IA")?;
        let path = evaluation_dir.join("validated-result.json");
        self.write_json_immutable(&path, validated)?;
        let relative =
            path.strip_prefix(&self.vault).unwrap_or(&path).to_string_lossy().replace('\\', "/");
        let now = Utc::now();
        if let Some(evaluation) = record.evaluations.last_mut() {
            evaluation.validated_result_path = Some(relative.clone());
            evaluation.completed_at = Some(now);
        }
        // Pointeur courant conservé pour compatibilité avec les anciens consommateurs.
        record.validated_result_path = Some(relative);
        record.state = next_state;
        record.updated_at = now;
        self.write_json(&self.record_path(operation_id), &record)?;
        Ok(record)
    }

    pub fn record_error(
        &mut self,
        operation_id: &str,
        state: AiOperationState,
        error: AiOperationError,
    ) -> Result<AiOperationRecord, AiStorageError> {
        let mut record = self.load(operation_id)?;
        if !matches!(
            state,
            AiOperationState::ValidationFailed
                | AiOperationState::Interrupted
                | AiOperationState::Failed
        ) {
            return Err(AiStorageError::Conflict(format!(
                "l'état « {} » ne représente pas un échec d'opération IA",
                state.label()
            )));
        }
        let previous_state = record.state;
        record.state = record.state.transition_to(state)?;
        record.updated_at = Utc::now();
        let mut error_for_attempt = Some(error.clone());
        if matches!(
            state,
            AiOperationState::ValidationFailed
                | AiOperationState::Interrupted
                | AiOperationState::Failed
        ) && let Some(evaluation) = record.evaluations.last_mut()
            && evaluation.completed_at.is_none()
        {
            evaluation.completed_at = Some(record.updated_at);
            evaluation.error = Some(error.clone());
            error_for_attempt = None;
        } else if state == AiOperationState::Failed
            && previous_state == AiOperationState::Validated
            && let Some(evaluation) = record.evaluations.last_mut()
        {
            // La validation locale est terminée, mais la publication métier a échoué.
            // Conserver cette erreur sur l'évaluation évite de falsifier l'essai fournisseur.
            evaluation.error = Some(error.clone());
            error_for_attempt = None;
        }
        if let Some(error) = error_for_attempt
            && let Some(attempt) = record.attempts.last_mut()
        {
            if attempt.completed_at.is_none() {
                attempt.completed_at = Some(record.updated_at);
            }
            attempt.error = Some(error);
        }
        self.write_json(&self.record_path(operation_id), &record)?;
        Ok(record)
    }

    pub fn correct(
        &mut self,
        operation_id: &str,
        correction: &Value,
    ) -> Result<AiOperationRecord, AiStorageError> {
        let mut record = self.load(operation_id)?;
        let next_state = record.state.transition_to(AiOperationState::RepairPending)?;
        let mut correction_paths = record.correction_paths.clone();
        if let Some(previous_path) = record.correction_path.as_ref()
            && !correction_paths.contains(previous_path)
        {
            correction_paths.push(previous_path.clone());
        }
        let version = correction_paths.len().checked_add(1).ok_or_else(|| {
            AiStorageError::Conflict("nombre maximal de corrections IA atteint".to_owned())
        })?;
        let path = self.operation_dir(operation_id).join(format!("correction-v{version:06}.json"));
        self.write_json_immutable(&path, correction)?;
        let relative =
            path.strip_prefix(&self.vault).unwrap_or(&path).to_string_lossy().replace('\\', "/");
        correction_paths.push(relative.clone());
        record.correction_paths = correction_paths;
        record.correction_path = Some(relative);
        record.state = next_state;
        record.updated_at = Utc::now();
        self.write_json(&self.record_path(operation_id), &record)?;
        Ok(record)
    }
}
