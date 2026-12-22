//! Tests des primitives de fichiers.

use std::{fs, sync::Arc, thread, time::Duration};

use crate::{
    Mode, lock, read_bounded, read_bounded_required, read_bounded_to_string, rename_no_replace,
    replace_file, write_atomic,
};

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
fn replace_file_publishes_a_streamed_file_over_an_existing_one() -> TestResult {
    let directory = tempfile::tempdir()?;
    let destination = directory.path().join("archive.zip");
    let staged = directory.path().join("archive.zip.partial");
    fs::write(&destination, b"ancien")?;
    fs::write(&staged, b"nouveau")?;
    replace_file(&staged, &destination)?;
    assert_eq!(fs::read(&destination)?, b"nouveau");
    assert!(!staged.exists());
    assert!(replace_file(&staged, &destination).is_err(), "source absente : erreur d'E/S");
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

/// Un tube nommé sans écrivain bloquerait l'ouverture : le refus doit venir de
/// l'inspection, avant toute ouverture.
#[cfg(unix)]
#[test]
fn a_bounded_read_refuses_a_pipe_and_a_symlink_without_blocking() -> TestResult {
    use std::{os::unix::fs::symlink, process::Command};

    let directory = tempfile::tempdir()?;
    let pipe = directory.path().join("tube");
    let created = Command::new("mkfifo").arg(&pipe).status()?;
    assert!(created.success(), "mkfifo a échoué");
    let error = read_bounded(&pipe, 64).err().ok_or("un tube doit être refusé")?;
    assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);

    let target = directory.path().join("cible.toml");
    fs::write(&target, b"ok")?;
    let link = directory.path().join("lien.toml");
    symlink(&target, &link)?;
    let error = read_bounded(&link, 64).err().ok_or("un lien symbolique doit être refusé")?;
    assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
    // Un lien cassé est refusé aussi, il ne passe pas pour une absence.
    let broken = directory.path().join("casse.toml");
    symlink(directory.path().join("absent"), &broken)?;
    assert!(read_bounded(&broken, 64).is_err());
    assert!(read_bounded_to_string(&link, 64).is_err());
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

#[test]
fn locking_an_open_file_tells_contention_from_a_taken_lock() -> TestResult {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("open.lock");
    let first =
        fs::OpenOptions::new().read(true).write(true).create(true).truncate(false).open(&path)?;
    let second = fs::OpenOptions::new().read(true).write(true).open(&path)?;
    assert!(lock::try_lock_file(&first)?);
    assert!(!lock::try_lock_file(&second)?);
    assert!(!lock::try_lock_file_shared(&second)?);
    drop(first);
    assert!(lock::try_lock_file(&second)?);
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

#[test]
fn a_move_without_replacement_carries_the_bytes_and_removes_the_source() -> TestResult {
    let directory = tempfile::tempdir()?;
    let from = directory.path().join("from");
    let to = directory.path().join("to");
    fs::write(&from, b"payload")?;
    rename_no_replace(&from, &to)?;
    assert_eq!(fs::read(&to)?, b"payload");
    assert!(!from.exists());
    Ok(())
}

#[test]
fn a_move_never_replaces_an_existing_destination() -> TestResult {
    let directory = tempfile::tempdir()?;
    let from = directory.path().join("from");
    let to = directory.path().join("to");
    fs::write(&from, b"new")?;
    fs::write(&to, b"old")?;
    let error = rename_no_replace(&from, &to).err().ok_or("move must fail")?;
    assert_eq!(error.kind(), std::io::ErrorKind::AlreadyExists);
    assert_eq!(fs::read(&from)?, b"new");
    assert_eq!(fs::read(&to)?, b"old");
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_dangling_symbolic_destination_counts_as_existing() -> TestResult {
    let directory = tempfile::tempdir()?;
    let from = directory.path().join("from");
    let to = directory.path().join("to");
    fs::write(&from, b"new")?;
    std::os::unix::fs::symlink(directory.path().join("nowhere"), &to)?;
    let error = rename_no_replace(&from, &to).err().ok_or("move must fail")?;
    assert_eq!(error.kind(), std::io::ErrorKind::AlreadyExists);
    assert!(from.exists());
    assert!(!directory.path().join("nowhere").exists());
    Ok(())
}

#[test]
fn moving_a_missing_source_reports_not_found_and_creates_nothing() -> TestResult {
    let directory = tempfile::tempdir()?;
    let to = directory.path().join("to");
    let error =
        rename_no_replace(&directory.path().join("absent"), &to).err().ok_or("move must fail")?;
    assert_eq!(error.kind(), std::io::ErrorKind::NotFound);
    assert!(!to.exists());
    Ok(())
}

#[test]
fn moving_a_directory_is_refused() -> TestResult {
    let directory = tempfile::tempdir()?;
    let from = directory.path().join("dir");
    fs::create_dir(&from)?;
    let error =
        rename_no_replace(&from, &directory.path().join("to")).err().ok_or("move must fail")?;
    assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
    assert!(from.is_dir());
    Ok(())
}

#[test]
fn the_copy_fallback_is_exclusive() -> TestResult {
    let directory = tempfile::tempdir()?;
    let from = directory.path().join("from");
    let to = directory.path().join("to");
    fs::write(&from, b"data")?;
    fs::write(&to, b"old")?;
    let error = crate::rename::copy_exclusive(&from, &to).err().ok_or("must fail")?;
    assert_eq!(error.kind(), std::io::ErrorKind::AlreadyExists);
    assert_eq!(fs::read(&to)?, b"old");
    fs::remove_file(&to)?;
    crate::rename::copy_exclusive(&from, &to)?;
    assert_eq!(fs::read(&to)?, b"data");
    assert_eq!(fs::read(&from)?, b"data");
    Ok(())
}

#[cfg(unix)]
#[test]
fn the_copy_fallback_keeps_the_source_permissions() -> TestResult {
    use std::os::unix::fs::PermissionsExt;
    let directory = tempfile::tempdir()?;
    for mode in [0o600, 0o640, 0o755] {
        let from = directory.path().join(format!("from-{mode:o}"));
        let to = directory.path().join(format!("to-{mode:o}"));
        fs::write(&from, b"secret")?;
        fs::set_permissions(&from, fs::Permissions::from_mode(mode))?;
        crate::rename::copy_exclusive(&from, &to)?;
        assert_eq!(fs::metadata(&to)?.permissions().mode() & 0o777, mode);
    }
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_failed_copy_removes_the_partial_destination() -> TestResult {
    let directory = tempfile::tempdir()?;
    let from = directory.path().join("source-dir");
    let to = directory.path().join("to");
    // Lire un dossier échoue après la création de la destination.
    fs::create_dir(&from)?;
    assert!(crate::rename::copy_exclusive(&from, &to).is_err());
    assert!(!to.exists());
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_move_whose_source_cannot_be_removed_rolls_the_destination_back() -> TestResult {
    use std::os::unix::fs::PermissionsExt;
    let directory = tempfile::tempdir()?;
    let locked = directory.path().join("locked");
    fs::create_dir(&locked)?;
    let from = locked.join("from");
    let to = directory.path().join("to");
    fs::write(&from, b"data")?;
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o500))?;
    let outcome = rename_no_replace(&from, &to);
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o700))?;
    if outcome.is_ok() {
        // Exécution avec des droits qui ignorent les modes (root) : rien à vérifier.
        return Ok(());
    }
    assert!(!to.exists());
    assert_eq!(fs::read(&from)?, b"data");
    Ok(())
}

#[test]
fn a_required_read_reports_absence_and_oversize() -> TestResult {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("store.json");
    let missing = read_bounded_required(&path, 8).err().ok_or("absent attendu")?;
    assert_eq!(missing.kind(), std::io::ErrorKind::NotFound);
    fs::write(&path, "123456789")?;
    let oversized = read_bounded_required(&path, 8).err().ok_or("limite attendue")?;
    assert_eq!(oversized.kind(), std::io::ErrorKind::InvalidData);
    fs::write(&path, "12345678")?;
    assert_eq!(read_bounded_required(&path, 8)?, b"12345678");
    Ok(())
}
