//! Inspection déterministe des fichiers avant leur import dans le vault.
use std::{fs, io::Read, path::Path};

use crate::{Vault, VaultError};

/// Famille matérielle détectée à partir de la signature du fichier.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileKind {
    Audio,
    Pdf,
    Image,
    Document,
    Text,
    Other,
}

/// Résultat d'inspection ; l'extension n'est jamais utilisée seule pour décider du type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileInspection {
    pub kind: FileKind,
    pub mime_type: &'static str,
    pub extension: &'static str,
    pub signature: &'static str,
}

impl Vault {
    /// Identifie un fichier régulier sans suivre un lien symbolique.
    pub fn inspect_file(path: impl AsRef<Path>) -> Result<FileInspection, VaultError> {
        let path = path.as_ref();
        let metadata = fs::symlink_metadata(path)
            .map_err(|source| VaultError::Io { path: path.to_path_buf(), source })?;
        if !metadata.is_file() || metadata.file_type().is_symlink() {
            return Err(VaultError::refused_source(path, &metadata));
        }

        let mut file = fs::File::open(path)
            .map_err(|source| VaultError::Io { path: path.to_path_buf(), source })?;
        let mut sample = [0_u8; 8192];
        let count = file
            .read(&mut sample)
            .map_err(|source| VaultError::Io { path: path.to_path_buf(), source })?;
        let bytes = &sample[..count];
        let extension = path.extension().and_then(|value| value.to_str()).unwrap_or_default();
        Ok(detect(bytes, extension))
    }
}

fn detect(bytes: &[u8], extension: &str) -> FileInspection {
    let ext = extension.to_ascii_lowercase();
    let is = |signature: &[u8]| bytes.starts_with(signature);

    if is(b"%PDF-") {
        return result(FileKind::Pdf, "application/pdf", "pdf", "pdf");
    }
    if is(b"\x89PNG\r\n\x1a\n") {
        return result(FileKind::Image, "image/png", "png", "png");
    }
    if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        return result(FileKind::Image, "image/jpeg", "jpg", "jpeg");
    }
    if is(b"GIF87a") || is(b"GIF89a") {
        return result(FileKind::Image, "image/gif", "gif", "gif");
    }
    if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return result(FileKind::Image, "image/webp", "webp", "webp");
    }
    if is(b"BM") {
        return result(FileKind::Image, "image/bmp", "bmp", "bmp");
    }
    if bytes.starts_with(b"II*\0") || bytes.starts_with(b"MM\0*") {
        return result(FileKind::Image, "image/tiff", "tiff", "tiff");
    }

    // Un BOM UTF-16 (`FF FE` ou `FE FF`) ressemble à une synchro de trame MP3 :
    // il est reconnu avant les signatures audio. Nemo ne lit que l'UTF-8, le
    // texte n'est donc pas traité comme tel, mais il n'est plus pris pour un son.
    if is(b"\xff\xfe") || is(b"\xfe\xff") {
        return result(FileKind::Other, "text/plain; charset=utf-16", "txt", "utf16-text");
    }
    if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WAVE" {
        return result(FileKind::Audio, "audio/wav", "wav", "wav");
    }
    if is(b"fLaC") {
        return result(FileKind::Audio, "audio/flac", "flac", "flac");
    }
    if is(b"OggS") {
        return result(FileKind::Audio, "audio/ogg", "ogg", "ogg");
    }
    if bytes.len() >= 2 && bytes[0] == 0xff && (bytes[1] & 0xf6) == 0xf0 {
        return result(FileKind::Audio, "audio/aac", "aac", "aac-adts");
    }
    if is(b"ID3") || (bytes.len() >= 2 && bytes[0] == 0xff && (bytes[1] & 0xe0) == 0xe0) {
        return result(FileKind::Audio, "audio/mpeg", "mp3", "mp3");
    }
    if bytes.len() >= 16 && &bytes[4..8] == b"ftyp" {
        let major_brand = &bytes[8..12];
        let compatible_audio_brand =
            bytes[16..].as_chunks::<4>().0.iter().any(|brand| brand == b"M4A " || brand == b"M4B ");
        if major_brand == b"M4A " || major_brand == b"M4B " || compatible_audio_brand {
            let is_m4b = major_brand == b"M4B "
                || bytes[16..].as_chunks::<4>().0.iter().any(|brand| brand == b"M4B ");
            return result(
                FileKind::Audio,
                "audio/mp4",
                if is_m4b { "m4b" } else { "m4a" },
                "iso-bmff-audio",
            );
        }
    }

    // Les formats Office modernes sont des ZIP : la signature est vérifiée,
    // puis l'extension sert seulement à distinguer les sous-formats du conteneur.
    if is(b"PK\x03\x04") {
        let (mime, normalized_ext) = match ext.as_str() {
            "docx" => {
                ("application/vnd.openxmlformats-officedocument.wordprocessingml.document", "docx")
            }
            "pptx" => (
                "application/vnd.openxmlformats-officedocument.presentationml.presentation",
                "pptx",
            ),
            "xlsx" => ("application/vnd.openxmlformats-officedocument.spreadsheetml.sheet", "xlsx"),
            _ => return result(FileKind::Other, "application/zip", "zip", "zip"),
        };
        return result(FileKind::Document, mime, normalized_ext, "zip-office");
    }
    if is(b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1") {
        let (mime, normalized_extension) = match ext.as_str() {
            "doc" => ("application/msword", "doc"),
            "ppt" => ("application/vnd.ms-powerpoint", "ppt"),
            "xls" => ("application/vnd.ms-excel", "xls"),
            _ => ("application/x-ole-storage", "ole"),
        };
        return result(FileKind::Document, mime, normalized_extension, "ole-compound");
    }

    if is_probably_utf8_text(bytes) {
        return result(FileKind::Text, "text/plain; charset=utf-8", "txt", "utf8-text");
    }

    result(FileKind::Other, "application/octet-stream", "bin", "unknown")
}

