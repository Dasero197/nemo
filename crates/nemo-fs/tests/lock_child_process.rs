//! Le verrou n'est pas hérité par un processus fils (close-on-exec) : un autre
//! terminal, ou une commande enchaînée, le voit tenu tant que la garde vit.
//!
//! Test à part (son propre binaire) : entre `fork` et `exec`, un fils tient une copie
//! de tous les verrous du processus, ce qui fausserait les autres tests qui en prennent.

use std::{error::Error, path::Path, process::Command};

use nemo_fs::lock::try_exclusive;

const PATH_VAR: &str = "NEMO_TEST_CHILD_LOCK_PATH";
const EXPECT_VAR: &str = "NEMO_TEST_CHILD_LOCK_EXPECT";
const CHILD_TEST: &str = "child_probe_of_the_lock";

type TestResult = Result<(), Box<dyn Error>>;

/// Corps du processus fils : sans la variable de chemin il ne fait rien.
#[test]
fn child_probe_of_the_lock() -> TestResult {
    let Some(path) = std::env::var_os(PATH_VAR) else {
        return Ok(());
    };
    let held = try_exclusive(Path::new(&path))?.is_none();
    assert_eq!(held, std::env::var(EXPECT_VAR)? == "held", "verrou tenu vu par le fils");
    Ok(())
}

fn child_agrees(path: &Path, expected: &str) -> Result<bool, Box<dyn Error>> {
    Ok(Command::new(std::env::current_exe()?)
        .args(["--exact", CHILD_TEST])
        .env(PATH_VAR, path)
        .env(EXPECT_VAR, expected)
        .status()?
        .success())
}

#[test]
fn a_child_process_sees_the_lock_held_then_free() -> TestResult {
    let directory = tempfile::tempdir()?;
    let lock = directory.path().join("test.lock");
    let guard = try_exclusive(&lock)?.ok_or("le verrou libre doit être pris")?;
    assert!(child_agrees(&lock, "held")?, "le fils doit voir le verrou tenu");
    drop(guard);
    assert!(child_agrees(&lock, "free")?, "le fils doit prendre le verrou libre");
    Ok(())
}
