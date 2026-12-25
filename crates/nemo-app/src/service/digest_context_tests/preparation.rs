//! Tests de la préparation du paquet Digest (découpage, idempotence, sources approuvées).

use super::support::assert_packet_follows_schema;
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
    assert_packet_follows_schema(&packet)?;
    // `prepare` ne crée que le paquet : le profil provider n'est connu qu'au lancement du
    // digest, aucun plan n'est écrit.
    let mut created = Vec::new();
    let digests_root = app.vault().resolve_relative(".nemo/digests")?;
    let mut pending = vec![digests_root.clone()];
    while let Some(directory) = pending.pop() {
        for entry in std::fs::read_dir(&directory)? {
            let path = entry?.path();
            if path.is_dir() {
                pending.push(path);
            } else {
                created.push(path.strip_prefix(&digests_root)?.to_path_buf());
            }
        }
    }
    // Le paquet et son index d'activation, rien d'autre : aucun plan.
    created.sort();
    assert!(
        created.iter().all(|path| path.starts_with("prepared")),
        "fichiers inattendus sous .nemo/digests : {created:?}"
    );
    assert!(created.contains(&prepared_relative.strip_prefix(".nemo/digests")?.to_path_buf()));

    let excluded = app.prepare_digest_context(
        &session.id.short_ref(),
        false,
        "fra+eng",
        &[material.material.id.short_ref()],
    )?;
    assert!(excluded.chunks.is_empty());
    assert_eq!(excluded.omitted_materials.len(), 1);
    assert!(excluded.omitted_materials[0].explicitly_excluded);

    // Le retrait de l'original ne retire pas le texte extrait de l'index ni du digest.
    let material_ref = material.material.id.short_ref();
    app.set_material_sensitive(&material_ref, true)?;
    app.withhold_material_original(&material_ref)?;
    let after_withhold =
        app.prepare_digest_context(&session.id.short_ref(), false, "fra+eng", &[])?;
    assert_eq!(after_withhold.chunks.len(), 1);
    assert_eq!(after_withhold.chunks[0].content, "Définition de la régression linéaire.");
    let rebuilt = app.rebuild_search_index()?;
    assert_eq!(rebuilt, 1);
    let hits = app.search(&crate::SearchInput {
        query: "régression linéaire".to_owned(),
        kinds: vec![crate::SearchKind::Content],
        page: 1,
        limit: 10,
    })?;
    assert_eq!(hits.total, 1, "la reconstruction conserve le texte extrait");
    Ok(())
}

