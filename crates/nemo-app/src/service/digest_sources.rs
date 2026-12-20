//! Collecte des extraits bruts d'une séance (PDF, texte, transcriptions approuvées) pour le paquet Digest.

use super::*;

/// Sources d'une séance avant compaction.
pub(super) struct CollectedDigestSources {
    pub(super) session: Session,
    pub(super) sources: Vec<DigestPacketSourceFingerprint>,
    pub(super) chunks: Vec<DigestContextChunk>,
    pub(super) lexicon_terms: Vec<String>,
    pub(super) omitted_materials: Vec<DigestOmittedMaterial>,
}

#[derive(Serialize)]
pub(super) struct DigestPacketSourceFingerprint {
    material_id: String,
    sha256: String,
    size_bytes: u64,
    /// Portion retenue pour la séance ; absente pour le document entier, ce qui
    /// laisse inchangée l'empreinte des paquets antérieurs aux plages de pages.
    #[serde(skip_serializing_if = "Option::is_none")]
    page_ranges: Option<String>,
}

impl NemoApp {
    /// Extraits bruts de la séance (avant compaction), avec ce qui entre dans
    /// l'empreinte du paquet.
    pub(super) fn collect_digest_sources(
        &self,
        session_reference: &str,
        ocr: bool,
        ocr_languages: &str,
        excluded_material_references: &[String],
    ) -> Result<CollectedDigestSources, AppError> {
        let _activity = nemo_shutdown::activity("préparation du digest");
        let session = self.resolve_session(session_reference)?;
        // Préparer un paquet écrit dans le vault : interdit sur un cours archivé.
        self.ensure_operations_allowed(session.course_id)?;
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

        let page_ranges = self
            .repository
            .list_session_material_page_ranges(session.id)?
            .into_iter()
            .collect::<std::collections::HashMap<_, _>>();
        let sources = materials
            .iter()
            .map(|material| DigestPacketSourceFingerprint {
                material_id: material.id.to_string(),
                sha256: material.sha256.clone(),
                size_bytes: material.size_bytes,
                page_ranges: page_ranges.get(&material.id).map(ToString::to_string),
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
                    let selected_pages = page_ranges.get(&material.id);
                    if let Some(ranges) = selected_pages {
                        let page_count = extracted.document_page_count();
                        if ranges.last_page() > page_count {
                            return Err(CoreError::Conflict(format!(
                                "la séance `{}` retient les pages {ranges} de `{}`, qui n'en compte que {page_count} ; corrige la portion avec `nemo doc link {material_ref} --session {session_ref} --pages …`",
                                session.title,
                                material.original_name,
                                material_ref = material.id.short_ref(),
                                session_ref = session.id.short_ref(),
                            ))
                            .into());
                        }
                    }
                    // Une extraction partielle (faite pour d'autres séances, ou avant un
                    // changement de portion) ne doit pas amputer celle-ci en silence.
                    if !extraction_covers(extracted.selected_pages.as_deref(), selected_pages) {
                        return Err(CoreError::Conflict(format!(
                            "l'extraction de `{}` ne couvre pas les pages retenues par la séance `{}` ({}) ; relance `nemo extract {material_ref}` puis le digest",
                            material.original_name,
                            session.title,
                            selected_pages.map_or_else(|| "document entier".to_owned(), ToString::to_string),
                            material_ref = material.id.short_ref(),
                        ))
                        .into());
                    }
                    let chunk_count_before = chunks.len();
                    for page in extracted.pages {
                        if selected_pages.is_some_and(|ranges| !ranges.contains(page.page_number)) {
                            continue;
                        }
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
                                compaction: None,
                            });
                        }
                    }
                    if chunks.len() == chunk_count_before {
                        omitted_materials.push(DigestOmittedMaterial {
                            source_id: source_id.clone(),
                            title: source_title.clone(),
                            media_kind: material.media_kind.as_str().to_owned(),
                            reason: match selected_pages {
                                Some(ranges) => format!(
                                    "aucun texte exploitable dans les pages retenues ({ranges})"
                                ),
                                None => "aucun texte exploitable n'a été extrait du PDF".to_owned(),
                            },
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
                            compaction: None,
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
                                segment_index.saturating_add(1)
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
                            compaction: None,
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

        Ok(CollectedDigestSources { session, sources, chunks, lexicon_terms, omitted_materials })
    }
}

/// Indique si une extraction (pages extraites, `None` = document entier) couvre
/// les pages qu'une séance retient (`None` = document entier).
fn extraction_covers(extracted: Option<&[[u32; 2]]>, wanted: Option<&PageRanges>) -> bool {
    let Some(extracted) = extracted else { return true };
    let Some(wanted) = wanted else { return false };
    PageRanges::from_spans(extracted).is_some_and(|covered| covered.covers(wanted))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_partial_extraction_must_cover_the_session_pages() -> Result<(), nemo_domain::DomainError> {
        let wanted: PageRanges = "2,4".parse()?;
        assert!(extraction_covers(None, Some(&wanted)), "extraction entière");
        assert!(extraction_covers(Some(&[[1, 2], [4, 4]]), Some(&wanted)));
        assert!(!extraction_covers(Some(&[[2, 2]]), Some(&wanted)), "page 4 manquante");
        assert!(!extraction_covers(Some(&[[1, 4]]), None), "la séance veut tout le document");
        Ok(())
    }
}
