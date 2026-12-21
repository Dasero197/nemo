//! Tests des primitives de fichiers.

use std::{fs, sync::Arc, thread, time::Duration};

use crate::{Mode, lock, read_bounded, read_bounded_to_string, write_atomic};

type TestResult = Result<(), Box<dyn std::error::Error>>;

#[test]
fn an_atomic_write_round_trips_and_replaces_the_previous_content() -> TestResult {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("state.toml");
    write_atomic(&path, b"premier", Mode::Private)?;
    write_atomic(&path, b"second", Mode::Private)?;
    assert_eq!(read_bounded(&path, 64)?.as_deref(), Some(&b"second"[..]));
    assert_eq!(leftover_temporaries(directory.path())?, 0);
    Ok(())
}

#[test]
fn concurrent_writers_never_publish_a_mixed_file() -> TestResult {
    let directory = tempfile::tempdir()?;
    let path = Arc::new(directory.path().join("registry.toml"));
    let payloads: Vec<Vec<u8>> =
        (0..8_u8).map(|writer| vec![b'a' + writer; 64 * 1024]).collect::<Vec<_>>();
    let payloads = Arc::new(payloads);
    let handles = (0..8)
        .map(|writer| {
            let path = Arc::clone(&path);
            let payloads = Arc::clone(&payloads);
            thread::spawn(move || -> std::io::Result<()> {
                for _ in 0..50 {
                    write_atomic(&path, &payloads[writer], Mode::Private)?;
                }
                Ok(())
            })
        })
        .collect::<Vec<_>>();
    for handle in handles {
        handle.join().map_err(|_| "un écrivain a paniqué")??;
    }
    let published = read_bounded(&path, 1024 * 1024)?.ok_or("fichier absent")?;
    assert!(payloads.iter().any(|payload| payload == &published), "contenu mélangé");
    assert_eq!(leftover_temporaries(directory.path())?, 0);
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_private_file_is_readable_by_its_owner_only() -> TestResult {
    use std::os::unix::fs::PermissionsExt;
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("providers.toml");
    write_atomic(&path, b"x", Mode::Private)?;
    assert_eq!(fs::metadata(&path)?.permissions().mode() & 0o777, 0o600);
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_symbolic_destination_is_refused_and_its_target_untouched() -> TestResult {
    let directory = tempfile::tempdir()?;
    let target = directory.path().join("ailleurs.txt");
    fs::write(&target, b"intact")?;
    let link = directory.path().join("config.toml");
    std::os::unix::fs::symlink(&target, &link)?;
    assert!(write_atomic(&link, b"pirate", Mode::Private).is_err());
    assert_eq!(fs::read(&target)?, b"intact");
    assert!(read_bounded(&link, 64).is_err());
    Ok(())
}

#[test]
fn a_directory_destination_is_refused() -> TestResult {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("dossier");
    fs::create_dir(&path)?;
    assert!(write_atomic(&path, b"x", Mode::Shared).is_err());
    assert!(read_bounded(&path, 64).is_err());
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_failed_write_leaves_no_temporary_file() -> TestResult {
    use std::os::unix::fs::PermissionsExt;
    let directory = tempfile::tempdir()?;
    let locked = directory.path().join("lecture-seule");
    fs::create_dir(&locked)?;
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o500))?;
    let result = write_atomic(&locked.join("state.toml"), b"x", Mode::Private);
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o700))?;
    // Sous root, le dossier reste inscriptible : seul le nettoyage compte alors.
    if result.is_err() {
        assert_eq!(leftover_temporaries(&locked)?, 0);
    }
    Ok(())
}

#[test]
fn a_bounded_read_refuses_oversized_files_and_reports_absence() -> TestResult {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("gros.toml");
    assert!(read_bounded(&path, 8)?.is_none());
    fs::write(&path, b"0123456789")?;
    assert!(read_bounded(&path, 8).is_err());
    assert_eq!(read_bounded(&path, 10)?.map(|bytes| bytes.len()), Some(10));
    Ok(())
}

#[test]
fn a_text_read_refuses_invalid_utf8() -> TestResult {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("binaire");
    fs::write(&path, [0xff, 0xfe])?;
    assert!(read_bounded_to_string(&path, 8).is_err());
    fs::write(&path, "état")?;
    assert_eq!(read_bounded_to_string(&path, 8)?.as_deref(), Some("état"));
    Ok(())
}

#[test]
fn an_exclusive_lock_excludes_a_second_holder_until_released() -> TestResult {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join(".providers.lock");
    let first = lock::try_exclusive(&path)?.ok_or("premier verrou refusé")?;
    assert!(lock::try_exclusive(&path)?.is_none());
    assert!(lock::try_shared(&path)?.is_none());
    assert!(lock::exclusive_waiting(&path, Duration::from_millis(120))?.is_none());
    drop(first);
    assert!(lock::try_exclusive(&path)?.is_some());
    Ok(())
}

#[test]
fn shared_locks_coexist_and_exclude_an_exclusive_holder() -> TestResult {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("model.lock");
    let reader = lock::try_shared(&path)?.ok_or("verrou partagé refusé")?;
    let second_reader = lock::try_shared(&path)?.ok_or("second verrou partagé refusé")?;
    assert!(lock::try_exclusive(&path)?.is_none());
    drop((reader, second_reader));
    assert!(lock::try_exclusive(&path)?.is_some());
    Ok(())
}

fn leftover_temporaries(directory: &std::path::Path) -> std::io::Result<usize> {
    Ok(fs::read_dir(directory)?
        .filter_map(Result::ok)
        .filter(|entry| entry.file_name().to_string_lossy().ends_with(".partial"))
        .count())
}

#[test]
fn available_space_is_reported_for_an_existing_directory() -> std::io::Result<()> {
    let dir = tempfile::tempdir()?;
    assert!(crate::available_space(dir.path())? > 0);
    Ok(())
}

#[test]
fn available_space_near_uses_the_nearest_existing_ancestor() -> std::io::Result<()> {
    let dir = tempfile::tempdir()?;
    let missing = dir.path().join("pas/encore/créé");
    assert!(crate::available_space(&missing).is_err());
    assert!(crate::available_space_near(&missing)? > 0);
    Ok(())
}
