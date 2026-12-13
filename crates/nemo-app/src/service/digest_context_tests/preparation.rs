//! Tests de la préparation du paquet Digest (découpage, idempotence, sources approuvées).

use super::*;

#[test]
fn context_chunks_are_bounded_and_preserve_unicode() {
    let source = "é中a";
    let chunks = split_context_text(source, 2);
    assert_eq!(chunks, vec!["é中", "a"]);
    assert!(chunks.iter().all(|chunk| chunk.chars().count() <= 2));
}

#[test]
fn context_chunking_handles_empty_and_zero_limit() {
    assert!(split_context_text("", 3).is_empty());
    assert!(split_context_text("text", 0).is_empty());
}

#[test]
fn bounded_context_reader_rejects_oversized_files() -> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("oversized.txt");
    std::fs::write(&path, b"12345")?;
    assert!(read_regular_file_limited(&path, 4).is_err());
    assert_eq!(read_regular_file_limited(&path, 5)?, b"12345");
    Ok(())
}

#[test]
fn transcript_chunks_keep_timestamp_ranges_and_respect_character_limit() {
    let segments = vec![
        TranscriptionSegment {
            start_ms: 100,
            end_ms: 500,
            text: "Première phrase".to_owned(),
            speaker_label: None,
            confidence: None,
        },
        TranscriptionSegment {
            start_ms: 500,
            end_ms: 900,
            text: "Deuxième phrase".to_owned(),
            speaker_label: None,
            confidence: None,
        },
        TranscriptionSegment {
            start_ms: 900,
            end_ms: 1_300,
            text: "Troisième phrase".to_owned(),
            speaker_label: None,
            confidence: None,
        },
    ];
    let chunks = split_transcription_context(&segments, 40);
    assert!(chunks.len() > 1);
    assert_eq!(chunks.first().map(|chunk| chunk.start_ms), Some(100));
    assert_eq!(chunks.last().map(|chunk| chunk.end_ms), Some(1_300));
    assert!(chunks.iter().all(|chunk| chunk.content.chars().count() <= 40));
    assert!(chunks.iter().all(|chunk| chunk.content.contains(" ms] ")));
}

#[test]
fn digest_prepare_includes_text_and_records_explicit_exclusions()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let app = NemoApp::initialize(directory.path().join("vault"), None)?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Préparation digest", None)?;
    let date = NaiveDate::from_ymd_opt(2026, 11, 11)
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "date invalide"))?;
    let session = app.create_session(&course.id.short_ref(), Some(date), None)?;
    let text_path = directory.path().join("support.txt");
    std::fs::write(&text_path, "Définition de la régression linéaire.")?;
    let material = app.ingest_add(
        &text_path,
        "professor_material",
        Some(&course.id.short_ref()),
        Some(&session.id.short_ref()),
    )?;

    let packet = app.prepare_digest_context(&session.id.short_ref(), false, "fra+eng", &[])?;
    assert_eq!(packet.schema_version, 2);
    assert_eq!(packet.chunks.len(), 1);
    assert_eq!(packet.chunks[0].source_format, "text_file");
    assert_eq!(packet.chunks[0].source_id, material.material.id.to_string());
    assert_eq!(packet.chunks[0].content, "Définition de la régression linéaire.");

    let prepared_relative = PathBuf::from(".nemo/digests/prepared")
        .join(&packet.session_id)
        .join(format!("{}.json", packet.packet_id));
    let prepared_absolute = app.vault().resolve_relative(&prepared_relative)?;
    let prepared_bytes = std::fs::read(&prepared_absolute)?;
    let stored_packet: DigestPreparedPacket = serde_json::from_slice(&prepared_bytes)?;
    assert_eq!(stored_packet, packet);
    // Aucun plan tokenisé n'est créé ici : le profil provider n'est connu
    // qu'au lancement du digest.
    let plan_relative = PathBuf::from(".nemo/digests/plans")
        .join(&packet.session_id)
        .join(format!("{}.json", packet.packet_id));
    assert!(!app.vault().resolve_relative(&plan_relative)?.exists());

    let excluded = app.prepare_digest_context(
        &session.id.short_ref(),
        false,
        "fra+eng",
        &[material.material.id.short_ref()],
    )?;
    assert!(excluded.chunks.is_empty());
    assert_eq!(excluded.omitted_materials.len(), 1);
    assert!(excluded.omitted_materials[0].explicitly_excluded);
    Ok(())
}

