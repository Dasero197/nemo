//! Lecture sûre d'un package non fiable : inspection, vérification et extraction.
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::{self, BufReader, Read, Write},
    path::{Path, PathBuf},
};

use crate::{
    PackageError, PackagePhase, PackageProgress, PackageResult, ProgressFn,
    compression::LONG_WINDOW_LOG,
    crypto::{SecretString, is_encrypted, plaintext},
    hash::{HashingReader, sha256_bytes},
    manifest::{MANIFEST_PATH, PackageManifest},
    record::{PackageRecord, validate_records},
};

/// Limites de sûreté appliquées à la lecture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReadLimits {
    pub max_manifest_bytes: u64,
    pub max_record_set_bytes: u64,
    /// Volume cumulé des enregistrements : ils sont tous gardés en mémoire.
    pub max_records_total_bytes: u64,
    pub max_entries: usize,
    pub max_entry_bytes: u64,
    pub max_total_bytes: u64,
}

/// Choix des contenus à extraire, fait une fois tous les enregistrements lus (ils
/// précèdent les contenus dans l'archive) : renvoie les SHA-256 à écrire. Les autres
/// contenus sont lus et vérifiés sans être écrits.
pub type BlobSelector<'a> =
    &'a mut dyn FnMut(&PackageManifest, &[PackageRecord]) -> PackageResult<BTreeSet<String>>;

/// Remplissage nul admis après la fin tar (les outils tar en ajoutent quelques blocs).
const MAX_TRAILING_PADDING_BYTES: usize = 1024 * 1024;

impl Default for ReadLimits {
    fn default() -> Self {
        Self {
            max_manifest_bytes: 64 << 20,
            max_record_set_bytes: 256 << 20,
            max_records_total_bytes: 384 << 20,
            max_entries: 2_000_000,
            max_entry_bytes: 64 << 30,
            max_total_bytes: 512 << 30,
        }
    }
}

/// Package entièrement lu et vérifié (contenus non conservés).
#[derive(Debug, Clone, PartialEq)]
pub struct VerifiedPackage {
    pub manifest: PackageManifest,
    pub records: Vec<PackageRecord>,
    /// SHA-256 de l'archive elle-même.
    pub sha256: String,
    pub compressed_bytes: u64,
}

/// Package vérifié et extrait dans un répertoire de travail.
#[derive(Debug, Clone, PartialEq)]
pub struct ExtractedPackage {
    pub root: PathBuf,
    pub package: VerifiedPackage,
}

impl ExtractedPackage {
    /// Chemin extrait d'un contenu déclaré par le manifeste.
    #[must_use]
    pub fn blob_path(&self, sha256: &str) -> Option<PathBuf> {
        self.package
            .manifest
            .blobs
            .iter()
            .find(|blob| blob.sha256 == sha256)
            .map(|blob| self.root.join(blob.path()))
    }

    /// Relit une extraction déjà faite (reprise d'un import interrompu) : manifeste et
    /// enregistrements sont revérifiés ; les contenus le seront à leur copie.
    pub fn reopen(root: &Path, sha256: &str, compressed_bytes: u64) -> PackageResult<Self> {
        let manifest: PackageManifest =
            serde_json::from_slice(&fs::read(root.join(MANIFEST_PATH))?)?;
        manifest.validate()?;
        let mut records = Vec::new();
        for set in &manifest.record_sets {
            let bytes = fs::read(root.join(set.path()))?;
            if sha256_bytes(&bytes) != set.sha256 {
                return Err(PackageError::integrity("extraction de travail altérée"));
            }
            records.extend(parse_record_set(&bytes, &set.entity_type)?);
        }
        validate_records(&manifest, &records)?;
        Ok(Self {
            root: root.to_path_buf(),
            package: VerifiedPackage {
                manifest,
                records,
                sha256: sha256.to_owned(),
                compressed_bytes,
            },
        })
    }
}

/// Lecteur d'un fichier `.nemo-pack`.
#[derive(Debug, Clone)]
pub struct PackageReader {
    path: PathBuf,
    limits: ReadLimits,
    passphrase: Option<SecretString>,
}

