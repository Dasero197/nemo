//! Génération initiale du Digest et orchestration du pipeline.

use super::*;

impl NemoApp {
    /// Génère un digest depuis un paquet préparé, valide ses preuves et conserve
    /// chaque tentative dans le système de jobs/runs ainsi que dans le vault.
    /// Une sortie valide reste `needs_review` : seule la revue humaine peut l'adopter.
    pub fn run_digest(
        &self,
        session_reference: &str,
        packet_reference: Option<&str>,
        route: nemo_ai::AiRoute<'_>,
    ) -> Result<DigestRunOutcome, AppError> {
        let mut no_progress = |_event: ExecutionProgress| {};
        self.run_digest_with_progress(session_reference, packet_reference, route, &mut no_progress)
    }

    pub(super) fn resolve_digest_user_instructions(
        vault: &Vault,
        supplied: Option<&str>,
        resume_context: Option<&DigestResumeContext>,
    ) -> Result<Option<String>, AppError> {
        let instructions = if let Some(resume) = resume_context {
            let expected_hash = resume
                .expected_options
                .get("user_instructions_sha256")
                .and_then(serde_json::Value::as_str);
            match expected_hash {
                Some(expected_hash) => {
                    let expected_bytes = resume
                        .expected_options
                        .get("user_instructions_bytes")
                        .and_then(serde_json::Value::as_u64)
                        .ok_or_else(|| {
                            CoreError::Conflict(
                                "la taille de la consigne est absente des options du run source"
                                    .to_owned(),
                            )
                        })?;
                    let path = resume.source_run_directory.join("user-instructions.txt");
                    let absolute = vault.resolve_relative(&path)?;
                    let bytes = read_regular_file_limited(
                        &absolute,
                        crate::MAX_DIGEST_USER_INSTRUCTIONS_BYTES as u64,
                    )?;
                    let actual_hash = hex::encode(Sha256::digest(&bytes));
                    if actual_hash != expected_hash
                        || u64::try_from(bytes.len()).unwrap_or(u64::MAX) != expected_bytes
                    {
                        return Err(CoreError::Conflict(
                            "la consigne sauvegardée du run source ne correspond plus à son empreinte"
                                .to_owned(),
                        )
                        .into());
                    }
                    Some(String::from_utf8(bytes).map_err(|error| {
                        CoreError::Persistence(format!(
                            "la consigne sauvegardée n'est plus du texte UTF-8 : {error}"
                        ))
                    })?)
                }
                None => {
                    if resume.expected_options.get("user_instructions_sha256").is_some()
                        || resume.expected_options.get("user_instructions_bytes").is_some()
                    {
                        return Err(CoreError::Conflict(
                            "les métadonnées de consigne du run source sont invalides".to_owned(),
                        )
                        .into());
                    }
                    None
                }
            }
        } else {
            supplied.map(str::to_owned)
        };
        validate_digest_user_instructions(instructions.as_deref())?;
        Ok(instructions)
    }

    /// Génère un digest en publiant les étapes longues à l'appelant.
    pub fn run_digest_with_progress(
        &self,
        session_reference: &str,
        packet_reference: Option<&str>,
        route: nemo_ai::AiRoute<'_>,
        progress: &mut ProgressCallback<'_>,
    ) -> Result<DigestRunOutcome, AppError> {
        self.run_digest_with_detail_level_and_progress(
            &crate::RunDigestInput {
                session_reference: session_reference.to_owned(),
                packet_reference: packet_reference.map(str::to_owned),
                detail_level: DigestDetailLevel::Detailed,
                user_instructions: None,
                mode: crate::DigestRunMode::Auto,
                enrich: false,
                workload: None,
            },
            route,
            progress,
        )
    }

    /// Génère directement un nouveau run, sans préflight des runs existants :
    /// `Recompute`/`Abandon` imposent un recalcul complet, `Auto` laisse le
    /// moteur réutiliser ou reprendre une opération aux mêmes entrées. Les
    /// modes `Reuse` et `Resume` relèvent de [`NemoApp::run_digest_use_case`].
    pub fn run_digest_with_detail_level_and_progress(
        &self,
        input: &crate::RunDigestInput,
        route: nemo_ai::AiRoute<'_>,
        progress: &mut ProgressCallback<'_>,
    ) -> Result<DigestRunOutcome, AppError> {
        let policy = match input.mode {
            crate::DigestRunMode::Auto => nemo_ai::AiRunPolicy::ReuseOrResume,
            crate::DigestRunMode::Recompute | crate::DigestRunMode::Abandon => {
                nemo_ai::AiRunPolicy::Recompute
            }
            crate::DigestRunMode::Reuse | crate::DigestRunMode::Resume { .. } => {
                return Err(CoreError::Conflict(
                    "réutilisation et reprise passent par le préflight de `digest run`".to_owned(),
                )
                .into());
            }
        };
        self.generate_digest(input, route, policy, progress)
    }

    /// Nouveau run métier exécuté par le moteur selon `policy`.
    pub(super) fn generate_digest(
        &self,
        input: &crate::RunDigestInput,
        route: nemo_ai::AiRoute<'_>,
        policy: nemo_ai::AiRunPolicy,
        progress: &mut ProgressCallback<'_>,
    ) -> Result<DigestRunOutcome, AppError> {
        self.run_digest_internal(
            super::digest_run::DigestRunRequest {
                session_reference: &input.session_reference,
                packet_reference: input.packet_reference.as_deref(),
                route,
                detail_level: input.detail_level,
                user_instructions: input.user_instructions.as_deref(),
                resume: None,
                policy,
                enrich: input.enrich,
                workload: input.workload.clone(),
            },
            progress,
        )
    }
}
