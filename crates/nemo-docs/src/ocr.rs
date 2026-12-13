//! Reconnaissance de caractères (Tesseract) d'images et de pages rendues.

use super::tools::run_command;
use super::*;

pub(super) struct OcrCandidate {
    pub(super) image_index: Option<u32>,
    pub(super) text: String,
}

pub(super) fn native_text_needs_page_ocr(text: &str) -> bool {
    text.chars().filter(|character| character.is_alphanumeric()).count()
        < MIN_NATIVE_TEXT_CHARS_FOR_PAGE_OCR
}
pub(super) fn recognize_image(
    image: &Path,
    options: ExtractionOptions<'_>,
) -> Result<String, DocumentError> {
    let output = run_command(
        "tesseract",
        Command::new(options.tesseract)
            .arg(image)
            .arg("stdout")
            .args(["-l", options.ocr_languages]),
    )?;
    String::from_utf8(output.stdout)
        .map(|text| text.trim().to_owned())
        .map_err(|_| DocumentError::InvalidUtf8)
}

pub(super) fn recognize_rendered_page(
    input: &Path,
    page_number: u32,
    temp: &TempDir,
    options: ExtractionOptions<'_>,
) -> Result<String, DocumentError> {
    let prefix = temp.path().join(format!("page-{page_number}-rendered"));
    let page = page_number.to_string();
    run_command(
        "pdftoppm",
        Command::new("pdftoppm")
            .args(["-f", &page, "-l", &page, "-png", "-singlefile"])
            .arg(input)
            .arg(&prefix),
    )?;
    let rendered = prefix.with_extension("png");
    let text = recognize_image(&rendered, options);
    // Le rendu n'est utile qu'à cet OCR : il est retiré aussitôt, succès ou échec.
    let _ = std::fs::remove_file(&rendered);
    text
}
