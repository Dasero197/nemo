//! Plusieurs processus créent la même base au même instant : tous doivent atteindre le
//! mode WAL.
//!
//! Test à part (son propre binaire) : entre `fork` et `exec`, un fils tient une copie de
//! tous les descripteurs du processus, verrous compris, ce qui retarde la libération des
//! verrous que prennent les autres tests du même binaire et les rend instables.

use std::{
    error::Error,
    process::{Command, Stdio},
};

use nemo_fs::sqlite::enable_wal;

const CHILD_VARIABLE: &str = "NEMO_FS_TEST_WAL_CHILD";
const CHILD_TEST: &str = "wal_child_process";

/// Corps des processus enfants du test ci-dessous ; sans variable, il ne fait rien.
#[test]
fn wal_child_process() -> rusqlite::Result<()> {
    let Some(path) = std::env::var_os(CHILD_VARIABLE) else {
        return Ok(());
    };
    let connection = rusqlite::Connection::open(path)?;
    connection.busy_timeout(std::time::Duration::from_secs(10))?;
    enable_wal(&connection)
}

#[test]
fn concurrent_first_creations_in_separate_processes_all_reach_wal_mode()
-> Result<(), Box<dyn Error>> {
    let directory = tempfile::tempdir()?;
    let executable = std::env::current_exe()?;
    for round in 0..3 {
        let path = directory.path().join(format!("registry-{round}.sqlite3"));
        let mut children = Vec::new();
        for _ in 0..8 {
            children.push(
                Command::new(&executable)
                    .args(["--exact", CHILD_TEST, "--test-threads=1"])
                    .env(CHILD_VARIABLE, &path)
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()?,
            );
        }
        for mut child in children {
            assert!(child.wait()?.success(), "un processus a échoué");
        }
    }
    Ok(())
}