#[test]
fn digest_prepare_is_idempotent_and_reactivates_a_reused_packet()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let app = NemoApp::initialize(directory.path().join("vault"), None)?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Préparation idempotente", None)?;
    let session = app.create_session(&course.id.short_ref(), None, None)?;
    let text_path = directory.path().join("support.txt");
    std::fs::write(&text_path, "Définition de la dérivée.")?;
    let material = app.ingest_add(
        &text_path,
        "professor_material",
        Some(&course.id.short_ref()),
        Some(&session.id.short_ref()),
    )?;
    let session_ref = session.id.short_ref();
    let session_id = session.id.to_string();
    let packet_files = |app: &NemoApp| -> Result<usize, Box<dyn std::error::Error>> {
        let directory = app
            .vault()
            .resolve_relative(PathBuf::from(".nemo/digests/prepared").join(&session_id))?;
        Ok(std::fs::read_dir(directory)?
            .filter_map(Result::ok)
            .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "json"))
            .count())
    };

    let first = app.prepare_digest_context_tracked(&session_ref, false, "fra+eng", &[])?;
    assert!(!first.reused_existing);
    let fingerprint = first.packet.input_fingerprint.clone();
    assert!(fingerprint.as_ref().is_some_and(|value| value.len() == 64));

    // Rien n'a changé (les langues OCR sont sans effet sans OCR) : même paquet.
    let second = app.prepare_digest_context_tracked(&session_ref, false, "eng", &[])?;
    assert!(second.reused_existing);
    assert_eq!(second.packet, first.packet);
    assert_eq!(packet_files(&app)?, 1);

    // Une exclusion change les entrées : nouveau paquet, devenu actif.
    let excluded = app.prepare_digest_context_tracked(
        &session_ref,
        false,
        "fra+eng",
        &[material.material.id.short_ref()],
    )?;
    assert!(!excluded.reused_existing);
    assert_ne!(excluded.packet.packet_id, first.packet.packet_id);
    assert_ne!(excluded.packet.input_fingerprint, fingerprint);
    let (active, _, _) = app.load_prepared_digest_packet(&session_id, None)?;
    assert_eq!(active.packet_id, excluded.packet.packet_id);

    // Revenir aux entrées initiales réutilise l'ancien paquet, sans le réécrire,
    // et le rend de nouveau actif malgré sa date plus ancienne.
    let prepared_path = app.vault().resolve_relative(
        PathBuf::from(".nemo/digests/prepared")
            .join(&session_id)
            .join(format!("{}.json", first.packet.packet_id)),
    )?;
    let bytes_before = std::fs::read(&prepared_path)?;
    let back = app.prepare_digest_context_tracked(&session_ref, false, "fra+eng", &[])?;
    assert!(back.reused_existing);
    assert_eq!(back.packet.packet_id, first.packet.packet_id);
    assert_eq!(std::fs::read(&prepared_path)?, bytes_before);
    let (active, _, _) = app.load_prepared_digest_packet(&session_id, None)?;
    assert_eq!(active.packet_id, first.packet.packet_id);
    assert_eq!(packet_files(&app)?, 2);

    // Un index périmé (paquet supprimé) ne bloque rien : le paquet est reconstruit.
    std::fs::remove_file(&prepared_path)?;
    let rebuilt = app.prepare_digest_context_tracked(&session_ref, false, "fra+eng", &[])?;
    assert!(!rebuilt.reused_existing);
    assert_ne!(rebuilt.packet.packet_id, first.packet.packet_id);
    assert_eq!(rebuilt.packet.input_fingerprint, fingerprint);
    Ok(())
}

