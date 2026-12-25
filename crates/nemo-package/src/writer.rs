//! Construction d'un package : enregistrements, contenus dédupliqués et écriture atomique.
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::{self, BufWriter, Read, Write},
    path::{Path, PathBuf},
};

use chrono::Utc;
use nemo_fs::scratch::partial::{self, PartialFile};

use crate::{
    CompressionProfile, PackageEncryption, PackageError, PackagePhase, PackageProgress,
    PackageResult, ProgressFn,
    compression::{FramedEncoder, is_precompressed_name},
    crypto::OutputSink,
    hash::{HashingReader, HashingWriter, sha256_bytes, sha256_file},
    manifest::{
        BlobEntry, FORMAT_MAJOR, FORMAT_MINOR, FORMAT_NAME, FormatVersion, MANIFEST_PATH,
        PackageManifest, PackageScope, Producer, RecordSetEntry, WithheldSummary, blob_path,
    },
    record::{PackageRecord, RecordFile, validate_records},
};

/// Identité et provenance du package à produire.
#[derive(Debug, Clone, PartialEq)]
pub struct PackageHeader {
    pub scope: PackageScope,
    pub source_vault_id: String,
    pub producer: Producer,
    pub exclusions: Vec<String>,
    pub origin_context: Option<serde_json::Value>,
}

/// Options d'écriture.
#[derive(Debug, Clone, Default)]
pub struct WriteOptions {
    pub profile: CompressionProfile,
    /// Remplacer un fichier de sortie existant.
    pub overwrite: bool,
    /// Chiffrement par phrase secrète, facultatif.
    pub encryption: Option<PackageEncryption>,
}

/// Résultat d'un export réussi.
#[derive(Debug, Clone, PartialEq)]
pub struct PackageSummary {
    pub path: PathBuf,
    /// SHA-256 de l'archive produite.
    pub sha256: String,
    pub compressed_bytes: u64,
    pub uncompressed_bytes: u64,
    pub manifest: PackageManifest,
    /// Le fichier est chiffré par phrase secrète.
    pub encrypted: bool,
}

enum BlobSource {
    File(PathBuf),
    Memory(Vec<u8>),
}

struct PendingBlob {
    source: BlobSource,
    size: u64,
    precompressed: bool,
    /// Regroupe les contenus de même nature pour mieux compresser.
    order_key: String,
}

/// Assemble les enregistrements et contenus d'un package, puis l'écrit.
pub struct PackageBuilder {
    header: PackageHeader,
    records: BTreeMap<String, PackageRecord>,
    blobs: BTreeMap<String, PendingBlob>,
    format_minor: u32,
    required_features: BTreeSet<String>,
    withheld_count: u64,
}

impl PackageBuilder {
    #[must_use]
    pub fn new(header: PackageHeader) -> Self {
        Self {
            header,
            records: BTreeMap::new(),
            blobs: BTreeMap::new(),
            format_minor: FORMAT_MINOR,
            required_features: BTreeSet::new(),
            withheld_count: 0,
        }
    }

    /// Déclare le plus petit format mineur nécessaire aux enregistrements ajoutés.
    pub fn require_format_minor(&mut self, minor: u32) {
        self.format_minor = self.format_minor.max(minor);
    }

    /// Déclare une capacité indispensable à la lecture correcte du package.
    pub fn require_feature(&mut self, feature: &str) {
        self.required_features.insert(feature.to_owned());
    }

    /// Décrit un original dont le contenu est volontairement absent du package.
    pub fn add_withheld_file(
        &mut self,
        role: &str,
        sha256: &str,
        size: u64,
        name: Option<&str>,
    ) -> PackageResult<RecordFile> {
        if role.is_empty() || role.len() > 64 || !crate::hash::is_sha256_hex(sha256) {
            return Err(PackageError::invalid("fichier retiré mal décrit"));
        }
        self.require_format_minor(1);
        self.require_feature("withheld-files");
        self.withheld_count = self.withheld_count.saturating_add(1);
        Ok(RecordFile {
            role: role.to_owned(),
            sha256: sha256.to_owned(),
            size,
            name: name.map(str::to_owned),
            withheld: true,
        })
    }

    /// Ajoute un fichier du disque ; un contenu identique déjà ajouté n'est stocké qu'une fois.
    pub fn add_file(
        &mut self,
        path: &Path,
        role: &str,
        name: Option<&str>,
    ) -> PackageResult<RecordFile> {
        let metadata = std::fs::symlink_metadata(path)?;
        if !metadata.is_file() {
            return Err(PackageError::invalid("seuls les fichiers réguliers sont exportables"));
        }
        let (sha256, size) = sha256_file(path)?;
        let hint = name
            .map(str::to_owned)
            .or_else(|| path.file_name().map(|file| file.to_string_lossy().into_owned()))
            .unwrap_or_default();
        self.register(&sha256, size, &hint, BlobSource::File(path.to_path_buf()));
        Ok(RecordFile {
            role: role.to_owned(),
            sha256,
            size,
            name: name.map(str::to_owned),
            withheld: false,
        })
    }

