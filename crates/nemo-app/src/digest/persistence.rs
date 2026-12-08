//! Persistance immuable des plans et checkpoints d'exécution Map.
//!
//! Chaque tentative possède son propre dossier. Les fichiers d'une tentative
//! sont créés sans écrasement ; seul le manifeste courant est remplacé de façon
//! atomique. Une unité marquée `succeeded` est réutilisée après revalidation ;
//! un checkpoint dont les preuves sont incompatibles peut être invalidé sans
//! supprimer ses artefacts, puis régénéré dans une nouvelle tentative.

use std::{
    ffi::OsStr,
    fs::{self, OpenOptions},
    io::{Read, Write},
    path::{Component, Path, PathBuf},
};

use nemo_llm::{
    DigestFragment, DigestFragmentArtifact, StructuredRequest, StructuredResponse,
    supports_digest_fragment_prompt_version,
};
use nemo_vault::Vault;
use serde::{Deserialize, Serialize};
use sha2::{Digest as Sha2Digest, Sha256};

use super::{
    DigestGenerationPlan, DigestMapExecution, DigestWorkUnit,
    map::validate_map_fragment_evidence_against_request,
};
use crate::service::DigestPreparedPacket;

pub const DIGEST_PIPELINE_MANIFEST_SCHEMA_VERSION: u32 = 1;
const MAX_PIPELINE_PLAN_BYTES: u64 = 32 * 1024 * 1024;
const MAX_PIPELINE_MANIFEST_BYTES: u64 = 64 * 1024 * 1024;
const MAX_MAP_REQUEST_BYTES: u64 = 2 * 1024 * 1024;
const MAX_MAP_RESPONSE_BYTES: u64 = 24 * 1024 * 1024;
const MAX_MAP_RESULT_BYTES: u64 = 8 * 1024 * 1024;
const MAX_MAP_FAILURE_BYTES: u64 = 64 * 1024;
const MAX_MAP_ATTEMPTS: u32 = 100;
const MAX_CHECKPOINT_MESSAGE_CHARS: usize = 8_000;

/// État agrégé du pipeline Map.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DigestPipelineStatus {
    Pending,
    Running,
    Failed,
    Completed,
}

/// État persistant d'une unité Map.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DigestMapUnitStatus {
    Pending,
    Running,
    Failed,
    Succeeded,
}

/// Checkpoint courant d'une unité ; les fichiers des tentatives précédentes
/// restent conservés dans leurs répertoires respectifs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DigestPipelineUnitCheckpoint {
    pub work_unit_id: String,
    pub sequence: u32,
    pub status: DigestMapUnitStatus,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure_sha256: Option<String>,
}

/// Manifeste versionné du pipeline, mis à jour atomiquement après chaque
/// transition d'état.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DigestPipelineManifest {
    pub schema_version: u32,
    pub artifact_kind: String,
    pub pipeline_id: String,
    pub plan_id: String,
    pub packet_id: String,
    pub packet_sha256: String,
    pub plan_sha256: String,
    pub status: DigestPipelineStatus,
    pub created_at: String,
    pub updated_at: String,
    pub units: Vec<DigestPipelineUnitCheckpoint>,
}

/// Stockage des artefacts et checkpoints d'un seul run digest.
#[derive(Debug)]
pub struct DigestPipelineStore {
    vault: Vault,
    pipeline_directory: PathBuf,
    plan: DigestGenerationPlan,
    manifest: DigestPipelineManifest,
}

impl DigestPipelineStore {
    /// Crée un pipeline neuf sous le dossier d'un run digest déjà créé.
    ///
    /// Le dossier `pipeline` doit être absent : une création ne remplace jamais
    /// un pipeline existant, même si son manifeste est incomplet.
    pub fn create(
        vault: &Vault,
        run_directory: impl AsRef<Path>,
        plan: DigestGenerationPlan,
        created_at: &str,
    ) -> Result<Self, String> {
        validate_timestamp(created_at)?;
        validate_plan(&plan)?;
        let run_directory = validate_run_directory(vault, run_directory.as_ref())?;
        let pipeline_directory = run_directory.join("pipeline");
        let pipeline_absolute = vault
            .resolve_relative(&pipeline_directory)
            .map_err(|error| format!("chemin pipeline invalide : {error}"))?;
        let plan_bytes = serialize_bounded(&plan, MAX_PIPELINE_PLAN_BYTES, "plan")?;
        let plan_sha256 = sha256_hex(&plan_bytes);

        let units = plan
            .work_units
            .iter()
            .map(|unit| DigestPipelineUnitCheckpoint {
                work_unit_id: unit.work_unit_id.clone(),
                sequence: unit.sequence,
                status: DigestMapUnitStatus::Pending,
                attempt: 0,
                started_at: None,
                finished_at: None,
                last_error: None,
                request_sha256: None,
                response_sha256: None,
                result_sha256: None,
                failure_sha256: None,
            })
            .collect();
        let mut manifest = DigestPipelineManifest {
            schema_version: DIGEST_PIPELINE_MANIFEST_SCHEMA_VERSION,
            artifact_kind: "digest_pipeline_manifest".to_owned(),
            pipeline_id: format!("pipeline-{}", &plan.packet_sha256[..16]),
            plan_id: plan.plan_id.clone(),
            packet_id: plan.packet_id.clone(),
            packet_sha256: plan.packet_sha256.clone(),
            plan_sha256,
            status: DigestPipelineStatus::Pending,
            created_at: created_at.to_owned(),
            updated_at: created_at.to_owned(),
            units,
        };
        refresh_pipeline_status(&mut manifest);
        validate_manifest(&manifest, &plan)?;
        let manifest_bytes =
            serialize_bounded(&manifest, MAX_PIPELINE_MANIFEST_BYTES, "manifeste")?;
        fs::create_dir(&pipeline_absolute).map_err(|error| {
            format!("création du dossier pipeline {} : {error}", pipeline_directory.display())
        })?;
        write_immutable_file(vault, &pipeline_directory.join("plan.json"), &plan_bytes)?;
        write_immutable_file(vault, &pipeline_directory.join("manifest.json"), &manifest_bytes)?;

        Ok(Self { vault: vault.clone(), pipeline_directory, plan, manifest })
    }

    /// Ouvre un pipeline déjà créé ou le crée s'il est absent.
    ///
    /// À la reprise, le plan fourni doit être strictement identique au plan
    /// immuable déjà enregistré. Un dossier existant incomplet ou symbolique
    /// n'est jamais remplacé.
    pub fn open_or_create(
        vault: &Vault,
        run_directory: impl AsRef<Path>,
        plan: DigestGenerationPlan,
        created_at: &str,
    ) -> Result<Self, String> {
        let run_directory = validate_run_directory(vault, run_directory.as_ref())?;
        let pipeline_directory = run_directory.join("pipeline");
        let pipeline_absolute = vault
            .resolve_relative(&pipeline_directory)
            .map_err(|error| format!("chemin pipeline invalide : {error}"))?;
        match fs::symlink_metadata(&pipeline_absolute) {
            Ok(metadata) => {
                if !metadata.is_dir() || metadata.file_type().is_symlink() {
                    return Err(
                        "le dossier pipeline existant n'est pas un répertoire sûr".to_owned()
                    );
                }
                let store = Self::open(vault, &run_directory)?;
                if store.plan != plan {
                    return Err(
                        "le plan demandé diffère du plan immuable du pipeline existant".to_owned()
                    );
                }
                Ok(store)
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                Self::create(vault, &run_directory, plan, created_at)
            }
            Err(error) => Err(format!("inspection du dossier pipeline : {error}")),
        }
    }

