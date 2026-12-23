//! Extraction documentaire locale avec provenance par page et par bloc.
#![forbid(unsafe_code)]

use nemo_fs::ReadablePath;
use std::{
    collections::{HashMap, HashSet},
    ffi::OsStr,
    ops::RangeInclusive,
    path::{Path, PathBuf},
    process::{Command, Output},
};

use serde::{Deserialize, Serialize};
use tempfile::TempDir;
use thiserror::Error;

mod assemble;
mod ocr;
mod poppler;
mod tools;

use assemble::{assemble_page, split_pages};
use ocr::{OcrCandidate, native_text_needs_page_ocr, recognize_image, recognize_rendered_page};
use poppler::{extract_embedded_images, parse_pdfimages_listing};
pub use tools::PdfProblem;
use tools::{run_command, validate_pdf};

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
    #[error(
        "les images extraites dépassent la limite totale de {MAX_EXTRACTED_IMAGE_BYTES} octets"
    )]
    ExtractedImagesTooLarge,
    #[error("outil {tool} introuvable ou impossible à lancer: {source}")]
    ToolLaunch { tool: &'static str, source: std::io::Error },
    /// L'outil a échoué ; le message cite le début et la fin de son stderr.
    #[error("{message}")]
    ToolFailed { tool: &'static str, message: String },
    #[error("la sortie de l'outil {tool} dépasse {max} octets")]
    ToolOutputTooLarge { tool: &'static str, max: usize },
    #[error("la sortie de pdftotext ou tesseract n'est pas UTF-8")]
    InvalidUtf8,
    #[error("le PDF ne contient aucune page exploitable")]
    EmptyDocument,
    #[error("pages demandées jusqu'à la page {requested}, mais le PDF n'en compte que {available}")]
    PagesOutOfRange { requested: u32, available: u32 },
    #[error("nombre de pages illisible dans la sortie de pdfinfo")]
    UnreadablePageCount,
    #[error("arrêt demandé : outil {tool} interrompu")]
    Interrupted { tool: &'static str },
    #[error("outil {tool} arrêté après {seconds} s sans terminer")]
    ToolTimeout { tool: &'static str, seconds: u64 },
    #[error("extraction arrêtée : le traitement a été annulé")]
    Cancelled,
}

impl DocumentError {
    /// Problème du PDF lui-même (protégé, vide, abîmé) quand c'est lui la cause de
    /// l'échec, donc qu'aucune nouvelle tentative ne le corrigera ; `None` sinon.
    #[must_use]
    pub fn unusable_pdf_problem(&self) -> Option<PdfProblem> {
        match self {
            Self::ToolFailed { message, .. } => tools::pdf_failure_problem(message),
            Self::EmptyDocument => Some(PdfProblem::NoPages),
            _ => None,
        }
    }

    /// Cause en français du problème du PDF (voir [`Self::unusable_pdf_problem`]).
    #[must_use]
    pub fn unusable_pdf_cause(&self) -> Option<&'static str> {
        self.unusable_pdf_problem().map(PdfProblem::cause)
    }
}

/// Délai maximal d'un outil qui parcourt tout le document (`pdftotext`, `pdfimages`).
const DOCUMENT_TOOL_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30 * 60);
/// Délai maximal d'un outil appliqué à une page ou une image (`pdftoppm`, `tesseract`).
const PAGE_TOOL_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10 * 60);
/// Sortie standard d'un outil (texte de `pdftotext` ou de `tesseract`, listes de
/// `pdfinfo` et `pdfimages`) gardée au plus : au-delà, l'extraction est refusée
/// plutôt que lue à moitié.
const MAX_TOOL_STDOUT_BYTES: usize = 256 * 1024 * 1024;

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
    /// Nombre total de pages du document, sélectionnées ou non. Absent (0) dans
    /// les artefacts antérieurs, qui couvraient alors toutes leurs pages.
    #[serde(default)]
    pub total_pages: u32,
    /// Plages extraites `[début, fin]` ; absent : document entier.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected_pages: Option<Vec<[u32; 2]>>,
}

impl ExtractionOutput {
    /// Nombre total de pages du document, y compris pour un artefact ancien.
    #[must_use]
    pub fn document_page_count(&self) -> u32 {
        let extracted = u32::try_from(self.pages.len()).unwrap_or(u32::MAX);
        self.total_pages.max(extracted)
    }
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
    /// Pages à extraire (numérotées à partir de 1, bornes incluses) ; `None` :
    /// tout le document. Le texte natif est lu en une passe (`pdftotext`, rapide) ;
    /// les autres pages ne sont ni traitées, ni rendues, ni passées à l'OCR.
    pub pages: Option<&'a [RangeInclusive<u32>]>,
    /// Dossier où ranger le travail de l'OCR (rendus de pages, images extraites) :
    /// un groupe verrouillé y est créé, que le balayage retire si le processus meurt
    /// (le vault donne `.nemo/work/ocr`). `None` : dossier temporaire du système, retiré
    /// à la fin de l'extraction seulement.
    pub scratch_root: Option<&'a Path>,
}

