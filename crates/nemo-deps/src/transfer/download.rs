//! Téléchargement en flux avec reprise contrôlée du fichier `.partial`.

use super::client::{content_range_start, ensure_success, request_error};
use super::*;
use nemo_fs::ReadablePath;

impl HttpClient {
    /// Télécharge un fichier, le vérifie puis le publie à `destination`.
    /// Un `.partial` laissé par une interruption est repris seulement s'il
    /// correspond à la même URL, la même empreinte et la même taille.
    pub fn download(
        &self,
        request: &DownloadRequest<'_>,
        progress: &mut dyn FnMut(TransferProgress),
        cancel: &dyn Cancellation,
    ) -> Result<()> {
        let parsed = self.checked_url(request.url)?;
        let partial = sibling_with_suffix(request.destination, ".partial");
        let meta_path = sibling_with_suffix(request.destination, ".partial.json");
        let meta = PartialMeta {
            url: request.url.to_owned(),
            digest: request.digest.clone(),
            size: request.size,
        };
        ensure_absent_or_regular(request.destination)?;
        let mut offset = resumable_offset(&partial, &meta_path, &meta, request.size)?;
        if offset == 0 {
            write_meta(&meta_path, &meta)?;
        }

        let complete = request.size.is_some_and(|size| offset == size);
        if !complete {
            let mut http = self.download.get(parsed);
            if let Some(accept) = request.accept {
                http = http.header(reqwest::header::ACCEPT, accept);
            }
            if offset > 0 {
                http = http.header(RANGE, format!("bytes={offset}-"));
            }
            let response = http.send().map_err(|error| request_error(request.url, &error))?;
            let status = response.status();
            if offset > 0 && status == StatusCode::RANGE_NOT_SATISFIABLE {
                // Le fichier partiel est déjà complet ou n'est plus valable.
                remove_partial(&partial, &meta_path)?;
                write_meta(&meta_path, &meta)?;
                return Err(DepsError::new(
                    ErrorKind::TransientNetwork,
                    format!("reprise refusée par le serveur pour {}", request.url),
                ));
            }
            let response = ensure_success(request.url, response)?;
            let partial_content = response.status() == StatusCode::PARTIAL_CONTENT;
            let resumed = offset > 0
                && partial_content
                && content_range_start(response.headers()) == Some(offset);
            if partial_content && !resumed {
                // Une portion qui ne commence pas où la reprise l'attend ne peut
                // être ni ajoutée ni prise pour le fichier entier : on repart de zéro.
                remove_partial(&partial, &meta_path)?;
                write_meta(&meta_path, &meta)?;
                return Err(DepsError::new(
                    ErrorKind::TransientNetwork,
                    format!(
                        "reprise incohérente pour {} ; nouvel essai depuis le début",
                        request.url
                    ),
                ));
            }
            if !resumed {
                offset = 0;
            }
            let total = request
                .size
                .or_else(|| response.content_length().map(|length| length.saturating_add(offset)));
            let mut file = open_partial(&partial, resumed)?;
            if let Err(error) =
                stream_body(response, &mut file, offset, total, request, progress, cancel)
            {
                // Un fichier trop gros ne sera jamais valable : il n'est pas gardé
                // pour une reprise. Une coupure ou une annulation le garde.
                if error.kind == ErrorKind::IntegrityMismatch {
                    drop(file);
                    remove_partial(&partial, &meta_path)?;
                }
                return Err(error);
            }
            file.sync_all().map_err(|error| {
                DepsError::io(format!("synchronisation de {}", partial.readable()), &error)
            })?;
        }

        if let Err(error) = verify_file(&partial, request.digest, request.size) {
            remove_partial(&partial, &meta_path)?;
            return Err(error);
        }
        nemo_fs::rename_retrying(&partial, request.destination).map_err(|error| {
            DepsError::rename(format!("publication de {}", request.destination.readable()), &error)
        })?;
        let _ = std::fs::remove_file(&meta_path);
        Ok(())
    }
}