    /// Recharge un pipeline et vérifie l'intégrité du plan, du manifeste et
    /// de tous les artefacts déclarés comme réussis.
    pub fn open(vault: &Vault, run_directory: impl AsRef<Path>) -> Result<Self, String> {
        let run_directory = validate_run_directory(vault, run_directory.as_ref())?;
        let pipeline_directory = run_directory.join("pipeline");
        let pipeline_absolute = vault
            .resolve_relative(&pipeline_directory)
            .map_err(|error| format!("chemin pipeline invalide : {error}"))?;
        let metadata = fs::symlink_metadata(&pipeline_absolute).map_err(|error| {
            format!("lecture du dossier pipeline {} : {error}", pipeline_directory.display())
        })?;
        if !metadata.is_dir() || metadata.file_type().is_symlink() {
            return Err("le dossier pipeline n'est pas un répertoire sûr".to_owned());
        }

        let plan_bytes = read_bounded_file(
            vault,
            &pipeline_directory.join("plan.json"),
            MAX_PIPELINE_PLAN_BYTES,
            "plan",
        )?;
        let manifest_bytes = read_bounded_file(
            vault,
            &pipeline_directory.join("manifest.json"),
            MAX_PIPELINE_MANIFEST_BYTES,
            "manifeste",
        )?;
        let plan: DigestGenerationPlan = serde_json::from_slice(&plan_bytes)
            .map_err(|error| format!("plan de génération illisible : {error}"))?;
        let manifest: DigestPipelineManifest = serde_json::from_slice(&manifest_bytes)
            .map_err(|error| format!("manifeste de pipeline illisible : {error}"))?;
        validate_plan(&plan)?;
        if manifest.plan_sha256 != sha256_hex(&plan_bytes) {
            return Err("l'empreinte du plan persisté ne correspond pas au manifeste".to_owned());
        }
        validate_manifest(&manifest, &plan)?;

        let store = Self { vault: vault.clone(), pipeline_directory, plan, manifest };
        store.verify_succeeded_checkpoints()?;
        Ok(store)
    }

    /// Plan immutable correspondant à ce pipeline.
    #[must_use]
    pub const fn plan(&self) -> &DigestGenerationPlan {
        &self.plan
    }

    /// Manifeste courant du pipeline.
    #[must_use]
    pub const fn manifest(&self) -> &DigestPipelineManifest {
        &self.manifest
    }

    /// Référence relative au vault du dossier pipeline.
    #[must_use]
    pub fn pipeline_directory(&self) -> &Path {
        &self.pipeline_directory
    }

    /// Identifiants ordonnés des unités qui doivent encore être exécutées.
    #[must_use]
    pub fn resumable_work_unit_ids(&self) -> Vec<String> {
        self.manifest
            .units
            .iter()
            .filter(|checkpoint| checkpoint.status != DigestMapUnitStatus::Succeeded)
            .map(|checkpoint| checkpoint.work_unit_id.clone())
            .collect()
    }

    /// Démarre une nouvelle tentative et persiste cet état avant l'appel LLM.
    /// Une unité `running` au redémarrage est considérée comme interrompue et
    /// peut être relancée avec un numéro de tentative distinct.
    pub fn begin_map_attempt(
        &mut self,
        work_unit_id: &str,
        started_at: &str,
    ) -> Result<u32, String> {
        validate_timestamp(started_at)?;
        let index = self.unit_index(work_unit_id)?;
        let checkpoint = &self.manifest.units[index];
        if checkpoint.status == DigestMapUnitStatus::Succeeded {
            return Err(format!("l'unité Map `{work_unit_id}` est déjà validée"));
        }
        if checkpoint.attempt >= MAX_MAP_ATTEMPTS {
            return Err(format!(
                "l'unité Map `{work_unit_id}` a atteint la limite de {MAX_MAP_ATTEMPTS} tentatives"
            ));
        }
        let attempt = checkpoint.attempt + 1;
        let attempt_directory = self.attempt_directory(work_unit_id, attempt)?;

        let previous_manifest = self.manifest.clone();
        let checkpoint = &mut self.manifest.units[index];
        checkpoint.status = DigestMapUnitStatus::Running;
        checkpoint.attempt = attempt;
        checkpoint.started_at = Some(started_at.to_owned());
        checkpoint.finished_at = None;
        checkpoint.last_error = None;
        checkpoint.request_sha256 = None;
        checkpoint.response_sha256 = None;
        checkpoint.result_sha256 = None;
        checkpoint.failure_sha256 = None;
        self.manifest.updated_at = started_at.to_owned();
        refresh_pipeline_status(&mut self.manifest);
        if let Err(error) = self.persist_manifest() {
            self.manifest = previous_manifest;
            return Err(error);
        }

        let attempt_parent = attempt_directory
            .parent()
            .ok_or_else(|| "dossier parent de tentative absent".to_owned())?;
        self.vault
            .ensure_directory(attempt_parent)
            .map_err(|error| format!("création du dossier de l'unité Map : {error}"))?;
        let attempt_absolute = self
            .vault
            .resolve_relative(&attempt_directory)
            .map_err(|error| format!("chemin de tentative invalide : {error}"))?;
        fs::create_dir(&attempt_absolute).map_err(|error| {
            format!("création du dossier de tentative {} : {error}", attempt_directory.display())
        })?;
        Ok(attempt)
    }

    /// Enregistre les trois artefacts d'une tentative réussie sans écrasement,
    /// puis publie atomiquement le checkpoint `succeeded`.
    pub fn record_map_success(
        &mut self,
        work_unit_id: &str,
        execution: &DigestMapExecution,
        finished_at: &str,
    ) -> Result<(), String> {
        validate_timestamp(finished_at)?;
        let index = self.unit_index(work_unit_id)?;
        let checkpoint = self.manifest.units[index].clone();
        if checkpoint.status != DigestMapUnitStatus::Running {
            return Err(format!(
                "l'unité Map `{work_unit_id}` doit être `running` avant sa validation"
            ));
        }
        let unit = self.work_unit(work_unit_id)?;
        validate_execution(unit, &checkpoint, execution)?;
        let attempt_directory = self.attempt_directory(work_unit_id, checkpoint.attempt)?;
        let request_bytes =
            serialize_bounded(&execution.request, MAX_MAP_REQUEST_BYTES, "requête Map")?;
        let response_bytes =
            serialize_bounded(&execution.response, MAX_MAP_RESPONSE_BYTES, "réponse Map")?;
        let result_bytes =
            serialize_bounded(&execution.artifact, MAX_MAP_RESULT_BYTES, "résultat Map")?;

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

        let previous_manifest = self.manifest.clone();
        let checkpoint = &mut self.manifest.units[index];
        checkpoint.status = DigestMapUnitStatus::Succeeded;
        checkpoint.finished_at = Some(finished_at.to_owned());
        checkpoint.last_error = None;
        checkpoint.request_sha256 = Some(request_sha256);
        checkpoint.response_sha256 = Some(response_sha256);
        checkpoint.result_sha256 = Some(result_sha256);
        checkpoint.failure_sha256 = None;
        self.manifest.updated_at = finished_at.to_owned();
        refresh_pipeline_status(&mut self.manifest);
        if let Err(error) = self.persist_manifest() {
            self.manifest = previous_manifest;
            return Err(error);
        }
        Ok(())
    }

    /// Publie comme checkpoint réussi un résultat revalidé localement à partir
    /// d'une réponse déjà persistée. Le numéro de tentative n'est pas incrémenté
    /// et le rapport d'échec historique reste conservé sur disque.
    pub fn record_local_map_success(
        &mut self,
        work_unit_id: &str,
        expected_attempt: u32,
        execution: &DigestMapExecution,
        finished_at: &str,
    ) -> Result<(), String> {
        let index = self.unit_index(work_unit_id)?;
        let checkpoint = self.manifest.units[index].clone();
        if checkpoint.status != DigestMapUnitStatus::Failed {
            return Err(format!(
                "l'unité Map `{work_unit_id}` doit être failed avant une revalidation locale"
            ));
        }
        if checkpoint.attempt != expected_attempt {
            return Err(format!(
                "la tentative Map `{work_unit_id}` a changé : attendue {expected_attempt}, actuelle {}",
                checkpoint.attempt
            ));
        }

        // Réutilise toutes les validations et l'écriture atomique du chemin
        // nominal sans publier de transition intermédiaire `running`.
        let previous_manifest = self.manifest.clone();
        self.manifest.units[index].status = DigestMapUnitStatus::Running;
        match self.record_map_success(work_unit_id, execution, finished_at) {
            Ok(()) => Ok(()),
            Err(error) => {
                self.manifest = previous_manifest;
                Err(error)
            }
        }
    }