impl Default for ExtractionOptions<'static> {
    fn default() -> Self {
        let defaults = &nemo_config::defaults().document_extraction;
        Self {
            ocr: defaults.ocr,
            ocr_languages: defaults.ocr_languages.as_str(),
            tesseract: Path::new("tesseract"),
            pages: None,
            scratch_root: None,
        }
    }
}

/// Dossier de travail de l'OCR : retiré à la destruction, ou par le balayage après un arrêt brutal.
enum OcrScratch {
    Group(nemo_fs::scratch::ScratchGroup),
    Temporary(TempDir),
}

impl OcrScratch {
    fn create(root: Option<&Path>) -> Result<Self, DocumentError> {
        match root {
            Some(root) => nemo_fs::scratch::ScratchGroup::create(root)
                .map(Self::Group)
                .map_err(|source| DocumentError::Io { path: root.to_path_buf(), source }),
            None => nemo_fs::private_tempdir("nemo-ocr-")
                .map(Self::Temporary)
                .map_err(|source| DocumentError::Io { path: std::env::temp_dir(), source }),
        }
    }

    fn path(&self) -> &Path {
        match self {
            Self::Group(group) => group.path(),
            Self::Temporary(directory) => directory.path(),
        }
    }
}

/// Nombre de pages d'un PDF, lu par `pdfinfo` sans extraire le contenu.
pub fn pdf_page_count(input: &Path) -> Result<u32, DocumentError> {
    validate_pdf(input)?;
    let output = run_command("pdfinfo", Command::new("pdfinfo").arg(input))?;
    let info = String::from_utf8_lossy(&output.stdout);
    info.lines()
        .find_map(|line| line.strip_prefix("Pages:"))
        .and_then(|value| value.trim().parse::<u32>().ok())
        .ok_or(DocumentError::UnreadablePageCount)
}

/// Adaptateur Poppler + Tesseract ; les outils sont appelés sans shell.
pub struct PdfExtractor;

impl PdfExtractor {
    pub fn extract(
        input: &Path,
        options: ExtractionOptions<'_>,
    ) -> Result<ExtractionOutput, DocumentError> {
        Self::extract_with_progress(input, options, |_, _| std::ops::ControlFlow::Continue(()))
    }

    /// Extrait le document et signale chaque page terminée sans imposer de modèle de progression.
    /// Le rappel rend `ControlFlow::Break(())` pour arrêter l'extraction à la fin de la page en
    /// cours : le résultat est alors `DocumentError::Cancelled`.
    pub fn extract_with_progress<F>(
        input: &Path,
        options: ExtractionOptions<'_>,
        mut on_page_progress: F,
    ) -> Result<ExtractionOutput, DocumentError>
    where
        F: FnMut(usize, usize) -> std::ops::ControlFlow<()>,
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
        let document_pages = u32::try_from(native_pages.len()).unwrap_or(u32::MAX);
        let is_selected = |page: u32| {
            options.pages.is_none_or(|ranges| ranges.iter().any(|range| range.contains(&page)))
        };
        if let Some(ranges) = options.pages {
            let requested = ranges.iter().map(|range| *range.end()).max().unwrap_or(0);
            if requested > document_pages {
                return Err(DocumentError::PagesOutOfRange {
                    requested,
                    available: document_pages,
                });
            }
        }

        let (image_pages, embedded_images_detected) = if options.ocr {
            let listing =
                run_command("pdfimages", Command::new("pdfimages").arg("-list").arg(input))?;
            let parsed = parse_pdfimages_listing(&String::from_utf8_lossy(&listing.stdout));
            let image_count = u32::try_from(parsed.image_count).unwrap_or(u32::MAX);
            if parsed.image_count > MAX_EMBEDDED_IMAGES_PER_DOCUMENT {
                // Trop d'images pour les inspecter une à une (polycopié scanné) : les pages à
                // faible texte natif passent par l'OCR du rendu de page.
                (HashMap::new(), image_count)
            } else {
                (parsed.pages, image_count)
            }
        } else {
            (HashMap::new(), 0)
        };

        let temp = if options.ocr { Some(OcrScratch::create(options.scratch_root)?) } else { None };

