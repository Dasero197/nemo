//! Base SQLite produite par le vrai binaire Nemo 0.5.2 (vault initialisé, une année,
//! un cours « Compatibilité », une séance et un document texte). Cette version doit
//! l'ouvrir, la migrer, relire ses données et en faire une sauvegarde cohérente avec
//! le rusqlite actuel.
use std::path::{Path, PathBuf};

use nemo_core::AcademicRepository;
use nemo_store::SqliteStore;

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// Décompresse la base de 0.5.2 dans un dossier de test et rend son chemin.
fn database_of_0_5_2(directory: &Path) -> Result<PathBuf, Box<dyn std::error::Error>> {
    let compressed =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/v0_5_2/state.sqlite3.zst");
    let bytes = zstd::stream::decode_all(std::fs::File::open(compressed)?)?;
    assert!(bytes.starts_with(b"SQLite format 3\0"), "l'image décompressée n'est pas SQLite");
    let path = directory.join(".nemo").join("state.sqlite3");
    std::fs::create_dir_all(path.parent().ok_or("dossier parent")?)?;
    std::fs::write(&path, bytes)?;
    Ok(path)
}

#[test]
fn a_database_from_0_5_2_opens_migrates_and_keeps_its_data() -> TestResult {
    let directory = tempfile::tempdir()?;
    let path = database_of_0_5_2(directory.path())?;
    let store = SqliteStore::open_or_create(&path)?;

    let years = store.list_years()?;
    assert_eq!(years.len(), 1);
    assert_eq!(years[0].label, "2026-2027");
    let courses = store.list_courses(None)?;
    assert_eq!(courses.len(), 1);
    assert_eq!(courses[0].name, "Compatibilité");
    assert_eq!(store.list_sessions(None)?.len(), 1);

    // Une deuxième ouverture n'a plus rien à migrer et retrouve les mêmes données.
    drop(store);
    let reopened = SqliteStore::open_or_create(&path)?;
    assert_eq!(reopened.list_courses(None)?.len(), 1);
    Ok(())
}

#[test]
fn a_database_from_0_5_2_can_be_backed_up_and_the_copy_opens() -> TestResult {
    let directory = tempfile::tempdir()?;
    let path = database_of_0_5_2(directory.path())?;
    let store = SqliteStore::open_or_create(&path)?;
    let backup = directory.path().join("sauvegarde").join("state.sqlite3");
    store.backup_to(&backup)?;
    let copy = SqliteStore::open_or_create(&backup)?;
    assert_eq!(copy.list_years()?.len(), 1);
    assert_eq!(copy.list_courses(None)?.len(), 1);
    Ok(())
}