    /// Ajoute un contenu produit en mémoire (texte reconstruit, métadonnées…).
    pub fn add_bytes(&mut self, bytes: Vec<u8>, role: &str, name: Option<&str>) -> RecordFile {
        let sha256 = sha256_bytes(&bytes);
        let size = bytes.len() as u64;
        self.register(&sha256, size, name.unwrap_or_default(), BlobSource::Memory(bytes));
        RecordFile {
            role: role.to_owned(),
            sha256,
            size,
            name: name.map(str::to_owned),
            withheld: false,
        }
    }

    fn register(&mut self, sha256: &str, size: u64, hint: &str, source: BlobSource) {
        let precompressed = is_precompressed_name(hint);
        let extension = hint.rsplit_once('.').map(|(_, ext)| ext.to_ascii_lowercase());
        self.blobs.entry(sha256.to_owned()).or_insert(PendingBlob {
            source,
            size,
            precompressed,
            order_key: format!("{}|{hint}", extension.unwrap_or_default()),
        });
    }

    /// Ajoute un enregistrement ; un identifiant déjà présent est refusé.
    pub fn add_record(&mut self, record: PackageRecord) -> PackageResult<()> {
        if self.records.contains_key(&record.id) {
            return Err(PackageError::invalid(format!(
                "enregistrement `{}` ajouté deux fois",
                record.id
            )));
        }
        self.records.insert(record.id.clone(), record);
        Ok(())
    }

    /// Vrai si l'enregistrement est déjà présent.
    #[must_use]
    pub fn contains_record(&self, id: &str) -> bool {
        self.records.contains_key(id)
    }

    /// Nombre d'enregistrements déjà ajoutés.
    #[must_use]
    pub fn record_count(&self) -> usize {
        self.records.len()
    }

    /// Valide le graphe puis écrit l'archive dans un fichier temporaire du même
    /// répertoire, renommé atomiquement à la fin. Un échec ne laisse aucun fichier partiel.
    pub fn write(
        self,
        output: &Path,
        options: WriteOptions,
        progress: ProgressFn<'_>,
    ) -> PackageResult<PackageSummary> {
        if output.exists() && !options.overwrite {
            return Err(PackageError::Io(std::io::Error::new(
                std::io::ErrorKind::AlreadyExists,
                "le fichier de sortie existe déjà",
            )));
        }
        let mut record_sets: BTreeMap<String, Vec<PackageRecord>> = BTreeMap::new();
        for record in self.records.into_values() {
            record_sets.entry(record.entity_type.clone()).or_default().push(record);
        }
        let mut set_entries = Vec::new();
        let mut set_bytes = Vec::new();
        let mut all_records = Vec::new();
        for (entity_type, records) in record_sets {
            let bytes = serde_json::to_vec(&records)?;
            set_entries.push(RecordSetEntry {
                entity_type,
                count: records.len() as u64,
                size: bytes.len() as u64,
                sha256: sha256_bytes(&bytes),
            });
            set_bytes.push(bytes);
            all_records.extend(records);
        }
        let mut ordered: Vec<(String, PendingBlob)> = self.blobs.into_iter().collect();
        ordered.sort_by(|(left_sha, left), (right_sha, right)| {
            (left.precompressed, &left.order_key, left_sha).cmp(&(
                right.precompressed,
                &right.order_key,
                right_sha,
            ))
        });
        let manifest = PackageManifest {
            format_name: FORMAT_NAME.to_owned(),
            format_version: FormatVersion { major: FORMAT_MAJOR, minor: self.format_minor },
            package_id: uuid::Uuid::now_v7().to_string(),
            scope: self.header.scope,
            created_at: Utc::now(),
            created_by: self.header.producer,
            source_vault_id: self.header.source_vault_id,
            required_features: self.required_features.into_iter().collect(),
            withheld: (self.withheld_count > 0).then_some(WithheldSummary {
                mode: "originals".to_owned(),
                count: self.withheld_count,
            }),
            exclusions: self.header.exclusions,
            origin_context: self.header.origin_context,
            compression: options.profile.info(),
            record_sets: set_entries,
            blobs: ordered
                .iter()
                .map(|(sha256, blob)| BlobEntry {
                    sha256: sha256.clone(),
                    size: blob.size,
                    precompressed: blob.precompressed,
                })
                .collect(),
        };
        manifest.validate()?;
        validate_records(&manifest, &all_records)?;
        drop(all_records);

        let directory = match output.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => parent.to_path_buf(),
            _ => PathBuf::from("."),
        };
        // Partiel reconnaissable, verrouillé tant que l'export vit : après un arrêt brutal,
        // le prochain export dans ce dossier le retire (`partial::sweep`).
        let _swept = partial::sweep_kind(&directory, "pack");
        let partial = PartialFile::create(&directory, "pack")?;
        let file = partial.try_clone_file()?;
        let sink = HashingWriter::new(BufWriter::with_capacity(1 << 20, file));
        let sink = OutputSink::new(sink, options.encryption.as_ref())?;
        let mut tar = tar::Builder::new(FramedEncoder::new(sink, options.profile)?);
        tar.mode(tar::HeaderMode::Deterministic);

