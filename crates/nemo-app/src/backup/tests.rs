use super::create::split_racing_files;
use super::{
    BackupError, BackupOptions, create_backup, prune_backups, remove_backup, restore_backup,
    verify_backup,
};
use chrono::NaiveDate;
use nemo_core::{AcademicRepository, SearchRepository};
use nemo_domain::AcademicYear;
use nemo_store::SqliteStore;
use nemo_vault::Vault;
use std::{fs, path::Path};

fn fixture() -> Result<(tempfile::TempDir, Vault, SqliteStore), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let vault = Vault::initialize(directory.path().join("vault"), "Africa/Porto-Novo")?;
    let store = SqliteStore::open_or_create(vault.database_path())?;
    let year = AcademicYear::new(
        "2026-2027",
        Some(NaiveDate::from_ymd_opt(2026, 9, 1).ok_or("date invalide")?),
        Some(NaiveDate::from_ymd_opt(2027, 7, 31).ok_or("date invalide")?),
        "Africa/Porto-Novo",
    )?;
    store.create_year(&year)?;
    Ok((directory, vault, store))
}

#[test]
fn backup_space_estimate_accounts_for_file_overhead_and_safety_margin() {
    assert_eq!(super::estimated_space_with_overhead(100, 2).ok(), Some(8_297));
    assert!(super::estimated_space_with_overhead(u64::MAX, 1).is_err());
}

#[test]
fn backup_waits_for_other_content_operations_to_finish() -> Result<(), Box<dyn std::error::Error>> {
    let (_directory, vault, store) = fixture()?;
    let privacy_path = crate::privacy_lock::path(&vault);
    let _reader = nemo_fs::lock::try_shared(&privacy_path)?.ok_or("verrou partagé absent")?;
    let result = create_backup(&vault, &store, BackupOptions::default(), &[]);
    assert!(matches!(result, Err(BackupError::PrivacyBusy)));
    Ok(())
}

#[test]
fn backup_retention_waits_for_backup_and_privacy_operations()
-> Result<(), Box<dyn std::error::Error>> {
    let (_directory, vault, store) = fixture()?;
    let summary = create_backup(&vault, &store, BackupOptions::default(), &[])?;
    let privacy_path = crate::privacy_lock::path(&vault);
    let _reader = nemo_fs::lock::try_shared(&privacy_path)?.ok_or("verrou partagé absent")?;
    let result = prune_backups(&vault, 0, true);
    assert!(matches!(result, Err(BackupError::PrivacyBusy)));
    assert!(summary.path.is_dir(), "la sauvegarde reste présente si l'opération est verrouillée");
    Ok(())
}

#[test]
fn backup_retention_refuses_a_snapshot_held_by_a_restore() -> Result<(), Box<dyn std::error::Error>>
{
    let (_directory, vault, store) = fixture()?;
    let summary = create_backup(&vault, &store, BackupOptions::default(), &[])?;
    let lock_path = vault.root().join(".nemo/backups/.maintenance.lock");
    let _reader = nemo_fs::lock::try_shared(&lock_path)?.ok_or("verrou partagé absent")?;
    let result = prune_backups(&vault, 0, true);
    assert!(matches!(result, Err(BackupError::MaintenanceBusy)));
    assert!(summary.path.is_dir(), "la rétention ne retire pas un snapshot lu");
    Ok(())
}

#[test]
fn backup_restore_refuses_a_snapshot_held_by_retention() -> Result<(), Box<dyn std::error::Error>> {
    let (_directory, vault, store) = fixture()?;
    let summary = create_backup(&vault, &store, BackupOptions::default(), &[])?;
    let lock_path = vault.root().join(".nemo/backups/.maintenance.lock");
    let _writer = nemo_fs::lock::try_exclusive(&lock_path)?.ok_or("verrou exclusif absent")?;
    let result = restore_backup(&summary.path, vault.root().join("restored"), true);
    assert!(matches!(result, Err(BackupError::MaintenanceBusy)));
    Ok(())
}

#[test]
fn full_backup_contains_sqlite_and_all_vault_resources() -> Result<(), Box<dyn std::error::Error>> {
    let (_directory, vault, store) = fixture()?;
    fs::create_dir_all(vault.root().join("academic-years/2026-2027/courses/course/materials/one"))?;
    fs::write(
        vault.root().join("academic-years/2026-2027/courses/course/materials/one/original.pdf"),
        b"PDF source",
    )?;
    fs::write(
        vault.root().join("academic-years/2026-2027/courses/course/notes.md"),
        b"Notes approuvees",
    )?;

    let summary = create_backup(&vault, &store, BackupOptions::default(), &[])?;
    let payload = summary.path.join("payload");
    assert!(payload.join("nemo-vault.toml").is_file());
    assert_eq!(
        fs::read(
            payload.join("academic-years/2026-2027/courses/course/materials/one/original.pdf")
        )?,
        b"PDF source"
    );
    assert_eq!(
        fs::read(payload.join("academic-years/2026-2027/courses/course/notes.md"))?,
        b"Notes approuvees"
    );

    let verification = verify_backup(&summary.path)?;
    assert_eq!(verification.files_checked, summary.files_count);
    let restored_store = SqliteStore::open_or_create(payload.join(".nemo/state.sqlite3"))?;
    let years = restored_store.list_years()?;
    assert_eq!(years.len(), 1);
    assert_eq!(years[0].label, "2026-2027");

    assert!(verification.database_present);
    assert_eq!(verification.backup_id, summary.backup_id);
    Ok(())
}

