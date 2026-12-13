//! Enregistrements, tentatives et évaluations persistés d'une opération IA.
use std::path::Path;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::*;
use crate::AiStorageError;

pub(super) fn legacy_ai_operation_schema_version() -> u32 {
    1
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiOperationAttempt {
    pub number: u32,
    pub started_at: DateTime<Utc>,
    pub completed_at: Option<DateTime<Utc>>,
    pub provider: Option<String>,
    /// Profil fournisseur qui a réellement répondu (après un éventuel fallback).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_profile_id: Option<String>,
    pub model: Option<String>,
    pub raw_response_path: Option<String>,
    #[serde(default)]
    pub intermediate_paths: Vec<String>,
    pub error: Option<AiOperationError>,
}

/// Une passe de parsing/validation locale. Elle est distincte d'une tentative
/// fournisseur : plusieurs évaluations locales peuvent réutiliser la même réponse.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiOperationEvaluation {
    pub number: u32,
    pub created_at: DateTime<Utc>,
    pub completed_at: Option<DateTime<Utc>>,
    pub source_attempt: Option<u32>,
    pub parsed_result_path: Option<String>,
    pub validated_result_path: Option<String>,
    pub error: Option<AiOperationError>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiOperationEvaluationInspection {
    pub evaluation: AiOperationEvaluation,
    pub parsed_result: Option<Value>,
    pub validated_result: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiOperationError {
    pub step: String,
    pub kind: String,
    pub message: String,
    pub fields: Vec<String>,
}

/// Identité immuable d'un appel fournisseur au sein d'une opération logique.
/// Elle permet de retrouver le même appel après redémarrage, sans confondre deux
/// unités, versions sémantiques ou contrats de requête différents.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AiOperationIdentity {
    pub run_id: String,
    pub operation_type: String,
    pub stage: String,
    pub unit_id: String,
    pub input_fingerprint: String,
    pub semantic_version: String,
    pub request_fingerprint: String,
}

impl AiOperationIdentity {
    pub(super) fn validate(&self) -> Result<(), AiStorageError> {
        AiOperationStore::validate_operation_id(&self.run_id)?;
        for (label, value) in [
            ("type d'opération", self.operation_type.as_str()),
            ("étape", self.stage.as_str()),
            ("unité", self.unit_id.as_str()),
            ("empreinte d'entrée", self.input_fingerprint.as_str()),
            ("version sémantique", self.semantic_version.as_str()),
            ("empreinte de requête", self.request_fingerprint.as_str()),
        ] {
            if value.is_empty() || value.len() > 512 || value.chars().any(char::is_control) {
                return Err(AiStorageError::Conflict(format!("{label} de l'identité IA invalide")));
            }
        }
        Ok(())
    }

    pub(super) fn stable_operation_id(&self) -> Result<String, AiStorageError> {
        self.validate()?;
        let bytes = serde_json::to_vec(self).map_err(|error| {
            AiStorageError::Persistence(format!("sérialisation de l'identité IA : {error}"))
        })?;
        let digest = Sha256::digest(bytes);
        let mut uuid_bytes = [0_u8; 16];
        uuid_bytes.copy_from_slice(&digest[..16]);
        // Identifiant déterministe portant les bits de version/variant UUID v5.
        uuid_bytes[6] = (uuid_bytes[6] & 0x0f) | 0x50;
        uuid_bytes[8] = (uuid_bytes[8] & 0x3f) | 0x80;
        Ok(Uuid::from_bytes(uuid_bytes).to_string())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiOperationRecord {
    #[serde(default = "legacy_ai_operation_schema_version")]
    pub schema_version: u32,
    pub operation_id: String,
    pub run_id: Option<String>,
    /// Absent sur les manifestes historiques ; présent pour les appels du moteur générique.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution_identity: Option<AiOperationIdentity>,
    pub operation_type: String,
    pub state: AiOperationState,
    /// Type de fournisseur (`openai`, `gemini`…) de la dernière réponse.
    pub provider: Option<String>,
    /// Profil fournisseur qui a produit la dernière réponse persistée.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_profile_id: Option<String>,
    pub model: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub raw_response_path: Option<String>,
    pub parsed_result_path: Option<String>,
    pub validated_result_path: Option<String>,
    pub correction_path: Option<String>,
    #[serde(default)]
    pub correction_paths: Vec<String>,
    #[serde(default)]
    pub attempts: Vec<AiOperationAttempt>,
    #[serde(default)]
    pub evaluations: Vec<AiOperationEvaluation>,
}

impl AiOperationRecord {
    /// Returns the provider attempt that produced the response currently exposed by the record.
    /// A later failed attempt must not make a previous response appear to belong to its request.
    pub fn response_attempt(&self) -> Option<&AiOperationAttempt> {
        let Some(response_path) = self.raw_response_path.as_deref() else {
            return self.attempts.iter().rev().find(|attempt| attempt.raw_response_path.is_some());
        };
        if let Some(attempt) = self
            .attempts
            .iter()
            .rev()
            .find(|attempt| attempt.raw_response_path.as_deref() == Some(response_path))
        {
            return Some(attempt);
        }

        // Certains manifestes historiques ne renseignaient que le chemin racine.
        // Quand le chemin encode explicitement attempt-N, on peut encore rétablir
        // la provenance sans attribuer arbitrairement la réponse à la dernière tentative.
        let attempt_directory = Path::new(response_path)
            .parent()
            .and_then(|parent| parent.file_name())
            .and_then(|name| name.to_str())?;
        let attempt_number = attempt_directory.strip_prefix("attempt-")?.parse::<u32>().ok()?;
        self.attempts
            .iter()
            .find(|attempt| attempt.number == attempt_number)
            .or_else(|| (self.attempts.len() == 1).then(|| &self.attempts[0]))
    }

    /// Returns the request attempt associated with the current response, or the latest
    /// provider attempt when the operation has not produced any response yet.
    pub fn request_attempt(&self) -> Option<&AiOperationAttempt> {
        self.response_attempt()
            .or_else(|| if self.raw_response_path.is_none() { self.attempts.last() } else { None })
    }
}

/// Point de reprise d'un appel IA interrompu, calculé sans contacter le fournisseur.
#[derive(Debug, Clone, PartialEq)]
pub enum AiResumePoint {
    /// Le résultat validé existe déjà : seul le checkpoint manquait.
    Validated(Value),
    /// Une réponse brute persistée doit être réévaluée localement.
    RawResponse(Value),
    /// Aucune réponse persistée : un nouvel appel fournisseur est nécessaire.
    NoResponse,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiOperationIntermediateArtifact {
    pub attempt: u32,
    pub path: String,
    pub value: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiOperationCorrectionArtifact {
    pub version: u32,
    pub path: String,
    pub value: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiOperationInspection {
    pub record: AiOperationRecord,
    pub raw_response: Option<Value>,
    pub parsed_result: Option<Value>,
    pub validated_result: Option<Value>,
    pub correction: Option<Value>,
    #[serde(default)]
    pub intermediate_results: Vec<AiOperationIntermediateArtifact>,
    #[serde(default)]
    pub evaluation_results: Vec<AiOperationEvaluationInspection>,
    #[serde(default)]
    pub correction_history: Vec<AiOperationCorrectionArtifact>,
}
