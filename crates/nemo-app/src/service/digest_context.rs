//! Préparation et inspection du contexte destiné au Digest.

use super::digest_packet_store::PREPARED_PACKET_ACTIVE_FILE;
use super::digest_sources::{
    CollectedDigestSources, DigestPacketSourceFingerprint, ExclusionOffer,
};
use super::*;
use sha2::{Digest, Sha256};

/// Version de la recette d'empreinte des paquets : la changer invalide la
/// réutilisation des paquets existants sans les supprimer.
const DIGEST_PACKET_FINGERPRINT_VERSION: u32 = 2;

#[derive(Serialize)]
struct DigestPacketFingerprintInput<'a> {
    version: u32,
    session_id: &'a str,
    session_title: &'a str,
    sources: &'a [DigestPacketSourceFingerprint],
    ocr: bool,
    ocr_languages: &'a str,
    chunks: &'a [DigestContextChunk],
    lexicon_terms: &'a [String],
    omitted_materials: &'a [DigestOmittedMaterial],
}

fn digest_packet_input_fingerprint(
    input: &DigestPacketFingerprintInput<'_>,
) -> Result<String, AppError> {
    let bytes = serde_json::to_vec(input)
        .map_err(|error| CoreError::Persistence(format!("empreinte du paquet digest : {error}")))?;
    Ok(hex::encode(Sha256::digest(&bytes)))
}
impl NemoApp {
    /// Prépare un paquet déterministe de documents, textes et transcriptions approuvées.
    /// Aucun fournisseur LLM n'est appelé et aucun digest de substitution n'est produit.
    /// Cas d'usage typé de préparation déterministe du paquet Digest.
    #[tracing::instrument(skip_all, fields(operation = "digest.prepare", run_id = tracing::field::Empty))]
    pub fn prepare_digest_context_use_case(
        &self,
        input: &crate::PrepareDigestContextInput,
        progress: &mut ProgressCallback<'_>,
    ) -> Result<ApplicationResult<DigestPreparation>, AppError> {
        progress(ExecutionProgress::activity("Sélection des ressources de la séance"));
        let preparation = self.prepare_digest_context_compacted(
            &input.session_reference,
            input.ocr,
            &input.ocr_languages,
            &input.excluded_material_references,
            input.compaction,
        )?;
        let packet = &preparation.packet;
        progress(ExecutionProgress::activity(if preparation.reused_existing {
            format!(
                "Sources inchangées : paquet {} réutilisé ({} extrait(s))",
                packet.packet_id,
                packet.chunks.len()
            )
        } else {
            format!(
                "Contexte préparé : {} extrait(s), {} terme(s) de lexique",
                packet.chunks.len(),
                packet.lexicon_terms.len(),
            )
        }));
        Ok(ApplicationResult::ok(preparation))
    }

    /// Prépare le paquet de la séance ; renvoie le paquet existant si ses
    /// entrées sont identiques (voir [`Self::prepare_digest_context_tracked`]).
    pub fn prepare_digest_context(
        &self,
        session_reference: &str,
        ocr: bool,
        ocr_languages: &str,
        excluded_material_references: &[String],
    ) -> Result<DigestPreparedPacket, AppError> {
        self.prepare_digest_context_tracked(
            session_reference,
            ocr,
            ocr_languages,
            excluded_material_references,
        )
        .map(|preparation| preparation.packet)
    }

    /// Prépare le paquet de façon idempotente. Une empreinte sémantique couvre
    /// les ressources (identité et empreinte du contenu), les exclusions, les
    /// paramètres d'extraction, les extraits réellement préparés (donc les
    /// révisions de transcription approuvées) et le lexique. Si un paquet de la
    /// séance porte déjà cette empreinte, il est réutilisé tel quel (ses
    /// fichiers ne sont pas réécrits) et redevient le paquet actif.
    pub fn prepare_digest_context_tracked(
        &self,
        session_reference: &str,
        ocr: bool,
        ocr_languages: &str,
        excluded_material_references: &[String],
    ) -> Result<DigestPreparation, AppError> {
        self.prepare_digest_context_compacted(
            session_reference,
            ocr,
            ocr_languages,
            excluded_material_references,
            CompactionSelection::Auto,
        )
    }

    /// Comme [`Self::prepare_digest_context_tracked`], avec la compaction
    /// choisie pour les extraits : la compaction IA retenue par `selection`
    /// quand elle existe pour l'extrait, sinon la normalisation déterministe.
    pub fn prepare_digest_context_compacted(
        &self,
        session_reference: &str,
        ocr: bool,
        ocr_languages: &str,
        excluded_material_references: &[String],
        selection: CompactionSelection,
    ) -> Result<DigestPreparation, AppError> {
        let mut collected = self.collect_digest_sources(
            session_reference,
            ocr,
            ocr_languages,
            excluded_material_references,
            ExclusionOffer::Offered,
        )?;
        let raw_chunks = std::mem::take(&mut collected.chunks);
        let (chunks, unusable_compactions) = compaction::apply_compaction(
            &self.vault,
            raw_chunks,
            selection,
            &self.spoken_hesitations(),
        )?;
        collected.chunks = chunks;
        self.publish_prepared_packet(collected, ocr, ocr_languages, true, unusable_compactions)
    }