enum Expected {
    RecordSet { entity_type: String, sha256: String, size: u64 },
    Blob { sha256: String, size: u64 },
}

impl PackageReader {
    /// Ouvre un package avec les limites par défaut.
    pub fn open(path: &Path) -> PackageResult<Self> {
        Self::with_limits(path, ReadLimits::default())
    }

    /// Ouvre un package avec des limites explicites.
    pub fn with_limits(path: &Path, limits: ReadLimits) -> PackageResult<Self> {
        if !fs::symlink_metadata(path)?.is_file() {
            return Err(PackageError::invalid("le package doit être un fichier régulier"));
        }
        Ok(Self { path: path.to_path_buf(), limits, passphrase: None })
    }

    /// Phrase secrète d'un package chiffré.
    #[must_use]
    pub fn with_passphrase(mut self, passphrase: Option<SecretString>) -> Self {
        self.passphrase = passphrase;
        self
    }

    /// Le package est-il chiffré par phrase secrète ?
    pub fn is_encrypted(&self) -> PackageResult<bool> {
        is_encrypted(&self.path)
    }

    /// Comme [`Self::is_encrypted`], mais refuse d'emblée un fichier qui n'est ni
    /// un package chiffré ni une archive zstd : le décodeur ne produit alors que
    /// des messages de bibliothèque.
    fn checked_encryption(&self) -> PackageResult<bool> {
        if self.is_encrypted()? {
            return Ok(true);
        }
        let mut head = [0_u8; 4];
        let mut file = File::open(&self.path)?;
        let mut read = 0;
        while read < head.len() {
            let count = file.read(&mut head[read..])?;
            if count == 0 {
                break;
            }
            read = read.saturating_add(count);
        }
        if read == 0 {
            return Err(PackageError::invalid(
                "le fichier est vide ; récupère à nouveau le package, ou produis-en un avec `nemo export`",
            ));
        }
        let zstd_frame = read == head.len()
            && (head == ZSTD_MAGIC || (head[0] & 0xF0 == 0x50 && head[1..] == ZSTD_SKIPPABLE_TAIL));
        if !zstd_frame {
            return Err(PackageError::invalid(
                "ce fichier n'est pas un package Nemo ; un package est un fichier `.nemo-pack` produit par `nemo export`",
            ));
        }
        Ok(false)
    }

    /// Lit seulement le manifeste (première entrée) : rapide, sans vérifier les contenus.
    pub fn manifest(&self) -> PackageResult<PackageManifest> {
        let encrypted = self.checked_encryption()?;
        let read = || {
            let input = BufReader::new(File::open(&self.path)?);
            let plain = plaintext(input, encrypted, self.passphrase.as_ref())?;
            let mut decoder = zstd::stream::read::Decoder::new(plain)?;
            decoder.window_log_max(LONG_WINDOW_LOG)?;
            let mut archive = tar::Archive::new(decoder);
            let mut entries = archive.entries()?.raw(true);
            self.read_manifest(&mut entries)
        };
        read().map_err(|error| tampered(error, encrypted))
    }

