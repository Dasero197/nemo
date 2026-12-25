//! Empreintes cryptographiques et vérification de fichiers.

use nemo_fs::ReadablePath;
use serde::{Deserialize, Serialize};
use sha1::Sha1;
use sha2::{Digest as _, Sha256};
use std::fmt;
use std::fs::File;
use std::io::Read;
use std::path::Path;

use crate::error::{DepsError, ErrorKind, Result};

/// Algorithme d'empreinte.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DigestAlgorithm {
    Sha256,
    /// SHA-1 d'un blob Git (`blob <taille>\0` + contenu). Réservé aux fichiers
    /// dont la source ne publie que cette identité.
    GitBlobSha1,
}

/// Empreinte attendue, en hexadécimal minuscule.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Digest {
    pub algorithm: DigestAlgorithm,
    pub hex: String,
}

impl Digest {
    /// Empreinte SHA-256 validée.
    pub fn sha256(hex: &str) -> Result<Self> {
        Self::parse_hex(DigestAlgorithm::Sha256, hex, 64)
    }

    /// Empreinte SHA-1 de blob Git validée.
    pub fn git_blob_sha1(hex: &str) -> Result<Self> {
        Self::parse_hex(DigestAlgorithm::GitBlobSha1, hex, 40)
    }

    /// Lit `sha256:<hex>` (format du champ `digest` de GitHub).
    pub fn parse_prefixed(value: &str) -> Result<Self> {
        match value.split_once(':') {
            Some(("sha256", hex)) => Self::sha256(hex),
            _ => Err(DepsError::new(
                ErrorKind::IntegrityUnavailable,
                format!("empreinte publiée dans un format non pris en charge : {value}"),
            )),
        }
    }

    fn parse_hex(algorithm: DigestAlgorithm, hex: &str, length: usize) -> Result<Self> {
        let normalized = hex.trim().to_ascii_lowercase();
        if normalized.len() != length || !normalized.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(DepsError::new(
                ErrorKind::IntegrityUnavailable,
                format!("empreinte invalide : {hex}"),
            ));
        }
        Ok(Self { algorithm, hex: normalized })
    }
}

impl fmt::Display for Digest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let prefix = match self.algorithm {
            DigestAlgorithm::Sha256 => "sha256",
            DigestAlgorithm::GitBlobSha1 => "git-sha1",
        };
        write!(formatter, "{prefix}:{}", self.hex)
    }
}

/// Calcul incrémental d'une empreinte pendant un transfert.
pub enum Hasher {
    Sha256(Sha256),
    GitBlobSha1(Sha1),
}

impl Hasher {
    /// Prépare le calcul. Pour un blob Git, la taille totale doit être connue.
    pub fn new(algorithm: DigestAlgorithm, total_size: Option<u64>) -> Result<Self> {
        match algorithm {
            DigestAlgorithm::Sha256 => Ok(Self::Sha256(Sha256::new())),
            DigestAlgorithm::GitBlobSha1 => {
                let size = total_size.ok_or_else(|| {
                    DepsError::new(
                        ErrorKind::IntegrityUnavailable,
                        "une empreinte de blob Git exige la taille du fichier",
                    )
                })?;
                let mut hasher = Sha1::new();
                hasher.update(format!("blob {size}\0").as_bytes());
                Ok(Self::GitBlobSha1(hasher))
            }
        }
    }

    pub fn update(&mut self, bytes: &[u8]) {
        match self {
            Self::Sha256(hasher) => hasher.update(bytes),
            Self::GitBlobSha1(hasher) => hasher.update(bytes),
        }
    }

    #[must_use]
    pub fn finish(self) -> String {
        match self {
            Self::Sha256(hasher) => hex::encode(hasher.finalize()),
            Self::GitBlobSha1(hasher) => hex::encode(hasher.finalize()),
        }
    }
}

/// Empreinte d'un fichier existant.
pub fn hash_file(path: &Path, algorithm: DigestAlgorithm) -> Result<String> {
    let mut file = File::open(path)
        .map_err(|error| DepsError::io(format!("ouverture de {}", path.readable()), &error))?;
    let size = file
        .metadata()
        .map_err(|error| DepsError::io(format!("lecture de {}", path.readable()), &error))?
        .len();
    let mut hasher = Hasher::new(algorithm, Some(size))?;
    let mut buffer = vec![0_u8; 1024 * 1024];
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|error| DepsError::io(format!("lecture de {}", path.readable()), &error))?;
        if read == 0 {
            break;
        }
        hasher.update(buffer.get(..read).unwrap_or_default());
    }
    Ok(hasher.finish())
}