    /// Paquet de la séance pour un usage annexe (suggestion de topics) : il est
    /// préparé ou réutilisé comme d'habitude, mais ne devient pas le paquet
    /// actif, pour ne pas remplacer celui que `digest prepare` a choisi
    /// (exclusions, compaction) et que `digest run` utilisera.
    pub(super) fn prepare_digest_context_without_activation(
        &self,
        session_reference: &str,
        ocr: bool,
        ocr_languages: &str,
    ) -> Result<DigestPreparedPacket, AppError> {
        let mut collected = self.collect_digest_sources(
            session_reference,
            ocr,
            ocr_languages,
            &[],
            ExclusionOffer::NotOffered,
        )?;
        let raw_chunks = std::mem::take(&mut collected.chunks);
        collected.chunks = compaction::apply_compaction(
            &self.vault,
            raw_chunks,
            CompactionSelection::Auto,
            &self.spoken_hesitations(),
        )?
        .0;
        self.publish_prepared_packet(collected, ocr, ocr_languages, false, Vec::new())
            .map(|preparation| preparation.packet)
    }

    fn publish_prepared_packet(
        &self,
        collected: CollectedDigestSources,
        ocr: bool,
        ocr_languages: &str,
        activate: bool,
        unusable_compactions: Vec<compaction::UnusableCompaction>,
    ) -> Result<DigestPreparation, AppError> {
        let CollectedDigestSources { session, sources, chunks, lexicon_terms, omitted_materials } =
            collected;
        let session_id = session.id.to_string();
        let input_fingerprint = digest_packet_input_fingerprint(&DigestPacketFingerprintInput {
            version: DIGEST_PACKET_FINGERPRINT_VERSION,
            session_id: &session_id,
            session_title: &session.title,
            sources: &sources,
            ocr,
            ocr_languages: if ocr { ocr_languages } else { "" },
            chunks: &chunks,
            lexicon_terms: &lexicon_terms,
            omitted_materials: &omitted_materials,
        })?;
        let reusable = self
            .find_prepared_packet_by_fingerprint(&session_id, &input_fingerprint)?
            .filter(|existing| {
                // Un paquet modifié à la main ne porte plus les extraits calculés.
                existing.chunks == chunks
                    && existing.lexicon_terms == lexicon_terms
                    && existing.omitted_materials == omitted_materials
            });
        if let Some(existing) = reusable {
            if activate {
                self.write_prepared_packet_pointer(
                    &session_id,
                    PREPARED_PACKET_ACTIVE_FILE,
                    &existing.packet_id,
                    &input_fingerprint,
                )?;
            }
            tracing::info!(
                packet_id = %existing.packet_id,
                "sources inchangées : paquet digest existant réutilisé"
            );
            return Ok(DigestPreparation {
                packet: existing,
                reused_existing: true,
                unusable_compactions,
            });
        }

        let packet_id = Uuid::now_v7().to_string();
        let packet = DigestPreparedPacket {
            schema_version: 2,
            packet_id: packet_id.clone(),
            session_id: session_id.clone(),
            session_title: session.title,
            created_at: Utc::now().to_rfc3339(),
            chunks,
            lexicon_terms,
            omitted_materials,
            status: "prepared_for_ai_generation".to_owned(),
            input_fingerprint: Some(input_fingerprint.clone()),
        };
        let relative = format!(".nemo/digests/prepared/{session_id}/{packet_id}.json");
        let bytes = serde_json::to_vec_pretty(&packet).map_err(|error| {
            CoreError::Persistence(format!("sérialisation du paquet digest : {error}"))
        })?;
        // Paquet et pointeur d'index s'écrivent ensemble.
        let _persisting = nemo_shutdown::protect("enregistrement du paquet digest");
        // Le paquet est provider-agnostique. Le plan et les budgets sont
        // calculés uniquement au démarrage du digest, après résolution du profil.
        self.vault.write_atomic(&relative, &bytes)?;
        self.write_prepared_packet_pointer(
            &session_id,
            &format!("{input_fingerprint}.json"),
            &packet_id,
            &input_fingerprint,
        )?;
        if activate {
            self.write_prepared_packet_pointer(
                &session_id,
                PREPARED_PACKET_ACTIVE_FILE,
                &packet_id,
                &input_fingerprint,
            )?;
        }
        Ok(DigestPreparation { packet, reused_existing: false, unusable_compactions })
    }
}
