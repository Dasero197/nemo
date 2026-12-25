//! `defaults.toml` écrit par le vrai binaire Nemo 0.5.2 (`config asr set-language`,
//! `config asr local set-timeout`) : relu et réécrit sans perte par le toml actuel.
use std::{fs, path::Path};

use nemo_config::{DefaultsRegistry, load_user_defaults};

type TestResult = Result<(), Box<dyn std::error::Error>>;

const FIXTURE: &str = "tests/fixtures/v0_5_2/defaults.toml";

fn fixture_copy() -> Result<(tempfile::TempDir, std::path::PathBuf), Box<dyn std::error::Error>> {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join(FIXTURE);
    let contents = fs::read_to_string(source)?;
    #[cfg(windows)]
    let contents = contents.replace("/home/test/vault", r"C:\\home\\test\\vault");
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("defaults.toml");
    fs::write(&path, contents)?;
    Ok((directory, path))
}

#[test]
fn defaults_written_by_0_5_2_load_and_validate() -> TestResult {
    let (_directory, path) = fixture_copy()?;
    let registry = load_user_defaults(&path)?;
    assert_eq!(registry.schema_version, DefaultsRegistry::CURRENT_SCHEMA_VERSION);
    assert_eq!(registry.values.get("asr.language").map(String::as_str), Some("fr"));
    assert_eq!(registry.values.get("asr.timeout_seconds").map(String::as_str), Some("3600"));
    assert_eq!(registry.values.len(), 3);
    Ok(())
}

#[test]
fn defaults_from_0_5_2_are_rewritten_without_loss() -> TestResult {
    let (_directory, path) = fixture_copy()?;
    #[cfg(not(windows))]
    let original = std::fs::read_to_string(&path)?;
    let registry = load_user_defaults(&path)?;
    // Même sérialisation que `nemo config defaults set` : le texte 0.5.2 est reproduit tel quel.
    let rewritten = toml::to_string_pretty(&registry)?;
    #[cfg(not(windows))]
    assert_eq!(rewritten, original);
    #[cfg(windows)]
    assert!(rewritten.contains("vault.path = 'C:\\home\\test\\vault'"));
    let reread: DefaultsRegistry = toml::from_str(&rewritten)?;
    assert_eq!(reread, registry);
    Ok(())
}
