//! Préparation et inspection du contexte destiné au Digest.

use super::*;

impl NemoApp {
    /// Prépare un paquet déterministe de documents, textes et transcriptions approuvées.
    /// Aucun fournisseur LLM n'est appelé et aucun digest de substitution n'est produit.
    /// Cas d'usage typé de préparation déterministe du paquet Digest.
    #[tracing::instrument(skip_all, fields(operation = "digest.prepare", run_id = tracing::field::Empty))]
    pub fn prepare_digest_context_use_case(
        &self,
        input: &crate::PrepareDigestContextInput,
        progress: &mut ProgressCallback<'_>,
    ) -> Result<ApplicationResult<DigestPreparedPacket>, AppError> {
        progress(ExecutionProgress::activity("Sélection des ressources de la séance"));
        let packet = self.prepare_digest_context(
            &input.session_reference,
            input.ocr,
            &input.ocr_languages,
            &input.excluded_material_references,
        )?;
        progress(ExecutionProgress::activity(format!(
            "Contexte préparé : {} extrait(s), {} terme(s) de lexique",
            packet.chunks.len(),
            packet.lexicon_terms.len(),
        )));
        Ok(ApplicationResult::ok(packet))
    }

    pub fn prepare_digest_context(
        &self,
        session_reference: &str,
        ocr: bool,
        ocr_languages: &str,
        excluded_material_references: &[String],
    ) -> Result<DigestPreparedPacket, AppError> {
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

        let packet_id = Uuid::now_v7().to_string();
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
                    let extracted = nemo_docs::PdfExtractor::extract(
                        &source_path,
                        nemo_docs::ExtractionOptions { ocr, ocr_languages },
                    )?;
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

        let packet = DigestPreparedPacket {
            schema_version: 2,
            packet_id: packet_id.clone(),
            session_id: session.id.to_string(),
            session_title: session.title,
            created_at: Utc::now().to_rfc3339(),
            chunks,
            lexicon_terms,
            omitted_materials,
            status: "prepared_for_ai_generation".to_owned(),
        };
        let relative = format!(".nemo/digests/prepared/{}/{}.json", session.id, packet_id);
        let bytes = serde_json::to_vec_pretty(&packet).map_err(|error| {
            CoreError::Persistence(format!("sérialisation du paquet digest : {error}"))
        })?;
        // Le paquet est provider-agnostique. Le plan et les budgets sont
        // calculés uniquement au démarrage du digest, après résolution du profil.
        self.vault.write_atomic(&relative, &bytes)?;
        Ok(packet)
    }
}