    /// Enregistre l'échec d'une tentative. Le message est borné et les données
    /// des tentatives précédentes sont conservées.
    pub fn record_map_failure(
        &mut self,
        work_unit_id: &str,
        message: &str,
        finished_at: &str,
    ) -> Result<(), String> {
        validate_timestamp(finished_at)?;
        let index = self.unit_index(work_unit_id)?;
        let checkpoint = self.manifest.units[index].clone();
        if checkpoint.status != DigestMapUnitStatus::Running {
            return Err(format!(
                "l'unité Map `{work_unit_id}` doit être `running` avant l'enregistrement d'un échec"
            ));
        }
        let clean_message: String = message
            .chars()
            .filter(|character| !character.is_control())
            .take(MAX_CHECKPOINT_MESSAGE_CHARS)
            .collect();
        let failure = MapFailureArtifact {
            schema_version: nemo_llm::DIGEST_FRAGMENT_SCHEMA_VERSION,
            artifact_kind: "digest_map_failure".to_owned(),
            work_unit_id: work_unit_id.to_owned(),
            attempt: checkpoint.attempt,
            message: if clean_message.trim().is_empty() {
                "échec Map sans détail fourni".to_owned()
            } else {
                clean_message
            },
            recorded_at: finished_at.to_owned(),
        };
        let failure_bytes =
            serialize_bounded(&failure, MAX_MAP_FAILURE_BYTES, "rapport d'échec Map")?;
        let failure_sha256 = write_immutable_file(
            &self.vault,
            &self.attempt_directory(work_unit_id, checkpoint.attempt)?.join("failure.json"),
            &failure_bytes,
        )?;

        let previous_manifest = self.manifest.clone();
        let checkpoint = &mut self.manifest.units[index];
        checkpoint.status = DigestMapUnitStatus::Failed;
        checkpoint.finished_at = Some(finished_at.to_owned());
        checkpoint.last_error = Some(failure.message);
        checkpoint.request_sha256 = None;
        checkpoint.response_sha256 = None;
        checkpoint.result_sha256 = None;
        checkpoint.failure_sha256 = Some(failure_sha256);
        self.manifest.updated_at = finished_at.to_owned();
        refresh_pipeline_status(&mut self.manifest);
        if let Err(error) = self.persist_manifest() {
            self.manifest = previous_manifest;
            return Err(error);
        }
        Ok(())
    }

    /// Invalide un checkpoint réussi dont le fragment est devenu incompatible
    /// avec les règles de preuve, sans supprimer ni écraser ses artefacts. Le
    /// prochain `begin_map_attempt` utilisera un nouveau numéro de tentative.
    pub fn invalidate_succeeded_map_checkpoint(
        &mut self,
        work_unit_id: &str,
        message: &str,
        finished_at: &str,
    ) -> Result<(), String> {
        validate_timestamp(finished_at)?;
        let index = self.unit_index(work_unit_id)?;
        let checkpoint = self.manifest.units[index].clone();
        if checkpoint.status != DigestMapUnitStatus::Succeeded {
            return Err(format!(
                "l'unité Map `{work_unit_id}` doit être `succeeded` pour invalider son checkpoint"
            ));
        }
        let clean_message: String = message
            .chars()
            .filter(|character| !character.is_control())
            .take(MAX_CHECKPOINT_MESSAGE_CHARS)
            .collect();
        let failure = MapFailureArtifact {
            schema_version: nemo_llm::DIGEST_FRAGMENT_SCHEMA_VERSION,
            artifact_kind: "digest_map_failure".to_owned(),
            work_unit_id: work_unit_id.to_owned(),
            attempt: checkpoint.attempt,
            message: if clean_message.trim().is_empty() {
                "checkpoint Map historique à régénérer".to_owned()
            } else {
                clean_message
            },
            recorded_at: finished_at.to_owned(),
        };
        let failure_bytes =
            serialize_bounded(&failure, MAX_MAP_FAILURE_BYTES, "rapport d'invalidation Map")?;
        let failure_path =
            self.attempt_directory(work_unit_id, checkpoint.attempt)?.join("failure.json");
        let failure_sha256 = write_immutable_file(&self.vault, &failure_path, &failure_bytes)?;

        let previous_manifest = self.manifest.clone();
        let checkpoint = &mut self.manifest.units[index];
        checkpoint.status = DigestMapUnitStatus::Failed;
        checkpoint.finished_at = Some(finished_at.to_owned());
        checkpoint.last_error = Some(failure.message);
        checkpoint.request_sha256 = None;
        checkpoint.response_sha256 = None;
        checkpoint.result_sha256 = None;
        checkpoint.failure_sha256 = Some(failure_sha256);
        self.manifest.updated_at = finished_at.to_owned();
        refresh_pipeline_status(&mut self.manifest);
        if let Err(error) = self.persist_manifest() {
            self.manifest = previous_manifest;
            let _ = self.vault.remove_file(&failure_path);
            return Err(error);
        }
        Ok(())
    }

    /// Numéro de la dernière tentative enregistrée pour une unité Map.
    pub fn map_attempt(&self, work_unit_id: &str) -> Result<u32, String> {
        let index = self.unit_index(work_unit_id)?;
        Ok(self.manifest.units[index].attempt)
    }

    /// Indique si une unité Map est déjà validée.
    pub fn map_unit_succeeded(&self, work_unit_id: &str) -> Result<bool, String> {
        let index = self.unit_index(work_unit_id)?;
        Ok(self.manifest.units[index].status == DigestMapUnitStatus::Succeeded)
    }

    /// Recharge la requête et la réponse d'une tentative Map réussie en
    /// revérifiant les empreintes, le contrat du fragment et les preuves source.
    pub fn load_map_execution_metadata(
        &self,
        work_unit_id: &str,
        packet: &DigestPreparedPacket,
    ) -> Result<(StructuredRequest, StructuredResponse), String> {
        let index = self.unit_index(work_unit_id)?;
        let checkpoint = &self.manifest.units[index];
        if checkpoint.status != DigestMapUnitStatus::Succeeded {
            return Err(format!("l'unité Map `{work_unit_id}` n'est pas validée"));
        }
        let attempt_directory = self.attempt_directory(work_unit_id, checkpoint.attempt)?;
        let request_bytes = read_bounded_file(
            &self.vault,
            &attempt_directory.join("request.json"),
            MAX_MAP_REQUEST_BYTES,
            "requête Map",
        )?;
        let response_bytes = read_bounded_file(
            &self.vault,
            &attempt_directory.join("response.json"),
            MAX_MAP_RESPONSE_BYTES,
            "réponse Map",
        )?;
        if checkpoint.request_sha256.as_deref() != Some(sha256_hex(&request_bytes).as_str())
            || checkpoint.response_sha256.as_deref() != Some(sha256_hex(&response_bytes).as_str())
        {
            return Err(format!(
                "empreinte de requête ou réponse Map invalide pour `{work_unit_id}`"
            ));
        }
        let request: StructuredRequest = serde_json::from_slice(&request_bytes)
            .map_err(|error| format!("requête Map illisible pour `{work_unit_id}` : {error}"))?;
        let response: StructuredResponse = serde_json::from_slice(&response_bytes)
            .map_err(|error| format!("réponse Map illisible pour `{work_unit_id}` : {error}"))?;
        request.validate().map_err(|error| format!("requête Map invalide : {error}"))?;
        let artifact = self.load_map_result(work_unit_id)?;
        let metadata = &artifact.processing_metadata;
        response
            .validate_for(&metadata.provider_id, &metadata.model)
            .map_err(|error| format!("réponse Map invalide : {error}"))?;
        let unit = self.work_unit(work_unit_id)?;
        validate_map_fragment_evidence_against_request(packet, unit, &request, &artifact.fragment)
            .map_err(|error| {
                format!("preuves du fragment Map `{work_unit_id}` invalides : {error}")
            })?;
        let mismatches = [
            ("prompt_version/request", request.prompt_version == metadata.prompt_version),
            (
                "prompt_version/supported",
                supports_digest_fragment_prompt_version(&request.prompt_version),
            ),
            ("usage/response", response.usage == metadata.usage),
        ]
        .into_iter()
        .filter_map(|(field, matches)| (!matches).then_some(field))
        .collect::<Vec<_>>();
        if !mismatches.is_empty() {
            return Err(format!(
                "checkpoint Map `{work_unit_id}` tentative {} : métadonnées incohérentes [{}]; modèle demandé={}, modèle réel={}, profil réellement utilisé={}",
                checkpoint.attempt,
                mismatches.join(", "),
                request.model,
                response.model,
                response.provider_profile_id.as_deref().unwrap_or("non renseigné"),
            ));
        }
        // Le lien entre réponse brute et fragment normalisé est vérifié une fois,
        // avant l'écriture immuable, dans `record_map_success` / `validate_execution`.
        // Ne rejoue pas ici la normalisation courante : celle-ci peut évoluer entre
        // deux versions de Nemo (par exemple règles d'extraits PDF/audio) et rendre
        // artificiellement illisibles des checkpoints pourtant valides. À la reprise,
        // les deux fichiers sont relus sous SHA-256, puis les preuves sont contrôlées
        // contre les segments exacts de la requête persistée et le paquet immuable.
        // Les métadonnées fournisseur restent également contrôlées.
        Ok((request, response))
    }