    /// Lit le manifeste et les enregistrements, qui précèdent les contenus dans
    /// l'archive : la lecture s'arrête avant le premier contenu. Rapide même pour un
    /// gros package ; les contenus ne sont ni lus ni vérifiés.
    pub fn records(&self) -> PackageResult<(PackageManifest, Vec<PackageRecord>)> {
        let encrypted = self.checked_encryption()?;
        let read = || {
            let input = BufReader::new(File::open(&self.path)?);
            let plain = plaintext(input, encrypted, self.passphrase.as_ref())?;
            let mut decoder = zstd::stream::read::Decoder::new(plain)?;
            decoder.window_log_max(LONG_WINDOW_LOG)?;
            let mut archive = tar::Archive::new(decoder);
            let mut entries = archive.entries()?.raw(true);
            let manifest = self.read_manifest(&mut entries)?;
            let mut expected = manifest
                .record_sets
                .iter()
                .map(|set| (set.path(), set))
                .collect::<BTreeMap<_, _>>();
            let mut records = Vec::new();
            while !expected.is_empty() {
                let mut entry = entries.next().ok_or_else(|| {
                    PackageError::integrity("enregistrements absents de l'archive")
                })??;
                let path = String::from_utf8(entry.path_bytes().into_owned())
                    .map_err(|_| PackageError::invalid("nom d'entrée non UTF-8"))?;
                let set = expected.remove(&path).ok_or_else(|| {
                    PackageError::invalid("les enregistrements doivent précéder les contenus")
                })?;
                check_entry(&entry, &path)?;
                if entry.header().size()? != set.size || entry.size() != set.size {
                    return Err(PackageError::integrity("taille d'entrée différente du manifeste"));
                }
                let mut bytes = Vec::with_capacity(usize::try_from(set.size).unwrap_or(0));
                (&mut entry).take(set.size).read_to_end(&mut bytes)?;
                if bytes.len() as u64 != set.size || sha256_bytes(&bytes) != set.sha256 {
                    return Err(PackageError::integrity("enregistrements altérés"));
                }
                records.extend(parse_record_set(&bytes, &set.entity_type)?);
            }
            validate_records(&manifest, &records)?;
            Ok((manifest, records))
        };
        read().map_err(|error| tampered(error, encrypted))
    }

    /// Lit toute l'archive et vérifie chaque entrée, sans rien écrire.
    pub fn verify(&self, progress: ProgressFn<'_>) -> PackageResult<VerifiedPackage> {
        let encrypted = self.checked_encryption()?;
        self.scan(None, None, progress, encrypted).map_err(|error| tampered(error, encrypted))
    }

    /// Vérifie et extrait dans `staging`, répertoire existant et vide. En cas d'échec, ce
    /// qui a été écrit dans `staging` est retiré.
    pub fn extract(
        &self,
        staging: &Path,
        progress: ProgressFn<'_>,
    ) -> PackageResult<ExtractedPackage> {
        self.extract_with(staging, None, progress)
    }

    /// Comme [`Self::extract`], mais n'écrit que les contenus choisis par `select` ;
    /// toute l'archive reste lue et vérifiée. Les contenus non choisis sont absents de
    /// `staging` : seul l'appelant sait qu'il n'en aura pas besoin.
    pub fn extract_selected(
        &self,
        staging: &Path,
        select: BlobSelector<'_>,
        progress: ProgressFn<'_>,
    ) -> PackageResult<ExtractedPackage> {
        self.extract_with(staging, Some(select), progress)
    }

    fn extract_with(
        &self,
        staging: &Path,
        select: Option<BlobSelector<'_>>,
        progress: ProgressFn<'_>,
    ) -> PackageResult<ExtractedPackage> {
        if fs::read_dir(staging)?.next().is_some() {
            return Err(PackageError::invalid("le répertoire d'extraction doit être vide"));
        }
        let encrypted = self.checked_encryption()?;
        match self
            .scan(Some(staging), select, progress, encrypted)
            .map_err(|error| tampered(error, encrypted))
        {
            Ok(package) => Ok(ExtractedPackage { root: staging.to_path_buf(), package }),
            Err(error) => {
                for leftover in ["manifest.json", "records", "blobs"] {
                    let path = staging.join(leftover);
                    let _ = if path.is_dir() {
                        fs::remove_dir_all(&path)
                    } else {
                        fs::remove_file(&path)
                    };
                }
                Err(error)
            }
        }
    }

