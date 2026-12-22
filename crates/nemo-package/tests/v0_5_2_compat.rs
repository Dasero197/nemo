//! Packages produits par le vrai binaire Nemo 0.5.2 (`nemo export course`, cours
//! « Compatibilité », un document texte) : cette version doit les relire, avec
//! age et zstd actuels, et retrouver les codes de contrôle annoncés à l'époque.
use std::path::{Path, PathBuf};

use nemo_package::{PackageReader, SecretString, check_code, is_encrypted, sha256_file};

type TestResult = Result<(), Box<dyn std::error::Error>>;

const PASSPHRASE: &str = "phrase-de-test-compat";
/// Code de contrôle affiché par `nemo import inspect` sous 0.5.2.
const ENCRYPTED_CHECK_CODE: &str = "FSAW-QMK3-MAF6-KX4F";
const PLAIN_CHECK_CODE: &str = "KPEX-T21D-XP7K-0E6G";

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/v0_5_2").join(name)
}

fn no_progress() -> impl FnMut(nemo_package::PackageProgress) -> bool {
    |_| true
}

#[test]
fn an_encrypted_package_from_0_5_2_opens_with_its_passphrase_and_keeps_its_check_code() -> TestResult
{
    let path = fixture("course-encrypted.nemo-pack");
    assert!(is_encrypted(&path)?);
    assert_eq!(check_code(&sha256_file(&path)?.0), ENCRYPTED_CHECK_CODE);

    let wrong =
        PackageReader::open(&path)?.with_passphrase(Some(SecretString::from("autre".to_owned())));
    assert!(wrong.manifest().is_err());

    let reader = PackageReader::open(&path)?
        .with_passphrase(Some(SecretString::from(PASSPHRASE.to_owned())));
    let (manifest, records) = reader.records()?;
    assert_eq!(manifest.created_by.version, "0.5.2");
    assert_eq!(manifest.scope.kind, "course");
    assert_eq!(manifest.scope.label.as_deref(), Some("Compatibilité"));
    // Un cours, une séance, un document, son entrée d'index et le lien séance-document.
    assert_eq!(records.len(), 5);
    let verified = reader.verify(&mut no_progress())?;
    assert_eq!(check_code(&verified.sha256), ENCRYPTED_CHECK_CODE);

    let staging = tempfile::tempdir()?;
    let extracted = reader.extract(staging.path(), &mut no_progress())?;
    assert_eq!(extracted.package.records.len(), 5);
    Ok(())
}

#[test]
fn a_plain_package_from_0_5_2_verifies_and_extracts() -> TestResult {
    let path = fixture("course-plain.nemo-pack");
    assert!(!is_encrypted(&path)?);
    assert_eq!(check_code(&sha256_file(&path)?.0), PLAIN_CHECK_CODE);
    let reader = PackageReader::open(&path)?;
    assert_eq!(reader.manifest()?.created_by.version, "0.5.2");
    reader.verify(&mut no_progress())?;
    let staging = tempfile::tempdir()?;
    let extracted = reader.extract(staging.path(), &mut no_progress())?;
    assert_eq!(extracted.package.records.len(), 5);
    Ok(())
}