fn stream_body(
    mut response: Response,
    file: &mut File,
    mut received: u64,
    total: Option<u64>,
    request: &DownloadRequest<'_>,
    progress: &mut dyn FnMut(TransferProgress),
    cancel: &dyn Cancellation,
) -> Result<()> {
    let limit = request.size.unwrap_or(request.max_size);
    let mut buffer = vec![0_u8; 256 * 1024];
    progress(TransferProgress { received, total });
    loop {
        if cancel.is_cancelled() {
            return Err(DepsError::cancelled());
        }
        let read = response.read(&mut buffer).map_err(|error| {
            DepsError::new(
                ErrorKind::TransientNetwork,
                format!("transfert de {} interrompu : {error}", request.url),
            )
        })?;
        if read == 0 {
            break;
        }
        let chunk = buffer.get(..read).unwrap_or_default();
        received = received.saturating_add(u64::try_from(read).unwrap_or(u64::MAX));
        if received > limit {
            return Err(DepsError::new(
                ErrorKind::IntegrityMismatch,
                format!("{} dépasse la taille attendue ({limit} octets)", request.url),
            ));
        }
        file.write_all(chunk)
            .map_err(|error| DepsError::io("écriture du téléchargement", &error))?;
        progress(TransferProgress { received, total });
    }
    if let Some(size) = request.size
        && received < size
    {
        return Err(DepsError::new(
            ErrorKind::TransientNetwork,
            format!("transfert de {} incomplet ({received}/{size} octets)", request.url),
        ));
    }
    Ok(())
}

pub(super) fn sibling_with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.file_name().map(std::ffi::OsStr::to_os_string).unwrap_or_default();
    name.push(suffix);
    path.with_file_name(name)
}

fn ensure_absent_or_regular(path: &Path) -> Result<()> {
    match std::fs::symlink_metadata(path) {
        Ok(_) => Err(DepsError::new(
            ErrorKind::Conflict,
            format!("{} existe déjà ; aucun fichier n'est écrasé", path.readable()),
        )),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(DepsError::io(format!("inspection de {}", path.readable()), &error)),
    }
}

fn resumable_offset(
    partial: &Path,
    meta_path: &Path,
    meta: &PartialMeta,
    size: Option<u64>,
) -> Result<u64> {
    let partial_metadata = match std::fs::symlink_metadata(partial) {
        Ok(metadata) => Some(metadata),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => {
            return Err(DepsError::io(format!("inspection de {}", partial.readable()), &error));
        }
    };
    let Some(metadata) = partial_metadata else {
        let _ = std::fs::remove_file(meta_path);
        return Ok(0);
    };
    if !metadata.file_type().is_file() {
        return Err(DepsError::new(
            ErrorKind::Conflict,
            format!(
                "{} n'est pas un fichier ordinaire ; supprime-le puis recommence",
                partial.readable()
            ),
        ));
    }
    let same_resource = std::fs::read(meta_path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<PartialMeta>(&bytes).ok())
        .is_some_and(|previous| previous == *meta);
    let length = metadata.len();
    if same_resource && size.is_none_or(|size| length <= size) {
        Ok(length)
    } else {
        remove_partial(partial, meta_path)?;
        Ok(0)
    }
}

pub(super) fn write_meta(meta_path: &Path, meta: &PartialMeta) -> Result<()> {
    let bytes = serde_json::to_vec(meta).map_err(|error| {
        DepsError::new(ErrorKind::Io, format!("métadonnées de reprise : {error}"))
    })?;
    nemo_fs::write_atomic(meta_path, &bytes, nemo_fs::Mode::Private)
        .map_err(|error| DepsError::io(format!("écriture de {}", meta_path.readable()), &error))
}

fn open_partial(partial: &Path, append: bool) -> Result<File> {
    let mut options = OpenOptions::new();
    if append {
        options.append(true);
    } else {
        options.write(true).create(true).truncate(true);
    }
    // Un téléchargement en cours reste privé ; l'installation fixe ensuite les
    // droits du fichier publié.
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options
        .open(partial)
        .map_err(|error| DepsError::io(format!("ouverture de {}", partial.readable()), &error))
}

fn remove_partial(partial: &Path, meta_path: &Path) -> Result<()> {
    for path in [partial, meta_path] {
        match std::fs::remove_file(path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(DepsError::io(format!("suppression de {}", path.readable()), &error));
            }
        }
    }
    Ok(())
}