#[test]
fn backup_skips_scratch_directories_and_files() -> Result<(), Box<dyn std::error::Error>> {
    let (_directory, vault, store) = fixture()?;
    let material = vault.root().join("academic-years/year/courses/course/materials/one");
    let run = material.join("derived/audio/run-abc");
    let relative_run = "academic-years/year/courses/course/materials/one/derived/audio/run-abc";
    fs::create_dir_all(&run)?;
    fs::write(run.join("normalized.wav"), b"WAV")?;
    fs::write(material.join("notes.md"), b"Notes")?;
    let before = super::estimate_backup_payload(
        vault.root(),
        Path::new(""),
        BackupOptions::default(),
        &std::collections::BTreeSet::new(),
    )?;
    fs::create_dir_all(run.join(".nemo-audio-2.partial.deepfilter/denoised"))?;
    fs::write(run.join(".nemo-audio-1.partial.wav"), b"partiel")?;
    fs::write(run.join(".nemo-audio-2.partial.deepfilter/source.wav"), b"source")?;
    fs::write(run.join(".nemo-audio-2.partial.deepfilter/denoised/source.wav"), b"debruite")?;
    fs::create_dir_all(vault.root().join(".nemo/work/audio/group"))?;
    fs::write(vault.root().join(".nemo/work/audio/group/output.partial.wav"), b"travail")?;

    let after = super::estimate_backup_payload(
        vault.root(),
        Path::new(""),
        BackupOptions::default(),
        &std::collections::BTreeSet::new(),
    )?;
    let summary = create_backup(&vault, &store, BackupOptions::default(), &[])?;

    let payload = summary.path.join("payload");
    assert_eq!(fs::read(payload.join(relative_run).join("normalized.wav"))?, b"WAV");
    assert!(!payload.join(relative_run).join(".nemo-audio-1.partial.wav").exists());
    assert!(!payload.join(relative_run).join(".nemo-audio-2.partial.deepfilter").exists());
    assert!(!payload.join(".nemo/work").exists());
    assert_eq!(before, after, "l'estimation ne compte pas les fichiers de travail");
    verify_backup(&summary.path)?;
    Ok(())
}

#[test]
fn backup_keeps_user_internal_directories_but_not_cache_or_backups()
-> Result<(), Box<dyn std::error::Error>> {
    let (_directory, vault, store) = fixture()?;
    let kept = [
        (".nemo/transcript-workspaces/run-1/draft-abc.json", b"correction".as_slice()),
        (".nemo/digests/runs/s1/run-1/digest.json", b"digest".as_slice()),
        (".nemo/compactions/nettoyage/sha.json", b"compaction".as_slice()),
        (".nemo/assistance/topic-suggestions/run-1.json", b"topics".as_slice()),
        (".nemo/captures/cap-1/capture.ready.wav", b"audio".as_slice()),
        (".nemo/imports/imp-1.json", b"import".as_slice()),
    ];
    for (relative, content) in kept {
        let path = vault.root().join(relative);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(path, content)?;
    }
    fs::create_dir_all(vault.root().join(".nemo/cache-interne"))?;
    fs::write(vault.root().join(".nemo/cache-interne/x"), b"x")?;
    let estimated = super::estimate_backup_payload(
        vault.root(),
        Path::new(""),
        BackupOptions::default(),
        &std::collections::BTreeSet::new(),
    )?;
    let before_without = {
        for dir in super::BACKUP_INCLUDED_INTERNAL_DIRS {
            fs::remove_dir_all(vault.root().join(".nemo").join(dir))?;
        }
        super::estimate_backup_payload(
            vault.root(),
            Path::new(""),
            BackupOptions::default(),
            &std::collections::BTreeSet::new(),
        )?
    };
    assert_eq!(
        estimated.1,
        before_without.1 + kept.len(),
        "l'estimation compte les sous-dossiers internes retenus"
    );
    for (relative, content) in kept {
        let path = vault.root().join(relative);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(path, content)?;
    }

    let summary = create_backup(&vault, &store, BackupOptions::default(), &[])?;
    let payload = summary.path.join("payload");
    for (relative, content) in kept {
        assert_eq!(fs::read(payload.join(relative))?, content, "{relative} manquant");
    }
    assert!(!payload.join(".nemo/cache-interne").exists());
    assert!(!payload.join(".nemo/backups").exists());
    verify_backup(&summary.path)?;

    let without_media = create_backup(
        &vault,
        &store,
        BackupOptions { exclude_media: true, ..BackupOptions::default() },
        &[],
    )?;
    let no_media_payload = without_media.path.join("payload");
    assert!(!no_media_payload.join(".nemo/captures/cap-1/capture.ready.wav").exists());
    assert!(no_media_payload.join(".nemo/digests/runs/s1/run-1/digest.json").exists());
    verify_backup(&without_media.path)?;
    Ok(())
}

#[test]
fn exclude_media_keeps_text_and_omits_originals_and_audio_derivations()
-> Result<(), Box<dyn std::error::Error>> {
    let (_directory, vault, store) = fixture()?;
    let material = vault.root().join("academic-years/year/courses/course/materials/one");
    fs::create_dir_all(material.join("derived/audio"))?;
    fs::create_dir_all(material.join("extracted"))?;
    fs::write(material.join("original.pdf"), b"PDF")?;
    fs::write(material.join("derived/audio/normalized.wav"), b"WAV")?;
    fs::write(material.join("extracted/content.md"), b"Texte extrait")?;
    fs::write(vault.root().join("notes.md"), b"Notes")?;

    let summary = create_backup(
        &vault,
        &store,
        BackupOptions { exclude_media: true, ..BackupOptions::default() },
        &[],
    )?;
    let payload = summary.path.join("payload");
    assert!(
        !payload.join("academic-years/year/courses/course/materials/one/original.pdf").exists()
    );
    assert!(
        !payload
            .join("academic-years/year/courses/course/materials/one/derived/audio/normalized.wav")
            .exists()
    );
    assert_eq!(
        fs::read(
            payload.join("academic-years/year/courses/course/materials/one/extracted/content.md")
        )?,
        b"Texte extrait"
    );
    assert_eq!(fs::read(payload.join("notes.md"))?, b"Notes");
    assert_eq!(summary.excluded_media_count, 2);
    assert!(!summary.media_included);
    verify_backup(&summary.path)?;
    Ok(())
}