    fn read_manifest<R: Read>(
        &self,
        entries: &mut tar::Entries<'_, R>,
    ) -> PackageResult<PackageManifest> {
        let mut entry = entries.next().ok_or_else(|| PackageError::invalid("archive vide"))??;
        check_entry(&entry, MANIFEST_PATH)?;
        let size = entry.header().size()?;
        if size > self.limits.max_manifest_bytes {
            return Err(PackageError::Limit("manifeste trop volumineux".to_owned()));
        }
        let mut bytes = Vec::with_capacity(usize::try_from(size).unwrap_or(0));
        (&mut entry).take(size).read_to_end(&mut bytes)?;
        let manifest: PackageManifest = serde_json::from_slice(&bytes)?;
        manifest.validate()?;
        let entries_count = manifest.record_sets.len().saturating_add(manifest.blobs.len());
        if entries_count > self.limits.max_entries {
            return Err(PackageError::Limit("trop d'entrées dans le package".to_owned()));
        }
        let records_total =
            manifest.record_sets.iter().fold(0_u64, |total, set| total.saturating_add(set.size));
        if records_total > self.limits.max_records_total_bytes {
            return Err(PackageError::Limit("enregistrements trop volumineux au total".to_owned()));
        }
        if manifest.record_sets.iter().any(|set| set.size > self.limits.max_record_set_bytes) {
            return Err(PackageError::Limit(
                "ensemble d'enregistrements trop volumineux".to_owned(),
            ));
        }
        if manifest.blobs.iter().any(|blob| blob.size > self.limits.max_entry_bytes) {
            return Err(PackageError::Limit("contenu trop volumineux".to_owned()));
        }
        if manifest.uncompressed_bytes() > self.limits.max_total_bytes {
            return Err(PackageError::Limit("volume décompressé total trop élevé".to_owned()));
        }
        Ok(manifest)
    }

