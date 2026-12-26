//! Collecte des extraits bruts d'une séance (PDF, texte, transcriptions approuvées) pour le paquet Digest.

use super::*;
use nemo_fs::ReadablePath;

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

/// La commande qui prépare les extraits accepte-t-elle `--exclude` ? Le conseil d'un
/// PDF illisible ne nomme que ce que la commande en cours offre.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ExclusionOffer {
    /// `nemo digest prepare` et `nemo compact run`.
    Offered,
    /// Un usage annexe (suggestion de topics) : pas d'option `--exclude`.
    NotOffered,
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
        exclusion: ExclusionOffer,
    ) -> Result<CollectedDigestSources, AppError> {
        let _privacy = crate::privacy_lock::shared_or_refuse(&self.vault)?;
        let _activity = nemo_shutdown::activity("préparation du digest");
        let session = self.resolve_session(session_reference)?;
        // Préparer un paquet écrit dans le vault : interdit sur une séance archivée,
        // comme `digest plan`, même quand un paquet identique existe déjà.
        if session.status == SessionStatus::Archived {
            return Err(super::resource_helpers::archived_session_refusal(
                &session,
                "impossible d'y préparer un digest",
            ));
        }
        // Idem sur un cours archivé.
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
            let source_path = if material.original_removed {
                None
            } else {
                Some(self.original_for(&material, OriginalUse::DigestPreparation)?)
            };
            match material.media_kind {
                MediaKind::Pdf => {
                    let extracted = match self.load_reusable_pdf_extraction(
                        &material,
                        ocr,
                        ocr_languages,
                    )? {
                        Some(extraction) => extraction,
                        None if material.original_removed => {
                            return Err(AppError::Refused(format!(
                                "l'original de « {} » a été retiré et aucune extraction réutilisable n'est enregistrée ; réimporte le PDF de même SHA-256 avant de préparer le digest",
                                material.original_name
                            )));
                        }
                        None => {
                            self.extract_pdf(&material.id.short_ref(), ocr, ocr_languages)
                                .map_err(|error| {
                                    unreadable_pdf_error(&material, &session, exclusion, error)
                                })?
                                .extraction
                        }
                    };
                    if let Some(source_path) = &source_path {
                        verify_material_fingerprint(
                            &material,
                            source_path,
                            OriginalUse::DigestPreparation,
                        )?;
                    }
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
                            reason: {
                                let base = match selected_pages {
                                    Some(ranges) => format!(
                                        "aucun texte exploitable dans les pages retenues ({ranges})"
                                    ),
                                    None => {
                                        "aucun texte exploitable n'a été extrait du PDF".to_owned()
                                    }
                                };
                                if ocr {
                                    base
                                } else {
                                    format!(
                                        "{base} ; s'il s'agit d'un scan, relance avec l'option --ocr"
                                    )
                                }
                            },
                            explicitly_excluded: false,
                        });
                    }
                }
                MediaKind::Text => {
                    let text = if material.original_removed {
                        let indexed = self.search_repository
                            .material_content(&material.id.to_string())?
                            .ok_or_else(|| AppError::Refused(format!(
                                "l'original de « {} » a été retiré et son texte extrait n'est pas disponible dans l'index",
                                material.original_name
                            )))?;
                        indexed
                            .strip_prefix(&format!("{}\n", material.original_name))
                            .unwrap_or("")
                            .to_owned()
                    } else {
                        let source_path = source_path.as_ref().ok_or_else(|| {
                            AppError::Refused(format!(
                                "le chemin de l'original de « {} » n'est pas disponible",
                                material.original_name
                            ))
                        })?;
                        let metadata = inspect_original(
                            &material,
                            source_path,
                            OriginalUse::DigestPreparation,
                        )?;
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
                        verify_material_fingerprint(
                            &material,
                            source_path,
                            OriginalUse::DigestPreparation,
                        )?;
                        let bytes =
                            read_regular_file_limited(source_path, MAX_DIGEST_TEXT_SOURCE_BYTES)?;
                        verify_material_fingerprint(
                            &material,
                            source_path,
                            OriginalUse::DigestPreparation,
                        )?;
                        String::from_utf8(bytes).map_err(|error| {
                            CoreError::Persistence(format!(
                                "la ressource texte {} n'est pas en UTF-8 : {error}",
                                source_path.readable()
                            ))
                        })?
                    };
                    if u64::try_from(text.len()).unwrap_or(u64::MAX) > MAX_DIGEST_TEXT_SOURCE_BYTES
                    {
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
                    let approved = self.load_approved_transcription(&material)?;
                    if let Some(source_path) = &source_path {
                        verify_material_fingerprint(
                            &material,
                            source_path,
                            OriginalUse::DigestPreparation,
                        )?;
                    }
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
                        let normalized = nemo_domain::lexicon_key(&term);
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

/// Un PDF protégé, vide ou abîmé fait échouer toute la préparation : l'erreur nomme le
/// document fautif et les deux façons de continuer sans lui. Les autres échecs
/// (annulation, arrêt, outil absent ou bloqué) gardent leur message, qui porte son
/// propre conseil.
fn unreadable_pdf_error(
    material: &Material,
    session: &Session,
    exclusion: ExclusionOffer,
    error: AppError,
) -> AppError {
    let material_ref = material.id.short_ref();
    let session_ref = session.id.short_ref();
    let wrapped =
        wrap_unreadable_pdf(&material.original_name, &material_ref, &session_ref, exclusion, error);
    if matches!(wrapped, AppError::Core(_)) {
        tracing::warn!(material = %material.id, "lecture du PDF impossible");
    }
    wrapped
}

fn wrap_unreadable_pdf(
    name: &str,
    material_ref: &str,
    session_ref: &str,
    exclusion: ExclusionOffer,
    error: AppError,
) -> AppError {
    let cause = match &error {
        AppError::Document(document_error) => document_error.unusable_pdf_cause(),
        _ => None,
    };
    let Some(cause) = cause else { return error };
    let unlink = format!("`nemo doc unlink {material_ref} --session {session_ref}`");
    let way_out = match exclusion {
        ExclusionOffer::Offered => format!(
            "relance la commande avec `--exclude {material_ref}` pour le laisser de côté, \
             ou retire-le de la séance avec {unlink}"
        ),
        ExclusionOffer::NotOffered => format!("retire-le de la séance avec {unlink}"),
    };
    CoreError::Conflict(format!("le PDF `{name}` ne peut pas être lu : {cause} ; {way_out}")).into()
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

    #[test]
    fn only_a_pdf_defect_is_wrapped_other_tool_failures_keep_their_message() {
        let stuck = nemo_docs::DocumentError::ToolFailed {
            tool: "pdftoppm",
            message: "le processus garde sa sortie ouverte".to_owned(),
        };
        let kept = wrap_unreadable_pdf(
            "c.pdf",
            "ab12",
            "cd34",
            ExclusionOffer::Offered,
            AppError::Document(stuck),
        );
        assert!(kept.to_string().contains("garde sa sortie ouverte"), "{kept}");
        assert!(!kept.to_string().contains("ne peut pas être lu"), "{kept}");

        let damaged = || {
            AppError::Document(nemo_docs::DocumentError::ToolFailed {
                tool: "pdftotext",
                message: "Syntax Error: boom".to_owned(),
            })
        };
        let wrapped =
            wrap_unreadable_pdf("c.pdf", "ab12", "cd34", ExclusionOffer::Offered, damaged());
        let text = wrapped.to_string();
        assert!(text.contains("`c.pdf` ne peut pas être lu"), "{text}");
        assert!(text.contains("--exclude ab12"), "{text}");
        assert!(text.contains("nemo doc unlink ab12 --session cd34"), "{text}");

        // Sans option `--exclude` pour la commande, seul le retrait de la séance est proposé.
        let without =
            wrap_unreadable_pdf("c.pdf", "ab12", "cd34", ExclusionOffer::NotOffered, damaged())
                .to_string();
        assert!(!without.contains("--exclude"), "{without}");
        assert!(without.contains("nemo doc unlink ab12 --session cd34"), "{without}");
    }
}