#[test]
fn exclude_sensitive_audio_backup_omits_audio_derivatives_but_keeps_transcript()
-> Result<(), Box<dyn std::error::Error>> {
    use nemo_core::MaterialRepository;
    use nemo_domain::{Course, Material, MediaKind, SourceKind};
    let (_directory, vault, store) = fixture()?;
    let year = store.list_years()?.remove(0);
    let course = Course::new(year.id, "Cours audio", "cours-audio")?;
    store.create_course(&course)?;
    let stored = "academic-years/2026-2027/courses/cours-audio/materials/n/audio.wav";
    let material = Material::new(
        course.id,
        SourceKind::ProfessorLecture,
        MediaKind::Audio,
        "audio.wav",
        stored,
        "b".repeat(64),
        6,
        serde_json::json!({}),
    )?;
    store.register_material(&material, None, None)?;
    let original = vault.root().join(stored);
    fs::create_dir_all(original.parent().ok_or("dossier du document")?)?;
    fs::write(&original, b"audio")?;
    let normalized =
        original.parent().ok_or("dossier du document")?.join("derived/audio/normalized.wav");
    fs::create_dir_all(normalized.parent().ok_or("dossier audio dérivé")?)?;
    fs::write(&normalized, b"normalise")?;
    let transcript = original.parent().ok_or("dossier du document")?.join("transcript.json");
    fs::write(&transcript, "transcription conservée")?;
    assert!(store.set_material_sensitive(material.id, true)?);

    let summary = create_backup(
        &vault,
        &store,
        BackupOptions { exclude_sensitive: true, ..BackupOptions::default() },
        &[],
    )?;
    assert_eq!(summary.excluded_sensitive_count, 2);
    let payload = summary.path.join("payload");
    assert!(!payload.join(stored).exists());
    assert!(!payload.join(normalized.strip_prefix(vault.root())?).exists());
    assert_eq!(
        fs::read(payload.join(transcript.strip_prefix(vault.root())?))?,
        "transcription conservée".as_bytes()
    );
    verify_backup(&summary.path)?;
    let snapshot = SqliteStore::open_existing(payload.join(".nemo/state.sqlite3"))?;
    let restored = snapshot.get_material(material.id)?.ok_or("document absent de la copie")?;
    assert!(restored.sensitive && restored.original_removed);
    Ok(())
}

#[test]
fn backup_refuses_active_jobs_before_creating_a_snapshot() -> Result<(), Box<dyn std::error::Error>>
{
    let (_directory, vault, store) = fixture()?;
    let error = create_backup(&vault, &store, BackupOptions::default(), &["job-123".to_owned()]);
    assert!(matches!(error, Err(BackupError::ActiveJobs(_))));
    assert!(!vault.root().join(".nemo/backups").exists());
    Ok(())
}

#[test]
fn a_backup_without_manifest_says_to_delete_its_folder() -> Result<(), Box<dyn std::error::Error>> {
    let (_directory, vault, store) = fixture()?;
    let summary = create_backup(&vault, &store, BackupOptions::default(), &[])?;
    fs::remove_file(summary.path.join("manifest.json"))?;
    let Err(error) = verify_backup(&summary.path) else {
        return Err("la vérification aurait dû échouer".into());
    };
    assert!(matches!(error, BackupError::MissingManifest(_)));
    let shown = error.to_string();
    assert!(shown.contains("supprime le dossier"), "{shown}");
    Ok(())
}

#[test]
fn backup_refuses_partial_files_and_cleans_the_incomplete_snapshot()
-> Result<(), Box<dyn std::error::Error>> {
    let (_directory, vault, store) = fixture()?;
    fs::write(vault.root().join("audio.capture.partial"), b"partial")?;
    assert!(matches!(
        create_backup(&vault, &store, BackupOptions::default(), &[]),
        Err(BackupError::IncompleteFile(_))
    ));
    let backups = vault.root().join(".nemo/backups");
    assert!(!backups.exists());
    Ok(())
}

#[test]
fn verification_detects_tampering_and_unlisted_files() -> Result<(), Box<dyn std::error::Error>> {
    let (_directory, vault, store) = fixture()?;
    fs::write(vault.root().join("notes.md"), b"Notes originales")?;
    let summary = create_backup(&vault, &store, BackupOptions::default(), &[])?;
    let payload_file = summary.path.join("payload/notes.md");
    fs::write(&payload_file, b"Notes modifiees")?;
    assert!(matches!(verify_backup(&summary.path), Err(BackupError::IntegrityMismatch(_))));

    fs::write(&payload_file, b"Notes originales")?;
    fs::write(summary.path.join("payload/extra.txt"), b"extra")?;
    assert!(matches!(verify_backup(&summary.path), Err(BackupError::InvalidManifest(_))));
    Ok(())
}

#[test]
fn verification_rejects_unlisted_entries_outside_the_payload()
-> Result<(), Box<dyn std::error::Error>> {
    let (_directory, vault, store) = fixture()?;
    let summary = create_backup(&vault, &store, BackupOptions::default(), &[])?;
    fs::write(summary.path.join("unexpected.txt"), b"not covered by manifest")?;
    assert!(matches!(verify_backup(&summary.path), Err(BackupError::InvalidManifest(_))));
    Ok(())
}

#[test]
fn manifest_paths_reject_traversal_absolute_and_platform_separators() {
    assert!(super::parse_manifest_path("../outside").is_err());
    assert!(super::parse_manifest_path("/etc/passwd").is_err());
    assert!(super::parse_manifest_path("C:\\windows\\system.ini").is_err());
    assert_eq!(
        super::parse_manifest_path(".nemo/state.sqlite3").ok(),
        Some(std::path::PathBuf::from(".nemo/state.sqlite3"))
    );
}

#[cfg(unix)]
#[test]
fn backup_refuses_a_symlinked_backup_destination() -> Result<(), Box<dyn std::error::Error>> {
    use std::os::unix::fs::symlink;
    let (directory, vault, store) = fixture()?;
    let outside = directory.path().join("outside-backups");
    fs::create_dir(&outside)?;
    symlink(&outside, vault.root().join(".nemo/backups"))?;
    assert!(matches!(
        create_backup(&vault, &store, BackupOptions::default(), &[]),
        Err(BackupError::UnsafeEntry(_))
    ));
    assert!(fs::read_dir(outside)?.next().is_none());
    Ok(())
}

