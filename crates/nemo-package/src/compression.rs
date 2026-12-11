//! Profils Zstandard et encodeur capable de changer de niveau entre deux trames.
use std::io::{self, Write};

use crate::manifest::CompressionInfo;

/// Fenêtre des correspondances longues du profil maximal : 2^27 = 128 Mio.
pub(crate) const LONG_WINDOW_LOG: u32 = 27;
/// Niveau de la trame finale qui regroupe les contenus déjà compressés.
const PRECOMPRESSED_LEVEL: i32 = 3;

/// Compromis taille/temps de l'export. Le format ne change pas : tout lecteur lit tous
/// les profils.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum CompressionProfile {
    /// Plus petit fichier sans perte (niveau 19, fenêtre longue 128 Mio, multi-cœurs).
    #[default]
    Maximum,
    /// Bon taux pour un temps modéré (niveau 12, fenêtre longue).
    Balanced,
    /// Export rapide (niveau 3).
    Fast,
}

impl CompressionProfile {
    /// Nom stable du profil.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Maximum => "maximum",
            Self::Balanced => "balanced",
            Self::Fast => "fast",
        }
    }

    /// Profil depuis son nom stable.
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "maximum" => Some(Self::Maximum),
            "balanced" => Some(Self::Balanced),
            "fast" => Some(Self::Fast),
            _ => None,
        }
    }

    const fn level(self) -> i32 {
        match self {
            Self::Maximum => 19,
            Self::Balanced => 12,
            Self::Fast => 3,
        }
    }

    const fn long_window(self) -> Option<u32> {
        match self {
            Self::Maximum | Self::Balanced => Some(LONG_WINDOW_LOG),
            Self::Fast => None,
        }
    }

    pub(crate) fn info(self) -> CompressionInfo {
        CompressionInfo {
            algorithm: "zstd".to_owned(),
            profile: self.as_str().to_owned(),
            level: self.level(),
            long_window_log: self.long_window(),
        }
    }
}

/// Extensions de contenus déjà compressés : les recompresser fort coûte du temps sans gain.
const PRECOMPRESSED_EXTENSIONS: &[&str] = &[
    "7z", "aac", "avif", "br", "bz2", "docx", "epub", "flac", "gif", "gz", "heic", "jpeg", "jpg",
    "m4a", "m4v", "mkv", "mov", "mp3", "mp4", "odp", "ods", "odt", "ogg", "opus", "png", "pptx",
    "rar", "webm", "webp", "xlsx", "xz", "zip", "zst",
];

/// Vrai si le nom désigne un format déjà compressé (d'après son extension).
#[must_use]
pub fn is_precompressed_name(name: &str) -> bool {
    name.rsplit_once('.').is_some_and(|(_, extension)| {
        let extension = extension.to_ascii_lowercase();
        PRECOMPRESSED_EXTENSIONS.contains(&extension.as_str())
    })
}

fn workers() -> u32 {
    std::thread::available_parallelism()
        .map(|count| u32::try_from(count.get()).unwrap_or(1))
        .unwrap_or(1)
        .clamp(1, 16)
}

fn encoder<W: Write>(
    writer: W,
    level: i32,
    long_window: Option<u32>,
) -> io::Result<zstd::stream::write::Encoder<'static, W>> {
    let mut encoder = zstd::stream::write::Encoder::new(writer, level)?;
    encoder.include_checksum(true)?;
    if let Some(window) = long_window {
        encoder.long_distance_matching(true)?;
        encoder.window_log(window)?;
    }
    let workers = workers();
    if workers > 1 {
        encoder.multithread(workers)?;
    }
    Ok(encoder)
}

/// Encodeur Zstandard dont le niveau peut baisser pour la fin de l'archive : la trame
/// courante est terminée et une nouvelle commence. Les lecteurs Zstandard enchaînent
/// les trames de façon transparente.
pub(crate) struct FramedEncoder<W: Write> {
    current: Option<zstd::stream::write::Encoder<'static, W>>,
    switched: bool,
}

impl<W: Write> FramedEncoder<W> {
    pub(crate) fn new(writer: W, profile: CompressionProfile) -> io::Result<Self> {
        Ok(Self {
            current: Some(encoder(writer, profile.level(), profile.long_window())?),
            switched: false,
        })
    }

    /// Passe au niveau des contenus déjà compressés (une seule fois).
    pub(crate) fn switch_to_precompressed(&mut self) -> io::Result<()> {
        if self.switched {
            return Ok(());
        }
        let writer = self.take()?.finish()?;
        self.current = Some(encoder(writer, PRECOMPRESSED_LEVEL, None)?);
        self.switched = true;
        Ok(())
    }

    pub(crate) fn finish(mut self) -> io::Result<W> {
        self.take()?.finish()
    }

    fn take(&mut self) -> io::Result<zstd::stream::write::Encoder<'static, W>> {
        self.current.take().ok_or_else(|| io::Error::other("encodeur zstd déjà terminé"))
    }

    fn active(&mut self) -> io::Result<&mut zstd::stream::write::Encoder<'static, W>> {
        self.current.as_mut().ok_or_else(|| io::Error::other("encodeur zstd déjà terminé"))
    }
}

impl<W: Write> Write for FramedEncoder<W> {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        self.active()?.write(buffer)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.active()?.flush()
    }
}
