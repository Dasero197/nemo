//! Préparation et inspection du contexte destiné au Digest.

use super::*;
use serde::Deserialize;
use sha2::{Digest, Sha256};

/// Version de la recette d'empreinte des paquets : la changer invalide la
/// réutilisation des paquets existants sans les supprimer.
const DIGEST_PACKET_FINGERPRINT_VERSION: u32 = 1;
/// Sous-dossier (ignoré par l'inventaire des paquets) des index de préparation.
pub(super) const PREPARED_PACKET_INDEX_DIRECTORY: &str = "index";
/// Paquet actif de la séance : le dernier préparé ou réutilisé.
pub(super) const PREPARED_PACKET_ACTIVE_FILE: &str = "active.json";
const MAX_PREPARED_PACKET_POINTER_BYTES: u64 = 4 * 1024;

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

#[derive(Serialize)]
struct DigestPacketSourceFingerprint {
    material_id: String,
    sha256: String,
    size_bytes: u64,
}

/// Pointeur persistant vers un paquet (index par empreinte ou paquet actif).
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct PreparedPacketPointer {
    pub(super) packet_id: String,
    pub(super) input_fingerprint: String,
}

fn digest_packet_input_fingerprint(
    input: &DigestPacketFingerprintInput<'_>,
) -> Result<String, AppError> {
    let bytes = serde_json::to_vec(input)
        .map_err(|error| CoreError::Persistence(format!("empreinte du paquet digest : {error}")))?;
    Ok(hex::encode(Sha256::digest(&bytes)))
}