#[test]
fn digest_prepare_detects_an_approved_source_change() -> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let app = NemoApp::initialize(directory.path().join("vault"), None)?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Sources modifiées", None)?;
    let session = app.create_session(&course.id.short_ref(), None, None)?;
    let first_path = directory.path().join("partie-1.txt");
    std::fs::write(&first_path, "Première partie.")?;
    app.ingest_add(
        &first_path,
        "professor_material",
        Some(&course.id.short_ref()),
        Some(&session.id.short_ref()),
    )?;
    let first = app.prepare_digest_context_tracked(&session.id.short_ref(), false, "fra", &[])?;

    let second_path = directory.path().join("partie-2.txt");
    std::fs::write(&second_path, "Seconde partie.")?;
    app.ingest_add(
        &second_path,
        "professor_material",
        Some(&course.id.short_ref()),
        Some(&session.id.short_ref()),
    )?;
    let second = app.prepare_digest_context_tracked(&session.id.short_ref(), false, "fra", &[])?;
    assert!(!second.reused_existing);
    assert_ne!(second.packet.input_fingerprint, first.packet.input_fingerprint);
    assert_eq!(second.packet.chunks.len(), 2);
    Ok(())
}

#[test]
fn digest_prepare_reuses_persisted_ocr_extraction_when_pdf_has_no_native_text()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let app = NemoApp::initialize(directory.path().join("vault"), None)?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("PDF OCR vers Digest", None)?;
    let session = app.create_session(&course.id.short_ref(), None, None)?;
    let source = directory.path().join("support-sans-texte-natif.pdf");
    std::fs::write(&source, b"%PDF-1.7\nOCR-only fixture; source remains immutable\n")?;
    let imported = app.ingest_add(
        &source,
        "professor_material",
        Some(&course.id.short_ref()),
        Some(&session.id.short_ref()),
    )?;

    let recognized_text =
        "La fragmentation horizontale répartit les lignes d'une relation entre plusieurs sites.";
    let extraction = app.extract_pdf_with(
        &imported.material.id.short_ref(),
        true,
        "fra+eng",
        |input, options| {
            assert!(input.is_file());
            assert!(options.ocr);
            assert_eq!(options.ocr_languages, "fra+eng");
            Ok(nemo_docs::ExtractionOutput {
                source_path: input.display().to_string(),
                pages: vec![nemo_docs::ExtractedPage {
                    page_number: 1,
                    text: recognized_text.to_owned(),
                    extraction_method: nemo_docs::ExtractionMethod::Ocr,
                    blocks: vec![nemo_docs::ExtractedBlock {
                        block_index: 1,
                        origin: nemo_docs::ExtractionOrigin::Ocr,
                        image_index: None,
                        text: recognized_text.to_owned(),
                        possible_overlap_with_native: false,
                    }],
                    ocr_attempted: true,
                    duplicate_blocks_suppressed: 0,
                }],
                native_pages: 0,
                ocr_pages: 1,
                mixed_pages: 0,
                ocr_attempted_pages: 1,
                embedded_images_detected: 0,
                empty_pages: 0,
            })
        },
    )?;
    assert_eq!(extraction.extraction.native_pages, 0);
    assert_eq!(extraction.extraction.ocr_pages, 1);
    assert_eq!(extraction.run.state, nemo_domain::ProcessingRunState::Succeeded);

    // `digest prepare` n'active pas explicitement l'OCR. Il doit réutiliser
    // l'artefact OCR déjà validé au lieu de relire uniquement le texte natif du PDF.
    let packet = app.prepare_digest_context(&session.id.short_ref(), false, "fra+eng", &[])?;

    assert_eq!(packet.chunks.len(), 1);
    assert_eq!(packet.chunks[0].source_id, imported.material.id.to_string());
    assert_eq!(packet.chunks[0].source_format, "pdf_page");
    assert_eq!(packet.chunks[0].page_number, Some(1));
    assert_eq!(packet.chunks[0].content, recognized_text);
    assert!(packet.omitted_materials.is_empty());

    let extraction_jobs = app.repository.list_processing_jobs_for_target(
        nemo_domain::ProcessingTarget::Material(imported.material.id),
        nemo_domain::ProcessingJobType::Extraction,
        100,
    )?;
    assert_eq!(
        extraction_jobs.len(),
        1,
        "le run OCR validé doit être réutilisé sans relancer l'extraction"
    );
    Ok(())
}

