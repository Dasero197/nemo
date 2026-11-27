// Internal helpers for the service layer.
use super::*;

pub(super) fn ok_check(name: &str, detail: impl Into<String>) -> DoctorCheck {
    DoctorCheck { name: name.to_owned(), status: CheckStatus::Ok, detail: detail.into() }
}
pub(super) fn error_check(name: &str, detail: impl Into<String>) -> DoctorCheck {
    DoctorCheck { name: name.to_owned(), status: CheckStatus::Error, detail: detail.into() }
}
pub(super) fn version_arguments(name: &str) -> &'static [&'static str] {
    match name {
        // FFmpeg/ffprobe et Poppler utilisent un indicateur court pour leur version.
        "ffmpeg" | "ffprobe" => &["-version"],
        "pdftotext" | "pdfimages" | "pdftoppm" => &["-v"],
        "whisper-cli" => &["--version"],
        _ => &["--version"],
    }
}

pub(super) fn check_executable(name: &str) -> DoctorCheck {
    match Command::new(name).args(version_arguments(name)).output() {
        Ok(output) if output.status.success() => {
            let stdout = String::from_utf8_lossy(&output.stdout);
            let stderr = String::from_utf8_lossy(&output.stderr);
            let detail =
                stdout.lines().next().or_else(|| stderr.lines().next()).unwrap_or("installé");
            ok_check(name, detail.to_owned())
        }
        Ok(_) => DoctorCheck {
            name: name.to_owned(),
            status: CheckStatus::Warning,
            detail: format!(
                "commande présente mais {} a échoué",
                version_arguments(name).join(" ")
            ),
        },
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => DoctorCheck {
            name: name.to_owned(),
            status: CheckStatus::OptionalMissing,
            detail: match name {
                "ffmpeg" | "ffprobe" => "requis pour l'inspection/normalisation audio ; source officielle : https://ffmpeg.org/download.html".to_owned(),
                "whisper-cli" => "requis pour la transcription locale ; sources Nemo : ./scripts/install-whisper.cpp.sh, puis ./scripts/find-whisper.sh".to_owned(),
                "pdftotext" => "requis pour l'extraction PDF native ; Poppler : https://poppler.freedesktop.org".to_owned(),
                "pdfimages" => "requis pour les images PDF ; Poppler : https://poppler.freedesktop.org".to_owned(),
                "pdftoppm" => "requis pour le rendu OCR ; Poppler : https://poppler.freedesktop.org".to_owned(),
                "tesseract" => "requis pour l'OCR explicite ; source officielle : https://tesseract-ocr.github.io".to_owned(),
                "typst" => "requis pour l'export PDF ; binaire officiel : https://typst.app".to_owned(),
                _ => "optionnel pour les fonctions actuellement livrées".to_owned(),
            },
        },
        Err(error) => DoctorCheck {
            name: name.to_owned(),
            status: CheckStatus::Warning,
            detail: error.to_string(),
        },
    }
}
