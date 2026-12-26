//! Application d'un plan d'import : fichiers journalisés, puis transaction SQLite unique.
//!
//! Garanties :
//! - un seul import (plan, application, abandon) à la fois par vault (verrou) ;
//! - aucun fichier n'est jamais remplacé : chaque écriture échoue si la destination existe ;
//! - chaque fichier écrit est inscrit au journal *après* son écriture, avec son SHA-256 ;
//! - si la base n'a pas été validée, la reprise retire exactement ces fichiers, et seulement
//!   s'ils ont toujours le contenu écrit par l'import ;
//! - si la base a été validée (l'import figure dans `imported_packages`), la reprise garde
//!   les fichiers et termine l'import.

use nemo_core::{ExchangeBatch, ImportedPackage};
use nemo_fs::ReadablePath;
use nemo_package::ExtractedPackage;

use super::plan::{FileActionKind, FileSource};
use super::*;

const JOURNAL_FILE: &str = "journal.jsonl";
const LOCK_FILE: &str = ".lock";

#[derive(Debug, Serialize, Deserialize)]
struct JournalHeader {
    import_id: String,
    #[serde(default)]
    restore_material_originals: Vec<String>,
    #[serde(default)]
    privacy_sync_hashes: Vec<String>,
}

#[derive(Debug, Serialize, Deserialize)]
struct JournalEntry {
    path: String,
    sha256: String,
}

/// Issue de la reprise d'un journal.
enum Recovery {
    /// Aucun journal.
    Clean,
    /// Import non validé : fichiers retirés.
    RolledBack(usize),
    /// Import validé en base avant l'interruption : terminé.
    Completed,
}

impl NemoApp {
    fn journal_relative(plan_id: &str) -> PathBuf {
        imports_relative(plan_id).join(JOURNAL_FILE)
    }

    /// Verrou exclusif des imports du vault, relâché à la fin de l'opération.
    pub(super) fn acquire_import_lock(&self) -> Result<fs::File, AppError> {
        let directory = self.vault.ensure_directory(IMPORTS_DIRECTORY)?;
        let path = directory.join(LOCK_FILE);
        let file = nemo_fs::private_append()
            .read(true)
            .open(&path)
            .map_err(|error| CoreError::Persistence(format!("verrou d'import : {error}")))?;
        let acquired = nemo_fs::lock::try_lock_file(&file)
            .map_err(|error| CoreError::Persistence(format!("verrou d'import : {error}")))?;
        if !acquired {
            return Err(CoreError::Conflict(
                "un autre import est en cours dans ce vault ; réessaie après sa fin".to_owned(),
            )
            .into());
        }
        Ok(file)
    }

    /// Reprend les imports interrompus de tous les plans.
    pub(super) fn recover_interrupted_imports(
        &self,
        progress: &mut ProgressCallback<'_>,
    ) -> Result<(), AppError> {
        self.recover_imports_except_unreadable(None, progress)
    }