    fn scan(
        &self,
        staging: Option<&Path>,
        mut select: Option<BlobSelector<'_>>,
        progress: ProgressFn<'_>,
        encrypted: bool,
    ) -> PackageResult<VerifiedPackage> {
        let phase =
            if staging.is_some() { PackagePhase::Extracting } else { PackagePhase::Verifying };
        let mut source =
            HashingReader::new(BufReader::with_capacity(1 << 20, File::open(&self.path)?));
        let plain = plaintext(&mut source, encrypted, self.passphrase.as_ref())?;
        let mut decoder = zstd::stream::read::Decoder::new(plain)?;
        decoder.window_log_max(LONG_WINDOW_LOG)?;
        let mut archive = tar::Archive::new(decoder);
        let mut entries = archive.entries()?.raw(true);
        let manifest = self.read_manifest(&mut entries)?;
        if let Some(root) = staging {
            write_new(&root.join(MANIFEST_PATH), &serde_json::to_vec_pretty(&manifest)?)?;
        }

        let mut expected: BTreeMap<String, Expected> = BTreeMap::new();
        for set in &manifest.record_sets {
            expected.insert(
                set.path(),
                Expected::RecordSet {
                    entity_type: set.entity_type.clone(),
                    sha256: set.sha256.clone(),
                    size: set.size,
                },
            );
        }
        for blob in &manifest.blobs {
            expected.insert(
                blob.path(),
                Expected::Blob { sha256: blob.sha256.clone(), size: blob.size },
            );
        }
        let total = manifest.uncompressed_bytes();
        let mut done = 0_u64;
        let mut records = Vec::new();
        // Contenus à écrire : tous, sauf sélection (calculée au premier contenu).
        let mut wanted: Option<BTreeSet<String>> = None;
        for entry in entries {
            let mut entry = entry?;
            let path = String::from_utf8(entry.path_bytes().into_owned())
                .map_err(|_| PackageError::invalid("nom d'entrée non UTF-8"))?;
            let Some(item) = expected.remove(&path) else {
                return Err(PackageError::invalid("entrée inattendue ou en double dans l'archive"));
            };
            check_entry(&entry, &path)?;
            let declared = match &item {
                Expected::RecordSet { size, .. } | Expected::Blob { size, .. } => *size,
            };
            if entry.header().size()? != declared || entry.size() != declared {
                return Err(PackageError::integrity("taille d'entrée différente du manifeste"));
            }
            match item {
                Expected::RecordSet { entity_type, sha256, size } => {
                    let mut bytes = Vec::with_capacity(usize::try_from(size).unwrap_or(0));
                    (&mut entry).take(size).read_to_end(&mut bytes)?;
                    if bytes.len() as u64 != size || sha256_bytes(&bytes) != sha256 {
                        return Err(PackageError::integrity("enregistrements altérés"));
                    }
                    if let Some(root) = staging {
                        write_new(&root.join(&path), &bytes)?;
                    }
                    records.extend(parse_record_set(&bytes, &entity_type)?);
                    done = done.saturating_add(size);
                }
                Expected::Blob { sha256, size } => {
                    if wanted.is_none()
                        && let Some(select) = select.as_mut()
                    {
                        if expected.values().any(|item| matches!(item, Expected::RecordSet { .. }))
                        {
                            return Err(PackageError::invalid(
                                "les enregistrements doivent précéder les contenus",
                            ));
                        }
                        wanted = Some(select(&manifest, &records)?);
                    }
                    let write_to = staging
                        .filter(|_| wanted.as_ref().is_none_or(|wanted| wanted.contains(&sha256)));
                    let mut reader = HashingReader::new((&mut entry).take(size));
                    let mut tracker =
                        Tracker { progress: &mut *progress, phase, done, total, cancelled: false };
                    let copied = match write_to {
                        Some(root) => {
                            let target = root.join(&path);
                            if let Some(parent) = target.parent() {
                                nemo_fs::create_dir_all_private(parent)?;
                            }
                            let mut file = nemo_fs::private_create_new().open(&target)?;
                            let result = copy_tracked(&mut reader, &mut file, &mut tracker);
                            file.sync_all()?;
                            result
                        }
                        None => copy_tracked(&mut reader, &mut io::sink(), &mut tracker),
                    };
                    if tracker.cancelled {
                        return Err(PackageError::Cancelled);
                    }
                    copied?;
                    let (actual, bytes) = reader.finish();
                    if actual != sha256 || bytes != size {
                        return Err(PackageError::integrity("contenu altéré (SHA-256 différent)"));
                    }
                    done = done.saturating_add(size);
                }
            }
            if !progress(PackageProgress { phase, done_bytes: done, total_bytes: total }) {
                return Err(PackageError::Cancelled);
            }
        }
        if !expected.is_empty() {
            return Err(PackageError::integrity(
                "des entrées du manifeste manquent dans l'archive",
            ));
        }
        // Après la fin tar, seuls des octets de remplissage nuls sont admis, et
        // en quantité bornée : un bourrage géant ne doit pas tourner sans fin.
        let mut decoder = archive.into_inner();
        let mut trailing = [0_u8; 8192];
        let mut padding = 0_usize;
        loop {
            let read = decoder.read(&mut trailing)?;
            if read == 0 {
                break;
            }
            if trailing[..read].iter().any(|byte| *byte != 0) {
                return Err(PackageError::invalid("données inattendues après la fin de l'archive"));
            }
            padding = padding.saturating_add(read);
            if padding > MAX_TRAILING_PADDING_BYTES {
                return Err(PackageError::Limit(
                    "remplissage anormalement long après la fin de l'archive".to_owned(),
                ));
            }
        }
        drop(decoder);
        io::copy(&mut source, &mut io::sink())?;
        let (sha256, compressed_bytes) = source.finish();
        validate_records(&manifest, &records)?;
        Ok(VerifiedPackage { manifest, records, sha256, compressed_bytes })
    }
}

fn parse_record_set(bytes: &[u8], entity_type: &str) -> PackageResult<Vec<PackageRecord>> {
    let records: Vec<PackageRecord> = serde_json::from_slice(bytes)?;
    if records.iter().any(|record| record.entity_type != entity_type) {
        return Err(PackageError::integrity("enregistrement rangé sous un autre type"));
    }
    Ok(records)
}

fn check_entry<R: Read>(entry: &tar::Entry<'_, R>, expected_path: &str) -> PackageResult<()> {
    if entry.header().entry_type() != tar::EntryType::Regular {
        return Err(PackageError::invalid(
            "seuls les fichiers réguliers sont admis (lien, répertoire ou périphérique refusé)",
        ));
    }
    if entry.path_bytes().as_ref() != expected_path.as_bytes() {
        return Err(PackageError::invalid("chemin d'entrée inattendu"));
    }
    if entry.link_name_bytes().is_some() {
        return Err(PackageError::invalid("lien refusé dans le package"));
    }
    Ok(())
}