#[cfg(unix)]
#[test]
fn backup_refuses_symlinks_in_the_vault() -> Result<(), Box<dyn std::error::Error>> {
    use std::os::unix::fs::symlink;
    let (_directory, vault, store) = fixture()?;
    let outside = vault.root().parent().ok_or("parent absent")?.join("outside.txt");
    fs::write(&outside, b"outside")?;
    symlink(&outside, vault.root().join("linked.txt"))?;
    assert!(matches!(
        create_backup(&vault, &store, BackupOptions::default(), &[]),
        Err(BackupError::UnsafeEntry(_))
    ));
    Ok(())
}

#[test]
fn backup_catalogue_lists_manifests_without_claiming_payload_integrity()
-> Result<(), Box<dyn std::error::Error>> {
    use super::{BackupManifestStatus, list_backups};

    let (_directory, vault, store) = fixture()?;
    fs::write(vault.root().join("notes.md"), b"Notes")?;
    let summary = create_backup(&vault, &store, BackupOptions::default(), &[])?;
    fs::write(summary.path.join("payload/notes.md"), "altération".as_bytes())?;

    let entries = list_backups(&vault)?;
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].backup_id, summary.backup_id);
    assert_eq!(entries[0].manifest_status, BackupManifestStatus::Valid);
    assert_eq!(entries[0].files_count, Some(summary.files_count));
    assert!(entries[0].issue.is_none());
    assert!(matches!(verify_backup(&summary.path), Err(BackupError::IntegrityMismatch(_))));
    Ok(())
}

#[test]
fn backup_catalogue_keeps_invalid_manifests_visible() -> Result<(), Box<dyn std::error::Error>> {
    use super::{BackupManifestStatus, list_backups};

    let (_directory, vault, store) = fixture()?;
    let summary = create_backup(&vault, &store, BackupOptions::default(), &[])?;
    fs::write(summary.path.join("manifest.json"), b"not-json")?;

    let entries = list_backups(&vault)?;
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].manifest_status, BackupManifestStatus::Invalid);
    assert!(entries[0].issue.as_deref().is_some_and(|issue| issue.contains("manifest")));
    Ok(())
}

#[test]
fn backup_reference_verification_accepts_unique_prefix_and_rejects_paths()
-> Result<(), Box<dyn std::error::Error>> {
    use super::resolve_backup_reference;

    let (_directory, vault, store) = fixture()?;
    let summary = create_backup(&vault, &store, BackupOptions::default(), &[])?;
    let prefix = &summary.backup_id[..8];
    let resolved = resolve_backup_reference(&vault, prefix)?;
    assert_eq!(resolved, summary.path);
    assert_eq!(verify_backup(&resolved)?.backup_id, summary.backup_id);

    assert!(matches!(
        resolve_backup_reference(&vault, "../outside"),
        Err(BackupError::InvalidReference(_))
    ));
    assert!(matches!(
        resolve_backup_reference(&vault, "ffffffff"),
        Err(BackupError::BackupNotFound(_))
    ));
    Ok(())
}

#[test]
fn backup_reference_accepts_the_short_reference_shown_by_the_list()
-> Result<(), Box<dyn std::error::Error>> {
    use super::{BackupError, resolve_backup_reference};

    let (_directory, vault, _store) = fixture()?;
    let backups = vault.root().join(".nemo/backups");
    fs::create_dir(&backups)?;
    let first = "12345678-0000-7000-8000-000000000001";
    let second = "12345678-0000-7000-8000-000000000002";
    fs::create_dir(backups.join(first))?;
    fs::create_dir(backups.join(second))?;
    let short = nemo_domain::short_ref_from_str(first).ok_or("référence courte")?;
    assert_eq!(short, "1234000000000001");
    let expected = nemo_fs::without_verbatim_prefix(&backups.join(first));
    assert_eq!(resolve_backup_reference(&vault, &short)?, expected);
    assert_eq!(resolve_backup_reference(&vault, &short.to_uppercase())?, expected);
    match resolve_backup_reference(&vault, "12345678") {
        Err(BackupError::AmbiguousReference { matches, .. }) => {
            assert!(matches.contains("1234000000000001"), "{matches}");
            assert!(matches.contains("1234000000000002"), "{matches}");
            assert!(!matches.contains(first), "{matches}");
        }
        other => panic!("ambiguïté attendue, obtenu {other:?}"),
    }
    Ok(())
}

#[test]
fn backup_reference_rejects_ambiguous_prefixes() -> Result<(), Box<dyn std::error::Error>> {
    use super::{BackupError, resolve_backup_reference};

    let (_directory, vault, _store) = fixture()?;
    let backups = vault.root().join(".nemo/backups");
    fs::create_dir(&backups)?;
    let first = "12345678-0000-7000-8000-000000000001";
    let second = "12345678-0000-7000-8000-000000000002";
    fs::create_dir(backups.join(first))?;
    fs::create_dir(backups.join(second))?;

    assert!(matches!(
        resolve_backup_reference(&vault, "12345678"),
        Err(BackupError::AmbiguousReference { .. })
    ));
    Ok(())
}

#[test]
fn backup_catalogue_sorts_snapshots_by_manifest_date_descending()
-> Result<(), Box<dyn std::error::Error>> {
    use super::list_backups;

    let (_directory, vault, store) = fixture()?;
    let older = create_backup(&vault, &store, BackupOptions::default(), &[])?;
    let newer = create_backup(&vault, &store, BackupOptions::default(), &[])?;

    for (path, timestamp) in [
        (older.path.join("manifest.json"), "2026-01-01T00:00:00Z"),
        (newer.path.join("manifest.json"), "2026-02-01T00:00:00Z"),
    ] {
        let mut manifest: serde_json::Value = serde_json::from_slice(&fs::read(&path)?)?;
        manifest["created_at"] = serde_json::Value::String(timestamp.to_owned());
        fs::write(path, serde_json::to_vec_pretty(&manifest)?)?;
    }

    let entries = list_backups(&vault)?;
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].backup_id, newer.backup_id);
    assert_eq!(entries[1].backup_id, older.backup_id);
    Ok(())
}