        let manifest_bytes = serde_json::to_vec_pretty(&manifest)?;
        append(&mut tar, MANIFEST_PATH, &manifest_bytes)?;
        for (entry, bytes) in manifest.record_sets.iter().zip(&set_bytes) {
            append(&mut tar, &entry.path(), bytes)?;
        }
        drop(set_bytes);

        let total = manifest.uncompressed_bytes();
        let mut done = manifest.record_sets.iter().map(|set| set.size).sum::<u64>();
        if !progress(PackageProgress {
            phase: PackagePhase::Writing,
            done_bytes: done,
            total_bytes: total,
        }) {
            return Err(PackageError::Cancelled);
        }
        for (sha256, blob) in ordered {
            if blob.precompressed {
                tar.get_mut().switch_to_precompressed()?;
            }
            let path = blob_path(&sha256);
            match blob.source {
                BlobSource::Memory(bytes) => append(&mut tar, &path, &bytes)?,
                BlobSource::File(source) => {
                    let mut reader = Tracked {
                        inner: HashingReader::new(
                            File::open(&source)
                                .map_err(|error| PackageError::Source {
                                    path: source.clone(),
                                    error,
                                })?
                                .take(blob.size),
                        ),
                        progress: &mut *progress,
                        done,
                        total,
                        cancelled: false,
                    };
                    let result = tar.append(&header(&path, blob.size)?, &mut reader);
                    if reader.cancelled {
                        return Err(PackageError::Cancelled);
                    }
                    result?;
                    let (actual, bytes) = reader.inner.finish();
                    if actual != sha256 || bytes != blob.size {
                        return Err(PackageError::integrity(
                            "un fichier a changé pendant l'export ; relance l'export",
                        ));
                    }
                }
            }
            done = done.saturating_add(blob.size);
            if !progress(PackageProgress {
                phase: PackagePhase::Writing,
                done_bytes: done,
                total_bytes: total,
            }) {
                return Err(PackageError::Cancelled);
            }
        }
        let encoder = tar.into_inner()?;
        let (buffered, sha256, compressed_bytes) = encoder.finish()?.finish()?.finish();
        let file = buffered.into_inner().map_err(io::IntoInnerError::into_error)?;
        file.sync_all()?;
        drop(file);
        if options.overwrite {
            partial.publish_replacing(output)
        } else {
            partial.publish_new(output)
        }
        .map_err(PackageError::Io)?;
        Ok(PackageSummary {
            path: output.to_path_buf(),
            sha256,
            compressed_bytes,
            uncompressed_bytes: total,
            manifest,
            encrypted: options.encryption.is_some(),
        })
    }
}

fn header(path: &str, size: u64) -> io::Result<tar::Header> {
    let mut header = tar::Header::new_gnu();
    header.set_path(path)?;
    header.set_size(size);
    header.set_mode(0o644);
    header.set_mtime(0);
    header.set_uid(0);
    header.set_gid(0);
    header.set_entry_type(tar::EntryType::Regular);
    header.set_cksum();
    Ok(header)
}

fn append<W: Write>(tar: &mut tar::Builder<W>, path: &str, bytes: &[u8]) -> io::Result<()> {
    tar.append(&header(path, bytes.len() as u64)?, bytes)
}

/// Lecteur qui publie l'avancement et interrompt la copie sur demande.
struct Tracked<'a, 'b, R> {
    inner: HashingReader<R>,
    progress: &'a mut (dyn FnMut(PackageProgress) -> bool + 'b),
    done: u64,
    total: u64,
    cancelled: bool,
}

impl<R: Read> Read for Tracked<'_, '_, R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let before = self.inner.byte_count();
        let read = self.inner.read(buffer)?;
        // Un appel par tranche de 8 Mio suffit pour une barre fluide.
        if (before >> 23) != (self.inner.byte_count() >> 23) {
            let progress = PackageProgress {
                phase: PackagePhase::Writing,
                done_bytes: self.done.saturating_add(self.inner.byte_count()),
                total_bytes: self.total,
            };
            if !(self.progress)(progress) {
                self.cancelled = true;
                return Err(io::Error::other("export annulé"));
            }
        }
        Ok(read)
    }
}