/// Un fichier texte long tient dans un seul morceau : le schéma publié ne le limite pas.
#[test]
fn digest_prepare_of_a_long_text_file_follows_the_published_schema()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let app = NemoApp::initialize(directory.path().join("vault"), None)?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Texte long", None)?;
    let session = app.create_session(&course.id.short_ref(), None, None)?;
    let text_path = directory.path().join("long.txt");
    std::fs::write(&text_path, "Une phrase du support de cours. ".repeat(1_000))?;
    app.ingest_add(
        &text_path,
        "professor_material",
        Some(&course.id.short_ref()),
        Some(&session.id.short_ref()),
    )?;
    let packet = app.prepare_digest_context(&session.id.short_ref(), false, "fra+eng", &[])?;
    assert!(packet.chunks.iter().any(|chunk| chunk.content.chars().count() > 12_000));
    assert_packet_follows_schema(&packet)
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
                total_pages: 0,
                selected_pages: None,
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
    assert_packet_follows_schema(&packet)?;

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
            text: "La qualité de service. Euh, ben voilà.".to_owned(),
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
    assert_eq!(approved.revision.segments[0].text, "La qualité de service. Euh, ben voilà.");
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
    assert_packet_follows_schema(&packet)?;

    // Les hésitations retirées viennent du réglage `transcript.hesitations`, pas du code :
    // la liste livrée retire « Euh », une liste réglée retire d'autres mots et change la
    // version de normalisation tracée (donc l'empreinte du paquet), la liste vide ne retire rien.
    let content_of =
        |app: &NemoApp| -> Result<(String, String, String), Box<dyn std::error::Error>> {
            let packet =
                app.prepare_digest_context(&session.id.short_ref(), false, "fra+eng", &[])?;
            let chunk = &packet.chunks[0];
            let version =
                chunk.compaction.as_ref().map(|c| c.mode_version.clone()).unwrap_or_default();
            Ok((
                chunk.content.clone(),
                version,
                packet.input_fingerprint.clone().unwrap_or_default(),
            ))
        };
    let (shipped, shipped_version, shipped_fingerprint) = content_of(&app)?;
    assert!(shipped.ends_with("La qualité de service. ben voilà."), "{shipped}");
    app.set_spoken_hesitations("ben");
    let (custom, custom_version, custom_fingerprint) = content_of(&app)?;
    assert!(custom.ends_with("La qualité de service. Euh, voilà."), "{custom}");
    assert_ne!(custom_version, shipped_version);
    assert_ne!(custom_fingerprint, shipped_fingerprint);
    app.set_spoken_hesitations("");
    let (none, _, _) = content_of(&app)?;
    assert!(none.ends_with("La qualité de service. Euh, ben voilà."), "{none}");
    app.set_spoken_hesitations("euh,heu,hum,hmm,mmh,uh,erm");
    let (again, again_version, again_fingerprint) = content_of(&app)?;
    assert_eq!(
        (again, again_version, again_fingerprint),
        (shipped, shipped_version, shipped_fingerprint)
    );

    std::fs::write(transcript_absolute, b"tampered")?;
    assert!(app.load_approved_transcription(&imported.material).is_err());
    Ok(())
}