#[test]
fn backup_catalogue_returns_empty_when_no_snapshot_exists() -> Result<(), Box<dyn std::error::Error>>
{
    use super::list_backups;

    let (_directory, vault, _store) = fixture()?;
    assert!(list_backups(&vault)?.is_empty());
    Ok(())
}

#[cfg(unix)]
#[test]
fn backup_catalogue_marks_symlinked_snapshots_unsafe_without_following_them()
-> Result<(), Box<dyn std::error::Error>> {
    use super::{BackupManifestStatus, list_backups};
    use std::os::unix::fs::symlink;

    let (directory, vault, _store) = fixture()?;
    let backups = vault.root().join(".nemo/backups");
    fs::create_dir(&backups)?;
    let outside = directory.path().join("outside-snapshot");
    fs::create_dir(&outside)?;
    fs::write(outside.join("secret.txt"), b"secret")?;
    symlink(&outside, backups.join("linked-backup"))?;

    let entries = list_backups(&vault)?;
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].manifest_status, BackupManifestStatus::Unsafe);
    assert_eq!(fs::read(outside.join("secret.txt"))?, b"secret");
    Ok(())
}

#[test]
fn restore_dry_run_validates_snapshot_without_creating_destination()
-> Result<(), Box<dyn std::error::Error>> {
    use super::restore_backup;

    let (directory, vault, store) = fixture()?;
    store.index_document(
        "note",
        "note-1",
        "Notes de restauration",
        "contenu restaurationunique",
    )?;
    fs::write(vault.root().join("notes.md"), b"document restaure")?;
    let snapshot = create_backup(&vault, &store, BackupOptions::default(), &[])?;
    let destination = directory.path().join("restore-dry-run");

    let report = restore_backup(&snapshot.path, &destination, true)?;
    assert!(report.dry_run);
    assert_eq!(report.backup_id, snapshot.backup_id);
    assert!(report.search_documents_reindexed >= 1);
    assert!(!destination.exists());
    assert!(snapshot.path.join("payload/notes.md").is_file());
    Ok(())
}

#[test]
fn restore_copies_vault_migrates_sqlite_and_rebuilds_fts_index()
-> Result<(), Box<dyn std::error::Error>> {
    use super::restore_backup;
    use nemo_vault::Vault as RestoredVault;

    let (directory, vault, store) = fixture()?;
    store.index_document("note", "note-restore-1", "Titre restauré", "terme restaurationunique")?;
    fs::create_dir_all(vault.root().join("academic-years/2026-2027/courses/course"))?;
    fs::write(
        vault.root().join("academic-years/2026-2027/courses/course/notes.md"),
        "Cours à restaurer".as_bytes(),
    )?;
    let snapshot = create_backup(&vault, &store, BackupOptions::default(), &[])?;
    let destination = directory.path().join("restored-vault");

    let report = restore_backup(&snapshot.path, &destination, false)?;
    assert!(!report.dry_run);
    assert_eq!(report.backup_id, snapshot.backup_id);
    assert!(destination.join("nemo-vault.toml").is_file());
    assert_eq!(
        fs::read(destination.join("academic-years/2026-2027/courses/course/notes.md"))?,
        "Cours à restaurer".as_bytes()
    );
    assert!(!destination.join(".nemo-restore-in-progress").exists());

    let restored_vault = RestoredVault::open(&destination)?;
    let restored_store = SqliteStore::open_or_create(restored_vault.database_path())?;
    let years = restored_store.list_years()?;
    assert_eq!(years.len(), 1);
    let hits = restored_store.search_documents("restaurationunique", 10)?;
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].id, "note-restore-1");
    assert_eq!(restored_store.integrity_check()?, "ok");
    assert_eq!(restored_store.foreign_key_violations()?, 0);
    Ok(())
}

#[test]
fn restore_refuses_existing_destination_without_modifying_it()
-> Result<(), Box<dyn std::error::Error>> {
    use super::{BackupError, restore_backup};

    let (directory, vault, store) = fixture()?;
    let snapshot = create_backup(&vault, &store, BackupOptions::default(), &[])?;
    let destination = directory.path().join("already-exists");
    fs::create_dir(&destination)?;
    fs::write(destination.join("sentinel.txt"), b"keep this")?;

    assert!(matches!(
        restore_backup(&snapshot.path, &destination, false),
        Err(BackupError::DestinationExists(_))
    ));
    assert_eq!(fs::read(destination.join("sentinel.txt"))?, b"keep this");
    Ok(())
}

#[test]
fn restore_refuses_corrupted_payload_before_creating_destination()
-> Result<(), Box<dyn std::error::Error>> {
    use super::{BackupError, restore_backup};

    let (directory, vault, store) = fixture()?;
    fs::write(vault.root().join("notes.md"), b"original")?;
    let snapshot = create_backup(&vault, &store, BackupOptions::default(), &[])?;
    fs::write(snapshot.path.join("payload/notes.md"), b"tampered")?;
    let destination = directory.path().join("must-not-exist");

    assert!(matches!(
        restore_backup(&snapshot.path, &destination, false),
        Err(BackupError::IntegrityMismatch(_))
    ));
    assert!(!destination.exists());
    Ok(())
}