    /// Charge un résultat réussi après contrôle du SHA-256, du contrat et de
    /// son rattachement exact à l'unité du plan.
    pub fn load_map_result(&self, work_unit_id: &str) -> Result<DigestFragmentArtifact, String> {
        let index = self.unit_index(work_unit_id)?;
        let checkpoint = &self.manifest.units[index];
        if checkpoint.status != DigestMapUnitStatus::Succeeded {
            return Err(format!("l'unité Map `{work_unit_id}` ne possède pas de résultat validé"));
        }
        let result_path =
            self.attempt_directory(work_unit_id, checkpoint.attempt)?.join("result.json");
        let result_bytes =
            read_bounded_file(&self.vault, &result_path, MAX_MAP_RESULT_BYTES, "résultat Map")?;
        let actual_sha256 = sha256_hex(&result_bytes);
        if checkpoint.result_sha256.as_deref() != Some(actual_sha256.as_str()) {
            return Err(format!("empreinte du résultat Map invalide pour `{work_unit_id}`"));
        }
        let artifact: DigestFragmentArtifact = serde_json::from_slice(&result_bytes)
            .map_err(|error| format!("artefact Map illisible pour `{work_unit_id}` : {error}"))?;
        validate_artifact_for_unit(&artifact, self.work_unit(work_unit_id)?)?;
        // Certains checkpoints historiques ont un numéro d'essai d'artefact
        // différent du compteur courant du manifeste (après des reprises anciennes).
        // Ce champ est informatif : le résultat reste réutilisable puisque le SHA-256,
        // le contrat du fragment et son rattachement à l'unité sont validés. Le
        // décalage est exposé dans l'index Map-Reduce pour audit, sans bloquer le run.
        Ok(artifact)
    }

    fn unit_index(&self, work_unit_id: &str) -> Result<usize, String> {
        self.manifest
            .units
            .iter()
            .position(|checkpoint| checkpoint.work_unit_id == work_unit_id)
            .ok_or_else(|| format!("unité Map inconnue : `{work_unit_id}`"))
    }

    fn work_unit(&self, work_unit_id: &str) -> Result<&DigestWorkUnit, String> {
        self.plan
            .work_units
            .iter()
            .find(|unit| unit.work_unit_id == work_unit_id)
            .ok_or_else(|| format!("unité absente du plan : `{work_unit_id}`"))
    }

    fn attempt_directory(&self, work_unit_id: &str, attempt: u32) -> Result<PathBuf, String> {
        if !valid_path_identifier(work_unit_id) || attempt == 0 || attempt > MAX_MAP_ATTEMPTS {
            return Err("identifiant ou numéro de tentative Map invalide".to_owned());
        }
        Ok(self
            .pipeline_directory
            .join("map")
            .join(work_unit_id)
            .join(format!("attempt-{attempt:06}")))
    }

    fn persist_manifest(&self) -> Result<(), String> {
        validate_manifest(&self.manifest, &self.plan)?;
        let bytes = serialize_bounded(&self.manifest, MAX_PIPELINE_MANIFEST_BYTES, "manifeste")?;
        self.vault
            .write_atomic(self.pipeline_directory.join("manifest.json"), &bytes)
            .map_err(|error| format!("mise à jour atomique du manifeste : {error}"))?;
        Ok(())
    }

