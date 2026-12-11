//! Extraction documentaire locale avec provenance par page et par bloc.
#![forbid(unsafe_code)]

use std::{
    collections::{HashMap, HashSet},
    ffi::OsStr,
    path::{Path, PathBuf},
    process::{Command, Output},
};

use serde::{Deserialize, Serialize};
use tempfile::TempDir;
use thiserror::Error;

const MAX_PDF_SIZE: u64 = 1_073_741_824;
const MAX_EMBEDDED_IMAGES_PER_DOCUMENT: usize = 512;
const MAX_EXTRACTED_IMAGE_BYTES: u64 = 536_870_912;
pub const MIN_NATIVE_TEXT_CHARS_FOR_PAGE_OCR: usize = 24;
pub const OCR_STRATEGY: &str = "embedded_images_then_low_text_page_render";
pub const EXTRACTION_ENGINE_ID: &str = "poppler+pdfimages+pdftoppm+tesseract";

#[derive(Debug, Error)]
pub enum DocumentError {
    #[error("accès au PDF {path}: {source}")]
    Io { path: PathBuf, source: std::io::Error },
    #[error("le fichier doit être un PDF régulier non symbolique: {0}")]
    InvalidInput(PathBuf),
    #[error("le PDF dépasse la limite de taille de {MAX_PDF_SIZE} octets")]
    TooLarge,
    #[error("le PDF contient plus de {MAX_EMBEDDED_IMAGES_PER_DOCUMENT} images à inspecter")]
    TooManyImages,
    #[error(
        "les images extraites dépassent la limite totale de {MAX_EXTRACTED_IMAGE_BYTES} octets"
    )]
    ExtractedImagesTooLarge,
    #[error("outil {tool} introuvable ou impossible à lancer: {source}")]
    ToolLaunch { tool: &'static str, source: std::io::Error },
    #[error("outil {tool} a échoué (code {code:?}): {stderr}")]
    ToolFailed { tool: &'static str, code: Option<i32>, stderr: String },
    #[error("la sortie de pdftotext ou tesseract n'est pas UTF-8")]
    InvalidUtf8,
    #[error("le PDF ne contient aucune page exploitable")]
    EmptyDocument,
    #[error("arrêt demandé : outil {tool} interrompu")]
    Interrupted { tool: &'static str },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtractedBlock {
    pub block_index: u32,
    pub origin: ExtractionOrigin,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image_index: Option<u32>,
    pub text: String,
    /// Signale un chevauchement lexical possible avec le texte natif.
    /// Le bloc est conservé : ce signal n'est pas une preuve de doublon.
    pub possible_overlap_with_native: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExtractionOrigin {
    Native,
    Ocr,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtractedPage {
    pub page_number: u32,
    /// Texte agrégé des blocs, natifs d'abord puis OCR.
    pub text: String,
    pub extraction_method: ExtractionMethod,
    pub blocks: Vec<ExtractedBlock>,
    pub ocr_attempted: bool,
    pub duplicate_blocks_suppressed: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExtractionMethod {
    Native,
    Ocr,
    Mixed,
    Empty,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtractionOutput {
    pub source_path: String,
    pub pages: Vec<ExtractedPage>,
    /// Nombre de pages contenant du texte natif, y compris les pages mixtes.
    pub native_pages: u32,
    /// Nombre de pages contenant au moins un bloc OCR conservé.
    pub ocr_pages: u32,
    pub mixed_pages: u32,
    pub ocr_attempted_pages: u32,
    pub embedded_images_detected: u32,
    pub empty_pages: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExtractionOptions<'a> {
    /// OCR des images intégrées et des pages dont le texte natif est très faible.
    pub ocr: bool,
    /// Langues Tesseract, par exemple `fra+eng`.
    pub ocr_languages: &'a str,
    /// Exécutable Tesseract à lancer : `tesseract` (cherché dans le `PATH`)
    /// ou le chemin résolu par l'appelant.
    pub tesseract: &'a Path,
}

impl Default for ExtractionOptions<'static> {
    fn default() -> Self {
        let defaults = &nemo_config::defaults().document_extraction;
        Self {
            ocr: defaults.ocr,
            ocr_languages: defaults.ocr_languages.as_str(),
            tesseract: Path::new("tesseract"),
        }
    }
}

struct OcrCandidate {
    image_index: Option<u32>,
    text: String,
}

#[derive(Default)]
struct PageImageEntries {
    output_file_count: usize,
    /// Couples the sequential output file index with the one-based actual image index.
    image_output_indices: Vec<(usize, u32)>,
}

struct PdfImageListing {
    pages: HashMap<u32, PageImageEntries>,
    image_count: usize,
}

/// Adaptateur Poppler + Tesseract ; les outils sont appelés sans shell.
pub struct PdfExtractor;

impl PdfExtractor {
    pub fn extract(
        input: &Path,
        options: ExtractionOptions<'_>,
    ) -> Result<ExtractionOutput, DocumentError> {
        Self::extract_with_progress(input, options, |_, _| {})
    }

    /// Extrait le document et signale chaque page terminée sans imposer de modèle de progression.
    pub fn extract_with_progress<F>(
        input: &Path,
        options: ExtractionOptions<'_>,
        mut on_page_progress: F,
    ) -> Result<ExtractionOutput, DocumentError>
    where
        F: FnMut(usize, usize),
    {
        validate_pdf(input)?;
        let output = run_command(
            "pdftotext",
            Command::new("pdftotext").args(["-layout", "-enc", "UTF-8"]).arg(input).arg("-"),
        )?;
        let native_text =
            String::from_utf8(output.stdout).map_err(|_| DocumentError::InvalidUtf8)?;
        let native_pages = split_pages(&native_text);
        if native_pages.is_empty() {
            return Err(DocumentError::EmptyDocument);
        }

        let (image_pages, embedded_images_detected) = if options.ocr {
            let listing =
                run_command("pdfimages", Command::new("pdfimages").arg("-list").arg(input))?;
            let parsed = parse_pdfimages_listing(&String::from_utf8_lossy(&listing.stdout));
            if parsed.image_count > MAX_EMBEDDED_IMAGES_PER_DOCUMENT {
                return Err(DocumentError::TooManyImages);
            }
            (parsed.pages, u32::try_from(parsed.image_count).unwrap_or(u32::MAX))
        } else {
            (HashMap::new(), 0)
        };

        let temp = if options.ocr {
            Some(
                TempDir::new()
                    .map_err(|source| DocumentError::Io { path: std::env::temp_dir(), source })?,
            )
        } else {
            None
        };

        let total_pages = native_pages.len();
        let mut pages = Vec::with_capacity(total_pages);
        let mut extracted_image_bytes = 0_u64;
        for (page_index, native_page) in native_pages.into_iter().enumerate() {
            let page_number = u32::try_from(page_index + 1).unwrap_or(u32::MAX);
            let page_images = image_pages.get(&page_number);
            let has_embedded_images =
                page_images.is_some_and(|images| !images.image_output_indices.is_empty());
            let needs_page_ocr = native_text_needs_page_ocr(&native_page);
            let should_ocr = options.ocr && (has_embedded_images || needs_page_ocr);
            let mut ocr_candidates = Vec::new();

            if should_ocr {
                let temp_dir = temp
                    .as_ref()
                    .ok_or_else(|| DocumentError::InvalidInput(input.to_path_buf()))?;
                if has_embedded_images {
                    let images = match page_images {
                        Some(entries) => {
                            extract_embedded_images(input, page_number, entries, temp_dir)?
                        }
                        None => Vec::new(),
                    };
                    let expected_image_count = page_images
                        .map(|entries| entries.image_output_indices.len())
                        .unwrap_or_default();
                    for (image_index, image_path) in &images {
                        let metadata = std::fs::symlink_metadata(image_path).map_err(|source| {
                            DocumentError::Io { path: image_path.clone(), source }
                        })?;
                        extracted_image_bytes = extracted_image_bytes
                            .checked_add(metadata.len())
                            .ok_or(DocumentError::ExtractedImagesTooLarge)?;
                        if extracted_image_bytes > MAX_EXTRACTED_IMAGE_BYTES {
                            return Err(DocumentError::ExtractedImagesTooLarge);
                        }
                        ocr_candidates.push(OcrCandidate {
                            image_index: Some(*image_index),
                            text: recognize_image(image_path, options)?,
                        });
                    }
                    // If Poppler listed an image but could not publish every expected file,
                    // OCR the rendered page as a completeness fallback instead of losing text.
                    if images.len() != expected_image_count {
                        ocr_candidates.push(OcrCandidate {
                            image_index: None,
                            text: recognize_rendered_page(input, page_number, temp_dir, options)?,
                        });
                    }
                } else {
                    ocr_candidates.push(OcrCandidate {
                        image_index: None,
                        text: recognize_rendered_page(input, page_number, temp_dir, options)?,
                    });
                }
            }

            pages.push(assemble_page(page_number, &native_page, ocr_candidates, should_ocr));
            on_page_progress(page_index + 1, total_pages);
        }

        let count_pages = |method: ExtractionMethod| {
            u32::try_from(pages.iter().filter(|page| page.extraction_method == method).count())
                .unwrap_or(u32::MAX)
        };
        let native_page_count = u32::try_from(
            pages
                .iter()
                .filter(|page| {
                    page.blocks.iter().any(|block| block.origin == ExtractionOrigin::Native)
                })
                .count(),
        )
        .unwrap_or(u32::MAX);
        let ocr_page_count = u32::try_from(
            pages
                .iter()
                .filter(|page| {
                    page.blocks.iter().any(|block| block.origin == ExtractionOrigin::Ocr)
                })
                .count(),
        )
        .unwrap_or(u32::MAX);
        let ocr_attempted_pages =
            u32::try_from(pages.iter().filter(|page| page.ocr_attempted).count())
                .unwrap_or(u32::MAX);
        let mixed_pages = count_pages(ExtractionMethod::Mixed);
        let empty_pages = count_pages(ExtractionMethod::Empty);

        Ok(ExtractionOutput {
            source_path: input.display().to_string(),
            pages,
            native_pages: native_page_count,
            ocr_pages: ocr_page_count,
            mixed_pages,
            ocr_attempted_pages,
            embedded_images_detected,
            empty_pages,
        })
    }
}

fn validate_pdf(input: &Path) -> Result<(), DocumentError> {
    let metadata = std::fs::symlink_metadata(input)
        .map_err(|source| DocumentError::Io { path: input.to_path_buf(), source })?;
    if !metadata.is_file() || metadata.file_type().is_symlink() {
        return Err(DocumentError::InvalidInput(input.to_path_buf()));
    }
    if metadata.len() > MAX_PDF_SIZE {
        return Err(DocumentError::TooLarge);
    }
    let mut file = std::fs::File::open(input)
        .map_err(|source| DocumentError::Io { path: input.to_path_buf(), source })?;
    let mut signature = [0_u8; 5];
    use std::io::Read;
    let read = file
        .read(&mut signature)
        .map_err(|source| DocumentError::Io { path: input.to_path_buf(), source })?;
    if read != signature.len() || &signature != b"%PDF-" {
        return Err(DocumentError::InvalidInput(input.to_path_buf()));
    }
    Ok(())
}

/// Lance un outil PDF isolé des signaux du terminal et supervisé par
/// `nemo-shutdown` : un arrêt demandé termine l'outil (et ses enfants) au lieu
/// d'attendre la fin d'un OCR de plusieurs minutes.
fn run_command(tool: &'static str, command: &mut Command) -> Result<Output, DocumentError> {
    use std::process::Stdio;
    use std::sync::mpsc;
    use std::time::Duration;

    command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    nemo_shutdown::process::isolate(command);
    let child = command.spawn().map_err(|source| DocumentError::ToolLaunch { tool, source })?;
    let guard = nemo_shutdown::process::supervise(format!("outil PDF {tool}"), &child);
    let (sender, receiver) = mpsc::channel();
    std::thread::Builder::new()
        .name(format!("nemo-docs-{tool}"))
        .spawn(move || {
            let _sent = sender.send(child.wait_with_output());
        })
        .map_err(|source| DocumentError::ToolLaunch { tool, source })?;
    let shutdown = nemo_shutdown::token();
    let output = loop {
        match receiver.recv_timeout(Duration::from_millis(100)) {
            Ok(result) => {
                break result.map_err(|source| DocumentError::ToolLaunch { tool, source })?;
            }
            Err(mpsc::RecvTimeoutError::Timeout) if shutdown.is_requested() => {
                guard.terminate();
                return Err(DocumentError::Interrupted { tool });
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Err(DocumentError::ToolLaunch {
                    tool,
                    source: std::io::Error::other("surveillance de l'outil interrompue"),
                });
            }
        }
    };
    drop(guard);
    if !output.status.success() {
        return Err(DocumentError::ToolFailed {
            tool,
            code: output.status.code(),
            stderr: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        });
    }
    Ok(output)
}

fn parse_pdfimages_listing(listing: &str) -> PdfImageListing {
    let mut pages = HashMap::<u32, PageImageEntries>::new();
    let mut image_count = 0_usize;
    for line in listing.lines() {
        let mut fields = line.split_whitespace();
        let Some(page_field) = fields.next() else {
            continue;
        };
        let Some(_number_field) = fields.next() else {
            continue;
        };
        let Some(image_kind) = fields.next() else {
            continue;
        };
        let Ok(page_number) = page_field.parse::<u32>() else {
            continue;
        };
        if !matches!(image_kind, "image" | "mask" | "smask") {
            continue;
        }
        let page_entries = pages.entry(page_number).or_default();
        let output_file_index = page_entries.output_file_count;
        page_entries.output_file_count = page_entries.output_file_count.saturating_add(1);
        if image_kind == "image" {
            let image_index =
                u32::try_from(page_entries.image_output_indices.len() + 1).unwrap_or(u32::MAX);
            page_entries.image_output_indices.push((output_file_index, image_index));
            image_count = image_count.saturating_add(1);
        }
    }
    PdfImageListing { pages, image_count }
}

fn native_text_needs_page_ocr(text: &str) -> bool {
    text.chars().filter(|character| character.is_alphanumeric()).count()
        < MIN_NATIVE_TEXT_CHARS_FOR_PAGE_OCR
}

fn extract_embedded_images(
    input: &Path,
    page_number: u32,
    entries: &PageImageEntries,
    temp: &TempDir,
) -> Result<Vec<(u32, PathBuf)>, DocumentError> {
    let prefix = temp.path().join(format!("page-{page_number}-image"));
    let page = page_number.to_string();
    run_command(
        "pdfimages",
        Command::new("pdfimages").args(["-f", &page, "-l", &page, "-png"]).arg(input).arg(&prefix),
    )?;
    collect_extracted_images(temp, &prefix, entries)
}

fn collect_extracted_images(
    temp: &TempDir,
    prefix: &Path,
    entries: &PageImageEntries,
) -> Result<Vec<(u32, PathBuf)>, DocumentError> {
    let prefix_name = prefix
        .file_name()
        .and_then(OsStr::to_str)
        .ok_or_else(|| DocumentError::InvalidInput(prefix.to_path_buf()))?;
    let mut extracted_by_index = HashMap::<usize, PathBuf>::new();
    let directory = std::fs::read_dir(temp.path())
        .map_err(|source| DocumentError::Io { path: temp.path().to_path_buf(), source })?;
    for entry in directory {
        let entry = entry
            .map_err(|source| DocumentError::Io { path: temp.path().to_path_buf(), source })?;
        let file_name = entry.file_name();
        let Some(output_file_index) = extracted_image_file_index(&file_name, prefix_name) else {
            continue;
        };
        if !is_supported_image(&entry.path()) {
            continue;
        }
        let path = entry.path();
        let metadata = std::fs::symlink_metadata(&path)
            .map_err(|source| DocumentError::Io { path: path.clone(), source })?;
        if metadata.is_file() && !metadata.file_type().is_symlink() {
            extracted_by_index.insert(output_file_index, path);
        }
    }

    let mut images = entries
        .image_output_indices
        .iter()
        .filter_map(|(output_file_index, image_index)| {
            extracted_by_index.get(output_file_index).map(|path| (*image_index, path.clone()))
        })
        .collect::<Vec<_>>();
    images.sort_by_key(|(image_index, _)| *image_index);
    Ok(images)
}

fn extracted_image_file_index(file_name: &OsStr, prefix_name: &str) -> Option<usize> {
    let file_name = file_name.to_str()?;
    let suffix = file_name.strip_prefix(prefix_name)?.strip_prefix('-')?;
    let index = suffix.split('.').next()?;
    index.parse::<usize>().ok()
}

fn is_supported_image(path: &Path) -> bool {
    matches!(
        path.extension().and_then(OsStr::to_str).unwrap_or_default().to_ascii_lowercase().as_str(),
        "png" | "jpg" | "jpeg" | "pbm" | "pgm" | "ppm" | "tif" | "tiff"
    )
}

fn recognize_image(image: &Path, options: ExtractionOptions<'_>) -> Result<String, DocumentError> {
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

fn recognize_rendered_page(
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
    recognize_image(&prefix.with_extension("png"), options)
}

fn split_pages(text: &str) -> Vec<String> {
    let mut pages = text.split('\u{000c}').map(str::to_owned).collect::<Vec<_>>();
    if pages.last().is_some_and(String::is_empty) {
        pages.pop();
    }
    pages
}

fn normalize_for_comparison(text: &str) -> String {
    let mut normalized = String::new();
    let mut pending_space = false;
    for character in text.chars().flat_map(char::to_lowercase) {
        if character.is_alphanumeric() {
            if pending_space && !normalized.is_empty() {
                normalized.push(' ');
            }
            normalized.push(character);
            pending_space = false;
        } else {
            pending_space = true;
        }
    }
    normalized
}

fn has_possible_token_overlap(native_text: &str, ocr_text: &str) -> bool {
    let native_tokens = normalize_for_comparison(native_text)
        .split_whitespace()
        .map(str::to_owned)
        .collect::<HashSet<_>>();
    normalize_for_comparison(ocr_text).split_whitespace().any(|token| native_tokens.contains(token))
}

fn is_confident_native_duplicate(native_normalized: &str, candidate_normalized: &str) -> bool {
    if native_normalized == candidate_normalized {
        return true;
    }
    candidate_normalized.chars().count() >= 18
        && candidate_normalized.split_whitespace().count() >= 3
        && native_normalized.contains(candidate_normalized)
}

fn assemble_page(
    page_number: u32,
    native_text: &str,
    ocr_candidates: Vec<OcrCandidate>,
    ocr_attempted: bool,
) -> ExtractedPage {
    let native_text = native_text.trim();
    let native_normalized = normalize_for_comparison(native_text);
    let mut blocks = Vec::new();
    let mut known_text = HashSet::new();
    let mut duplicate_blocks_suppressed = 0_u32;

    if !native_text.is_empty() {
        if !native_normalized.is_empty() {
            known_text.insert(native_normalized.clone());
        }
        blocks.push(ExtractedBlock {
            block_index: 1,
            origin: ExtractionOrigin::Native,
            image_index: None,
            text: native_text.to_owned(),
            possible_overlap_with_native: false,
        });
    }

    for candidate in ocr_candidates {
        let text = candidate.text.trim();
        if text.is_empty() {
            continue;
        }
        let normalized = normalize_for_comparison(text);
        if normalized.is_empty() {
            continue;
        }
        let already_present_in_native = !native_normalized.is_empty()
            && is_confident_native_duplicate(&native_normalized, &normalized);
        if already_present_in_native || !known_text.insert(normalized) {
            duplicate_blocks_suppressed = duplicate_blocks_suppressed.saturating_add(1);
            continue;
        }
        let block_index = u32::try_from(blocks.len() + 1).unwrap_or(u32::MAX);
        blocks.push(ExtractedBlock {
            block_index,
            origin: ExtractionOrigin::Ocr,
            image_index: candidate.image_index,
            text: text.to_owned(),
            possible_overlap_with_native: !native_text.is_empty()
                && has_possible_token_overlap(native_text, text),
        });
    }

    let has_native = blocks.iter().any(|block| block.origin == ExtractionOrigin::Native);
    let has_ocr = blocks.iter().any(|block| block.origin == ExtractionOrigin::Ocr);
    let extraction_method = match (has_native, has_ocr) {
        (true, true) => ExtractionMethod::Mixed,
        (true, false) => ExtractionMethod::Native,
        (false, true) => ExtractionMethod::Ocr,
        (false, false) => ExtractionMethod::Empty,
    };
    let text = blocks.iter().map(|block| block.text.as_str()).collect::<Vec<_>>().join("\n\n");

    ExtractedPage {
        page_number,
        text,
        extraction_method,
        blocks,
        ocr_attempted,
        duplicate_blocks_suppressed,
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn splits_native_text_by_form_feed_and_keeps_page_numbers() {
        let pages = split_pages("Page un\x0CPage deux\x0C");
        assert_eq!(pages, vec!["Page un", "Page deux"]);
    }

    #[test]
    fn keeps_empty_page_between_native_pages() {
        let pages = split_pages("Page un\x0C\x0CPage trois\x0C");
        assert_eq!(pages, vec!["Page un", "", "Page trois"]);
    }

    #[test]
    fn default_options_disable_ocr_and_use_french_english() {
        assert_eq!(
            ExtractionOptions::default(),
            ExtractionOptions {
                ocr: false,
                ocr_languages: "fra+eng",
                tesseract: Path::new("tesseract")
            }
        );
    }

    #[test]
    fn parses_embedded_image_pages_and_ignores_masks_and_headers() {
        let listing = "page num type width height color comp bpc enc interp object ID x-ppi y-ppi size ratio\n--------------------------------------------------------------------------------\n  1   0 image 1200 800 rgb 3 8 jpeg no 12 0 150 150 45K 1.2%\n  1   1 smask 1200 800 gray 1 8 image no 12 0 150 150 4K 0.4%\n  1   2 image 300 200 rgb 3 8 jpeg no 14 0 96 96 8K 1.0%\n  3   0 image 640 480 gray 1 8 jpeg no 18 0 96 96 22K 2.0%\n";
        let parsed = parse_pdfimages_listing(listing);
        assert_eq!(parsed.pages.len(), 2);
        assert_eq!(parsed.image_count, 3);
        let first_page = parsed.pages.get(&1).unwrap();
        assert_eq!(first_page.output_file_count, 3);
        assert_eq!(first_page.image_output_indices, vec![(0, 1), (2, 2)]);
        let third_page = parsed.pages.get(&3).unwrap();
        assert_eq!(third_page.image_output_indices, vec![(0, 1)]);
    }

    #[test]
    fn collector_excludes_mask_files_from_ocr_candidates() {
        let temp = TempDir::new().unwrap();
        let prefix = temp.path().join("page-1-image");
        let image = temp.path().join("page-1-image-000.png");
        let mask = temp.path().join("page-1-image-001.png");
        std::fs::write(&image, b"image").unwrap();
        std::fs::write(&mask, b"mask").unwrap();
        let entries = PageImageEntries { output_file_count: 2, image_output_indices: vec![(0, 1)] };
        let images = collect_extracted_images(&temp, &prefix, &entries).unwrap();
        assert_eq!(images, vec![(1, image)]);
    }

    #[test]
    fn extracted_image_filename_maps_poppler_output_sequence() {
        assert_eq!(
            extracted_image_file_index(OsStr::new("page-2-image-003.png"), "page-2-image"),
            Some(3)
        );
        assert_eq!(
            extracted_image_file_index(OsStr::new("page-2-image-004.smask"), "page-2-image"),
            Some(4)
        );
        assert_eq!(
            extracted_image_file_index(OsStr::new("page-20-image-003.png"), "page-2-image"),
            None
        );
    }

    #[test]
    fn short_native_pages_are_ocr_candidates_but_normal_pages_are_not() {
        assert!(native_text_needs_page_ocr(""));
        assert!(native_text_needs_page_ocr("Titre 2026"));
        assert!(!native_text_needs_page_ocr(
            "Cette page contient suffisamment de texte natif pour ne pas exiger un OCR intégral."
        ));
    }

    #[test]
    fn mixed_page_keeps_native_and_ocr_blocks_with_overlap_warning() {
        let page = assemble_page(
            2,
            "La régression logistique est un modèle.",
            vec![OcrCandidate {
                image_index: Some(1),
                text: "Schéma de régression logistique : modèle et probabilités".to_owned(),
            }],
            true,
        );
        assert_eq!(page.extraction_method, ExtractionMethod::Mixed);
        assert_eq!(page.blocks.len(), 2);
        assert_eq!(page.blocks[0].origin, ExtractionOrigin::Native);
        assert_eq!(page.blocks[1].origin, ExtractionOrigin::Ocr);
        assert_eq!(page.blocks[1].image_index, Some(1));
        assert!(page.blocks[1].possible_overlap_with_native);
        assert!(page.text.contains("La régression logistique est un modèle."));
        assert!(page.text.contains("Schéma de régression"));
    }

    #[test]
    fn exact_duplicate_ocr_is_suppressed_but_partial_overlap_is_retained() {
        let page = assemble_page(
            1,
            "La régression logistique est un modèle de classification.",
            vec![
                OcrCandidate { image_index: Some(1), text: "LA RÉGRESSION LOGISTIQUE".to_owned() },
                OcrCandidate {
                    image_index: Some(2),
                    text: "Modèle de classification binaire".to_owned(),
                },
            ],
            true,
        );
        assert_eq!(page.duplicate_blocks_suppressed, 1);
        assert_eq!(page.blocks.len(), 2);
        assert_eq!(page.blocks[1].origin, ExtractionOrigin::Ocr);
        assert!(page.blocks[1].possible_overlap_with_native);
        assert!(page.text.contains("Modèle de classification binaire"));
    }

    #[test]
    fn short_ocr_overlap_is_kept_instead_of_being_assumed_a_duplicate() {
        let page = assemble_page(
            1,
            "La théorie de la classification est présentée ici.",
            vec![OcrCandidate { image_index: Some(1), text: "de".to_owned() }],
            true,
        );
        assert_eq!(page.blocks.len(), 2);
        assert_eq!(page.duplicate_blocks_suppressed, 0);
        assert!(page.blocks[1].possible_overlap_with_native);
    }

    #[test]
    fn ocr_only_and_empty_pages_keep_distinct_statuses() {
        let ocr_page = assemble_page(
            1,
            "",
            vec![OcrCandidate { image_index: None, text: "Contenu scanné reconnu".to_owned() }],
            true,
        );
        assert_eq!(ocr_page.extraction_method, ExtractionMethod::Ocr);
        assert_eq!(ocr_page.blocks[0].origin, ExtractionOrigin::Ocr);

        let empty_page = assemble_page(2, "", Vec::new(), true);
        assert_eq!(empty_page.extraction_method, ExtractionMethod::Empty);
        assert!(empty_page.ocr_attempted);
        assert!(empty_page.blocks.is_empty());
    }

    #[test]
    fn rejects_non_pdf_signature() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("not.pdf");
        std::fs::write(&path, b"plain text").unwrap();
        assert!(matches!(validate_pdf(&path), Err(DocumentError::InvalidInput(_))));
    }

    #[cfg(unix)]
    #[test]
    fn rejects_symlink_input() {
        use std::os::unix::fs::symlink;
        let temp = tempfile::tempdir().unwrap();
        let target = temp.path().join("target.pdf");
        let link = temp.path().join("link.pdf");
        std::fs::write(&target, b"%PDF-1.7").unwrap();
        symlink(&target, &link).unwrap();
        assert!(matches!(validate_pdf(&link), Err(DocumentError::InvalidInput(_))));
    }
}