#[test]
fn restore_rejects_sqlite_payload_that_is_hash_consistent_but_not_a_database()
-> Result<(), Box<dyn std::error::Error>> {
    use super::restore_backup;
    use sha2::{Digest, Sha256};

    let (directory, vault, store) = fixture()?;
    let snapshot = create_backup(&vault, &store, BackupOptions::default(), &[])?;
    let database = snapshot.path.join("payload/.nemo/state.sqlite3");
    fs::write(&database, b"not a sqlite database")?;
    let manifest_path = snapshot.path.join("manifest.json");
    let mut manifest: serde_json::Value = serde_json::from_slice(&fs::read(&manifest_path)?)?;
    let database_entry = manifest["files"]
        .as_array_mut()
        .ok_or("manifest files absent")?
        .iter_mut()
        .find(|entry| entry["path"] == ".nemo/state.sqlite3")
        .ok_or("entrée SQLite absente")?;
    let bytes = fs::read(&database)?;
    database_entry["size_bytes"] = serde_json::Value::from(bytes.len() as u64);
    database_entry["sha256"] = serde_json::Value::String(hex::encode(Sha256::digest(&bytes)));
    let total_bytes = manifest["files"]
        .as_array()
        .ok_or("manifest files absent")?
        .iter()
        .map(|entry| entry["size_bytes"].as_u64().unwrap_or(0))
        .sum::<u64>();
    manifest["total_bytes"] = serde_json::Value::from(total_bytes);
    fs::write(&manifest_path, serde_json::to_vec_pretty(&manifest)?)?;

    let destination = directory.path().join("invalid-db-restore");
    assert!(restore_backup(&snapshot.path, &destination, true).is_err());
    assert!(!destination.exists());
    Ok(())
}

#[test]
fn restore_rejects_manifest_vault_identity_mismatch() -> Result<(), Box<dyn std::error::Error>> {
    use super::{BackupError, restore_backup};

    let (directory, vault, store) = fixture()?;
    let snapshot = create_backup(&vault, &store, BackupOptions::default(), &[])?;
    let manifest_path = snapshot.path.join("manifest.json");
    let mut manifest: serde_json::Value = serde_json::from_slice(&fs::read(&manifest_path)?)?;
    manifest["vault_id"] = serde_json::Value::String("different-vault-identity".to_owned());
    fs::write(&manifest_path, serde_json::to_vec_pretty(&manifest)?)?;

    let destination = directory.path().join("wrong-identity-restore");
    assert!(matches!(
        restore_backup(&snapshot.path, &destination, true),
        Err(BackupError::VaultIdentityMismatch)
    ));
    assert!(!destination.exists());
    Ok(())
}

#[test]
fn restore_rejects_a_missing_destination_parent_without_creating_it()
-> Result<(), Box<dyn std::error::Error>> {
    use super::{BackupError, restore_backup};

    let (directory, vault, store) = fixture()?;
    let snapshot = create_backup(&vault, &store, BackupOptions::default(), &[])?;
    let missing_parent = directory.path().join("missing-parent");
    let destination = missing_parent.join("restored-vault");
    assert!(matches!(
        restore_backup(&snapshot.path, &destination, true),
        Err(BackupError::InvalidDestinationParent(_))
    ));
    assert!(!missing_parent.exists());
    Ok(())
}

#[test]
fn restore_rejects_destination_inside_the_source_snapshot() -> Result<(), Box<dyn std::error::Error>>
{
    use super::{BackupError, restore_backup};

    let (_directory, vault, store) = fixture()?;
    let snapshot = create_backup(&vault, &store, BackupOptions::default(), &[])?;
    let nested_parent = snapshot.path.join("payload");
    let destination = nested_parent.join("nested-restore");
    assert!(matches!(
        restore_backup(&snapshot.path, &destination, true),
        Err(BackupError::DestinationInsideBackup(_))
    ));
    Ok(())
}

#[cfg(unix)]
#[test]
fn restore_refuses_symlink_destination_without_following_it()
-> Result<(), Box<dyn std::error::Error>> {
    use super::{BackupError, restore_backup};
    use std::os::unix::fs::symlink;

    let (directory, vault, store) = fixture()?;
    let snapshot = create_backup(&vault, &store, BackupOptions::default(), &[])?;
    let outside = directory.path().join("outside-restore");
    fs::create_dir(&outside)?;
    fs::write(outside.join("sentinel.txt"), b"untouched")?;
    let destination = directory.path().join("restore-link");
    symlink(&outside, &destination)?;

    assert!(matches!(
        restore_backup(&snapshot.path, &destination, false),
        Err(BackupError::DestinationExists(_))
    ));
    assert_eq!(fs::read(outside.join("sentinel.txt"))?, b"untouched");
    Ok(())
}

#[cfg(unix)]
#[test]
fn restore_refuses_symlink_in_snapshot_payload() -> Result<(), Box<dyn std::error::Error>> {
    use super::{BackupError, restore_backup};
    use std::os::unix::fs::symlink;

    let (directory, vault, store) = fixture()?;
    let snapshot = create_backup(&vault, &store, BackupOptions::default(), &[])?;
    let external = directory.path().join("external-secret.txt");
    fs::write(&external, b"secret")?;
    symlink(&external, snapshot.path.join("payload/linked.txt"))?;
    let destination = directory.path().join("symlink-payload-restore");

    assert!(matches!(
        restore_backup(&snapshot.path, &destination, true),
        Err(BackupError::UnsafeEntry(_))
    ));
    assert!(!destination.exists());
    assert_eq!(fs::read(&external)?, b"secret");
    Ok(())
}

#[cfg(unix)]
#[test]
fn backup_reference_never_follows_a_symlinked_snapshot() -> Result<(), Box<dyn std::error::Error>> {
    use super::{BackupError, resolve_backup_reference};
    use std::os::unix::fs::symlink;

    let (directory, vault, _store) = fixture()?;
    let backups = vault.root().join(".nemo/backups");
    fs::create_dir(&backups)?;
    let outside = directory.path().join("outside-snapshot");
    fs::create_dir(&outside)?;
    let linked_id = "12345678-0000-7000-8000-000000000001";
    symlink(&outside, backups.join(linked_id))?;

    assert!(matches!(
        resolve_backup_reference(&vault, "12345678"),
        Err(BackupError::BackupNotFound(_))
    ));
    Ok(())
}

