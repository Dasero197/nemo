//! Lecture bornée : un tube nommé et un lien symbolique sont refusés sans bloquer.
//!
//! Test à part (son propre binaire) : il lance `mkfifo`, et entre `fork` et `exec` le
//! fils tient une copie des verrous du processus, ce qui retarderait leur libération
//! dans les autres tests du binaire principal.

#![cfg(unix)]

use std::{fs, process::Command};

use nemo_fs::{read_bounded, read_bounded_to_string};

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// Un tube nommé sans écrivain bloquerait l'ouverture : le refus doit venir de
/// l'inspection, avant toute ouverture.
#[test]
fn a_bounded_read_refuses_a_pipe_and_a_symlink_without_blocking() -> TestResult {
    use std::os::unix::fs::symlink;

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