fn write_new(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        nemo_fs::create_dir_all_private(parent)?;
    }
    let mut file = nemo_fs::private_create_new().open(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

struct Tracker<'a, 'b> {
    progress: &'a mut (dyn FnMut(PackageProgress) -> bool + 'b),
    phase: PackagePhase,
    done: u64,
    total: u64,
    cancelled: bool,
}

fn copy_tracked<R: Read, W: Write>(
    reader: &mut HashingReader<R>,
    writer: &mut W,
    tracker: &mut Tracker<'_, '_>,
) -> io::Result<()> {
    let mut buffer = vec![0_u8; 1 << 20];
    loop {
        let read = reader.read(&mut buffer)?;
        if read == 0 {
            return Ok(());
        }
        writer.write_all(&buffer[..read])?;
        let before = reader.byte_count().saturating_sub(read as u64);
        if (before >> 23) != (reader.byte_count() >> 23) {
            let progress = PackageProgress {
                phase: tracker.phase,
                done_bytes: tracker.done.saturating_add(reader.byte_count()),
                total_bytes: tracker.total,
            };
            if !(tracker.progress)(progress) {
                tracker.cancelled = true;
                return Err(io::Error::other("lecture annulée"));
            }
        }
    }
}

/// Début d'une trame zstd, et fin de l'en-tête d'une trame zstd « sautable ».
const ZSTD_MAGIC: [u8; 4] = [0x28, 0xB5, 0x2F, 0xFD];
const ZSTD_SKIPPABLE_TAIL: [u8; 3] = [0x2A, 0x4D, 0x18];

/// Les erreurs du décodeur et de l'archive arrivent comme erreurs d'E/S génériques,
/// avec le texte anglais de la bibliothèque : elles deviennent un diagnostic français.
/// Dans un flux chiffré, toute erreur de lecture signale un contenu altéré ou tronqué :
/// l'auteur de la modification n'avait pas la phrase secrète.
fn tampered(error: PackageError, encrypted: bool) -> PackageError {
    let PackageError::Io(io) = &error else { return error };
    // Une erreur du système (disque, droits) porte un code d'erreur de l'OS : elle garde
    // son propre message, seuls les diagnostics du décodeur et de l'archive n'en ont pas.
    if io.raw_os_error().is_some() {
        return error;
    }
    if !matches!(
        io.kind(),
        io::ErrorKind::InvalidData | io::ErrorKind::UnexpectedEof | io::ErrorKind::Other
    ) {
        return error;
    }
    if encrypted {
        if matches!(io.kind(), io::ErrorKind::InvalidData | io::ErrorKind::UnexpectedEof) {
            return PackageError::integrity("package chiffré altéré ou tronqué");
        }
        return error;
    }
    if io.kind() == io::ErrorKind::UnexpectedEof {
        return PackageError::integrity(
            "package incomplet : le fichier s'arrête avant sa fin, récupère-le à nouveau",
        );
    }
    if io.to_string().contains("too much memory") {
        return PackageError::Limit(
            "la fenêtre de compression de ce package dépasse la limite acceptée par Nemo"
                .to_owned(),
        );
    }
    PackageError::integrity(
        "package altéré : son contenu ne correspond plus à ce qui a été écrit, récupère une copie intacte",
    )
}

#[cfg(test)]
mod tampered_tests {
    use super::*;

    #[test]
    fn a_disk_error_keeps_its_own_message_but_a_decoder_error_is_reported_as_altered() {
        let disk = PackageError::Io(io::Error::from_raw_os_error(5));
        assert!(matches!(tampered(disk, false), PackageError::Io(_)));
        let decoder = PackageError::Io(io::Error::new(io::ErrorKind::InvalidData, "corrupt"));
        let converted = tampered(decoder, false);
        assert!(converted.to_string().contains("altéré"), "{converted}");
    }
}
