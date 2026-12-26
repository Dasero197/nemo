//! Installation dans le magasin de Nemo : téléchargement, vérification, publication.

use super::executor::{millis, retry_event};
use super::*;
use nemo_fs::ReadablePath;

impl<'a> Installer<'a> {
    /// Verrouille la ressource, prépare puis publie dans le magasin.
    pub(super) fn install_managed(
        &self,
        id: ResourceId,
        method: &'static str,
        run: &mut Run<'_>,
        prepare: impl FnOnce(&Self, &ResourceLock, &mut Run<'_>) -> Result<Installed>,
    ) -> Result<StepOutcome> {
        let lock = self.store.lock(&resource_key(id))?;
        let previous =
            self.store.current(&resource_key(id)).ok().flatten().map(|installed| installed.version);
        let installed = prepare(self, &lock, run)?;
        // Contrôle de la version publiée elle-même, à son emplacement final ;
        // la précédente n'est retirée qu'après ce contrôle, sinon elle revient.
        let checked = match installed.entry_point.as_deref() {
            Some(program) => self
                .check_entry_point(id, program)
                .and_then(|()| self.check_publication(id, program)),
            None => Ok(()),
        };
        if let Err(error) = checked {
            self.store.roll_back(&lock, &installed, previous.as_deref())?;
            return Err(error);
        }
        self.store.prune(&lock)?;
        drop(lock);
        let detail = match self.inspector.refresh(id) {
            ResourceState::Present { detail, .. } => detail,
            // Une variable d'override ou un autre emplacement prioritaire masque
            // la version installée : elle est publiée et vérifiée quand même.
            _ => String::new(),
        };
        Ok(StepOutcome::Installed {
            method,
            detail: format!("{} {detail}", installed.version).trim().to_owned(),
        })
    }

    pub(super) fn github_release(
        &self,
        id: ResourceId,
        release: &GithubRelease,
        lock: &ResourceLock,
        run: &mut Run<'_>,
    ) -> Result<Installed> {
        let asset = self.retry.run(run.cancel, retry_event(id, run.observer), || {
            self.github.resolve(self.http, release)
        })?;
        let version = asset.version().trim_start_matches('v').to_owned();
        let archive = self.fetch(id, &asset.url, &asset.digest, Some(asset.size), lock, run)?;
        let source = ReceiptSource {
            kind: "github_release".to_owned(),
            location: asset.url.clone(),
            digest: Some(asset.digest.to_string()),
        };
        self.unpack_and_publish(
            id,
            &archive,
            release.format,
            release.layout,
            &Publication { lock, version: &version, source },
        )
    }

    pub(super) fn direct_download(
        &self,
        id: ResourceId,
        download: &DirectDownload,
        lock: &ResourceLock,
        run: &mut Run<'_>,
    ) -> Result<Installed> {
        let digest = Digest::sha256(download.sha256)?;
        let archive = self.fetch(id, download.url, &digest, None, lock, run)?;
        let source = ReceiptSource {
            kind: "download".to_owned(),
            location: download.url.to_owned(),
            digest: Some(digest.to_string()),
        };
        self.unpack_and_publish(
            id,
            &archive,
            download.format,
            download.layout,
            &Publication { lock, version: download.version, source },
        )
    }

    /// Télécharge dans `.downloads`, ou réutilise un fichier déjà vérifié.
    pub(super) fn fetch(
        &self,
        id: ResourceId,
        url: &str,
        digest: &Digest,
        size: Option<u64>,
        lock: &ResourceLock,
        run: &mut Run<'_>,
    ) -> Result<PathBuf> {
        let destination = self.store.downloads(lock)?.join(&digest.hex);
        if std::fs::symlink_metadata(&destination).is_ok() {
            if verify_file(&destination, digest, size).is_ok() {
                return Ok(destination);
            }
            std::fs::remove_file(&destination).map_err(|error| {
                DepsError::io(format!("suppression de {}", destination.readable()), &error)
            })?;
        }
        let request = DownloadRequest {
            url,
            destination: &destination,
            digest,
            size,
            max_size: size.unwrap_or(MAX_UNSIZED_DOWNLOAD),
            accept: Some("application/octet-stream"),
        };
        // Progression et nouvelles tentatives sont signalées au moment où elles
        // se produisent ; les deux rappels ne s'exécutent jamais en même temps.
        let observer = std::cell::RefCell::new(&mut *run.observer);
        let mut next_report = 0_u64;
        let result = self.retry.run(
            run.cancel,
            |attempt, error, delay| {
                observer.borrow_mut().on_event(&InstallEvent::Retrying {
                    id,
                    attempt,
                    delay_ms: millis(delay),
                    reason: error.message.clone(),
                });
            },
            || {
                self.http.download(
                    &request,
                    &mut |TransferProgress { received, total }| {
                        if received >= next_report || total == Some(received) {
                            next_report = received.saturating_add(PROGRESS_STEP);
                            observer.borrow_mut().on_event(&InstallEvent::Download {
                                id,
                                received,
                                total,
                            });
                        }
                    },
                    run.cancel,
                )
            },
        );
        result.map(|()| destination)
    }

    fn unpack_and_publish(
        &self,
        id: ResourceId,
        archive: &Path,
        format: ArchiveFormat,
        layout: Layout,
        publication: &Publication<'_>,
    ) -> Result<Installed> {
        let lock = publication.lock;
        let (staging, entry_point) = match (format, layout) {
            (ArchiveFormat::Raw, Layout::Executable { file_name, .. }) => {
                let staging = self.store.staging(lock)?;
                let entry_point = format!("bin/{file_name}");
                install_executable(archive, &staging.path().join(&entry_point))?;
                (staging, entry_point)
            }
            (ArchiveFormat::Raw, Layout::Bundle { .. }) => {
                return Err(DepsError::new(
                    ErrorKind::InvalidCatalog,
                    "un fichier brut ne forme pas un bundle",
                ));
            }
            (_, Layout::Executable { path, file_name }) => {
                let work = self.store.work_directory(lock)?;
                extract(archive, format, work.path(), self.limits)?;
                let staging = self.store.staging(lock)?;
                let entry_point = format!("bin/{file_name}");
                let source = work.path().join(crate::archive::safe_relative_path(path)?);
                install_executable(&source, &staging.path().join(&entry_point))?;
                (staging, entry_point)
            }
            (_, Layout::Bundle { root, entry_point }) => {
                let work = self.store.work_directory(lock)?;
                let unpacked = work.path().join("bundle");
                create_dir(&unpacked)?;
                extract(archive, format, &unpacked, self.limits)?;
                let bundle_root = if root.is_empty() {
                    unpacked
                } else {
                    unpacked.join(crate::archive::safe_relative_path(root)?)
                };
                if !std::fs::symlink_metadata(&bundle_root).is_ok_and(|metadata| metadata.is_dir())
                {
                    return Err(DepsError::new(
                        ErrorKind::InvalidArchive,
                        format!("dossier {root} absent de l'archive"),
                    ));
                }
                (self.store.adopt(lock, &bundle_root)?, entry_point.to_owned())
            }
        };
        self.check_entry_point(id, &staging.path().join(&entry_point))?;
        let installed = self.store.publish(
            lock,
            staging,
            publication.version,
            &self.inspector.environment().target.to_string(),
            publication.source.clone(),
            Some(&entry_point),
        )?;
        remove_download(archive);
        Ok(installed)
    }

    /// Contrôle fonctionnel fourni par l'appelant, s'il y en a un.
    fn check_publication(&self, id: ResourceId, program: &Path) -> Result<()> {
        let Some(check) = self.publication_check else {
            return Ok(());
        };
        check(id, program).map_err(|reason| {
            DepsError::new(
                ErrorKind::VerificationFailed,
                format!("{} : {reason}", id.display_name()),
            )
        })
    }

    /// Contrôle l'exécutable préparé avant de le publier.
    pub(super) fn check_entry_point(&self, id: ResourceId, program: &Path) -> Result<()> {
        self.inspector.verify_program(id, program).map(drop).map_err(|reason| {
            DepsError::new(
                ErrorKind::VerificationFailed,
                format!("{} : {reason}", id.display_name()),
            )
        })
    }
}

pub(super) struct Publication<'a> {
    pub(super) lock: &'a ResourceLock,
    pub(super) version: &'a str,
    pub(super) source: ReceiptSource,
}

pub(super) fn create_dir(path: &Path) -> Result<()> {
    nemo_fs::create_dir_all_private(path)
        .map_err(|error| DepsError::io(format!("création de {}", path.readable()), &error))
}

/// Copie un exécutable ordinaire (jamais un lien) et le rend exécutable.
pub(super) fn install_executable(source: &Path, destination: &Path) -> Result<()> {
    let metadata = std::fs::symlink_metadata(source).map_err(|_| {
        DepsError::new(ErrorKind::VerificationFailed, format!("{} est absent", source.readable()))
    })?;
    if !metadata.is_file() {
        return Err(DepsError::new(
            ErrorKind::UnsafeArchive,
            format!("{} n'est pas un fichier ordinaire", source.readable()),
        ));
    }
    if let Some(parent) = destination.parent() {
        create_dir(parent)?;
    }
    std::fs::copy(source, destination)
        .map_err(|error| DepsError::io(format!("copie vers {}", destination.readable()), &error))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(destination, std::fs::Permissions::from_mode(0o755)).map_err(
            |error| DepsError::io(format!("droits de {}", destination.readable()), &error),
        )?;
    }
    Ok(())
}

pub(super) fn remove_download(archive: &Path) {
    let _ = std::fs::remove_file(archive);
}