/// Vérifie la taille et l'empreinte d'un fichier.
pub fn verify_file(path: &Path, expected: &Digest, expected_size: Option<u64>) -> Result<()> {
    if let Some(size) = expected_size {
        let actual = std::fs::symlink_metadata(path)
            .map_err(|error| DepsError::io(format!("lecture de {}", path.readable()), &error))?
            .len();
        if actual != size {
            return Err(DepsError::new(
                ErrorKind::IntegrityMismatch,
                format!("{} : taille {actual} au lieu de {size} octets", path.readable()),
            ));
        }
    }
    let actual = hash_file(path, expected.algorithm)?;
    if actual != expected.hex {
        return Err(DepsError::new(
            ErrorKind::IntegrityMismatch,
            format!("{} : empreinte inattendue (attendue {expected})", path.readable()),
        ));
    }
    Ok(())
}

/// Lit une empreinte dans un fichier de sommes au format `sha256sum`
/// (`<hex>  <nom>` ou `<hex> *<nom>`).
pub fn digest_from_checksums(contents: &str, file_name: &str) -> Result<Digest> {
    let mut found = None;
    for line in contents.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((hex, name)) = line.split_once(char::is_whitespace) else {
            continue;
        };
        let name = name.trim_start().trim_start_matches('*');
        if name == file_name {
            if found.is_some() {
                return Err(DepsError::new(
                    ErrorKind::IntegrityUnavailable,
                    format!("{file_name} apparaît plusieurs fois dans le fichier de sommes"),
                ));
            }
            found = Some(Digest::sha256(hex)?);
        }
    }
    found.ok_or_else(|| {
        DepsError::new(
            ErrorKind::IntegrityUnavailable,
            format!("{file_name} est absent du fichier de sommes publié"),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn digests_are_validated_and_normalized() -> Result<()> {
        let digest = Digest::parse_prefixed(
            "sha256:A6D077D0A95EED5A2EBA715B2DAE06BE954F624CCBF85758A03F389DED33118C",
        )?;
        assert_eq!(digest.hex, "a6d077d0a95eed5a2eba715b2dae06be954f624ccbf85758a03f389ded33118c");
        assert!(Digest::sha256("abc").is_err());
        assert!(Digest::parse_prefixed("md5:abc").is_err());
        Ok(())
    }

    #[test]
    fn git_blob_sha1_matches_git_hash_object() -> Result<()> {
        // `printf 'hello\n' | git hash-object --stdin`
        let mut hasher = Hasher::new(DigestAlgorithm::GitBlobSha1, Some(6))?;
        hasher.update(b"hello\n");
        assert_eq!(hasher.finish(), "ce013625030ba8dba906f756967f9e9ca394464a");
        Ok(())
    }

    #[test]
    fn checksum_files_are_parsed_strictly() -> Result<()> {
        let sums = "\
65303c49aa00000000000000000000000000000000000000000000000000f72f  nemo-worker-linux.tar.gz
26c05536bb00000000000000000000000000000000000000000000000000096f *nemo-worker-macos.tar.gz
";
        assert_eq!(
            digest_from_checksums(sums, "nemo-worker-macos.tar.gz")?.hex,
            "26c05536bb00000000000000000000000000000000000000000000000000096f"
        );
        let missing = digest_from_checksums(sums, "autre.zip").map_err(|error| error.kind);
        assert_eq!(missing, Err(ErrorKind::IntegrityUnavailable));
        let duplicated = format!("{sums}{sums}");
        assert!(digest_from_checksums(&duplicated, "nemo-worker-linux.tar.gz").is_err());
        Ok(())
    }

    #[test]
    fn file_verification_detects_size_and_content_changes() -> Result<()> {
        let directory = tempfile::tempdir().map_err(|error| DepsError::io("tempdir", &error))?;
        let path = directory.path().join("fichier");
        std::fs::write(&path, b"hello\n").map_err(|error| DepsError::io("écriture", &error))?;
        let good =
            Digest::sha256("5891b5b522d5df086d0ff0b110fbd9d21bb4fc7163af34d08286a2e846f6be03")?;
        verify_file(&path, &good, Some(6))?;
        assert_eq!(
            verify_file(&path, &good, Some(7)).map_err(|e| e.kind),
            Err(ErrorKind::IntegrityMismatch)
        );
        let bad = Digest::sha256(&"0".repeat(64))?;
        assert_eq!(
            verify_file(&path, &bad, None).map_err(|e| e.kind),
            Err(ErrorKind::IntegrityMismatch)
        );
        Ok(())
    }
}
