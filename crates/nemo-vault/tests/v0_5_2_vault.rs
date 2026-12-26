//! `nemo-vault.toml` écrit par le vrai binaire Nemo 0.5.2 : le vault s'ouvre.
use std::path::Path;

use nemo_vault::Vault;

#[test]
fn a_vault_initialized_by_0_5_2_opens() -> Result<(), Box<dyn std::error::Error>> {
    let root = tempfile::tempdir()?;
    std::fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/v0_5_2/nemo-vault.toml"),
        root.path().join("nemo-vault.toml"),
    )?;
    let vault = Vault::open(root.path())?;
    assert_eq!(vault.config().timezone, "UTC");
    assert_eq!(vault.config().vault_id, "01a29afe-5d4a-75be-a722-a644eab03a33");
    Ok(())
}