#[test]
fn backup_use_cases_keep_listing_creation_verification_and_restore_consistent()
-> Result<(), Box<dyn std::error::Error>> {
    let (directory, vault, _store) = fixture()?;
    let app = crate::NemoApp::open(vault.root())?;

    let initial = app.list_backups_use_case(&crate::ListBackupsInput {})?;
    assert!(initial.data.is_empty());

    let created = app.create_backup_use_case(&crate::CreateBackupInput {
        exclude_media: false,
        exclude_sensitive: false,
    })?;
    let listed = app.list_backups_use_case(&crate::ListBackupsInput {})?;
    assert_eq!(listed.data.len(), 1);
    assert_eq!(listed.data[0].backup_id, created.data.backup_id);

    let by_reference = app.verify_backup_use_case(&crate::VerifyBackupInput {
        reference: created.data.backup_id.clone(),
    })?;
    assert_eq!(by_reference.data.backup_id, created.data.backup_id);

    let by_path = app.verify_backup_path_use_case(&crate::VerifyBackupPathInput {
        path: created.data.path.clone(),
    })?;
    assert_eq!(by_path.data.files_checked, created.data.files_count);

    let destination = directory.path().join("restore-prevalidation");
    let restored = crate::NemoApp::restore_backup_use_case(&crate::RestoreBackupInput {
        backup_path: created.data.path,
        destination: destination.clone(),
        dry_run: true,
    })?;
    assert!(restored.data.dry_run);
    assert!(!destination.exists());
    Ok(())
}

#[test]
fn backup_retention_keeps_the_last_verified_snapshot_and_removes_only_verified_excess()
-> Result<(), Box<dyn std::error::Error>> {
    let (_directory, vault, store) = fixture()?;
    let first = create_backup(&vault, &store, BackupOptions::default(), &[])?;
    let second = create_backup(&vault, &store, BackupOptions::default(), &[])?;
    let latest = super::list_backups(&vault)?[0].backup_id.clone();
    let removable = if latest == first.backup_id {
        second.backup_id.as_str()
    } else {
        first.backup_id.as_str()
    };
    let removal_preview = remove_backup(&vault, removable, false)?;
    assert!(!removal_preview.removed);
    assert_eq!(removal_preview.reference, removable);
    assert!(first.path.exists(), "l'aperçu de suppression ne modifie rien");
    let preview = prune_backups(&vault, 1, false)?;
    assert_eq!(preview.retained.len(), 1);
    assert!(preview.candidates.len() == 1);
    assert!(first.path.exists() && second.path.exists(), "l'aperçu ne supprime rien");

    let applied = prune_backups(&vault, 1, true)?;
    assert_eq!(applied.removed.len(), 1);
    assert_eq!(applied.retained.len(), 1);
    let retained_path = vault.root().join(".nemo/backups").join(&applied.retained_verified);
    assert!(retained_path.is_dir());
    assert!(verify_backup(&retained_path).is_ok());
    assert!(remove_backup(&vault, &applied.retained_verified, false).is_err());
    Ok(())
}

#[test]
fn restore_refuses_a_destination_inside_any_vault() -> Result<(), Box<dyn std::error::Error>> {
    let (directory, vault, store) = fixture()?;
    let summary = create_backup(&vault, &store, BackupOptions::default(), &[])?;
    let inside = vault.root().join("sub");
    let error = super::restore_backup(&summary.path, &inside, false)
        .err()
        .ok_or("destination dans le vault acceptée")?;
    assert!(matches!(error, BackupError::DestinationInsideVault { .. }), "{error}");
    assert!(error.to_string().contains("hors de tout vault"), "{error}");
    assert!(!inside.exists());
    super::restore_backup(&summary.path, directory.path().join("restored"), true)?;
    Ok(())
}

#[test]
fn a_backup_is_published_whole_and_abandoned_partials_are_swept()
-> Result<(), Box<dyn std::error::Error>> {
    let (_directory, vault, store) = fixture()?;
    let backups = vault.root().join(".nemo/backups");
    fs::create_dir_all(backups.join(".partial-old/payload"))?;
    fs::write(backups.join(".partial-old.lock"), "")?;

    let summary = create_backup(&vault, &store, BackupOptions::default(), &[])?;
    assert!(summary.path.join("manifest.json").is_file());
    assert!(!backups.join(".partial-old").exists(), "un dossier abandonné est retiré");
    let names: Vec<String> = fs::read_dir(&backups)?
        .map(|entry| entry.map(|entry| entry.file_name().to_string_lossy().into_owned()))
        .collect::<Result<_, _>>()?;
    assert_eq!(names, vec![summary.backup_id.clone()], "aucun reste provisoire : {names:?}");

    // Un dossier dont la commande vit encore n'est ni listé comme valide ni retiré.
    let running = backups.join(".partial-live");
    fs::create_dir_all(&running)?;
    let guard = nemo_fs::lock::try_exclusive(&backups.join(".partial-live.lock"))?
        .ok_or("verrou indisponible")?;
    create_backup(&vault, &store, BackupOptions::default(), &[])?;
    assert!(running.exists());
    let listed = super::list_backups(&vault)?;
    let entry = listed
        .iter()
        .find(|entry| entry.backup_id == ".partial-live")
        .ok_or("dossier provisoire non listé")?;
    assert!(entry.issue.as_deref().is_some_and(|issue| issue.contains("en cours")));
    drop(guard);
    Ok(())
}

fn register_material(
    store: &SqliteStore,
    stored_path: &str,
) -> Result<nemo_domain::Material, Box<dyn std::error::Error>> {
    use nemo_core::{AcademicRepository, MaterialRepository};
    use nemo_domain::{Course, MediaKind, SourceKind};
    let year = store.list_years()?.remove(0);
    let course = Course::new(year.id, "Cours", "cours")?;
    store.create_course(&course)?;
    let material = nemo_domain::Material::new(
        course.id,
        SourceKind::PersonalNote,
        MediaKind::Text,
        "notes.txt",
        stored_path,
        "a".repeat(64),
        5,
        serde_json::json!({}),
    )?;
    store.register_material(&material, None, None)?;
    Ok(material)
}