#[test]
fn digest_uses_only_approved_transcription_revisions_and_keeps_lexicon()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let app = NemoApp::initialize(directory.path().join("vault"), None)?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Transcription digest", None)?;
    let date = NaiveDate::from_ymd_opt(2026, 11, 11)
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "date invalide"))?;
    let session = app.create_session(&course.id.short_ref(), Some(date), None)?;
    let audio_path = directory.path().join("cours.m4a");
    std::fs::write(&audio_path, b"\0\0\0\x18ftypM4A \0\0\0\0 original")?;
    let imported = app.ingest_add(
        &audio_path,
        "professor_lecture",
        Some(&course.id.short_ref()),
        Some(&session.id.short_ref()),
    )?;
    assert!(app.load_approved_transcription(&imported.material)?.is_none());
    let unapproved_packet =
        app.prepare_digest_context(&session.id.short_ref(), false, "fra+eng", &[])?;
    assert!(unapproved_packet.chunks.is_empty());
    assert_eq!(unapproved_packet.omitted_materials.len(), 1);

    let material_directory =
        std::path::Path::new(&imported.material.stored_path).parent().ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "dossier de ressource absent")
        })?;
    let old_run_id = uuid::Uuid::now_v7().to_string();
    let old_run_reference = nemo_domain::short_ref_from_str(&old_run_id)
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "run id invalide"))?;
    let old_run_directory = material_directory
        .join("derived")
        .join("transcripts")
        .join(format!("run-{old_run_reference}"));
    app.vault().ensure_directory(&old_run_directory)?;
    let old_transcript_relative = old_run_directory.join("transcript.json");
    let old_transcript = serde_json::json!({
        "schema_version": 1,
        "artifact_kind": "transcription",
        "material_id": imported.material.id.to_string(),
        "audio_duration_ms": 1_000,
        "source": {"original_sha256": imported.material.sha256},
        "options": {}
    });
    app.vault()
        .write_atomic(&old_transcript_relative, &serde_json::to_vec_pretty(&old_transcript)?)?;
    let old_transcript_path = app.vault().resolve_relative(&old_transcript_relative)?;
    let old_fingerprint = nemo_vault::Vault::fingerprint_file(&old_transcript_path)?;
    let old_revision_id = uuid::Uuid::now_v7().to_string();
    let old_revision = super::StoredTranscriptionRevision {
        schema_version: 1,
        artifact_kind: "transcription_revision".to_owned(),
        revision_id: old_revision_id.clone(),
        created_at: "2020-01-01T00:00:00Z".to_owned(),
        review_state: "approved".to_owned(),
        source_run_id: old_run_id,
        source_transcript_path: old_transcript_relative.to_string_lossy().replace('\\', "/"),
        source_transcript_sha256: old_fingerprint.sha256,
        material_id: imported.material.id.to_string(),
        parent_revision_id: None,
        detected_language: Some("fr".to_owned()),
        segments: vec![TranscriptionSegment {
            start_ms: 250,
            end_ms: 1_250,
            text: "Ancienne transcription invalide.".to_owned(),
            speaker_label: None,
            confidence: None,
        }],
    };
    let old_revisions_directory = old_run_directory.join("revisions");
    app.vault().ensure_directory(&old_revisions_directory)?;
    app.vault().write_atomic(
        old_revisions_directory.join(format!("revision-{old_revision_id}.json")),
        &serde_json::to_vec_pretty(&old_revision)?,
    )?;

    let run_id = uuid::Uuid::now_v7().to_string();
    let run_reference = nemo_domain::short_ref_from_str(&run_id)
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "run id invalide"))?;
    let run_directory =
        material_directory.join("derived").join("transcripts").join(format!("run-{run_reference}"));
    app.vault().ensure_directory(&run_directory)?;
    let transcript_relative = run_directory.join("transcript.json");
    let transcript_path_string = transcript_relative.to_string_lossy().replace('\\', "/");
    let transcript_artifact = serde_json::json!({
        "schema_version": 1,
        "artifact_kind": "transcription",
        "material_id": imported.material.id.to_string(),
        "audio_duration_ms": 2_000,
        "source": {"original_sha256": imported.material.sha256},
        "options": {"lexicon_terms": ["QoS", "MikroTik", "qos"]}
    });
    let transcript_bytes = serde_json::to_vec_pretty(&transcript_artifact)?;
    app.vault().write_atomic(&transcript_relative, &transcript_bytes)?;
    let transcript_absolute = app.vault().resolve_relative(&transcript_relative)?;
    let fingerprint = nemo_vault::Vault::fingerprint_file(&transcript_absolute)?;
    let revision_id = uuid::Uuid::now_v7().to_string();
    let revision = super::StoredTranscriptionRevision {
        schema_version: 1,
        artifact_kind: "transcription_revision".to_owned(),
        revision_id: revision_id.clone(),
        created_at: chrono::Utc::now().to_rfc3339(),
        review_state: "approved".to_owned(),
        source_run_id: run_id,
        source_transcript_path: transcript_path_string,
        source_transcript_sha256: fingerprint.sha256,
        material_id: imported.material.id.to_string(),
        parent_revision_id: None,
        detected_language: Some("fr".to_owned()),
        segments: vec![TranscriptionSegment {
            start_ms: 250,
            end_ms: 1_250,
            text: "La qualité de service.".to_owned(),
            speaker_label: None,
            confidence: None,
        }],
    };
    let revisions_directory = run_directory.join("revisions");
    app.vault().ensure_directory(&revisions_directory)?;
    let revision_path = revisions_directory.join(format!("revision-{revision_id}.json"));
    app.vault().write_atomic(&revision_path, &serde_json::to_vec_pretty(&revision)?)?;

    let approved = app.load_approved_transcription(&imported.material)?.ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::NotFound, "révision approuvée non chargée")
    })?;
    assert_eq!(approved.revision.segments[0].text, "La qualité de service.");
    assert!(!approved.revision.revision_id.is_empty());
    assert_eq!(approved.lexicon_terms, vec!["QoS".to_owned(), "MikroTik".to_owned()]);

    let packet = app.prepare_digest_context(&session.id.short_ref(), false, "fra+eng", &[])?;
    assert_eq!(packet.chunks.len(), 1);
    assert_eq!(packet.chunks[0].source_format, "approved_transcript");
    assert_eq!(packet.chunks[0].source_revision_id.as_deref(), Some(revision_id.as_str()));
    assert_eq!(packet.chunks[0].start_ms, Some(250));
    assert_eq!(packet.chunks[0].end_ms, Some(1_250));
    assert!(packet.chunks[0].content.contains("La qualité de service."));
    assert_eq!(packet.lexicon_terms, vec!["QoS".to_owned(), "MikroTik".to_owned()]);

    std::fs::write(transcript_absolute, b"tampered")?;
    assert!(app.load_approved_transcription(&imported.material).is_err());
    Ok(())
}
