//! Checkpoints immuables des niveaux Reduce.
//!
//! Chaque niveau conserve son plan, son manifeste et les tentatives de chaque
//! unité. À la reprise, les unités réussies sont vérifiées puis réutilisées ;
//! les unités pending, failed ou running interrompues reçoivent une nouvelle
//! tentative sans écraser les artefacts précédents.

use std::{
    fs::{self, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
};

use nemo_llm::{DigestFragment, DigestFragmentArtifact, StructuredRequest, StructuredResponse};
use nemo_vault::Vault;
use serde::{Deserialize, Serialize};
use sha2::{Digest as Sha2Digest, Sha256};

use super::{
    DIGEST_REDUCE_PROMPT_VERSION, DigestReduceExecution, DigestReducePlan, DigestReduceWorkUnit,
};

pub const DIGEST_REDUCE_LEVEL_MANIFEST_SCHEMA_VERSION: u32 = 1;
const MAX_REDUCE_PLAN_BYTES: u64 = 32 * 1024 * 1024;
const MAX_REDUCE_MANIFEST_BYTES: u64 = 32 * 1024 * 1024;
const MAX_REDUCE_REQUEST_BYTES: u64 = 4 * 1024 * 1024;
const MAX_REDUCE_RESPONSE_BYTES: u64 = 24 * 1024 * 1024;
const MAX_REDUCE_RESULT_BYTES: u64 = 8 * 1024 * 1024;
const MAX_REDUCE_FAILURE_BYTES: u64 = 64 * 1024;
const MAX_REDUCE_ATTEMPTS: u32 = 100;
const MAX_CHECKPOINT_MESSAGE_CHARS: usize = 8_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DigestReduceUnitStatus {
    Pending,
    Running,
    Failed,
    Succeeded,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DigestReduceLevelStatus {
    Pending,
    Running,
    Failed,
    Completed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DigestReduceUnitCheckpoint {
    pub work_unit_id: String,
    pub sequence: u32,
    pub status: DigestReduceUnitStatus,
    pub attempt: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub response_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result_sha256: Option<String>,
    /// Empreinte de la sortie normalisée/corrigée utilisée pour produire le résultat.
    /// `None` reste accepté pour les checkpoints historiques antérieurs à ce champ.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub normalized_output_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure_sha256: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DigestReduceLevelManifest {
    pub schema_version: u32,
    pub artifact_kind: String,
    pub level: u32,
    pub plan_sha256: String,
    pub status: DigestReduceLevelStatus,
    pub created_at: String,
    pub updated_at: String,
    pub units: Vec<DigestReduceUnitCheckpoint>,
}

#[derive(Debug)]
pub struct DigestReduceLevelStore {
    vault: Vault,
    level_directory: PathBuf,
    plan: DigestReducePlan,
    manifest: DigestReduceLevelManifest,
}

impl DigestReduceLevelStore {
    /// Ouvre un niveau déjà commencé ou crée son plan/manifeste immuable.
    pub fn open_or_create(
        vault: &Vault,
        pipeline_directory: impl AsRef<Path>,
        plan: DigestReducePlan,
        created_at: &str,
    ) -> Result<Self, String> {
        validate_timestamp(created_at)?;
        validate_reduce_plan(&plan)?;
        let pipeline_directory = pipeline_directory.as_ref();
        let pipeline_absolute = vault
            .resolve_relative(pipeline_directory)
            .map_err(|error| format!("chemin du pipeline non sûr : {error}"))?;
        let pipeline_metadata = fs::symlink_metadata(&pipeline_absolute)
            .map_err(|error| format!("lecture du dossier pipeline : {error}"))?;
        if !pipeline_metadata.is_dir() || pipeline_metadata.file_type().is_symlink() {
            return Err("le dossier pipeline n'est pas un répertoire sûr".to_owned());
        }
        let level_directory =
            pipeline_directory.join("reduce").join(format!("level-{:03}", plan.level));
        let level_absolute = vault
            .resolve_relative(&level_directory)
            .map_err(|error| format!("chemin du niveau Reduce non sûr : {error}"))?;
        match fs::symlink_metadata(&level_absolute) {
            Ok(metadata) => {
                if !metadata.is_dir() || metadata.file_type().is_symlink() {
                    return Err(
                        "le dossier de niveau Reduce n'est pas un répertoire sûr".to_owned()
                    );
                }
                Self::open(vault, &level_directory, plan)
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                Self::create(vault, level_directory, plan, created_at)
            }
            Err(error) => Err(format!("inspection du niveau Reduce : {error}")),
        }
    }

    /// Ouvre et valide un niveau Reduce existant sans jamais le créer.
    pub fn open_existing(
        vault: &Vault,
        pipeline_directory: impl AsRef<Path>,
        expected_plan: DigestReducePlan,
    ) -> Result<Self, String> {
        validate_reduce_plan(&expected_plan)?;
        let pipeline_directory = pipeline_directory.as_ref();
        let pipeline_absolute = vault
            .resolve_relative(pipeline_directory)
            .map_err(|error| format!("chemin du pipeline non sûr : {error}"))?;
        let pipeline_metadata = fs::symlink_metadata(&pipeline_absolute)
            .map_err(|error| format!("lecture du dossier pipeline : {error}"))?;
        if !pipeline_metadata.is_dir() || pipeline_metadata.file_type().is_symlink() {
            return Err("le dossier pipeline n'est pas un répertoire sûr".to_owned());
        }
        let level_directory =
            pipeline_directory.join("reduce").join(format!("level-{:03}", expected_plan.level));
        let level_absolute = vault
            .resolve_relative(&level_directory)
            .map_err(|error| format!("chemin du niveau Reduce non sûr : {error}"))?;
        let metadata = fs::symlink_metadata(&level_absolute).map_err(|error| {
            format!("niveau Reduce {} absent ou illisible : {error}", expected_plan.level)
        })?;
        if !metadata.is_dir() || metadata.file_type().is_symlink() {
            return Err(format!(
                "le dossier du niveau Reduce {} n'est pas sûr",
                expected_plan.level
            ));
        }
        Self::open(vault, &level_directory, expected_plan)
    }

    /// Lit et valide le plan immuable d'un niveau existant, sans ouvrir ni
    /// modifier son manifeste. Utilisé pour découvrir la configuration initiale
    /// lors de l'inspection des checkpoints.
    pub fn read_existing_plan(
        vault: &Vault,
        pipeline_directory: impl AsRef<Path>,
        level: u32,
    ) -> Result<DigestReducePlan, String> {
        let level_directory =
            pipeline_directory.as_ref().join("reduce").join(format!("level-{level:03}"));
        let level_absolute = vault
            .resolve_relative(&level_directory)
            .map_err(|error| format!("chemin du niveau Reduce non sûr : {error}"))?;
        let level_metadata = fs::symlink_metadata(&level_absolute)
            .map_err(|error| format!("inspection du niveau Reduce {level} : {error}"))?;
        if !level_metadata.is_dir() || level_metadata.file_type().is_symlink() {
            return Err(format!("le dossier du niveau Reduce {level} n'est pas sûr"));
        }
        let absolute = vault
            .resolve_relative(level_directory.join("plan.json"))
            .map_err(|error| format!("chemin du plan Reduce non sûr : {error}"))?;
        let metadata = fs::symlink_metadata(&absolute)
            .map_err(|error| format!("lecture du plan Reduce niveau {level} : {error}"))?;
        if !metadata.is_file()
            || metadata.file_type().is_symlink()
            || metadata.len() > MAX_REDUCE_PLAN_BYTES
        {
            return Err(format!(
                "plan Reduce niveau {level} absent, non régulier ou trop volumineux"
            ));
        }
        let bytes = read_bounded_file(
            vault,
            &level_directory.join("plan.json"),
            MAX_REDUCE_PLAN_BYTES,
            "plan Reduce",
        )?;
        let plan: DigestReducePlan = serde_json::from_slice(&bytes)
            .map_err(|error| format!("plan Reduce niveau {level} illisible : {error}"))?;
        validate_reduce_plan(&plan)?;
        if plan.level != level {
            return Err(format!(
                "le plan Reduce annonce le niveau {}, attendu {level}",
                plan.level
            ));
        }
        Ok(plan)
    }

    fn create(
        vault: &Vault,
        level_directory: PathBuf,
        plan: DigestReducePlan,
        created_at: &str,
    ) -> Result<Self, String> {
        let plan_bytes = serialize_bounded(&plan, MAX_REDUCE_PLAN_BYTES, "plan Reduce")?;
        let plan_sha256 = sha256_hex(&plan_bytes);
        let units = plan
            .units
            .iter()
            .map(|unit| DigestReduceUnitCheckpoint {
                work_unit_id: unit.work_unit_id.clone(),
                sequence: unit.sequence,
                status: DigestReduceUnitStatus::Pending,
                attempt: 0,
                started_at: None,
                finished_at: None,
                last_error: None,
                request_sha256: None,
                response_sha256: None,
                result_sha256: None,
                normalized_output_sha256: None,
                failure_sha256: None,
            })
            .collect();
        let mut manifest = DigestReduceLevelManifest {
            schema_version: DIGEST_REDUCE_LEVEL_MANIFEST_SCHEMA_VERSION,
            artifact_kind: "digest_reduce_level_manifest".to_owned(),
            level: plan.level,
            plan_sha256,
            status: DigestReduceLevelStatus::Pending,
            created_at: created_at.to_owned(),
            updated_at: created_at.to_owned(),
            units,
        };
        refresh_status(&mut manifest);
        validate_manifest(&manifest, &plan)?;

        let parent = level_directory
            .parent()
            .ok_or_else(|| "dossier parent du niveau Reduce absent".to_owned())?;
        vault
            .ensure_directory(parent)
            .map_err(|error| format!("création du dossier Reduce : {error}"))?;
        let absolute = vault
            .resolve_relative(&level_directory)
            .map_err(|error| format!("chemin du niveau Reduce non sûr : {error}"))?;
        fs::create_dir(&absolute).map_err(|error| {
            format!("création du niveau Reduce {} : {error}", level_directory.display())
        })?;
        write_immutable_file(vault, &level_directory.join("plan.json"), &plan_bytes)?;
        let manifest_bytes =
            serialize_bounded(&manifest, MAX_REDUCE_MANIFEST_BYTES, "manifeste Reduce")?;
        write_immutable_file(vault, &level_directory.join("manifest.json"), &manifest_bytes)?;
        Ok(Self { vault: vault.clone(), level_directory, plan, manifest })
    }

    fn open(
        vault: &Vault,
        level_directory: &Path,
        expected_plan: DigestReducePlan,
    ) -> Result<Self, String> {
        let plan_bytes = read_bounded_file(
            vault,
            &level_directory.join("plan.json"),
            MAX_REDUCE_PLAN_BYTES,
            "plan Reduce",
        )?;
        let manifest_bytes = read_bounded_file(
            vault,
            &level_directory.join("manifest.json"),
            MAX_REDUCE_MANIFEST_BYTES,
            "manifeste Reduce",
        )?;
        let plan: DigestReducePlan = serde_json::from_slice(&plan_bytes)
            .map_err(|error| format!("plan Reduce illisible : {error}"))?;
        let manifest: DigestReduceLevelManifest = serde_json::from_slice(&manifest_bytes)
            .map_err(|error| format!("manifeste Reduce illisible : {error}"))?;
        validate_reduce_plan(&plan)?;
        if plan != expected_plan {
            return Err("le plan Reduce recalculé diffère du plan immuable du niveau".to_owned());
        }
        if manifest.plan_sha256 != sha256_hex(&plan_bytes) {
            return Err("l'empreinte du plan Reduce ne correspond pas au manifeste".to_owned());
        }
        validate_manifest(&manifest, &plan)?;
        let store = Self {
            vault: vault.clone(),
            level_directory: level_directory.to_path_buf(),
            plan,
            manifest,
        };
        store.verify_checkpoints()?;
        Ok(store)
    }

    #[cfg(test)]
    #[must_use]
    pub const fn plan(&self) -> &DigestReducePlan {
        &self.plan
    }

    #[must_use]
    pub const fn manifest(&self) -> &DigestReduceLevelManifest {
        &self.manifest
    }

    #[must_use]
    pub fn level_directory(&self) -> &Path {
        &self.level_directory
    }

    pub fn unit_succeeded(&self, work_unit_id: &str) -> Result<bool, String> {
        let index = self.unit_index(work_unit_id)?;
        Ok(self.manifest.units[index].status == DigestReduceUnitStatus::Succeeded)
    }

    pub fn unit_failed(&self, work_unit_id: &str) -> Result<bool, String> {
        let index = self.unit_index(work_unit_id)?;
        Ok(self.manifest.units[index].status == DigestReduceUnitStatus::Failed)
    }

    pub fn attempt(&self, work_unit_id: &str) -> Result<u32, String> {
        let index = self.unit_index(work_unit_id)?;
        Ok(self.manifest.units[index].attempt)
    }

    #[cfg(test)]
    pub fn resumable_work_unit_ids(&self) -> Vec<String> {
        self.manifest
            .units
            .iter()
            .filter(|checkpoint| checkpoint.status != DigestReduceUnitStatus::Succeeded)
            .map(|checkpoint| checkpoint.work_unit_id.clone())
            .collect()
    }

    /// Enregistre l'état `running` avant l'appel fournisseur.
    pub fn begin_attempt(&mut self, work_unit_id: &str, started_at: &str) -> Result<u32, String> {
        validate_timestamp(started_at)?;
        let index = self.unit_index(work_unit_id)?;
        let checkpoint = &self.manifest.units[index];
        if checkpoint.status == DigestReduceUnitStatus::Succeeded {
            return Err(format!("l'unité Reduce `{work_unit_id}` est déjà validée"));
        }
        if checkpoint.attempt >= MAX_REDUCE_ATTEMPTS {
            return Err(format!(
                "l'unité Reduce `{work_unit_id}` a atteint la limite de {MAX_REDUCE_ATTEMPTS} tentatives"
            ));
        }
        let attempt = checkpoint.attempt + 1;
        let attempt_directory = self.attempt_directory(work_unit_id, attempt)?;
        let previous_manifest = self.manifest.clone();
        let checkpoint = &mut self.manifest.units[index];
        checkpoint.status = DigestReduceUnitStatus::Running;
        checkpoint.attempt = attempt;
        checkpoint.started_at = Some(started_at.to_owned());
        checkpoint.finished_at = None;
        checkpoint.last_error = None;
        checkpoint.request_sha256 = None;
        checkpoint.response_sha256 = None;
        checkpoint.result_sha256 = None;
        checkpoint.normalized_output_sha256 = None;
        checkpoint.failure_sha256 = None;
        self.manifest.updated_at = started_at.to_owned();
        refresh_status(&mut self.manifest);
        if let Err(error) = self.persist_manifest() {
            self.manifest = previous_manifest;
            return Err(error);
        }
        let parent = attempt_directory
            .parent()
            .ok_or_else(|| "dossier parent de tentative Reduce absent".to_owned())?;
        self.vault
            .ensure_directory(parent)
            .map_err(|error| format!("création du dossier d'unité Reduce : {error}"))?;
        let absolute = self
            .vault
            .resolve_relative(&attempt_directory)
            .map_err(|error| format!("chemin de tentative Reduce non sûr : {error}"))?;
        fs::create_dir(&absolute).map_err(|error| {
            format!("création de la tentative Reduce {} : {error}", attempt_directory.display())
        })?;
        Ok(attempt)
    }

    pub fn record_success(
        &mut self,
        work_unit_id: &str,
        execution: &DigestReduceExecution,
        finished_at: &str,
    ) -> Result<(), String> {
        validate_timestamp(finished_at)?;
        let index = self.unit_index(work_unit_id)?;
        let checkpoint = self.manifest.units[index].clone();
        if checkpoint.status != DigestReduceUnitStatus::Running {
            return Err(format!(
                "l'unité Reduce `{work_unit_id}` doit être running avant validation"
            ));
        }
        let unit = self.work_unit(work_unit_id)?.clone();
        validate_execution(&unit, &checkpoint, execution)?;
        let attempt_directory = self.attempt_directory(work_unit_id, checkpoint.attempt)?;
        let request_bytes =
            serialize_bounded(&execution.request, MAX_REDUCE_REQUEST_BYTES, "requête Reduce")?;
        let response_bytes =
            serialize_bounded(&execution.response, MAX_REDUCE_RESPONSE_BYTES, "réponse Reduce")?;
        let result_bytes =
            serialize_bounded(&execution.artifact, MAX_REDUCE_RESULT_BYTES, "résultat Reduce")?;
        let normalized_output_bytes = execution.normalized_output.as_bytes();
        if u64::try_from(normalized_output_bytes.len()).unwrap_or(u64::MAX)
            > MAX_REDUCE_RESPONSE_BYTES
        {
            return Err(format!(
                "sortie normalisée Reduce dépasse la limite de {MAX_REDUCE_RESPONSE_BYTES} octets"
            ));
        }
        let request_sha256 = write_immutable_file(
            &self.vault,
            &attempt_directory.join("request.json"),
            &request_bytes,
        )?;
        let response_sha256 = write_immutable_file(
            &self.vault,
            &attempt_directory.join("response.json"),
            &response_bytes,
        )?;
        let result_sha256 = write_immutable_file(
            &self.vault,
            &attempt_directory.join("result.json"),
            &result_bytes,
        )?;
        let normalized_output_sha256 = write_immutable_file(
            &self.vault,
            &attempt_directory.join("normalized-output.json"),
            normalized_output_bytes,
        )?;

        let previous_manifest = self.manifest.clone();
        let checkpoint = &mut self.manifest.units[index];
        checkpoint.status = DigestReduceUnitStatus::Succeeded;
        checkpoint.finished_at = Some(finished_at.to_owned());
        checkpoint.last_error = None;
        checkpoint.request_sha256 = Some(request_sha256);
        checkpoint.response_sha256 = Some(response_sha256);
        checkpoint.result_sha256 = Some(result_sha256);
        checkpoint.normalized_output_sha256 = Some(normalized_output_sha256);
        checkpoint.failure_sha256 = None;
        self.manifest.updated_at = finished_at.to_owned();
        refresh_status(&mut self.manifest);
        if let Err(error) = self.persist_manifest() {
            self.manifest = previous_manifest;
            return Err(error);
        }
        Ok(())
    }

    /// Publie un checkpoint Reduce revalidé localement à partir d'une réponse
    /// fournisseur déjà enregistrée, sans incrémenter le numéro de tentative.
    /// Le fichier d'échec existant reste conservé pour l'audit.
    pub fn record_local_success(
        &mut self,
        work_unit_id: &str,
        expected_attempt: u32,
        execution: &DigestReduceExecution,
        finished_at: &str,
    ) -> Result<(), String> {
        let index = self.unit_index(work_unit_id)?;
        let checkpoint = self.manifest.units[index].clone();
        if checkpoint.status != DigestReduceUnitStatus::Failed {
            return Err(format!(
                "l'unité Reduce `{work_unit_id}` doit être failed avant une revalidation locale"
            ));
        }
        if checkpoint.attempt != expected_attempt {
            return Err(format!(
                "la tentative Reduce `{work_unit_id}` a changé : attendue {expected_attempt}, actuelle {}",
                checkpoint.attempt
            ));
        }

        let previous_manifest = self.manifest.clone();
        self.manifest.units[index].status = DigestReduceUnitStatus::Running;
        match self.record_success(work_unit_id, execution, finished_at) {
            Ok(()) => Ok(()),
            Err(error) => {
                self.manifest = previous_manifest;
                Err(error)
            }
        }
    }

    pub fn record_failure(
        &mut self,
        work_unit_id: &str,
        message: &str,
        finished_at: &str,
    ) -> Result<(), String> {
        validate_timestamp(finished_at)?;
        let index = self.unit_index(work_unit_id)?;
        let checkpoint = self.manifest.units[index].clone();
        if checkpoint.status != DigestReduceUnitStatus::Running {
            return Err(format!("l'unité Reduce `{work_unit_id}` doit être running avant échec"));
        }
        let clean_message: String = message
            .chars()
            .filter(|character| !character.is_control())
            .take(MAX_CHECKPOINT_MESSAGE_CHARS)
            .collect();
        let failure = ReduceFailureArtifact {
            schema_version: 1,
            artifact_kind: "digest_reduce_failure".to_owned(),
            work_unit_id: work_unit_id.to_owned(),
            level: self.plan.level,
            attempt: checkpoint.attempt,
            message: if clean_message.trim().is_empty() {
                "échec Reduce sans détail fourni".to_owned()
            } else {
                clean_message
            },
            recorded_at: finished_at.to_owned(),
        };
        let failure_bytes =
            serialize_bounded(&failure, MAX_REDUCE_FAILURE_BYTES, "rapport d'échec Reduce")?;
        let failure_sha256 = write_immutable_file(
            &self.vault,
            &self.attempt_directory(work_unit_id, checkpoint.attempt)?.join("failure.json"),
            &failure_bytes,
        )?;
        let previous_manifest = self.manifest.clone();
        let checkpoint = &mut self.manifest.units[index];
        checkpoint.status = DigestReduceUnitStatus::Failed;
        checkpoint.finished_at = Some(finished_at.to_owned());
        checkpoint.last_error = Some(failure.message);
        checkpoint.request_sha256 = None;
        checkpoint.response_sha256 = None;
        checkpoint.result_sha256 = None;
        checkpoint.normalized_output_sha256 = None;
        checkpoint.failure_sha256 = Some(failure_sha256);
        self.manifest.updated_at = finished_at.to_owned();
        refresh_status(&mut self.manifest);
        if let Err(error) = self.persist_manifest() {
            self.manifest = previous_manifest;
            return Err(error);
        }
        Ok(())
    }

    pub fn load_result(&self, work_unit_id: &str) -> Result<DigestFragmentArtifact, String> {
        let index = self.unit_index(work_unit_id)?;
        let checkpoint = &self.manifest.units[index];
        if checkpoint.status != DigestReduceUnitStatus::Succeeded {
            return Err(format!(
                "l'unité Reduce `{work_unit_id}` ne possède pas de résultat validé"
            ));
        }
        let result_bytes = read_bounded_file(
            &self.vault,
            &self.attempt_directory(work_unit_id, checkpoint.attempt)?.join("result.json"),
            MAX_REDUCE_RESULT_BYTES,
            "résultat Reduce",
        )?;
        if checkpoint.result_sha256.as_deref() != Some(sha256_hex(&result_bytes).as_str()) {
            return Err(format!("empreinte du résultat Reduce invalide pour `{work_unit_id}`"));
        }
        let artifact: DigestFragmentArtifact =
            serde_json::from_slice(&result_bytes).map_err(|error| {
                format!("résultat Reduce illisible pour `{work_unit_id}` : {error}")
            })?;
        validate_artifact(&artifact, self.work_unit(work_unit_id)?, checkpoint.attempt)?;
        Ok(artifact)
    }

    pub fn load_execution_metadata(
        &self,
        work_unit_id: &str,
    ) -> Result<(StructuredRequest, StructuredResponse), String> {
        let index = self.unit_index(work_unit_id)?;
        let checkpoint = &self.manifest.units[index];
        if checkpoint.status != DigestReduceUnitStatus::Succeeded {
            return Err(format!("l'unité Reduce `{work_unit_id}` n'est pas validée"));
        }
        let attempt_directory = self.attempt_directory(work_unit_id, checkpoint.attempt)?;
        let request_bytes = read_bounded_file(
            &self.vault,
            &attempt_directory.join("request.json"),
            MAX_REDUCE_REQUEST_BYTES,
            "requête Reduce",
        )?;
        let response_bytes = read_bounded_file(
            &self.vault,
            &attempt_directory.join("response.json"),
            MAX_REDUCE_RESPONSE_BYTES,
            "réponse Reduce",
        )?;
        if checkpoint.request_sha256.as_deref() != Some(sha256_hex(&request_bytes).as_str())
            || checkpoint.response_sha256.as_deref() != Some(sha256_hex(&response_bytes).as_str())
        {
            return Err(format!(
                "empreinte de requête ou réponse Reduce invalide pour `{work_unit_id}`"
            ));
        }
        let request: StructuredRequest = serde_json::from_slice(&request_bytes)
            .map_err(|error| format!("requête Reduce illisible : {error}"))?;
        let response: StructuredResponse = serde_json::from_slice(&response_bytes)
            .map_err(|error| format!("réponse Reduce illisible : {error}"))?;
        request.validate().map_err(|error| format!("requête Reduce invalide : {error}"))?;
        let artifact = self.load_result(work_unit_id)?;
        let metadata = &artifact.processing_metadata;
        response
            .validate_for(&metadata.provider_id, &metadata.model)
            .map_err(|error| format!("réponse Reduce invalide : {error}"))?;
        let mismatches = [
            ("prompt_version/request", request.prompt_version == metadata.prompt_version),
            (
                "prompt_version/supported",
                super::reduce::supports_digest_reduce_prompt_version(&request.prompt_version),
            ),
            ("usage/response", response.usage == metadata.usage),
            ("attempt", metadata.attempt == checkpoint.attempt),
        ]
        .into_iter()
        .filter_map(|(field, matches)| (!matches).then_some(field))
        .collect::<Vec<_>>();
        if !mismatches.is_empty() {
            return Err(format!(
                "checkpoint Reduce `{work_unit_id}` tentative {} : métadonnées incohérentes [{}]; modèle demandé={}, modèle réel={}, profil réellement utilisé={}",
                checkpoint.attempt,
                mismatches.join(", "),
                request.model,
                response.model,
                response.provider_profile_id.as_deref().unwrap_or("non renseigné"),
            ));
        }
        let unit = self.work_unit(work_unit_id)?;
        let normalized_output =
            if let Some(expected_sha256) = checkpoint.normalized_output_sha256.as_deref() {
                let bytes = read_bounded_file(
                    &self.vault,
                    &attempt_directory.join("normalized-output.json"),
                    MAX_REDUCE_RESPONSE_BYTES,
                    "sortie normalisée Reduce",
                )?;
                if expected_sha256 != sha256_hex(&bytes) {
                    return Err(format!(
                        "empreinte de la sortie normalisée Reduce invalide pour `{work_unit_id}`"
                    ));
                }
                String::from_utf8(bytes).map_err(|error| {
                    format!("sortie normalisée Reduce non UTF-8 pour `{work_unit_id}` : {error}")
                })?
            } else {
                // Compatibilité avec les checkpoints créés avant la persistance
                // séparée des corrections locales.
                response.output_text.clone()
            };
        let parsed = DigestFragment::parse_and_validate(
            &normalized_output,
            &unit.fragment_id(),
            work_unit_id,
            &unit.input_chunk_ids,
        )
        .map_err(|error| format!("fragment Reduce de la sortie normalisée invalide : {error}"))?;
        if parsed != artifact.fragment {
            return Err(format!(
                "la réponse Reduce diffère du fragment persisté pour `{work_unit_id}`"
            ));
        }
        Ok((request, response))
    }

    fn verify_checkpoints(&self) -> Result<(), String> {
        for checkpoint in &self.manifest.units {
            match checkpoint.status {
                DigestReduceUnitStatus::Succeeded => {
                    self.load_result(&checkpoint.work_unit_id)?;
                    self.load_execution_metadata(&checkpoint.work_unit_id)?;
                }
                DigestReduceUnitStatus::Failed => {
                    let expected = checkpoint.failure_sha256.as_deref().ok_or_else(|| {
                        format!("empreinte d'échec absente pour `{}`", checkpoint.work_unit_id)
                    })?;
                    let bytes = read_bounded_file(
                        &self.vault,
                        &self
                            .attempt_directory(&checkpoint.work_unit_id, checkpoint.attempt)?
                            .join("failure.json"),
                        MAX_REDUCE_FAILURE_BYTES,
                        "rapport d'échec Reduce",
                    )?;
                    if sha256_hex(&bytes) != expected {
                        return Err(format!(
                            "intégrité du rapport d'échec compromise pour `{}`",
                            checkpoint.work_unit_id
                        ));
                    }
                }
                DigestReduceUnitStatus::Pending | DigestReduceUnitStatus::Running => {}
            }
        }
        Ok(())
    }

    fn unit_index(&self, work_unit_id: &str) -> Result<usize, String> {
        self.manifest
            .units
            .iter()
            .position(|checkpoint| checkpoint.work_unit_id == work_unit_id)
            .ok_or_else(|| format!("unité Reduce inconnue : `{work_unit_id}`"))
    }

    fn work_unit(&self, work_unit_id: &str) -> Result<&DigestReduceWorkUnit, String> {
        self.plan
            .units
            .iter()
            .find(|unit| unit.work_unit_id == work_unit_id)
            .ok_or_else(|| format!("unité absente du plan Reduce : `{work_unit_id}`"))
    }

    fn attempt_directory(&self, work_unit_id: &str, attempt: u32) -> Result<PathBuf, String> {
        if !valid_path_identifier(work_unit_id) || attempt == 0 || attempt > MAX_REDUCE_ATTEMPTS {
            return Err("identifiant ou numéro de tentative Reduce invalide".to_owned());
        }
        Ok(self.level_directory.join(work_unit_id).join(format!("attempt-{attempt:06}")))
    }

    fn persist_manifest(&self) -> Result<(), String> {
        validate_manifest(&self.manifest, &self.plan)?;
        let bytes =
            serialize_bounded(&self.manifest, MAX_REDUCE_MANIFEST_BYTES, "manifeste Reduce")?;
        self.vault
            .write_atomic(self.level_directory.join("manifest.json"), &bytes)
            .map_err(|error| format!("mise à jour atomique du manifeste Reduce : {error}"))?;
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReduceFailureArtifact {
    schema_version: u32,
    artifact_kind: String,
    work_unit_id: String,
    level: u32,
    attempt: u32,
    message: String,
    recorded_at: String,
}

fn validate_execution(
    unit: &DigestReduceWorkUnit,
    checkpoint: &DigestReduceUnitCheckpoint,
    execution: &DigestReduceExecution,
) -> Result<(), String> {
    execution.request.validate().map_err(|error| format!("requête Reduce invalide : {error}"))?;
    let artifact = &execution.artifact;
    artifact.validate().map_err(|error| format!("artefact Reduce invalide : {error}"))?;
    validate_artifact(artifact, unit, checkpoint.attempt)?;
    let metadata = &artifact.processing_metadata;
    execution
        .response
        .validate_for(&metadata.provider_id, &metadata.model)
        .map_err(|error| format!("réponse Reduce invalide : {error}"))?;
    let metadata_mismatches = [
        ("attempt", metadata.attempt == checkpoint.attempt),
        ("prompt_version/request", execution.request.prompt_version == metadata.prompt_version),
        (
            "prompt_version/current",
            execution.request.prompt_version == DIGEST_REDUCE_PROMPT_VERSION,
        ),
        ("usage/response", execution.response.usage == metadata.usage),
        ("provider_id/response", execution.response.provider_id == metadata.provider_id),
        ("model/response", execution.response.model == metadata.model),
    ]
    .into_iter()
    .filter_map(|(field, matches)| (!matches).then_some(field))
    .collect::<Vec<_>>();
    if !metadata_mismatches.is_empty() {
        return Err(format!(
            "checkpoint Reduce `{}` tentative {} : métadonnées incompatibles [{}]; modèle demandé={}, modèle réel={}, profil réellement utilisé={}",
            checkpoint.work_unit_id,
            checkpoint.attempt,
            metadata_mismatches.join(", "),
            execution.request.model,
            execution.response.model,
            execution.response.provider_profile_id.as_deref().unwrap_or("non renseigné"),
        ));
    }
    let response_fragment = DigestFragment::parse_and_validate(
        &execution.normalized_output,
        &unit.fragment_id(),
        &unit.work_unit_id,
        &unit.input_chunk_ids,
    )
    .map_err(|error| format!("fragment de réponse Reduce invalide : {error}"))?;
    if response_fragment != artifact.fragment {
        return Err("le fragment persisté diffère de la sortie JSON du fournisseur".to_owned());
    }
    Ok(())
}

fn validate_artifact(
    artifact: &DigestFragmentArtifact,
    unit: &DigestReduceWorkUnit,
    expected_attempt: u32,
) -> Result<(), String> {
    artifact
        .validate()
        .map_err(|error| format!("artefact de fragment Reduce invalide : {error}"))?;
    artifact
        .fragment
        .validate(&unit.fragment_id(), &unit.work_unit_id, &unit.input_chunk_ids)
        .map_err(|error| format!("fragment Reduce non rattaché à l'unité planifiée : {error}"))?;
    if artifact.processing_metadata.attempt != expected_attempt {
        return Err("numéro de tentative incohérent dans l'artefact Reduce".to_owned());
    }
    Ok(())
}

fn validate_reduce_plan(plan: &DigestReducePlan) -> Result<(), String> {
    if plan.schema_version != 1
        || plan.artifact_kind != "digest_reduce_plan"
        || plan.level == 0
        || plan.input_fragment_ids.is_empty()
        || plan.input_fragment_ids.len() > 100_000
        || plan.units.len() > 50_000
        || plan.passthrough_fragment_ids.len() > plan.input_fragment_ids.len()
        || plan.configuration.target_input_tokens == 0
        || plan.configuration.max_children < 2
        || super::planner::token_estimator_ratio(&plan.configuration.token_estimator).is_none()
    {
        return Err("plan Reduce incomplet ou incompatible".to_owned());
    }
    let mut input_ids = std::collections::HashSet::new();
    if plan
        .input_fragment_ids
        .iter()
        .any(|id| !valid_path_identifier(id) || !input_ids.insert(id.as_str()))
    {
        return Err("le plan Reduce contient un identifiant d'entrée vide ou dupliqué".to_owned());
    }
    let mut assigned = std::collections::HashSet::new();
    for (index, unit) in plan.units.iter().enumerate() {
        if unit.level != plan.level
            || unit.sequence != u32::try_from(index + 1).unwrap_or(u32::MAX)
            || unit.work_unit_id != format!("reduce-l{:03}-{:06}", plan.level, unit.sequence)
            || !valid_path_identifier(&unit.work_unit_id)
            || unit.children.len() < 2
            || unit.estimated_input_tokens > u64::from(unit.target_input_tokens)
            || unit.target_input_tokens != plan.configuration.target_input_tokens
            || unit.max_children != plan.configuration.max_children
            || unit.input_chunk_ids.is_empty()
        {
            return Err(format!("unité invalide dans le plan Reduce : `{}`", unit.work_unit_id));
        }
        let mut child_tokens = 0_u64;
        for child in &unit.children {
            if !input_ids.contains(child.fragment_id.as_str())
                || !valid_path_identifier(&child.work_unit_id)
                || child.estimated_tokens == 0
                || !assigned.insert(child.fragment_id.as_str())
            {
                return Err(format!(
                    "enfant invalide ou dupliqué dans l'unité `{}`",
                    unit.work_unit_id
                ));
            }
            child_tokens = child_tokens
                .checked_add(child.estimated_tokens)
                .ok_or_else(|| "budget des enfants Reduce débordé".to_owned())?;
        }
        let mut chunk_ids = std::collections::HashSet::new();
        if unit.input_chunk_ids.iter().any(|chunk_id| {
            chunk_id.trim().is_empty()
                || chunk_id.chars().count() > 256
                || chunk_id.chars().any(char::is_control)
                || !chunk_ids.insert(chunk_id.as_str())
        }) || child_tokens != unit.estimated_input_tokens
        {
            return Err(format!(
                "preuves ou budget d'enfants incohérents dans `{}`",
                unit.work_unit_id
            ));
        }
    }
    for id in &plan.passthrough_fragment_ids {
        if !input_ids.contains(id.as_str()) || !assigned.insert(id.as_str()) {
            return Err(format!("fragment passthrough invalide ou dupliqué : `{id}`"));
        }
    }
    if assigned.len() != input_ids.len() {
        return Err("le plan Reduce ne couvre pas tous les fragments d'entrée".to_owned());
    }
    Ok(())
}

fn validate_manifest(
    manifest: &DigestReduceLevelManifest,
    plan: &DigestReducePlan,
) -> Result<(), String> {
    if manifest.schema_version != DIGEST_REDUCE_LEVEL_MANIFEST_SCHEMA_VERSION
        || manifest.artifact_kind != "digest_reduce_level_manifest"
        || manifest.level != plan.level
        || manifest.plan_sha256.len() != 64
        || !manifest.plan_sha256.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return Err("manifeste de niveau Reduce incompatible avec son plan".to_owned());
    }
    validate_timestamp(&manifest.created_at)?;
    validate_timestamp(&manifest.updated_at)?;
    if manifest.units.len() != plan.units.len() {
        return Err("le manifeste Reduce ne couvre pas exactement les unités du plan".to_owned());
    }
    for (checkpoint, unit) in manifest.units.iter().zip(&plan.units) {
        if checkpoint.work_unit_id != unit.work_unit_id
            || checkpoint.sequence != unit.sequence
            || checkpoint.attempt > MAX_REDUCE_ATTEMPTS
        {
            return Err("ordre ou identité d'unité incohérent dans le manifeste Reduce".to_owned());
        }
        match checkpoint.status {
            DigestReduceUnitStatus::Pending => {
                if checkpoint.attempt != 0
                    || checkpoint.started_at.is_some()
                    || checkpoint.finished_at.is_some()
                    || checkpoint.last_error.is_some()
                    || checkpoint.request_sha256.is_some()
                    || checkpoint.response_sha256.is_some()
                    || checkpoint.result_sha256.is_some()
                    || checkpoint.failure_sha256.is_some()
                    || checkpoint.normalized_output_sha256.is_some()
                {
                    return Err(format!(
                        "checkpoint Reduce pending incohérent pour `{}`",
                        unit.work_unit_id
                    ));
                }
            }
            DigestReduceUnitStatus::Running => {
                if checkpoint.attempt == 0
                    || checkpoint.started_at.is_none()
                    || checkpoint.finished_at.is_some()
                    || checkpoint.last_error.is_some()
                    || checkpoint.request_sha256.is_some()
                    || checkpoint.response_sha256.is_some()
                    || checkpoint.result_sha256.is_some()
                    || checkpoint.failure_sha256.is_some()
                    || checkpoint.normalized_output_sha256.is_some()
                {
                    return Err(format!(
                        "checkpoint Reduce running incohérent pour `{}`",
                        unit.work_unit_id
                    ));
                }
                validate_timestamp(checkpoint.started_at.as_deref().unwrap_or_default())?;
            }
            DigestReduceUnitStatus::Failed => {
                if checkpoint.attempt == 0
                    || checkpoint.started_at.is_none()
                    || checkpoint.finished_at.is_none()
                    || checkpoint.last_error.as_ref().is_none_or(|value| {
                        value.trim().is_empty()
                            || value.chars().count() > MAX_CHECKPOINT_MESSAGE_CHARS
                            || value.chars().any(char::is_control)
                    })
                    || checkpoint.failure_sha256.as_deref().is_none_or(|hash| !is_sha256(hash))
                    || checkpoint.request_sha256.is_some()
                    || checkpoint.response_sha256.is_some()
                    || checkpoint.result_sha256.is_some()
                    || checkpoint.normalized_output_sha256.is_some()
                {
                    return Err(format!(
                        "checkpoint Reduce failed incohérent pour `{}`",
                        unit.work_unit_id
                    ));
                }
                validate_timestamp(checkpoint.started_at.as_deref().unwrap_or_default())?;
                validate_timestamp(checkpoint.finished_at.as_deref().unwrap_or_default())?;
            }
            DigestReduceUnitStatus::Succeeded => {
                if checkpoint.attempt == 0
                    || checkpoint.started_at.is_none()
                    || checkpoint.finished_at.is_none()
                    || checkpoint.last_error.is_some()
                    || checkpoint.request_sha256.as_deref().is_none_or(|hash| !is_sha256(hash))
                    || checkpoint.response_sha256.as_deref().is_none_or(|hash| !is_sha256(hash))
                    || checkpoint.result_sha256.as_deref().is_none_or(|hash| !is_sha256(hash))
                    || checkpoint
                        .normalized_output_sha256
                        .as_deref()
                        .is_some_and(|hash| !is_sha256(hash))
                    || checkpoint.failure_sha256.is_some()
                {
                    return Err(format!(
                        "checkpoint Reduce succeeded incohérent pour `{}`",
                        unit.work_unit_id
                    ));
                }
                validate_timestamp(checkpoint.started_at.as_deref().unwrap_or_default())?;
                validate_timestamp(checkpoint.finished_at.as_deref().unwrap_or_default())?;
            }
        }
    }
    let mut expected = manifest.clone();
    refresh_status(&mut expected);
    if expected.status != manifest.status {
        return Err("état agrégé du manifeste Reduce incohérent".to_owned());
    }
    Ok(())
}

fn refresh_status(manifest: &mut DigestReduceLevelManifest) {
    manifest.status = if !manifest.units.is_empty()
        && manifest
            .units
            .iter()
            .all(|checkpoint| checkpoint.status == DigestReduceUnitStatus::Succeeded)
    {
        DigestReduceLevelStatus::Completed
    } else if manifest
        .units
        .iter()
        .any(|checkpoint| checkpoint.status == DigestReduceUnitStatus::Running)
    {
        DigestReduceLevelStatus::Running
    } else if manifest
        .units
        .iter()
        .any(|checkpoint| checkpoint.status == DigestReduceUnitStatus::Failed)
    {
        DigestReduceLevelStatus::Failed
    } else if manifest
        .units
        .iter()
        .any(|checkpoint| checkpoint.status == DigestReduceUnitStatus::Succeeded)
    {
        DigestReduceLevelStatus::Running
    } else {
        DigestReduceLevelStatus::Pending
    };
}

fn validate_timestamp(value: &str) -> Result<(), String> {
    if value.trim().is_empty() || value.chars().count() > 128 || value.chars().any(char::is_control)
    {
        return Err("horodatage de checkpoint vide ou invalide".to_owned());
    }
    Ok(())
}

fn valid_path_identifier(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

fn is_sha256(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn serialize_bounded<T: Serialize>(value: &T, limit: u64, label: &str) -> Result<Vec<u8>, String> {
    let bytes = serde_json::to_vec_pretty(value)
        .map_err(|error| format!("sérialisation {label} impossible : {error}"))?;
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > limit {
        return Err(format!("{label} dépasse la limite de {limit} octets"));
    }
    Ok(bytes)
}

fn write_immutable_file(vault: &Vault, relative: &Path, contents: &[u8]) -> Result<String, String> {
    let parent = relative.parent().ok_or_else(|| "chemin d'artefact sans parent".to_owned())?;
    vault
        .ensure_directory(parent)
        .map_err(|error| format!("création du dossier d'artefact : {error}"))?;
    let destination = vault
        .resolve_relative(relative)
        .map_err(|error| format!("chemin d'artefact non sûr : {error}"))?;
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&destination).map_err(|error| {
        format!("création de l'artefact immuable {} : {error}", relative.display())
    })?;
    if let Err(error) = file.write_all(contents).and_then(|()| file.sync_all()) {
        drop(file);
        let _ = fs::remove_file(&destination);
        return Err(format!("écriture de l'artefact {} : {error}", relative.display()));
    }
    if let Some(directory) = destination.parent().and_then(|parent| fs::File::open(parent).ok()) {
        let _ = directory.sync_all();
    }
    Ok(sha256_hex(contents))
}

fn read_bounded_file(
    vault: &Vault,
    relative: &Path,
    limit: u64,
    label: &str,
) -> Result<Vec<u8>, String> {
    let absolute = vault
        .resolve_relative(relative)
        .map_err(|error| format!("chemin de {label} non sûr : {error}"))?;
    let metadata = fs::symlink_metadata(&absolute)
        .map_err(|error| format!("lecture des métadonnées de {label} : {error}"))?;
    if !metadata.is_file() || metadata.file_type().is_symlink() || metadata.len() > limit {
        return Err(format!("{label} absent, non régulier ou supérieur à {limit} octets"));
    }
    let file =
        fs::File::open(&absolute).map_err(|error| format!("ouverture de {label} : {error}"))?;
    let mut contents = Vec::with_capacity(usize::try_from(metadata.len()).unwrap_or(0));
    file.take(limit.saturating_add(1))
        .read_to_end(&mut contents)
        .map_err(|error| format!("lecture de {label} : {error}"))?;
    if u64::try_from(contents.len()).unwrap_or(u64::MAX) > limit {
        return Err(format!("{label} dépasse la limite de {limit} octets"));
    }
    Ok(contents)
}

fn sha256_hex(contents: &[u8]) -> String {
    hex::encode(Sha256::digest(contents))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used)]

    use std::{fs, path::Path};

    use nemo_llm::{
        DigestFragment, DigestFragmentArtifact, DigestFragmentProcessingMetadata,
        StructuredRequest, StructuredResponse,
    };
    use nemo_vault::Vault;
    use tempfile::tempdir;

    use super::{DigestReduceLevelStatus, DigestReduceLevelStore, DigestReduceUnitStatus};
    use crate::digest::{
        DigestReduceConfiguration, DigestReduceExecution, build_digest_reduce_plan,
    };

    fn vault_and_pipeline() -> (tempfile::TempDir, Vault, std::path::PathBuf) {
        let directory = tempdir().expect("dossier temporaire");
        let vault = Vault::initialize(directory.path(), "UTC").expect("vault temporaire");
        let pipeline = Path::new(".nemo/digests/runs/session-reduce/run-test-001/pipeline");
        vault.ensure_directory(pipeline).expect("dossier pipeline");
        (directory, vault, pipeline.to_path_buf())
    }

    fn child(fragment_id: &str, work_unit_id: &str, chunk_id: &str) -> DigestFragmentArtifact {
        DigestFragmentArtifact {
            schema_version: 1,
            artifact_kind: "digest_fragment".to_owned(),
            fragment: DigestFragment {
                schema_version: 1,
                fragment_id: fragment_id.to_owned(),
                work_unit_id: work_unit_id.to_owned(),
                input_chunk_ids: vec![chunk_id.to_owned()],
                items: Vec::new(),
            },
            processing_metadata: DigestFragmentProcessingMetadata {
                provider_id: "openai-compatible".to_owned(),
                model: "test-model".to_owned(),
                prompt_version: "digest-map-fragment-v2".to_owned(),
                attempt: 1,
                recorded_at: "2026-11-20T08:00:00Z".to_owned(),
                usage: None,
            },
        }
    }

    fn plan() -> super::super::DigestReducePlan {
        let children = vec![
            child("fragment-map-000001", "map-000001", "chunk-a"),
            child("fragment-map-000002", "map-000002", "chunk-b"),
        ];
        build_digest_reduce_plan(
            &children,
            1,
            DigestReduceConfiguration {
                target_input_tokens: 100_000,
                ..DigestReduceConfiguration::default()
            },
        )
        .expect("plan Reduce")
    }

    fn execution(unit: &super::super::DigestReduceWorkUnit, attempt: u32) -> DigestReduceExecution {
        let fragment = DigestFragment {
            schema_version: 1,
            fragment_id: unit.fragment_id(),
            work_unit_id: unit.work_unit_id.clone(),
            input_chunk_ids: unit.input_chunk_ids.clone(),
            items: Vec::new(),
        };
        let output_text = serde_json::to_string(&fragment).expect("fragment JSON");
        let request = StructuredRequest {
            model: "test-model".to_owned(),
            prompt_version: "digest-reduce-fragment-v2".to_owned(),
            system_prompt: "Instructions de test".to_owned(),
            user_prompt: "Fragments de test".to_owned(),
            response_schema: serde_json::json!({"type":"object"}),
            temperature: 0.1,
            max_output_tokens: 512,
        };
        let response = StructuredResponse {
            provider_id: "openai-compatible".to_owned(),
            provider_profile_id: None,
            model: "test-model".to_owned(),
            output_text,
            raw_response: None,
            usage: None,
            finish_reason: None,
        };
        let artifact = DigestFragmentArtifact {
            schema_version: 1,
            artifact_kind: "digest_fragment".to_owned(),
            fragment,
            processing_metadata: DigestFragmentProcessingMetadata {
                provider_id: "openai-compatible".to_owned(),
                model: "test-model".to_owned(),
                prompt_version: "digest-reduce-fragment-v2".to_owned(),
                attempt,
                recorded_at: "2026-11-20T08:01:00Z".to_owned(),
                usage: None,
            },
        };
        let normalized_output = response.output_text.clone();
        DigestReduceExecution { request, response, normalized_output, artifact }
    }

    #[test]
    fn reduce_level_manifest_schema_is_a_valid_json_object() {
        let schema: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../schemas/digest-reduce-level-manifest.schema.json"
        ))
        .expect("schéma JSON");
        assert_eq!(schema["type"], "object");
        assert_eq!(schema["properties"]["schema_version"]["const"], 1);
    }

    #[test]
    fn creates_level_plan_and_pending_manifest_then_reopens_immutably() {
        let (_directory, vault, pipeline) = vault_and_pipeline();
        let first = DigestReduceLevelStore::open_or_create(
            &vault,
            &pipeline,
            plan(),
            "2026-11-20T08:00:00Z",
        )
        .expect("création niveau");
        assert_eq!(first.manifest().status, DigestReduceLevelStatus::Pending);
        assert_eq!(first.resumable_work_unit_ids().len(), 1);
        let reopened = DigestReduceLevelStore::open_or_create(
            &vault,
            &pipeline,
            plan(),
            "2026-11-20T08:02:00Z",
        )
        .expect("réouverture niveau");
        assert_eq!(reopened.plan(), first.plan());
    }

    #[test]
    fn interrupted_reduce_unit_gets_a_new_attempt_without_overwriting() {
        let (_directory, vault, pipeline) = vault_and_pipeline();
        let mut store = DigestReduceLevelStore::open_or_create(
            &vault,
            &pipeline,
            plan(),
            "2026-11-20T08:00:00Z",
        )
        .expect("création niveau");
        let unit_id = store.plan().units[0].work_unit_id.clone();
        assert_eq!(store.begin_attempt(&unit_id, "2026-11-20T08:01:00Z"), Ok(1));
        drop(store);
        let mut resumed = DigestReduceLevelStore::open_or_create(
            &vault,
            &pipeline,
            plan(),
            "2026-11-20T08:02:00Z",
        )
        .expect("reprise niveau");
        assert_eq!(resumed.begin_attempt(&unit_id, "2026-11-20T08:03:00Z"), Ok(2));
        assert_eq!(resumed.manifest().units[0].status, DigestReduceUnitStatus::Running);
    }

    #[test]
    fn failed_attempt_is_preserved_and_can_be_retried() {
        let (_directory, vault, pipeline) = vault_and_pipeline();
        let mut store = DigestReduceLevelStore::open_or_create(
            &vault,
            &pipeline,
            plan(),
            "2026-11-20T08:00:00Z",
        )
        .expect("création niveau");
        let unit_id = store.plan().units[0].work_unit_id.clone();
        store.begin_attempt(&unit_id, "2026-11-20T08:01:00Z").expect("début");
        store
            .record_failure(&unit_id, "HTTP 503 temporaire", "2026-11-20T08:02:00Z")
            .expect("échec enregistré");
        drop(store);
        let mut reopened = DigestReduceLevelStore::open_or_create(
            &vault,
            &pipeline,
            plan(),
            "2026-11-20T08:03:00Z",
        )
        .expect("réouverture");
        assert_eq!(reopened.begin_attempt(&unit_id, "2026-11-20T08:04:00Z"), Ok(2));
    }

    #[test]
    fn reduce_success_accepts_a_valid_fallback_model_different_from_requested_model() {
        let (_directory, vault, pipeline) = vault_and_pipeline();
        let mut store = DigestReduceLevelStore::open_or_create(
            &vault,
            &pipeline,
            plan(),
            "2026-11-20T08:00:00Z",
        )
        .expect("création niveau");
        let unit = store.plan().units[0].clone();
        store.begin_attempt(&unit.work_unit_id, "2026-11-20T08:01:00Z").expect("début");
        let mut fallback_execution = execution(&unit, 1);
        fallback_execution.request.model = "primary-model".to_owned();
        fallback_execution.response.provider_id = "fallback-provider".to_owned();
        fallback_execution.response.provider_profile_id = Some("fallback-profile".to_owned());
        fallback_execution.response.model = "fallback-model".to_owned();
        fallback_execution.artifact.processing_metadata.provider_id =
            "fallback-provider".to_owned();
        fallback_execution.artifact.processing_metadata.model = "fallback-model".to_owned();
        store
            .record_success(&unit.work_unit_id, &fallback_execution, "2026-11-20T08:02:00Z")
            .expect("réponse valide d'un profil fallback acceptée");
        drop(store);
        let reopened = DigestReduceLevelStore::open_or_create(
            &vault,
            &pipeline,
            plan(),
            "2026-11-20T08:03:00Z",
        )
        .expect("réouverture");
        assert!(reopened.load_execution_metadata(&unit.work_unit_id).is_ok());
    }

    #[test]
    fn successful_reduce_result_is_hashed_reloaded_and_not_scheduled_again() {
        let (_directory, vault, pipeline) = vault_and_pipeline();
        let mut store = DigestReduceLevelStore::open_or_create(
            &vault,
            &pipeline,
            plan(),
            "2026-11-20T08:00:00Z",
        )
        .expect("création niveau");
        let unit = store.plan().units[0].clone();
        store.begin_attempt(&unit.work_unit_id, "2026-11-20T08:01:00Z").expect("début");
        store
            .record_success(&unit.work_unit_id, &execution(&unit, 1), "2026-11-20T08:02:00Z")
            .expect("résultat enregistré");
        assert_eq!(store.manifest().status, DigestReduceLevelStatus::Completed);
        assert!(store.resumable_work_unit_ids().is_empty());
        drop(store);
        let reopened = DigestReduceLevelStore::open_or_create(
            &vault,
            &pipeline,
            plan(),
            "2026-11-20T08:03:00Z",
        )
        .expect("niveau terminé réouvert");
        assert_eq!(
            reopened.load_result(&unit.work_unit_id).expect("résultat").fragment.fragment_id,
            unit.fragment_id()
        );
        assert!(reopened.load_execution_metadata(&unit.work_unit_id).is_ok());
        assert!(reopened.resumable_work_unit_ids().is_empty());
    }

    #[test]
    fn reopening_detects_tampered_reduce_result() {
        let (_directory, vault, pipeline) = vault_and_pipeline();
        let mut store = DigestReduceLevelStore::open_or_create(
            &vault,
            &pipeline,
            plan(),
            "2026-11-20T08:00:00Z",
        )
        .expect("création niveau");
        let unit = store.plan().units[0].clone();
        store.begin_attempt(&unit.work_unit_id, "2026-11-20T08:01:00Z").expect("début");
        store
            .record_success(&unit.work_unit_id, &execution(&unit, 1), "2026-11-20T08:02:00Z")
            .expect("résultat");
        let path = store
            .level_directory()
            .join(&unit.work_unit_id)
            .join("attempt-000001")
            .join("result.json");
        let absolute = vault.resolve_relative(path).expect("chemin résultat");
        fs::write(absolute, b"{}").expect("altération test");
        assert!(
            DigestReduceLevelStore::open_or_create(
                &vault,
                &pipeline,
                plan(),
                "2026-11-20T08:03:00Z",
            )
            .is_err()
        );
    }

    #[test]
    fn refuses_to_resume_a_level_with_a_different_plan() {
        let (_directory, vault, pipeline) = vault_and_pipeline();
        DigestReduceLevelStore::open_or_create(&vault, &pipeline, plan(), "2026-11-20T08:00:00Z")
            .expect("création niveau");
        let children = vec![
            child("fragment-map-000001", "map-000001", "chunk-a"),
            child("fragment-map-000002", "map-000002", "chunk-b"),
        ];
        let changed_plan = build_digest_reduce_plan(
            &children,
            1,
            DigestReduceConfiguration {
                target_input_tokens: 90_000,
                ..DigestReduceConfiguration::default()
            },
        )
        .expect("autre plan");
        assert!(
            DigestReduceLevelStore::open_or_create(
                &vault,
                &pipeline,
                changed_plan,
                "2026-11-20T08:01:00Z",
            )
            .is_err()
        );
    }
}