fn is_probably_utf8_text(bytes: &[u8]) -> bool {
    if bytes.is_empty() || bytes.contains(&0) {
        return false;
    }
    let valid = match std::str::from_utf8(bytes) {
        Ok(value) => value,
        Err(error) if error.error_len().is_none() => {
            match std::str::from_utf8(&bytes[..error.valid_up_to()]) {
                Ok(value) => value,
                Err(_) => return false,
            }
        }
        Err(_) => return false,
    };
    valid.chars().all(|character| {
        !character.is_control() || matches!(character, '\n' | '\r' | '\t' | '\u{000c}')
    })
}

fn result(
    kind: FileKind,
    mime_type: &'static str,
    extension: &'static str,
    signature: &'static str,
) -> FileInspection {
    FileInspection { kind, mime_type, extension, signature }
}

#[cfg(test)]
mod tests {
    use super::{FileKind, Vault};
    use std::fs;

    #[test]
    fn detection_uses_signatures_not_only_extensions() -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let pdf = dir.path().join("renamed.data");
        fs::write(&pdf, b"%PDF-1.7\ncontent")?;
        assert_eq!(Vault::inspect_file(pdf)?.kind, FileKind::Pdf);

        let audio = dir.path().join("recording.m4a");
        fs::write(&audio, b"\0\0\0\x18ftypM4A \0\0\0\0")?;
        assert_eq!(Vault::inspect_file(audio)?.kind, FileKind::Audio);

        let image = dir.path().join("photo.bin");
        fs::write(&image, b"\x89PNG\r\n\x1a\ncontent")?;
        assert_eq!(Vault::inspect_file(image)?.kind, FileKind::Image);

        let text = dir.path().join("notes.unknown");
        fs::write(&text, "Régression linéaire\nRégularisation L2".as_bytes())?;
        assert_eq!(Vault::inspect_file(text)?.kind, FileKind::Text);

        let utf16 = dir.path().join("notes-unicode.txt");
        fs::write(&utf16, b"\xff\xfeN\0o\0t\0e\0")?;
        assert_eq!(Vault::inspect_file(utf16)?.kind, FileKind::Other);
        let mp3 = dir.path().join("frame.mp3");
        fs::write(&mp3, b"\xff\xfb\x90\x64\0\0")?;
        assert_eq!(Vault::inspect_file(mp3)?.kind, FileKind::Audio);
        Ok(())
    }

    #[test]
    #[cfg(unix)]
    fn inspection_rejects_directories_and_symlinks() -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let target = dir.path().join("target.pdf");
        fs::write(&target, b"%PDF-1.7")?;
        let link = dir.path().join("link.pdf");
        std::os::unix::fs::symlink(&target, &link)?;
        let link_message = Vault::inspect_file(&link).err().map(|e| e.to_string());
        let link_message = link_message.ok_or("lien accepté")?;
        assert!(link_message.contains("lien symbolique"), "{link_message}");
        assert!(!link_message.contains("relatif"), "{link_message}");
        let dir_message = Vault::inspect_file(dir.path()).err().map(|e| e.to_string());
        let dir_message = dir_message.ok_or("dossier accepté")?;
        assert!(dir_message.contains("est un dossier"), "{dir_message}");
        assert!(dir_message.contains("nemo ingest add"), "{dir_message}");
        Ok(())
    }
}