fn is_hex_fingerprint(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

const MAX_PDF_EXTRACTION_ARTIFACT_BYTES: u64 = 128 * 1024 * 1024;
const PDF_EXTRACTION_SCHEMA_VERSION: u32 = 2;
const PDF_EXTRACTION_RUN_SCHEMA_VERSION: &str = "pdf-extraction-v2";

#[derive(Debug, Deserialize)]
struct StoredPdfExtractionArtifact {
    schema_version: u32,
    artifact_kind: String,
    material_id: String,
    source: StoredPdfExtractionSource,
    engine: StoredPdfExtractionEngine,
    options: StoredPdfExtractionOptions,
    extraction: nemo_docs::ExtractionOutput,
}

#[derive(Debug, Deserialize)]
struct StoredPdfExtractionSource {
    original_path: String,
    sha256: String,
    size_bytes: u64,
}

#[derive(Debug, Deserialize)]
struct StoredPdfExtractionEngine {
    id: String,
}

#[derive(Debug, Deserialize)]
struct StoredPdfExtractionOptions {
    ocr: bool,
    ocr_languages: String,
    ocr_strategy: String,
    low_text_char_threshold: usize,
}

impl NemoApp {
    /// Réutilise la dernière extraction PDF validée si elle correspond toujours à l'original.
    /// Une extraction OCR déjà persistée reste utilisable même si `digest prepare`
    /// n'active pas lui-même l'OCR : le paquet doit consommer le contenu effectivement extrait.
    fn load_reusable_pdf_extraction(
        &self,
        material: &nemo_domain::Material,
        requested_ocr: bool,
        requested_languages: &str,
    ) -> Result<Option<nemo_docs::ExtractionOutput>, AppError> {
        let jobs = self.repository.list_processing_jobs_for_target(
            nemo_domain::ProcessingTarget::Material(material.id),
            ProcessingJobType::Extraction,
            100,
        )?;
        let material_directory = Path::new(&material.stored_path)
            .parent()
            .ok_or_else(|| CoreError::Conflict("chemin de stockage PDF invalide".to_owned()))?;
        let expected_extractions_directory = material_directory.join("derived").join("extractions");

        for job in jobs {
            if job.state != JobState::Succeeded {
                continue;
            }
            let runs = self.repository.list_processing_runs(job.id)?;
            for run in runs.into_iter().rev() {
                if run.state != nemo_domain::ProcessingRunState::Succeeded
                    || run.validation_state != RunValidationState::Valid
                    || run.engine != nemo_docs::EXTRACTION_ENGINE_ID
                    || run.schema_version.as_deref() != Some(PDF_EXTRACTION_RUN_SCHEMA_VERSION)
                {
                    continue;
                }
                let Some(output_path) = run.output_path.as_deref() else {
                    continue;
                };
                let relative_output = Path::new(output_path);
                let Some(run_directory) = relative_output.parent() else {
                    continue;
                };
                let is_expected_run_directory = run_directory.parent()
                    == Some(expected_extractions_directory.as_path())
                    && run_directory
                        .file_name()
                        .is_some_and(|name| name.to_string_lossy().starts_with("run-"))
                    && relative_output.file_name().is_some_and(|name| name == "extraction.json");
                if !is_expected_run_directory {
                    continue;
                }

                let absolute_output = match self.vault.resolve_relative(output_path) {
                    Ok(path) => path,
                    Err(error) => {
                        tracing::warn!(
                            processing_run_id = %run.id,
                            error = %error,
                            "artefact d'extraction PDF persistant inaccessible ; nouvelle extraction nécessaire"
                        );
                        continue;
                    }
                };
                let bytes = match read_regular_file_limited(
                    &absolute_output,
                    MAX_PDF_EXTRACTION_ARTIFACT_BYTES,
                ) {
                    Ok(bytes) => bytes,
                    Err(error) => {
                        tracing::warn!(
                            processing_run_id = %run.id,
                            error = %error,
                            "artefact d'extraction PDF persistant illisible ; nouvelle extraction nécessaire"
                        );
                        continue;
                    }
                };
                let artifact = match serde_json::from_slice::<StoredPdfExtractionArtifact>(&bytes) {
                    Ok(artifact) => artifact,
                    Err(error) => {
                        tracing::warn!(
                            processing_run_id = %run.id,
                            error = %error,
                            "artefact d'extraction PDF persistant invalide ; nouvelle extraction nécessaire"
                        );
                        continue;
                    }
                };

                let artifact_matches_material = artifact.schema_version
                    == PDF_EXTRACTION_SCHEMA_VERSION
                    && artifact.artifact_kind == "pdf_extraction"
                    && artifact.material_id == material.id.to_string()
                    && artifact.source.original_path == material.stored_path
                    && artifact.source.sha256 == material.sha256
                    && artifact.source.size_bytes == material.size_bytes
                    && artifact.engine.id == nemo_docs::EXTRACTION_ENGINE_ID
                    && artifact.extraction.source_path == material.stored_path
                    && artifact.extraction.pages.iter().any(|page| !page.text.trim().is_empty())
                    && artifact.options.ocr_strategy == nemo_docs::OCR_STRATEGY
                    && artifact.options.low_text_char_threshold
                        == nemo_docs::MIN_NATIVE_TEXT_CHARS_FOR_PAGE_OCR
                    && run.options.get("source_sha256").and_then(serde_json::Value::as_str)
                        == Some(material.sha256.as_str())
                    && run.options.get("source_size_bytes").and_then(serde_json::Value::as_u64)
                        == Some(material.size_bytes)
                    && run.options.get("ocr").and_then(serde_json::Value::as_bool)
                        == Some(artifact.options.ocr)
                    && run.options.get("ocr_languages").and_then(serde_json::Value::as_str)
                        == Some(artifact.options.ocr_languages.as_str())
                    && run.options.get("ocr_strategy").and_then(serde_json::Value::as_str)
                        == Some(artifact.options.ocr_strategy.as_str())
                    && run
                        .options
                        .get("low_text_char_threshold")
                        .and_then(serde_json::Value::as_u64)
                        == u64::try_from(artifact.options.low_text_char_threshold).ok();
                let artifact_satisfies_ocr = !requested_ocr
                    || (artifact.options.ocr
                        && artifact.options.ocr_languages == requested_languages);
                if !artifact_matches_material || !artifact_satisfies_ocr {
                    continue;
                }

                tracing::info!(
                    material_id = %material.id,
                    processing_job_id = %job.id,
                    processing_run_id = %run.id,
                    ocr_pages = artifact.extraction.ocr_pages,
                    native_pages = artifact.extraction.native_pages,
                    "réutilisation de l'extraction PDF persistée pour la préparation du digest"
                );
                return Ok(Some(artifact.extraction));
            }
        }
        Ok(None)
    }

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
        let preparation = self.prepare_digest_context_tracked(
            &input.session_reference,
            input.ocr,
            &input.ocr_languages,
            &input.excluded_material_references,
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
        let _activity = nemo_shutdown::activity("préparation du digest");
        let session = self.resolve_session(session_reference)?;
        let materials = self.repository.list_session_materials(session.id)?;
        let session_material_ids =
            materials.iter().map(|material| material.id.to_string()).collect::<HashSet<_>>();
        let mut excluded_ids = HashSet::new();
        for reference in excluded_material_references {
            let material = self.resolve_material(reference)?;
            let material_id = material.id.to_string();
            if !session_material_ids.contains(&material_id) {
                return Err(CoreError::Conflict(format!(
                    "la ressource `{reference}` n'est pas liée à la séance `{}`",
                    session.title
                ))
                .into());
            }
            excluded_ids.insert(material_id);
        }

        let sources = materials
            .iter()
            .map(|material| DigestPacketSourceFingerprint {
                material_id: material.id.to_string(),
                sha256: material.sha256.clone(),
                size_bytes: material.size_bytes,
            })
            .collect::<Vec<_>>();
        let mut chunks = Vec::new();
        let mut lexicon_terms = Vec::new();
        let mut seen_lexicon_terms = HashSet::new();
        let mut omitted_materials = Vec::new();

        for material in materials {
            let source_id = material.id.to_string();
            if excluded_ids.contains(&source_id) {
                omitted_materials.push(DigestOmittedMaterial {
                    source_id,
                    title: material.original_name,
                    media_kind: material.media_kind.as_str().to_owned(),
                    reason: "exclusion explicite demandée lors de la préparation".to_owned(),
                    explicitly_excluded: true,
                });
                continue;
            }

            let source_kind = material.source_kind.as_str().to_owned();
            let source_title = material.original_name.clone();
            let source_path = self.vault.resolve_relative(&material.stored_path)?;
            match material.media_kind {
                MediaKind::Pdf => {
                    verify_material_fingerprint(&material, &source_path)?;
                    let extracted =
                        match self.load_reusable_pdf_extraction(&material, ocr, ocr_languages)? {
                            Some(extraction) => extraction,
                            None => {
                                self.extract_pdf(&material.id.short_ref(), ocr, ocr_languages)?
                                    .extraction
                            }
                        };
                    verify_material_fingerprint(&material, &source_path)?;
                    let chunk_count_before = chunks.len();
                    for page in extracted.pages {
                        if page.text.trim().is_empty() {
                            continue;
                        }
                        let content = page.text;
                        if !content.trim().is_empty() {
                            chunks.push(DigestContextChunk {
                                chunk_id: format!("{}:p{}", material.id, page.page_number),
                                source_id: source_id.clone(),
                                source_kind: source_kind.clone(),
                                source_title: source_title.clone(),
                                source_media_kind: material.media_kind.as_str().to_owned(),
                                source_format: "pdf_page".to_owned(),
                                source_revision_id: None,
                                page_number: Some(page.page_number),
                                start_ms: None,
                                end_ms: None,
                                content,
                            });
                        }
                    }
                    if chunks.len() == chunk_count_before {
                        omitted_materials.push(DigestOmittedMaterial {
                            source_id: source_id.clone(),
                            title: source_title.clone(),
                            media_kind: material.media_kind.as_str().to_owned(),
                            reason: "aucun texte exploitable n'a été extrait du PDF".to_owned(),
                            explicitly_excluded: false,
                        });
                    }
                }
                MediaKind::Text => {
                    let metadata = fs::symlink_metadata(&source_path).map_err(|error| {
                        CoreError::Persistence(format!(
                            "inspection du texte {} : {error}",
                            source_path.display()
                        ))
                    })?;
                    if !metadata.is_file() || metadata.file_type().is_symlink() {
                        return Err(CoreError::Conflict(format!(
                            "la ressource texte n'est pas un fichier régulier : {}",
                            source_path.display()
                        ))
                        .into());
                    }
                    if metadata.len() > MAX_DIGEST_TEXT_SOURCE_BYTES {
                        omitted_materials.push(DigestOmittedMaterial {
                            source_id,
                            title: source_title,
                            media_kind: material.media_kind.as_str().to_owned(),
                            reason: format!(
                                "le texte dépasse la limite de {} octets",
                                MAX_DIGEST_TEXT_SOURCE_BYTES
                            ),
                            explicitly_excluded: false,
                        });
                        continue;
                    }
                    verify_material_fingerprint(&material, &source_path)?;
                    let bytes =
                        read_regular_file_limited(&source_path, MAX_DIGEST_TEXT_SOURCE_BYTES)?;
                    verify_material_fingerprint(&material, &source_path)?;
                    let text = String::from_utf8(bytes).map_err(|error| {
                        CoreError::Persistence(format!(
                            "la ressource texte {} n'est pas en UTF-8 : {error}",
                            source_path.display()
                        ))
                    })?;
                    if !parts_is_empty_text(&text) {
                        chunks.push(DigestContextChunk {
                            chunk_id: format!("{}:text", material.id),
                            source_id: source_id.clone(),
                            source_kind: source_kind.clone(),
                            source_title: source_title.clone(),
                            source_media_kind: material.media_kind.as_str().to_owned(),
                            source_format: "text_file".to_owned(),
                            source_revision_id: None,
                            page_number: None,
                            start_ms: None,
                            end_ms: None,
                            content: text.trim().to_owned(),
                        });
                    }
                    if parts_is_empty_text(&text) {
                        omitted_materials.push(DigestOmittedMaterial {
                            source_id,
                            title: source_title,
                            media_kind: material.media_kind.as_str().to_owned(),
                            reason: "le fichier texte est vide".to_owned(),
                            explicitly_excluded: false,
                        });
                    }
                }
                MediaKind::Audio => {
                    verify_material_fingerprint(&material, &source_path)?;
                    let approved = self.load_approved_transcription(&material)?;
                    verify_material_fingerprint(&material, &source_path)?;
                    let Some(approved) = approved else {
                        omitted_materials.push(DigestOmittedMaterial {
                            source_id,
                            title: source_title,
                            media_kind: material.media_kind.as_str().to_owned(),
                            reason: "aucune transcription corrigée et approuvée n'est disponible"
                                .to_owned(),
                            explicitly_excluded: false,
                        });
                        continue;
                    };
                    for term in approved.lexicon_terms {
                        let normalized = term.to_lowercase();
                        if seen_lexicon_terms.insert(normalized)
                            && lexicon_terms.len() < MAX_DIGEST_LEXICON_TERMS
                        {
                            lexicon_terms.push(term);
                        }
                    }
                    let transcript_revision_id = approved.revision.revision_id.clone();
                    let transcript_segments = approved
                        .revision
                        .segments
                        .iter()
                        .filter(|segment| !segment.text.trim().is_empty())
                        .collect::<Vec<_>>();
                    if transcript_segments.is_empty() {
                        omitted_materials.push(DigestOmittedMaterial {
                            source_id: source_id.clone(),
                            title: source_title.clone(),
                            media_kind: material.media_kind.as_str().to_owned(),
                            reason:
                                "la transcription approuvée ne contient aucun segment exploitable"
                                    .to_owned(),
                            explicitly_excluded: false,
                        });
                    }
                    for (segment_index, segment) in transcript_segments.into_iter().enumerate() {
                        chunks.push(DigestContextChunk {
                            chunk_id: format!(
                                "{}:t{}-{}:s{}",
                                material.id,
                                segment.start_ms,
                                segment.end_ms,
                                segment_index + 1
                            ),
                            source_id: source_id.clone(),
                            source_kind: source_kind.clone(),
                            source_title: source_title.clone(),
                            source_media_kind: material.media_kind.as_str().to_owned(),
                            source_format: "approved_transcript".to_owned(),
                            source_revision_id: Some(transcript_revision_id.clone()),
                            page_number: None,
                            start_ms: Some(segment.start_ms),
                            end_ms: Some(segment.end_ms),
                            content: format!(
                                "[{}-{} ms] {}",
                                segment.start_ms,
                                segment.end_ms,
                                segment.text.trim()
                            ),
                        });
                    }
                }
                MediaKind::Image | MediaKind::Document | MediaKind::Other => {
                    omitted_materials.push(DigestOmittedMaterial {
                        source_id,
                        title: source_title,
                        media_kind: material.media_kind.as_str().to_owned(),
                        reason: "ce format n'est pas encore extractible dans le paquet digest"
                            .to_owned(),
                        explicitly_excluded: false,
                    });
                }
            }
        }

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
        if let Some(existing) =
            self.find_prepared_packet_by_fingerprint(&session_id, &input_fingerprint)?
        {
            self.write_prepared_packet_pointer(
                &session_id,
                PREPARED_PACKET_ACTIVE_FILE,
                &existing.packet_id,
                &input_fingerprint,
            )?;
            tracing::info!(
                packet_id = %existing.packet_id,
                "sources inchangées : paquet digest existant réutilisé"
            );
            return Ok(DigestPreparation { packet: existing, reused_existing: true });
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
        self.write_prepared_packet_pointer(
            &session_id,
            PREPARED_PACKET_ACTIVE_FILE,
            &packet_id,
            &input_fingerprint,
        )?;
        Ok(DigestPreparation { packet, reused_existing: false })
    }

    /// Paquet de la séance portant cette empreinte, s'il existe encore intact.
    /// Un index périmé (paquet absent, modifié ou d'une autre empreinte) est
    /// ignoré : le paquet est alors simplement reconstruit.
    fn find_prepared_packet_by_fingerprint(
        &self,
        session_id: &str,
        input_fingerprint: &str,
    ) -> Result<Option<DigestPreparedPacket>, AppError> {
        let Some(pointer) =
            self.read_prepared_packet_pointer(session_id, &format!("{input_fingerprint}.json"))?
        else {
            return Ok(None);
        };
        if pointer.input_fingerprint != input_fingerprint {
            return Ok(None);
        }
        let relative = PathBuf::from(".nemo/digests/prepared")
            .join(session_id)
            .join(format!("{}.json", pointer.packet_id));
        let absolute = self.vault.resolve_relative(&relative)?;
        if !absolute.is_file() {
            return Ok(None);
        }
        let bytes = read_regular_file_limited(&absolute, MAX_PREPARED_PACKET_BYTES)?;
        let Ok(packet) = serde_json::from_slice::<DigestPreparedPacket>(&bytes) else {
            return Ok(None);
        };
        let intact = packet.packet_id == pointer.packet_id
            && packet.session_id == session_id
            && packet.schema_version == 2
            && packet.status == "prepared_for_ai_generation"
            && packet.input_fingerprint.as_deref() == Some(input_fingerprint);
        Ok(intact.then_some(packet))
    }

    /// Lit un pointeur de l'index des paquets ; absent ou illisible vaut `None`.
    pub(super) fn read_prepared_packet_pointer(
        &self,
        session_id: &str,
        file_name: &str,
    ) -> Result<Option<PreparedPacketPointer>, AppError> {
        let relative = PathBuf::from(".nemo/digests/prepared")
            .join(session_id)
            .join(PREPARED_PACKET_INDEX_DIRECTORY)
            .join(file_name);
        let absolute = self.vault.resolve_relative(&relative)?;
        if !absolute.is_file() {
            return Ok(None);
        }
        let bytes = read_regular_file_limited(&absolute, MAX_PREPARED_PACKET_POINTER_BYTES)?;
        let pointer =
            serde_json::from_slice::<PreparedPacketPointer>(&bytes).ok().filter(|pointer| {
                is_hex_fingerprint(&pointer.input_fingerprint)
                    && Uuid::parse_str(&pointer.packet_id).is_ok()
            });
        Ok(pointer)
    }

    fn write_prepared_packet_pointer(
        &self,
        session_id: &str,
        file_name: &str,
        packet_id: &str,
        input_fingerprint: &str,
    ) -> Result<(), AppError> {
        let relative = PathBuf::from(".nemo/digests/prepared")
            .join(session_id)
            .join(PREPARED_PACKET_INDEX_DIRECTORY)
            .join(file_name);
        let pointer = PreparedPacketPointer {
            packet_id: packet_id.to_owned(),
            input_fingerprint: input_fingerprint.to_owned(),
        };
        let bytes = serde_json::to_vec_pretty(&pointer).map_err(|error| {
            CoreError::Persistence(format!("sérialisation de l'index des paquets : {error}"))
        })?;
        self.vault.write_atomic(&relative, &bytes)?;
        Ok(())
    }
}