    /// Comme `recover_interrupted_imports`, mais le journal illisible du plan `abandoned` est
    /// supprimé au lieu d'arrêter la reprise : `nemo import abandon` sort ainsi d'une impasse.
    pub(super) fn recover_imports_except_unreadable(
        &self,
        abandoned: Option<&str>,
        progress: &mut ProgressCallback<'_>,
    ) -> Result<(), AppError> {
        let directory = self.vault.resolve_relative(IMPORTS_DIRECTORY)?;
        let Ok(entries) = fs::read_dir(&directory) else {
            return Ok(());
        };
        for entry in entries.flatten() {
            let plan_id = entry.file_name().to_string_lossy().into_owned();
            if uuid::Uuid::parse_str(&plan_id).is_err() {
                continue;
            }
            // Sous verrou, un répertoire sans plan ni journal est le reste d'un calcul de plan
            // interrompu : son extraction de travail est retirée.
            let plan_directory = entry.path();
            if !plan_directory.join("plan.json").exists()
                && !plan_directory.join(JOURNAL_FILE).exists()
            {
                fs::remove_dir_all(&plan_directory).map_err(|error| {
                    CoreError::Persistence(format!("nettoyage d'un plan interrompu : {error}"))
                })?;
                continue;
            }
            let recovery = match self.recover_plan(&plan_id) {
                Ok(recovery) => recovery,
                Err(_) if abandoned == Some(plan_id.as_str()) => {
                    let _ = fs::remove_file(plan_directory.join(JOURNAL_FILE));
                    continue;
                }
                Err(error) => return Err(error),
            };
            match recovery {
                Recovery::RolledBack(removed) if removed > 0 => {
                    progress(ExecutionProgress::warning(format!(
                        "Import interrompu (plan {plan_id}) : {removed} fichier(s) incomplet(s) retiré(s)"
                    )));
                }
                Recovery::Completed => {
                    progress(ExecutionProgress::warning(format!(
                        "Import interrompu après son enregistrement (plan {plan_id}) : terminé"
                    )));
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn recover_plan(&self, plan_id: &str) -> Result<Recovery, AppError> {
        let path = self.vault.resolve_relative(Self::journal_relative(plan_id))?;
        let way_out = |problem: &str| {
            AppError::from(CoreError::Persistence(format!(
                "journal d'import {problem} ({}) ; lance `nemo doctor` pour vérifier le vault, puis lance `nemo import abandon <plan>` (plan `{}`) ou supprime le dossier `{}` du plan pour reprendre",
                path.readable(),
                plan_id,
                path.parent().unwrap_or(&path).readable()
            )))
        };
        // Une interruption peut couper le journal au milieu d'un caractère : la
        // dernière ligne est alors tronquée, et ignorée comme toute ligne tronquée.
        let text = match nemo_fs::read_bounded(&path, super::MAX_STORE_JSON_BYTES) {
            Ok(Some(bytes)) => String::from_utf8_lossy(&bytes).into_owned(),
            Ok(None) => return Ok(Recovery::Clean),
            Err(error) if error.kind() == std::io::ErrorKind::InvalidData => {
                return Err(way_out("trop volumineux"));
            }
            Err(_) => return Ok(Recovery::Clean),
        };
        let mut lines = text.lines();
        let header: JournalHeader = lines
            .next()
            .and_then(|line| serde_json::from_str(line).ok())
            .ok_or_else(|| way_out("illisible"))?;
        let lines = lines.collect::<Vec<_>>();
        let mut entries = Vec::new();
        for (index, line) in lines.iter().enumerate() {
            match serde_json::from_str::<JournalEntry>(line) {
                Ok(entry) => entries.push(entry),
                // Seule la dernière ligne peut être tronquée par une interruption.
                Err(_) if index.saturating_add(1) == lines.len() => {}
                Err(_) => {
                    return Err(way_out("corrompu"));
                }
            }
        }
        if self.exchange().imported_package(&header.import_id)?.is_some() {
            for id in &header.restore_material_originals {
                let mut material = self.show_material(id)?;
                if material.original_removed {
                    self.repository.set_material_original_removed(material.id, false)?;
                    material.original_removed = false;
                }
                self.sync_material_manifest_privacy(&material)?;
            }
            self.sync_imported_material_privacy(&header.privacy_sync_hashes)?;
            if let Ok(mut stored) = self.load_plan(plan_id) {
                stored.report.state = "applied".to_owned();
                stored.import_id = Some(header.import_id);
                self.save_plan(&stored)?;
            }
            self.clear_plan_workspace(plan_id)?;
            let _ = fs::remove_file(&path);
            return Ok(Recovery::Completed);
        }
        let mut removed = 0_usize;
        for entry in entries.iter().rev() {
            let absolute = self.vault.resolve_relative(&entry.path)?;
            let unchanged = fs::symlink_metadata(&absolute)
                .is_ok_and(|metadata| metadata.is_file() && !metadata.file_type().is_symlink())
                && Vault::fingerprint_file(&absolute)
                    .is_ok_and(|fingerprint| fingerprint.sha256 == entry.sha256);
            if unchanged {
                self.vault.remove_file(&entry.path)?;
                removed = removed.saturating_add(1);
            }
        }
        let conflicts = self.vault.resolve_relative(imports_relative(plan_id).join("conflicts"))?;
        if conflicts.exists() {
            fs::remove_dir_all(&conflicts).map_err(|error| {
                CoreError::Persistence(format!("nettoyage des conflits impossible : {error}"))
            })?;
        }
        fs::remove_file(&path)
            .map_err(|error| CoreError::Persistence(format!("journal d'import : {error}")))?;
        Ok(Recovery::RolledBack(removed))
    }

    /// Retire l'extraction de travail et les contenus réécrits d'un plan.
    pub(super) fn clear_plan_workspace(&self, plan_id: &str) -> Result<(), AppError> {
        for name in ["staging", "rewritten"] {
            let path = self.vault.resolve_relative(imports_relative(plan_id).join(name))?;
            if path.exists() {
                fs::remove_dir_all(&path).map_err(|error| {
                    CoreError::Persistence(format!(
                        "nettoyage de l'extraction impossible : {error}"
                    ))
                })?;
            }
        }
        Ok(())
    }

    fn sync_imported_material_privacy(&self, hashes: &[String]) -> Result<(), AppError> {
        if hashes.is_empty() {
            return Ok(());
        }
        for material in self
            .repository
            .list_materials(None)?
            .into_iter()
            .chain(self.repository.list_archived_materials(None, None)?)
            .filter(|material| hashes.contains(&material.sha256))
        {
            self.sync_material_manifest_privacy(&material)?;
        }
        Ok(())
    }

    fn append_journal(journal: &mut fs::File, line: &impl Serialize) -> Result<(), AppError> {
        let mut bytes =
            serde_json::to_vec(line).map_err(|error| CoreError::Persistence(error.to_string()))?;
        bytes.push(b'\n');
        journal
            .write_all(&bytes)
            .and_then(|()| journal.sync_data())
            .map_err(|error| CoreError::Persistence(format!("journal d'import : {error}")).into())
    }

    /// Applique un plan d'import. Les conflits de fichiers exigent `keep_local` : la version
    /// locale reste en place et la version importée est conservée à part.
    pub fn apply_import(
        &self,
        reference: &str,
        keep_local: bool,
        progress: &mut ProgressCallback<'_>,
    ) -> Result<ImportOutcome, AppError> {
        let _privacy = crate::privacy_lock::shared_or_refuse(&self.vault)?;
        let plan_id = self.resolve_plan_id(reference)?;
        let _lock = self.acquire_import_lock()?;
        self.recover_interrupted_imports(progress)?;
        let mut stored = self.load_plan(&plan_id)?;
        if stored.report.state != "planned" {
            return Err(CoreError::Conflict(format!(
                "ce plan est à l'état `{}` ; prépare un nouveau plan avec `nemo import plan`",
                stored.report.state
            ))
            .into());
        }
        let plan_directory = self.vault.resolve_relative(imports_relative(&plan_id))?;
        let staging = plan_directory.join("staging");
        let rewritten_dir = plan_directory.join("rewritten");
        let extracted =
            ExtractedPackage::reopen(&staging, &stored.archive_sha256, stored.compressed_bytes)
                .map_err(package_error)?;
        progress(ExecutionProgress::step_started("Contrôle du plan"));
        let computed = self.compute_plan(&extracted, &stored.target, &rewritten_dir)?;
        if computed.fingerprint != stored.fingerprint {
            return Err(CoreError::Conflict(
                "le vault a changé depuis le calcul du plan ; relance `nemo import plan` pour un plan à jour"
                    .to_owned(),
            )
            .into());
        }
        if !computed.report.conflicts.is_empty() && !keep_local {
            return Err(CoreError::Conflict(format!(
                "{} fichier(s) existent déjà avec un autre contenu ; relis le plan puis confirme avec --keep-local (version locale gardée, version importée mise de côté)",
                computed.report.conflicts.len()
            ))
            .into());
        }
        let needed = computed
            .files
            .iter()
            .filter(|file| file.kind != FileActionKind::Identical)
            .map(|file| file.size)
            .fold(0_u64, u64::saturating_add);
        self.vault.ensure_available_space(needed)?;
        let _guard = nemo_shutdown::protect("import du package");
        let import_id = uuid::Uuid::now_v7().to_string();
        let conflicts_relative = imports_relative(&plan_id).join("conflicts");
        let journal_relative = Self::journal_relative(&plan_id);
        let privacy_sync_hashes = computed
            .rows
            .iter()
            .filter(|(table, _)| *table == ExchangeTable::Materials)
            .filter_map(|(_, row)| column_text(row, "sha256"))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>();
        {
            let mut header = serde_json::to_vec(&JournalHeader {
                import_id: import_id.clone(),
                restore_material_originals: computed.restore_material_originals.clone(),
                privacy_sync_hashes: privacy_sync_hashes.clone(),
            })
            .map_err(|error| CoreError::Persistence(error.to_string()))?;
            header.push(b'\n');
            self.vault.write_atomic(&journal_relative, &header)?;
        }
        let mut journal = nemo_fs::private_append()
            .open(self.vault.resolve_relative(&journal_relative)?)
            .map_err(|error| CoreError::Persistence(format!("journal d'import : {error}")))?;

        progress(ExecutionProgress::step_started("Copie des fichiers"));
        let mut done = 0_u64;
        let mut files_written = 0_usize;
        let mut files_linked = 0_usize;
        let mut conflicts_kept = 0_usize;
        let copied = (|| {
            for file in &computed.files {
                let destination = match file.kind {
                    FileActionKind::Identical => continue,
                    FileActionKind::Create => PathBuf::from(&file.path),
                    FileActionKind::Conflict => conflicts_relative.join(&file.path),
                };
                let package_blob = || {
                    extracted.blob_path(&file.package_sha256).ok_or_else(|| {
                        AppError::from(CoreError::Persistence(
                            "contenu absent de l'extraction de travail".to_owned(),
                        ))
                    })
                };
                let mut linked = false;
                if file.kind == FileActionKind::Create
                    && let FileSource::Link { from } = &file.source
                {
                    let source = self.vault.resolve_relative(from)?;
                    if Vault::fingerprint_file(&source)
                        .is_ok_and(|fingerprint| fingerprint.sha256 == file.sha256)
                    {
                        linked = self
                            .vault
                            .link_file_new(from, &destination)
                            .map_err(|error| appeared(error, &destination))?;
                    }
                }
                if !linked {
                    let source = match file.source {
                        FileSource::Rewritten => rewritten_dir.join(&file.sha256),
                        FileSource::Package | FileSource::Link { .. } => package_blob()?,
                    };
                    let fingerprint = self
                        .vault
                        .copy_file_new(&source, &destination)
                        .map_err(|error| appeared(error, &destination))?;
                    if fingerprint.sha256 != file.sha256 {
                        let _ = self.vault.remove_file(&destination);
                        return Err(CoreError::Conflict(
                            "extraction de travail altérée : contenu différent du plan".to_owned(),
                        )
                        .into());
                    }
                }
                Self::append_journal(
                    &mut journal,
                    &JournalEntry {
                        path: destination.to_string_lossy().replace('\\', "/"),
                        sha256: file.sha256.clone(),
                    },
                )?;
                match (file.kind, linked) {
                    (FileActionKind::Create, true) => files_linked = files_linked.saturating_add(1),
                    (FileActionKind::Create, false) => {
                        files_written = files_written.saturating_add(1)
                    }
                    _ => conflicts_kept = conflicts_kept.saturating_add(1),
                }
                done = done.saturating_add(file.size);
                progress(ExecutionProgress::percentage(
                    percent(done, needed),
                    format!("Fichiers : {} sur {}", human_bytes(done), human_bytes(needed)),
                ));
            }
            Ok::<(), AppError>(())
        })();
        drop(journal);
        if let Err(error) = copied {
            self.recover_plan(&plan_id)?;
            return Err(error);
        }

        progress(ExecutionProgress::step_started("Enregistrement en base"));
        let manifest = &extracted.package.manifest;
        let restore_material_originals = computed.restore_material_originals.clone();
        let batch = ExchangeBatch {
            rows: computed.rows,
            package: ImportedPackage {
                import_id: import_id.clone(),
                package_id: manifest.package_id.clone(),
                archive_sha256: stored.archive_sha256.clone(),
                source_vault_id: manifest.source_vault_id.clone(),
                // Portée effectivement importée : celle de la partie choisie avec `--only`.
                scope_kind: computed.report.scope.entity_type().to_owned(),
                root_origin_id: computed.root_origin_id,
                target_key: computed.target_key,
                format_version: format!(
                    "{}.{}",
                    manifest.format_version.major, manifest.format_version.minor
                ),
                imported_at: Utc::now().to_rfc3339(),
                report_json: serde_json::to_string(&computed.report).unwrap_or_default(),
            },
            origins: computed.origins,
            reactivate_materials: computed.reactivate,
            restore_material_originals: restore_material_originals.clone(),
        };
        let applied = match self.exchange().exchange_apply(&batch) {
            Ok(applied) => applied,
            Err(error) => {
                self.recover_plan(&plan_id)?;
                return Err(with_abandon_hint(error, &plan_id).into());
            }
        };
        for id in restore_material_originals {
            let mut material = self.show_material(&id)?;
            material.original_removed = false;
            self.sync_material_manifest_privacy(&material)?;
        }
        self.sync_imported_material_privacy(&privacy_sync_hashes)?;
        stored.report.state = "applied".to_owned();
        stored.import_id = Some(import_id.clone());
        self.save_plan(&stored)?;
        let _ = fs::remove_file(self.vault.resolve_relative(&journal_relative)?);
        self.clear_plan_workspace(&plan_id)?;
        Ok(ImportOutcome {
            plan_id,
            import_id,
            inserted: applied.inserted,
            already_present: applied.already_present,
            files_written,
            files_linked,
            conflicts_kept,
            conflicts_directory: (conflicts_kept > 0)
                .then(|| conflicts_relative.to_string_lossy().replace('\\', "/")),
        })
    }
}

/// Un refus du package à l'application ne change rien : le plan reste « Planifié ». Le message
/// dit comment le retirer de la liste.
pub(super) fn with_abandon_hint(error: CoreError, plan_id: &str) -> CoreError {
    match error {
        CoreError::Conflict(message) => CoreError::Conflict(format!(
            "{message} ; rien n'a été importé, le plan reste planifié : abandonne-le avec `nemo import abandon <plan>` (plan `{plan_id}`)"
        )),
        other => other,
    }
}

/// Un fichier apparu entre le plan et l'écriture n'est jamais remplacé.
fn appeared(error: nemo_vault::VaultError, destination: &Path) -> AppError {
    match error {
        nemo_vault::VaultError::FileExists(_) => CoreError::Conflict(format!(
            "{} est apparu pendant l'import ; rien n'a été écrasé",
            destination.readable()
        ))
        .into(),
        other => other.into(),
    }
}