    fn verify_succeeded_checkpoints(&self) -> Result<(), String> {
        for checkpoint in &self.manifest.units {
            match checkpoint.status {
                DigestMapUnitStatus::Succeeded => {
                    let attempt_directory =
                        self.attempt_directory(&checkpoint.work_unit_id, checkpoint.attempt)?;
                    for (file_name, expected_hash, limit, label) in [
                        (
                            "request.json",
                            checkpoint.request_sha256.as_deref(),
                            MAX_MAP_REQUEST_BYTES,
                            "requête Map",
                        ),
                        (
                            "response.json",
                            checkpoint.response_sha256.as_deref(),
                            MAX_MAP_RESPONSE_BYTES,
                            "réponse Map",
                        ),
                        (
                            "result.json",
                            checkpoint.result_sha256.as_deref(),
                            MAX_MAP_RESULT_BYTES,
                            "résultat Map",
                        ),
                    ] {
                        let expected_hash = expected_hash.ok_or_else(|| {
                            format!(
                                "empreinte absente pour {label} de `{}`",
                                checkpoint.work_unit_id
                            )
                        })?;
                        let bytes = read_bounded_file(
                            &self.vault,
                            &attempt_directory.join(file_name),
                            limit,
                            label,
                        )?;
                        if sha256_hex(&bytes) != expected_hash {
                            return Err(format!(
                                "intégrité de {label} compromise pour `{}`",
                                checkpoint.work_unit_id
                            ));
                        }
                    }
                    self.load_map_result(&checkpoint.work_unit_id)?;
                }
                DigestMapUnitStatus::Failed => {
                    let expected_hash = checkpoint.failure_sha256.as_deref().ok_or_else(|| {
                        format!("empreinte de l'échec absente pour `{}`", checkpoint.work_unit_id)
                    })?;
                    let failure_path = self
                        .attempt_directory(&checkpoint.work_unit_id, checkpoint.attempt)?
                        .join("failure.json");
                    let bytes = read_bounded_file(
                        &self.vault,
                        &failure_path,
                        MAX_MAP_FAILURE_BYTES,
                        "rapport d'échec Map",
                    )?;
                    if sha256_hex(&bytes) != expected_hash {
                        return Err(format!(
                            "intégrité du rapport d'échec compromise pour `{}`",
                            checkpoint.work_unit_id
                        ));
                    }
                }
                DigestMapUnitStatus::Pending | DigestMapUnitStatus::Running => {}
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct MapFailureArtifact {
    schema_version: u32,
    artifact_kind: String,
    work_unit_id: String,
    attempt: u32,
    message: String,
    recorded_at: String,
}

fn validate_execution(
    unit: &DigestWorkUnit,
    checkpoint: &DigestPipelineUnitCheckpoint,
    execution: &DigestMapExecution,
) -> Result<(), String> {
    execution.request.validate().map_err(|error| format!("requête Map invalide : {error}"))?;
    execution
        .response
        .validate_for(
            &execution.artifact.processing_metadata.provider_id,
            &execution.artifact.processing_metadata.model,
        )
        .map_err(|error| format!("réponse Map invalide : {error}"))?;
    validate_artifact_for_unit(&execution.artifact, unit)?;
    let metadata = &execution.artifact.processing_metadata;
    let metadata_mismatches = [
        ("attempt", metadata.attempt == checkpoint.attempt),
        ("prompt_version/request", execution.request.prompt_version == metadata.prompt_version),
        (
            "prompt_version/supported",
            supports_digest_fragment_prompt_version(&execution.request.prompt_version),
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
            "checkpoint Map `{}` tentative {} : métadonnées incompatibles [{}]; modèle demandé={}, modèle réel={}, profil réellement utilisé={}",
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
        &unit.input_chunk_ids(),
    )
    .map_err(|error| format!("fragment de la réponse Map invalide : {error}"))?;
    if response_fragment != execution.artifact.fragment {
        return Err("le fragment persisté diffère de la sortie JSON du fournisseur".to_owned());
    }
    Ok(())
}

fn validate_artifact_for_unit(
    artifact: &DigestFragmentArtifact,
    unit: &DigestWorkUnit,
) -> Result<(), String> {
    artifact.validate().map_err(|error| format!("artefact de fragment invalide : {error}"))?;
    artifact
        .fragment
        .validate(&unit.fragment_id(), &unit.work_unit_id, &unit.input_chunk_ids())
        .map_err(|error| format!("fragment non rattaché à l'unité planifiée : {error}"))
}

fn validate_plan(plan: &DigestGenerationPlan) -> Result<(), String> {
    if plan.schema_version != 1
        || plan.artifact_kind != "digest_generation_plan"
        || plan.planner_version.trim().is_empty()
        || !valid_path_identifier(&plan.plan_id)
        || plan.packet_id.trim().is_empty()
        || plan.packet_id.chars().count() > 256
        || !is_sha256(&plan.packet_sha256)
        || plan.work_units.len() > 100_000
    {
        return Err("plan de génération incomplet ou incompatible".to_owned());
    }
    if plan.configuration.target_content_tokens == 0
        || plan.configuration.overlap_tokens >= plan.configuration.target_content_tokens
        || !super::planner::valid_token_estimator_id(&plan.configuration.token_estimator)
    {
        return Err("configuration du plan de génération invalide".to_owned());
    }
    let mut identifiers = std::collections::HashSet::with_capacity(plan.work_units.len());
    let mut planned_tokens = 0_u64;
    let mut planned_overlap_tokens = 0_u64;
    let mut source_tokens = 0_u64;
    for (index, unit) in plan.work_units.iter().enumerate() {
        let expected_sequence =
            u32::try_from(index + 1).map_err(|_| "séquence d'unité hors limites".to_owned())?;
        if !valid_path_identifier(&unit.work_unit_id)
            || !identifiers.insert(unit.work_unit_id.as_str())
            || unit.sequence != expected_sequence
            || unit.estimated_content_tokens == 0
            || unit.estimated_new_content_tokens == 0
            || unit.inputs.is_empty()
        {
            return Err("unité de travail du plan invalide ou dupliquée".to_owned());
        }
        let mut input_tokens = 0_u64;
        let mut overlap_tokens = 0_u64;
        let mut new_tokens = 0_u64;
        for input in &unit.inputs {
            if input.chunk_id.trim().is_empty()
                || input.chunk_id.chars().count() > 256
                || input.start_byte >= input.end_byte
                || input.estimated_tokens == 0
                || input.boundary_before.trim().is_empty()
            {
                return Err(format!("plage d'entrée invalide dans `{}`", unit.work_unit_id));
            }
            input_tokens = input_tokens
                .checked_add(input.estimated_tokens)
                .ok_or_else(|| "somme de tokens d'une unité débordée".to_owned())?;
            if input.overlap {
                overlap_tokens = overlap_tokens
                    .checked_add(input.estimated_tokens)
                    .ok_or_else(|| "somme des chevauchements débordée".to_owned())?;
            } else {
                new_tokens = new_tokens
                    .checked_add(input.estimated_tokens)
                    .ok_or_else(|| "somme du nouveau contenu débordée".to_owned())?;
            }
        }
        if input_tokens != unit.estimated_content_tokens
            || overlap_tokens != unit.estimated_overlap_tokens
            || new_tokens != unit.estimated_new_content_tokens
            || unit.estimated_new_content_tokens.checked_add(unit.estimated_overlap_tokens)
                != Some(unit.estimated_content_tokens)
        {
            return Err(format!("budget de tokens incohérent dans `{}`", unit.work_unit_id));
        }
        planned_tokens = planned_tokens
            .checked_add(input_tokens)
            .ok_or_else(|| "total planifié de tokens débordé".to_owned())?;
        planned_overlap_tokens = planned_overlap_tokens
            .checked_add(overlap_tokens)
            .ok_or_else(|| "total des chevauchements débordé".to_owned())?;
        source_tokens = source_tokens
            .checked_add(new_tokens)
            .ok_or_else(|| "total du contenu source débordé".to_owned())?;
    }
    if planned_tokens != plan.estimated_planned_tokens
        || planned_overlap_tokens != plan.estimated_overlap_tokens
        || source_tokens != plan.estimated_source_tokens
    {
        return Err("totaux de tokens incohérents dans le plan de génération".to_owned());
    }
    Ok(())
}

fn validate_manifest(
    manifest: &DigestPipelineManifest,
    plan: &DigestGenerationPlan,
) -> Result<(), String> {
    if manifest.schema_version != DIGEST_PIPELINE_MANIFEST_SCHEMA_VERSION
        || manifest.artifact_kind != "digest_pipeline_manifest"
        || manifest.pipeline_id != format!("pipeline-{}", &plan.packet_sha256[..16])
        || !valid_path_identifier(&manifest.pipeline_id)
        || manifest.plan_id != plan.plan_id
        || manifest.packet_id != plan.packet_id
        || manifest.packet_sha256 != plan.packet_sha256
        || !is_sha256(&manifest.plan_sha256)
    {
        return Err("manifeste incompatible avec le plan de génération".to_owned());
    }
    validate_timestamp(&manifest.created_at)?;
    validate_timestamp(&manifest.updated_at)?;
    if manifest.units.len() != plan.work_units.len() {
        return Err("le manifeste ne couvre pas exactement les unités du plan".to_owned());
    }
    for (checkpoint, unit) in manifest.units.iter().zip(&plan.work_units) {
        if checkpoint.work_unit_id != unit.work_unit_id
            || checkpoint.sequence != unit.sequence
            || checkpoint.attempt > MAX_MAP_ATTEMPTS
        {
            return Err("ordre ou identité d'unité incohérent dans le manifeste".to_owned());
        }
        match checkpoint.status {
            DigestMapUnitStatus::Pending => {
                if checkpoint.attempt != 0
                    || checkpoint.started_at.is_some()
                    || checkpoint.finished_at.is_some()
                    || checkpoint.last_error.is_some()
                    || checkpoint.request_sha256.is_some()
                    || checkpoint.response_sha256.is_some()
                    || checkpoint.result_sha256.is_some()
                    || checkpoint.failure_sha256.is_some()
                {
                    return Err(format!(
                        "checkpoint pending incohérent pour `{}`",
                        unit.work_unit_id
                    ));
                }
            }
            DigestMapUnitStatus::Running => {
                if checkpoint.attempt == 0
                    || checkpoint.started_at.is_none()
                    || checkpoint.finished_at.is_some()
                    || checkpoint.last_error.is_some()
                    || checkpoint.request_sha256.is_some()
                    || checkpoint.response_sha256.is_some()
                    || checkpoint.result_sha256.is_some()
                    || checkpoint.failure_sha256.is_some()
                {
                    return Err(format!(
                        "checkpoint running incohérent pour `{}`",
                        unit.work_unit_id
                    ));
                }
                validate_timestamp(checkpoint.started_at.as_deref().unwrap_or_default())?;
            }
            DigestMapUnitStatus::Failed => {
                if checkpoint.attempt == 0
                    || checkpoint.started_at.is_none()
                    || checkpoint.finished_at.is_none()
                    || checkpoint.last_error.as_ref().is_none_or(|message| {
                        message.trim().is_empty()
                            || message.chars().count() > MAX_CHECKPOINT_MESSAGE_CHARS
                            || message.chars().any(char::is_control)
                    })
                    || checkpoint.failure_sha256.as_deref().is_none_or(|hash| !is_sha256(hash))
                    || checkpoint.request_sha256.is_some()
                    || checkpoint.response_sha256.is_some()
                    || checkpoint.result_sha256.is_some()
                {
                    return Err(format!(
                        "checkpoint failed incohérent pour `{}`",
                        unit.work_unit_id
                    ));
                }
                validate_timestamp(checkpoint.started_at.as_deref().unwrap_or_default())?;
                validate_timestamp(checkpoint.finished_at.as_deref().unwrap_or_default())?;
            }
            DigestMapUnitStatus::Succeeded => {
                if checkpoint.attempt == 0
                    || checkpoint.started_at.is_none()
                    || checkpoint.finished_at.is_none()
                    || checkpoint.last_error.is_some()
                    || checkpoint.request_sha256.as_deref().is_none_or(|hash| !is_sha256(hash))
                    || checkpoint.response_sha256.as_deref().is_none_or(|hash| !is_sha256(hash))
                    || checkpoint.result_sha256.as_deref().is_none_or(|hash| !is_sha256(hash))
                    || checkpoint.failure_sha256.is_some()
                {
                    return Err(format!(
                        "checkpoint succeeded incohérent pour `{}`",
                        unit.work_unit_id
                    ));
                }
                validate_timestamp(checkpoint.started_at.as_deref().unwrap_or_default())?;
                validate_timestamp(checkpoint.finished_at.as_deref().unwrap_or_default())?;
            }
        }
    }
    let mut expected = manifest.clone();
    refresh_pipeline_status(&mut expected);
    if expected.status != manifest.status {
        return Err("état agrégé du manifeste incohérent avec ses checkpoints".to_owned());
    }
    Ok(())
}

fn refresh_pipeline_status(manifest: &mut DigestPipelineManifest) {
    manifest.status = if manifest
        .units
        .iter()
        .all(|checkpoint| checkpoint.status == DigestMapUnitStatus::Succeeded)
    {
        DigestPipelineStatus::Completed
    } else if manifest
        .units
        .iter()
        .any(|checkpoint| checkpoint.status == DigestMapUnitStatus::Running)
    {
        DigestPipelineStatus::Running
    } else if manifest
        .units
        .iter()
        .any(|checkpoint| checkpoint.status == DigestMapUnitStatus::Failed)
    {
        DigestPipelineStatus::Failed
    } else if manifest
        .units
        .iter()
        .any(|checkpoint| checkpoint.status == DigestMapUnitStatus::Succeeded)
    {
        DigestPipelineStatus::Running
    } else {
        DigestPipelineStatus::Pending
    };
}

fn validate_run_directory(vault: &Vault, relative: &Path) -> Result<PathBuf, String> {
    let components: Vec<_> = relative.components().collect();
    if components.len() != 5
        || components[0] != Component::Normal(OsStr::new(".nemo"))
        || components[1] != Component::Normal(OsStr::new("digests"))
        || components[2] != Component::Normal(OsStr::new("runs"))
    {
        return Err(
            "le pipeline doit être placé sous `.nemo/digests/runs/<session>/run-<id>`".to_owned()
        );
    }
    let session_id = components[3].as_os_str().to_string_lossy();
    let run_name = components[4].as_os_str().to_string_lossy();
    if !valid_path_identifier(&session_id)
        || !run_name.starts_with("run-")
        || !valid_path_identifier(run_name.trim_start_matches("run-"))
    {
        return Err("identifiant de séance ou de run invalide".to_owned());
    }
    let absolute = vault
        .resolve_relative(relative)
        .map_err(|error| format!("chemin de run non sûr : {error}"))?;
    let metadata = fs::symlink_metadata(&absolute)
        .map_err(|error| format!("lecture du dossier de run : {error}"))?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Err("le dossier de run n'est pas un répertoire sûr".to_owned());
    }
    Ok(relative.to_path_buf())
}

fn valid_path_identifier(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

fn validate_timestamp(value: &str) -> Result<(), String> {
    if value.trim().is_empty() || value.chars().count() > 128 || value.chars().any(char::is_control)
    {
        return Err("horodatage de checkpoint vide ou invalide".to_owned());
    }
    Ok(())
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
    let parent =
        relative.parent().ok_or_else(|| "chemin d'artefact sans dossier parent".to_owned())?;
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
#[allow(clippy::expect_used)]
fn build_digest_generation_plan_for_tests(
    packet: &crate::service::DigestPreparedPacket,
) -> DigestGenerationPlan {
    super::build_digest_generation_plan(
        packet,
        &"a".repeat(64),
        super::DigestPlanConfiguration {
            target_content_tokens: 40,
            overlap_tokens: 0,
            token_estimator: super::DIGEST_TOKEN_ESTIMATOR.to_owned(),
        },
    )
    .expect("plan de test")
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used)]

    use std::{fs, path::Path};

    use nemo_llm::{
        DigestFragment, DigestFragmentArtifact, DigestFragmentEvidence, DigestFragmentItem,
        DigestFragmentProcessingMetadata, DigestItemKind, DigestPurpose, ProviderKind,
        ProviderProfile, StructuredResponse,
    };
    use nemo_vault::Vault;
    use tempfile::tempdir;

    use crate::service::{DigestContextChunk, DigestPreparedPacket};

    use super::{
        DigestMapUnitStatus, DigestPipelineStatus, DigestPipelineStore,
        build_digest_generation_plan_for_tests,
    };

    fn vault() -> (tempfile::TempDir, Vault) {
        let directory = tempdir().expect("dossier temporaire");
        let vault = Vault::initialize(directory.path(), "UTC").expect("vault temporaire");
        (directory, vault)
    }

    fn packet() -> DigestPreparedPacket {
        DigestPreparedPacket {
            schema_version: 2,
            packet_id: "packet-persistence".to_owned(),
            session_id: "session-persistence".to_owned(),
            session_title: "Séance de persistance".to_owned(),
            created_at: "2026-11-20T00:00:00Z".to_owned(),
            chunks: vec![DigestContextChunk {
                chunk_id: "chunk-1".to_owned(),
                source_id: "source-1".to_owned(),
                source_kind: "course_material".to_owned(),
                source_title: "Document source".to_owned(),
                source_media_kind: "text".to_owned(),
                source_format: "text_file".to_owned(),
                source_revision_id: None,
                page_number: Some(1),
                start_ms: None,
                end_ms: None,
                content: "Une définition importante.".to_owned(),
            }],
            lexicon_terms: Vec::new(),
            omitted_materials: Vec::new(),
            status: "prepared_for_ai_generation".to_owned(),
        }
    }

    fn plan() -> super::DigestGenerationPlan {
        build_digest_generation_plan_for_tests(&packet())
    }

    fn profile() -> ProviderProfile {
        let mut profile = ProviderProfile::new(
            "test-map".to_owned(),
            ProviderKind::OpenAiCompatible,
            "model-test".to_owned(),
        );
        profile.max_context_tokens = Some(32_768);
        profile.max_supported_output_tokens = Some(4_096);
        profile
    }

    fn run_directory(vault: &Vault) -> std::path::PathBuf {
        let relative = Path::new(".nemo/digests/runs/session-persistence/run-test-001");
        vault.ensure_directory(relative).expect("dossier de run");
        relative.to_path_buf()
    }

    fn execution(unit: &super::DigestWorkUnit, attempt: u32) -> super::DigestMapExecution {
        let fragment = DigestFragment {
            schema_version: nemo_llm::DIGEST_FRAGMENT_SCHEMA_VERSION,
            fragment_id: unit.fragment_id(),
            work_unit_id: unit.work_unit_id.clone(),
            input_chunk_ids: unit.input_chunk_ids(),
            items: Vec::new(),
        };
        let output_text = serde_json::to_string(&fragment).expect("JSON fragment");
        let request = super::super::build_digest_map_request(&packet(), unit, &profile())
            .expect("requête Map de test");
        let response = StructuredResponse {
            provider_id: "openai-compatible".to_owned(),
            provider_profile_id: None,
            model: "model-test".to_owned(),
            output_text: output_text.clone(),
            raw_response: Some("{\"mock\":true}".to_owned()),
            usage: None,
            finish_reason: None,
        };
        let artifact = DigestFragmentArtifact {
            schema_version: 1,
            artifact_kind: "digest_fragment".to_owned(),
            fragment,
            processing_metadata: DigestFragmentProcessingMetadata {
                provider_id: "openai-compatible".to_owned(),
                model: "model-test".to_owned(),
                prompt_version: nemo_llm::DIGEST_FRAGMENT_PROMPT_VERSION.to_owned(),
                attempt,
                recorded_at: "2026-11-20T08:00:00+01:00".to_owned(),
                usage: None,
            },
        };
        super::DigestMapExecution { request, response, normalized_output: output_text, artifact }
    }

    #[test]
    fn creates_an_immutable_plan_and_pending_manifest() {
        let (_directory, vault) = vault();
        let run = run_directory(&vault);
        let store = DigestPipelineStore::create(&vault, &run, plan(), "2026-11-20T08:00:00+01:00")
            .expect("création pipeline");
        assert_eq!(store.manifest().status, DigestPipelineStatus::Pending);
        assert_eq!(store.resumable_work_unit_ids().len(), 1);
        assert!(
            vault
                .resolve_relative(store.pipeline_directory().join("plan.json"))
                .expect("plan")
                .is_file()
        );
        assert!(DigestPipelineStore::open(&vault, &run).is_ok());
    }

    #[test]
    fn open_or_create_reuses_an_identical_pipeline_and_rejects_a_changed_plan() {
        let (_directory, vault) = vault();
        let run = run_directory(&vault);
        let initial_plan = plan();
        let created = DigestPipelineStore::create(
            &vault,
            &run,
            initial_plan.clone(),
            "2026-11-20T08:00:00+01:00",
        )
        .expect("création pipeline");
        drop(created);
        let reopened = DigestPipelineStore::open_or_create(
            &vault,
            &run,
            initial_plan.clone(),
            "2026-11-20T08:01:00+01:00",
        )
        .expect("réouverture pipeline identique");
        assert_eq!(reopened.plan(), &initial_plan);

        let mut changed_plan = initial_plan;
        changed_plan.configuration.target_content_tokens += 1;
        assert!(
            DigestPipelineStore::open_or_create(
                &vault,
                &run,
                changed_plan,
                "2026-11-20T08:02:00+01:00",
            )
            .is_err()
        );
    }

    #[test]
    fn refuses_to_overwrite_an_existing_pipeline() {
        let (_directory, vault) = vault();
        let run = run_directory(&vault);
        DigestPipelineStore::create(&vault, &run, plan(), "2026-11-20T08:00:00+01:00")
            .expect("première création pipeline");
        assert!(
            DigestPipelineStore::create(&vault, &run, plan(), "2026-11-20T08:01:00+01:00",)
                .is_err()
        );
    }

    #[test]
    fn pipeline_manifest_schema_is_valid_json() {
        let schema: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../schemas/digest-pipeline-manifest.schema.json"
        ))
        .expect("schéma JSON");
        assert_eq!(schema["type"], "object");
        assert_eq!(schema["properties"]["schema_version"]["const"], 1);
    }

    #[test]
    fn interrupted_running_unit_is_resumable_with_a_new_attempt_number() {
        let (_directory, vault) = vault();
        let run = run_directory(&vault);
        let mut store =
            DigestPipelineStore::create(&vault, &run, plan(), "2026-11-20T08:00:00+01:00")
                .expect("création pipeline");
        let id = store.plan().work_units[0].work_unit_id.clone();
        assert_eq!(store.begin_map_attempt(&id, "2026-11-20T08:01:00+01:00"), Ok(1));
        drop(store);

        let mut resumed = DigestPipelineStore::open(&vault, &run).expect("réouverture pipeline");
        assert_eq!(resumed.resumable_work_unit_ids(), vec![id.clone()]);
        assert_eq!(resumed.begin_map_attempt(&id, "2026-11-20T08:02:00+01:00"), Ok(2));
        assert_eq!(resumed.manifest().units[0].status, DigestMapUnitStatus::Running);
    }

    #[test]
    fn map_success_rejects_a_stale_prompt_version() {
        let (_directory, vault) = vault();
        let run = run_directory(&vault);
        let mut store =
            DigestPipelineStore::create(&vault, &run, plan(), "2026-11-20T08:00:00+01:00")
                .expect("création pipeline");
        let unit = store.plan().work_units[0].clone();
        store
            .begin_map_attempt(&unit.work_unit_id, "2026-11-20T08:01:00+01:00")
            .expect("début tentative");
        let mut stale_execution = execution(&unit, 1);
        stale_execution.request.prompt_version = "digest-map-fragment-v0".to_owned();
        stale_execution.artifact.processing_metadata.prompt_version =
            "digest-map-fragment-v0".to_owned();
        let error = store
            .record_map_success(&unit.work_unit_id, &stale_execution, "2026-11-20T08:02:00+01:00")
            .expect_err("une tentative produite avec un ancien prompt ne doit pas être adoptée");
        assert!(error.contains("métadonnées"));
    }

    #[test]
    fn map_success_accepts_a_valid_fallback_model_different_from_requested_model() {
        let (_directory, vault) = vault();
        let run = run_directory(&vault);
        let mut store =
            DigestPipelineStore::create(&vault, &run, plan(), "2026-11-20T08:00:00+01:00")
                .expect("création pipeline");
        let unit = store.plan().work_units[0].clone();
        store
            .begin_map_attempt(&unit.work_unit_id, "2026-11-20T08:01:00+01:00")
            .expect("début tentative");
        let mut fallback_execution = execution(&unit, 1);
        fallback_execution.request.model = "primary-model".to_owned();
        fallback_execution.response.provider_id = "fallback-provider".to_owned();
        fallback_execution.response.provider_profile_id = Some("fallback-profile".to_owned());
        fallback_execution.response.model = "fallback-model".to_owned();
        fallback_execution.artifact.processing_metadata.provider_id =
            "fallback-provider".to_owned();
        fallback_execution.artifact.processing_metadata.model = "fallback-model".to_owned();
        store
            .record_map_success(
                &unit.work_unit_id,
                &fallback_execution,
                "2026-11-20T08:02:00+01:00",
            )
            .expect("réponse valide d'un profil fallback acceptée");
        drop(store);
        let reopened = DigestPipelineStore::open(&vault, &run).expect("réouverture pipeline");
        assert!(reopened.load_map_execution_metadata(&unit.work_unit_id, &packet()).is_ok());
    }

    #[test]
    fn successful_map_result_is_hashed_reloaded_and_never_scheduled_again() {
        let (_directory, vault) = vault();
        let run = run_directory(&vault);
        let mut store =
            DigestPipelineStore::create(&vault, &run, plan(), "2026-11-20T08:00:00+01:00")
                .expect("création pipeline");
        let unit = store.plan().work_units[0].clone();
        store
            .begin_map_attempt(&unit.work_unit_id, "2026-11-20T08:01:00+01:00")
            .expect("début tentative");
        store
            .record_map_success(
                &unit.work_unit_id,
                &execution(&unit, 1),
                "2026-11-20T08:02:00+01:00",
            )
            .expect("sauvegarde résultat");
        assert!(store.resumable_work_unit_ids().is_empty());
        assert_eq!(store.manifest().status, DigestPipelineStatus::Completed);
        drop(store);

        let reopened = DigestPipelineStore::open(&vault, &run).expect("réouverture pipeline");
        let artifact = reopened.load_map_result(&unit.work_unit_id).expect("résultat Map");
        assert_eq!(artifact.fragment.fragment_id, unit.fragment_id());
        assert!(reopened.load_map_execution_metadata(&unit.work_unit_id, &packet()).is_ok());
        assert!(reopened.resumable_work_unit_ids().is_empty());
    }

    #[test]
    fn legacy_map_artifact_attempt_mismatch_is_reused_after_integrity_checks() {
        let (_directory, vault) = vault();
        let run = run_directory(&vault);
        let mut store =
            DigestPipelineStore::create(&vault, &run, plan(), "2026-11-20T08:00:00+01:00")
                .expect("création pipeline");
        let unit = store.plan().work_units[0].clone();
        store
            .begin_map_attempt(&unit.work_unit_id, "2026-11-20T08:01:00+01:00")
            .expect("début tentative");
        assert!(
            store
                .record_map_success(
                    &unit.work_unit_id,
                    &execution(&unit, 2),
                    "2026-11-20T08:01:30+01:00",
                )
                .is_err(),
            "une nouvelle écriture doit garder une tentative strictement liée au checkpoint"
        );
        store
            .record_map_success(
                &unit.work_unit_id,
                &execution(&unit, 1),
                "2026-11-20T08:02:00+01:00",
            )
            .expect("sauvegarde résultat");

        let result_relative = store
            .attempt_directory(&unit.work_unit_id, 1)
            .expect("dossier de tentative")
            .join("result.json");
        let result_absolute = vault.resolve_relative(&result_relative).expect("chemin du résultat");
        let mut artifact: DigestFragmentArtifact =
            serde_json::from_slice(&fs::read(&result_absolute).expect("résultat Map"))
                .expect("artefact Map");
        // Certains anciens manifests ont gardé le compteur de checkpoint courant,
        // tandis que les métadonnées informatives de l'artefact ont un autre essai.
        artifact.processing_metadata.attempt = 2;
        let result_bytes = serde_json::to_vec_pretty(&artifact).expect("sérialisation résultat");
        fs::write(&result_absolute, &result_bytes).expect("mise à jour résultat de test");
        let checkpoint = store
            .manifest
            .units
            .iter_mut()
            .find(|checkpoint| checkpoint.work_unit_id == unit.work_unit_id)
            .expect("checkpoint Map");
        checkpoint.result_sha256 = Some(super::sha256_hex(&result_bytes));
        store.persist_manifest().expect("mise à jour manifeste de test");

        drop(store);
        let reopened =
            DigestPipelineStore::open(&vault, &run).expect("réouverture du checkpoint historique");
        let loaded =
            reopened.load_map_result(&unit.work_unit_id).expect("artefact historique réutilisable");
        assert_eq!(loaded.processing_metadata.attempt, 2);
        assert!(reopened.load_map_execution_metadata(&unit.work_unit_id, &packet()).is_ok());
    }

    #[test]
    fn map_persistence_validates_normalized_fragment_and_preserves_raw_provider_response() {
        let (_directory, vault) = vault();
        let run = run_directory(&vault);
        let mut store =
            DigestPipelineStore::create(&vault, &run, plan(), "2026-11-20T08:00:00+01:00")
                .expect("création pipeline");
        let unit = store.plan().work_units[0].clone();
        store
            .begin_map_attempt(&unit.work_unit_id, "2026-11-20T08:01:00+01:00")
            .expect("début tentative");

        let mut execution = execution(&unit, 1);
        let mut source_packet = packet();
        source_packet.chunks[0].source_format = "pdf".to_owned();
        execution.request =
            super::super::build_digest_map_request(&source_packet, &unit, &profile())
                .expect("requête Map PDF");
        let mut raw_fragment = execution.artifact.fragment.clone();
        raw_fragment.items.push(DigestFragmentItem {
            id: "raw-provider-item".to_owned(),
            kind: DigestItemKind::Definition,
            subtype: None,
            content: "Élément présent uniquement dans la réponse brute".to_owned(),
            topic_ids: Vec::new(),
            evidence: vec![DigestFragmentEvidence {
                chunk_id: unit.inputs[0].chunk_id.clone(),
                quote_or_excerpt: Some("Paraphrase non exacte".to_owned()),
            }],
            latex: None,
            explanation: None,
            purposes: vec![DigestPurpose::Understand],
            importance: Some(nemo_llm::DigestImportance::Important),
            presentation: Some(nemo_llm::DigestItemPresentation {
                compact: Some("Élément brut".to_owned()),
                detailed: None,
            }),
            origin: Some(nemo_llm::DigestItemOrigin {
                origin_type: nemo_llm::DigestOriginType::SourceExtracted,
                derived_from_item_ids: Vec::new(),
                instruction_ref: None,
            }),
        });
        execution.response.output_text =
            serde_json::to_string(&raw_fragment).expect("réponse fournisseur brute");
        let raw_output = execution.response.output_text.clone();
        let mut normalized_fragment = raw_fragment.clone();
        normalized_fragment.items[0].evidence[0].quote_or_excerpt = None;
        execution.artifact.fragment = normalized_fragment.clone();
        execution.normalized_output =
            serde_json::to_string(&normalized_fragment).expect("fragment normalisé");

        store
            .record_map_success(&unit.work_unit_id, &execution, "2026-11-20T08:02:00+01:00")
            .expect("le fragment normalisé doit être validé");

        let response_path = vault
            .resolve_relative(
                store
                    .attempt_directory(&unit.work_unit_id, 1)
                    .expect("dossier de tentative")
                    .join("response.json"),
            )
            .expect("chemin de réponse");
        let persisted_response: StructuredResponse =
            serde_json::from_slice(&fs::read(response_path).expect("réponse persistée"))
                .expect("JSON réponse persistée");
        assert_eq!(persisted_response.output_text, raw_output);
        assert_eq!(
            store.load_map_result(&unit.work_unit_id).expect("résultat Map").fragment,
            execution.artifact.fragment,
        );
        // La réponse brute contient une citation paraphrasée, mais l'artefact
        // normalisé reste relisible après fermeture/réouverture du checkpoint.
        drop(store);
        let reopened = DigestPipelineStore::open(&vault, &run).expect("réouverture");
        assert!(reopened.load_map_execution_metadata(&unit.work_unit_id, &source_packet).is_ok());
    }

    #[test]
    fn invalidated_succeeded_map_checkpoint_is_preserved_and_can_be_retried() {
        let (_directory, vault) = vault();
        let run = run_directory(&vault);
        let mut store =
            DigestPipelineStore::create(&vault, &run, plan(), "2026-11-20T08:00:00+01:00")
                .expect("création pipeline");
        let unit = store.plan().work_units[0].clone();
        let first_attempt = store
            .begin_map_attempt(&unit.work_unit_id, "2026-11-20T08:01:00+01:00")
            .expect("première tentative");
        let first_execution = execution(&unit, first_attempt);
        store
            .record_map_success(&unit.work_unit_id, &first_execution, "2026-11-20T08:02:00+01:00")
            .expect("checkpoint réussi");

        let old_result = store
            .pipeline_directory()
            .join("map")
            .join(&unit.work_unit_id)
            .join("attempt-000001")
            .join("result.json");
        let old_result_absolute = vault.resolve_relative(&old_result).expect("ancien résultat");
        let old_result_bytes = fs::read(&old_result_absolute).expect("lecture ancien résultat");

        store
            .invalidate_succeeded_map_checkpoint(
                &unit.work_unit_id,
                "preuve historique non vérifiable : citation non exacte",
                "2026-11-20T08:03:00+01:00",
            )
            .expect("invalidation ciblée");
        assert!(!store.map_unit_succeeded(&unit.work_unit_id).expect("statut Map"));
        assert_eq!(store.map_attempt(&unit.work_unit_id).expect("numéro tentative"), 1);
        assert_eq!(
            fs::read(&old_result_absolute).expect("ancien résultat conservé"),
            old_result_bytes
        );

        let second_attempt = store
            .begin_map_attempt(&unit.work_unit_id, "2026-11-20T08:04:00+01:00")
            .expect("nouvelle tentative");
        assert_eq!(second_attempt, 2);
        drop(store);
        let reopened =
            DigestPipelineStore::open(&vault, &run).expect("réouverture après invalidation");
        assert_eq!(reopened.map_attempt(&unit.work_unit_id).expect("tentative reprise"), 2);
    }

    #[test]
    fn failed_map_attempt_is_preserved_and_can_be_retried() {
        let (_directory, vault) = vault();
        let run = run_directory(&vault);
        let mut store =
            DigestPipelineStore::create(&vault, &run, plan(), "2026-11-20T08:00:00+01:00")
                .expect("création pipeline");
        let id = store.plan().work_units[0].work_unit_id.clone();
        store.begin_map_attempt(&id, "2026-11-20T08:01:00+01:00").expect("début tentative");
        store
            .record_map_failure(&id, "HTTP 503 temporaire", "2026-11-20T08:02:00+01:00")
            .expect("enregistrement échec");
        assert_eq!(store.manifest().status, DigestPipelineStatus::Failed);
        assert_eq!(store.resumable_work_unit_ids(), vec![id.clone()]);
        drop(store);

        let mut reopened = DigestPipelineStore::open(&vault, &run).expect("réouverture pipeline");
        assert_eq!(reopened.begin_map_attempt(&id, "2026-11-20T08:03:00+01:00"), Ok(2));
    }

    #[test]
    fn refuses_a_result_for_an_unstarted_or_foreign_work_unit() {
        let (_directory, vault) = vault();
        let run = run_directory(&vault);
        let mut store =
            DigestPipelineStore::create(&vault, &run, plan(), "2026-11-20T08:00:00+01:00")
                .expect("création pipeline");
        let unit = store.plan().work_units[0].clone();
        assert!(
            store
                .record_map_success(
                    &unit.work_unit_id,
                    &execution(&unit, 1),
                    "2026-11-20T08:02:00+01:00",
                )
                .is_err()
        );
        store
            .begin_map_attempt(&unit.work_unit_id, "2026-11-20T08:01:00+01:00")
            .expect("début tentative");
        let mut foreign = execution(&unit, 1);
        foreign.artifact.fragment.work_unit_id = "map-foreign".to_owned();
        assert!(
            store
                .record_map_success(&unit.work_unit_id, &foreign, "2026-11-20T08:02:00+01:00",)
                .is_err()
        );
    }

    #[test]
    fn reopening_detects_a_tampered_completed_result() {
        let (_directory, vault) = vault();
        let run = run_directory(&vault);
        let mut store =
            DigestPipelineStore::create(&vault, &run, plan(), "2026-11-20T08:00:00+01:00")
                .expect("création pipeline");
        let unit = store.plan().work_units[0].clone();
        store
            .begin_map_attempt(&unit.work_unit_id, "2026-11-20T08:01:00+01:00")
            .expect("début tentative");
        store
            .record_map_success(
                &unit.work_unit_id,
                &execution(&unit, 1),
                "2026-11-20T08:02:00+01:00",
            )
            .expect("sauvegarde résultat");
        let result = store
            .attempt_directory(&unit.work_unit_id, 1)
            .expect("dossier tentative")
            .join("result.json");
        let absolute = vault.resolve_relative(&result).expect("chemin résultat");
        fs::write(&absolute, b"{}").expect("altération test");
        assert!(DigestPipelineStore::open(&vault, &run).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn refuses_a_symlinked_run_directory() {
        use std::os::unix::fs::symlink;

        let (directory, vault) = vault();
        let target = directory.path().join("outside");
        fs::create_dir(&target).expect("dossier extérieur");
        let links = directory.path().join(".nemo/digests/runs/session-persistence");
        fs::create_dir_all(links.parent().expect("parent runs")).expect("parent liens");
        symlink(&target, &links).expect("symlink dossier séance");
        assert!(
            DigestPipelineStore::create(
                &vault,
                ".nemo/digests/runs/session-persistence/run-test-001",
                plan(),
                "2026-11-20T08:00:00+01:00",
            )
            .is_err()
        );
    }
}