#[test]
fn page_ranges_are_checked_at_import_and_limit_extraction_and_digest()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let mut app = NemoApp::initialize(directory.path().join("vault"), None)?;
    // Le PDF de test compte 4 pages (Poppler n'est pas requis par les tests).
    app.set_pdf_page_counter(std::sync::Arc::new(|_: &Path| Ok(4)));
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Poly paginé", None)?;
    let first = app.create_session(&course.id.short_ref(), None, None)?;
    let second = app.create_session(&course.id.short_ref(), None, Some("Suite".to_owned()))?;
    let source = directory.path().join("poly.pdf");
    std::fs::write(&source, b"%PDF-1.7\nfixture paginated handout\n")?;

    // Bornes fausses, séance absente ou document non paginé : rien n'est importé.
    let beyond: PageSelection = "3-9".parse()?;
    let refused = app.ingest_add_with_options(
        &source,
        "professor_material",
        None,
        Some(&first.id.short_ref()),
        None,
        Some(&beyond),
    );
    assert!(refused.as_ref().is_err_and(|error| error.to_string().contains("compte 4 page")));
    assert!(app.list_materials(Some(&course.id.short_ref()), None)?.is_empty());
    let pages: PageSelection = "4,2".parse()?;
    let without_session = app.ingest_add_with_options(
        &source,
        "professor_material",
        Some(&course.id.short_ref()),
        None,
        None,
        Some(&pages),
    );
    assert!(without_session.is_err());
    let text = directory.path().join("notes.txt");
    std::fs::write(&text, "Notes.")?;
    let not_paginated = app.ingest_add_with_options(
        &text,
        "personal_note",
        None,
        Some(&first.id.short_ref()),
        None,
        Some(&pages),
    );
    assert!(not_paginated.is_err());

    let imported = app.ingest_add_with_options(
        &source,
        "professor_material",
        None,
        Some(&first.id.short_ref()),
        None,
        Some(&pages),
    )?;
    let material_ref = imported.material.id.short_ref();
    assert_eq!(imported.session_pages.as_ref().map(ToString::to_string).as_deref(), Some("2,4"));

    // Extracteur factice qui respecte la sélection demandée, comme Poppler.
    let extract = |app: &NemoApp, expected: Option<Vec<std::ops::RangeInclusive<u32>>>| {
        app.extract_pdf_with(&material_ref, false, "fra+eng", move |input, options| {
            assert_eq!(options.pages.map(<[_]>::to_vec), expected);
            let selected = |page: &u32| {
                options.pages.is_none_or(|ranges| ranges.iter().any(|range| range.contains(page)))
            };
            Ok(nemo_docs::ExtractionOutput {
                source_path: input.display().to_string(),
                pages: (1..=4)
                    .filter(selected)
                    .map(|number| nemo_docs::ExtractedPage {
                        page_number: number,
                        text: format!("Contenu de la page {number}."),
                        extraction_method: nemo_docs::ExtractionMethod::Native,
                        blocks: Vec::new(),
                        ocr_attempted: false,
                        duplicate_blocks_suppressed: 0,
                    })
                    .collect(),
                native_pages: 0,
                ocr_pages: 0,
                mixed_pages: 0,
                ocr_attempted_pages: 0,
                embedded_images_detected: 0,
                empty_pages: 0,
                total_pages: 4,
                selected_pages: options
                    .pages
                    .map(|ranges| ranges.iter().map(|r| [*r.start(), *r.end()]).collect()),
            })
        })
    };
    // Seules les pages retenues par les séances sont extraites (et passées à l'OCR).
    extract(&app, Some(vec![2..=2, 4..=4]))?;
    let restricted = app.prepare_digest_context(&first.id.short_ref(), false, "fra+eng", &[])?;
    let restricted_pages =
        restricted.chunks.iter().map(|chunk| chunk.page_number).collect::<Vec<_>>();
    assert_eq!(restricted_pages, vec![Some(2), Some(4)]);

    // Une séance qui prend tout le document élargit l'extraction au document entier.
    app.link_material(&material_ref, &[second.id.short_ref()], None)?;
    assert_eq!(app.extraction_page_selection(imported.material.id)?, None);
    // L'extraction partielle existante ne couvre plus ce qui est demandé : elle
    // n'est pas réutilisée.
    assert!(app.load_reusable_pdf_extraction(&imported.material, false, "fra+eng")?.is_none());
    extract(&app, None)?;
    // L'extraction entière couvre toute portion : elle est réutilisée.
    assert!(app.load_reusable_pdf_extraction(&imported.material, false, "fra+eng")?.is_some());
    let whole = app.prepare_digest_context(&second.id.short_ref(), false, "fra+eng", &[])?;
    assert_eq!(whole.chunks.len(), 4);

    // Changer la portion change le paquet ; une portion hors du document est refusée.
    let wider: PageSelection = "1-3".parse()?;
    let changes = app.link_material(&material_ref, &[first.id.short_ref()], Some(&wider))?;
    assert_eq!((changes.created, changes.pages_updated), (0, 1));
    let widened = app.prepare_digest_context(&first.id.short_ref(), false, "fra+eng", &[])?;
    assert_ne!(widened.packet_id, restricted.packet_id);
    assert_eq!(widened.chunks.len(), 3);
    let refused_link = app.link_material(&material_ref, &[first.id.short_ref()], Some(&beyond));
    assert!(refused_link.is_err());
    Ok(())
}

#[test]
fn loading_a_never_prepared_session_names_the_prepare_command()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let app = NemoApp::initialize(directory.path().join("vault"), None)?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Jamais préparé", None)?;
    let session = app.create_session(&course.id.short_ref(), None, None)?;
    let error = app
        .load_prepared_digest_packet(&session.id.to_string(), None)
        .err()
        .ok_or("une séance jamais préparée doit être refusée")?
        .to_string();
    assert!(!error.contains("os error"), "{error}");
    assert!(!error.contains("persistance"), "{error}");
    assert!(
        error.contains("`nemo digest prepare <séance>`") && error.contains(&session.id.short_ref()),
        "{error}"
    );
    Ok(())
}