        let total_pages = (1..=document_pages).filter(|page| is_selected(*page)).count();
        let mut pages = Vec::with_capacity(total_pages);
        let mut extracted_image_bytes = 0_u64;
        for (page_index, native_page) in native_pages.into_iter().enumerate() {
            let page_number = u32::try_from(page_index + 1).unwrap_or(u32::MAX);
            if !is_selected(page_number) {
                continue;
            }
            let page_images = image_pages.get(&page_number);
            let has_embedded_images =
                page_images.is_some_and(|images| !images.image_output_indices.is_empty());
            let needs_page_ocr = native_text_needs_page_ocr(&native_page);
            let should_ocr = options.ocr && (has_embedded_images || needs_page_ocr);
            let mut ocr_candidates = Vec::new();

            if should_ocr {
                let temp_dir = temp
                    .as_ref()
                    .ok_or_else(|| DocumentError::InvalidInput(input.to_path_buf()))?
                    .path();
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
                        let text = recognize_image(image_path, options)?;
                        // Chaque image est retirée après son OCR : le dossier temporaire
                        // (souvent un tmpfs en mémoire) ne grossit pas avec le document.
                        let _ = std::fs::remove_file(image_path);
                        ocr_candidates.push(OcrCandidate { image_index: Some(*image_index), text });
                    }
                    // Page render fallback: Poppler could not publish every expected image,
                    // or the page text is neither native nor in its images (vector or outlined
                    // text drawn next to a logo): OCR the rendered page instead of losing it.
                    if rendered_page_ocr_needed(
                        &native_page,
                        &ocr_candidates,
                        images.len(),
                        expected_image_count,
                    ) {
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
            if on_page_progress(pages.len(), total_pages).is_break() {
                return Err(DocumentError::Cancelled);
            }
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
            source_path: input.readable().to_string(),
            pages,
            native_pages: native_page_count,
            ocr_pages: ocr_page_count,
            mixed_pages,
            ocr_attempted_pages,
            embedded_images_detected,
            empty_pages,
            total_pages: document_pages,
            selected_pages: options
                .pages
                .map(|ranges| ranges.iter().map(|range| [*range.start(), *range.end()]).collect()),
        })
    }
}

/// Faut-il aussi lire le rendu de la page quand elle contient des images ? Oui si Poppler n'a
/// pas livré toutes les images, ou si le texte natif et celui des images ensemble restent sous
/// le seuil : le texte de la page est alors dessiné autrement (vectoriel, courbes). Une page
/// scannée, dont l'image donne assez de texte, n'est pas lue deux fois.
fn rendered_page_ocr_needed(
    native_text: &str,
    image_candidates: &[OcrCandidate],
    extracted_images: usize,
    expected_images: usize,
) -> bool {
    if extracted_images != expected_images {
        return true;
    }
    let mut combined = native_text.to_owned();
    for candidate in image_candidates {
        combined.push('\n');
        combined.push_str(&candidate.text);
    }
    native_text_needs_page_ocr(&combined)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::poppler::{PageImageEntries, collect_extracted_images, extracted_image_file_index};
    use super::*;

    #[test]
    fn a_page_with_a_logo_and_outlined_text_is_also_read_from_its_rendering() {
        let logo = [OcrCandidate { image_index: Some(1), text: "ACME".to_owned() }];
        assert!(rendered_page_ocr_needed("", &logo, 1, 1));
        // Une page scannée dont l'image donne assez de texte n'est pas lue deux fois.
        let scan = [OcrCandidate {
            image_index: Some(1),
            text: "Un long texte reconnu dans l'image scannée de la page".to_owned(),
        }];
        assert!(!rendered_page_ocr_needed("", &scan, 1, 1));
        // Texte natif suffisant : rien à ajouter ; image manquante : toujours le rendu.
        let native = "Un texte natif assez long pour cette page";
        assert!(!rendered_page_ocr_needed(native, &logo, 1, 1));
        assert!(rendered_page_ocr_needed(native, &logo, 0, 1));
    }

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
                tesseract: Path::new("tesseract"),
                pages: None,
                scratch_root: None,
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
        let images = collect_extracted_images(temp.path(), &prefix, &entries).unwrap();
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

#[cfg(test)]
mod scratch_tests {
    use super::*;

    #[test]
    fn the_ocr_scratch_is_a_locked_group_that_a_sweep_removes_once_its_owner_is_gone()
    -> Result<(), Box<dyn std::error::Error>> {
        let root = tempfile::tempdir()?;
        let held = OcrScratch::create(Some(root.path()))?;
        assert!(held.path().starts_with(root.path()));
        std::fs::write(held.path().join("page-1-rendered.png"), b"png")?;
        let dead = root.path().join("0198-dead");
        std::fs::create_dir(&dead)?;
        std::fs::write(dead.join("lock"), b"")?;
        std::fs::write(dead.join("page-2-rendered.png"), b"png")?;

        let report = nemo_fs::scratch::sweep(root.path(), nemo_fs::scratch::UNLOCKED_GROUP_MIN_AGE);

        assert_eq!(report.removed, 1, "seul le groupe sans propriétaire part");
        assert!(!dead.exists() && held.path().exists());
        let path = held.path().to_path_buf();
        drop(held);
        assert!(!path.exists());
        let temporary = OcrScratch::create(None)?;
        assert!(temporary.path().is_dir());
        Ok(())
    }
}
