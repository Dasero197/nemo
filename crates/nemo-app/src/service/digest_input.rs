//! Entrées métier d'une génération Digest : empreinte et préparation sans appel IA.

use super::digest_strategy::{DIGEST_SEMANTIC_VERSION, DigestOperationInput};
use super::*;

/// Empreinte métier des entrées : version sémantique Digest, entrée de
/// l'opération (sources, niveau, consigne) et activation de l'enrichissement.
/// Profil et modèle sont comparés à part. Sans enrichissement, l'empreinte
/// reste celle des runs antérieurs à l'option.
pub(super) fn digest_input_fingerprint(
    input: &serde_json::Value,
    enrich: bool,
) -> Result<String, AppError> {
    let bytes = if enrich {
        serde_json::to_vec(&(DIGEST_SEMANTIC_VERSION, input, "enrichment"))
    } else {
        serde_json::to_vec(&(DIGEST_SEMANTIC_VERSION, input))
    }
    .map_err(|error| CoreError::Persistence(format!("empreinte de l'entrée Digest : {error}")))?;
    Ok(hex::encode(Sha256::digest(&bytes)))
}

/// Options métier qui déterminent l'entrée d'une génération Digest.
#[derive(Clone, Copy)]
pub(super) struct DigestInputSpec<'a> {
    pub(super) detail_level: DigestDetailLevel,
    pub(super) user_instructions: Option<&'a str>,
    pub(super) enrich: bool,
}

/// Entrées métier d'une génération Digest, calculées sans appel IA.
pub(super) struct PreparedDigestInput {
    pub(super) session: Session,
    pub(super) packet: DigestPreparedPacket,
    pub(super) packet_path: String,
    pub(super) packet_sha256: String,
    pub(super) evidence_sources: Vec<DigestEvidenceSource>,
    pub(super) user_instructions: Option<String>,
    pub(super) operation_input: DigestOperationInput,
    pub(super) input_value: serde_json::Value,
    pub(super) input_fingerprint: String,
}

impl NemoApp {
    /// Résout séance, cours et paquet, puis calcule l'entrée de l'opération et
    /// son empreinte métier. Le préflight et la génération partagent ce calcul.
    pub(super) fn prepare_digest_input(
        &self,
        session_reference: &str,
        packet_reference: Option<&str>,
        spec: DigestInputSpec<'_>,
        resume: Option<&DigestResumeContext>,
        progress: &mut ProgressCallback<'_>,
    ) -> Result<PreparedDigestInput, AppError> {
        let DigestInputSpec { detail_level, user_instructions, enrich } = spec;
        let session = self.resolve_session(session_reference)?;
        if session.status == SessionStatus::Archived {
            return Err(super::resource_helpers::archived_session_refusal(
                &session,
                "impossible d'y générer un digest",
            ));
        }
        let course = self.repository.get_course(session.course_id)?.ok_or_else(|| {
            CoreError::NotFound { entity: "cours", reference: session.course_id.to_string() }
        })?;
        if course.status == CourseStatus::Archived {
            return Err(super::resource_helpers::archived_course_refusal(
                &course,
                "impossible d'y générer un digest",
            ));
        }

        progress(ExecutionProgress::activity("Chargement du paquet préparé"));
        let (packet, packet_path, packet_sha256) =
            self.load_prepared_digest_packet(&session.id.to_string(), packet_reference)?;
        if packet.chunks.is_empty() {
            return Err(CoreError::Conflict(format!(
                "le paquet ne contient aucun extrait exploitable : {} ; aucun appel IA n'a été effectué",
                packet.empty_packet_advice()
            ))
            .into());
        }
        if let Some(resume) = resume
            && resume.expected_options.get("packet_sha256").and_then(serde_json::Value::as_str)
                != Some(packet_sha256.as_str())
        {
            return Err(CoreError::Conflict(
                "le paquet préparé du run source a changé ; relance `nemo digest run`".to_owned(),
            )
            .into());
        }
        let evidence_sources = digest_evidence_sources(&packet)?;
        let user_instructions =
            Self::resolve_digest_user_instructions(&self.vault, user_instructions, resume)?;
        let operation_input =
            DigestOperationInput::from_packet(&packet, detail_level, user_instructions.as_deref());
        let input_value = operation_input.to_value()?;
        let input_fingerprint = digest_input_fingerprint(&input_value, enrich)?;
        Ok(PreparedDigestInput {
            session,
            packet,
            packet_path,
            packet_sha256,
            evidence_sources,
            user_instructions,
            operation_input,
            input_value,
            input_fingerprint,
        })
    }
}