#[test]
fn backup_accepts_a_removed_document_whose_original_is_gone()
-> Result<(), Box<dyn std::error::Error>> {
    use nemo_core::MaterialRepository;
    let (_directory, vault, store) = fixture()?;
    let material =
        register_material(&store, "academic-years/y/courses/c/materials/n/original.txt")?;
    // `nemo doc remove` supprime le fichier et garde la ligne archivée.
    assert!(store.archive_material(material.id, &chrono::Utc::now())?);
    let summary = create_backup(&vault, &store, BackupOptions::default(), &[])?;
    verify_backup(&summary.path)?;
    Ok(())
}

#[test]
fn backup_keeps_and_reports_an_original_already_lost_in_the_vault()
-> Result<(), Box<dyn std::error::Error>> {
    let (_directory, vault, store) = fixture()?;
    register_material(&store, "academic-years/2026-2027/courses/cours/materials/n/original.txt")?;
    // L'original manque dans le vault lui-même : la sauvegarde se fait et le signale.
    let summary = create_backup(&vault, &store, BackupOptions::default(), &[])?;
    assert_eq!(
        summary.missing_originals,
        ["academic-years/2026-2027/courses/cours/materials/n/original.txt"]
    );
    let verification = verify_backup(&summary.path)?;
    assert_eq!(verification.missing_originals, summary.missing_originals);
    // Une sauvegarde déjà dans cet état (créée par 0.5.2) se restaure en avertissant.
    let target = tempfile::tempdir()?;
    let report = restore_backup(&summary.path, target.path().join("restored"), false)?;
    assert_eq!(report.missing_originals, summary.missing_originals);

    // Le fichier présent : plus aucun avertissement ; sans médias, un original absent
    // n'est pas signalé.
    let material_dir = vault.root().join("academic-years/2026-2027/courses/cours/materials/n");
    fs::create_dir_all(&material_dir)?;
    fs::write(material_dir.join("original.txt"), b"notes")?;
    let summary = create_backup(&vault, &store, BackupOptions::default(), &[])?;
    assert!(summary.missing_originals.is_empty());
    assert!(verify_backup(&summary.path)?.missing_originals.is_empty());
    Ok(())
}

#[test]
fn a_file_present_in_the_vault_but_absent_from_the_copy_is_a_race()
-> Result<(), Box<dyn std::error::Error>> {
    let vault = tempfile::tempdir()?;
    fs::write(vault.path().join("a.txt"), b"x")?;
    let (racing, lost) =
        split_racing_files(vault.path(), vec!["a.txt".to_owned(), "b.txt".to_owned()]);
    assert_eq!(racing, ["a.txt"]);
    assert_eq!(lost, ["b.txt"]);
    Ok(())
}

#[cfg(unix)]
#[test]
fn backup_and_restore_keep_private_files_private() -> Result<(), Box<dyn std::error::Error>> {
    use std::os::unix::fs::PermissionsExt;

    type Entry = (String, u32, bool);
    fn modes(root: &Path) -> Result<Vec<Entry>, Box<dyn std::error::Error>> {
        let mut found = Vec::new();
        let mut pending = vec![root.to_path_buf()];
        while let Some(directory) = pending.pop() {
            for entry in fs::read_dir(&directory)? {
                let path = entry?.path();
                let metadata = fs::symlink_metadata(&path)?;
                found.push((
                    path.display().to_string(),
                    metadata.permissions().mode() & 0o777,
                    metadata.is_dir(),
                ));
                if metadata.is_dir() {
                    pending.push(path);
                }
            }
        }
        Ok(found)
    }

    let (directory, vault, store) = fixture()?;
    let operation = vault.root().join("operations/abc/attempt-1");
    fs::create_dir_all(&operation)?;
    fs::write(operation.join("request.json"), b"{\"prompt\":\"secret\"}")?;
    fs::set_permissions(operation.join("request.json"), fs::Permissions::from_mode(0o600))?;
    // Un document d'origine lisible par tous dans le vault devient privé dans la copie.
    fs::write(vault.root().join("notes.md"), b"cours")?;
    fs::set_permissions(vault.root().join("notes.md"), fs::Permissions::from_mode(0o644))?;

    let summary = create_backup(&vault, &store, BackupOptions::default(), &[])?;
    let backups = summary.path.parent().ok_or("dossier des sauvegardes")?.to_path_buf();
    assert_eq!(fs::metadata(&backups)?.permissions().mode() & 0o777, 0o700);
    assert_eq!(fs::metadata(&summary.path)?.permissions().mode() & 0o777, 0o700);
    for (path, mode, is_dir) in modes(&summary.path)? {
        assert_eq!(mode, if is_dir { 0o700 } else { 0o600 }, "{path}");
    }

    let destination = directory.path().join("restored");
    restore_backup(&summary.path, &destination, false)?;
    assert_eq!(fs::metadata(&destination)?.permissions().mode() & 0o777, 0o700);
    for (path, mode, is_dir) in modes(&destination)? {
        assert_eq!(mode, if is_dir { 0o700 } else { 0o600 }, "{path}");
    }
    Ok(())
}

#[test]
fn backup_error_messages_never_show_the_windows_verbatim_prefix() {
    let verbatim = || std::path::PathBuf::from(r"\\?\C:\vault");
    let errors = [
        BackupError::Io { path: verbatim(), cause: std::io::Error::other("x") },
        BackupError::IncompleteFile(verbatim()),
        BackupError::UnsafeEntry(verbatim()),
        BackupError::SourceChanged(verbatim()),
        BackupError::MissingManifest(verbatim()),
        BackupError::IntegrityMismatch(verbatim()),
        BackupError::DestinationExists(verbatim()),
        BackupError::InvalidDestinationParent(verbatim()),
        BackupError::DestinationInsideBackup(verbatim()),
        BackupError::DestinationInsideVault { destination: verbatim(), vault: verbatim() },
        BackupError::ReservedRestoreEntry(verbatim()),
    ];
    for error in errors {
        let message = error.to_string();
        assert!(!message.contains(r"\\?\"), "{message}");
        assert!(message.contains(r"C:\vault"), "{message}");
    }
}
