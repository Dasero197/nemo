//! Images intégrées du PDF : listage `pdfimages`, extraction et collecte des fichiers produits.

use super::tools::run_command;
use super::*;

#[derive(Default)]
pub(super) struct PageImageEntries {
    pub(super) output_file_count: usize,
    /// Couples the sequential output file index with the one-based actual image index.
    pub(super) image_output_indices: Vec<(usize, u32)>,
}

pub(super) struct PdfImageListing {
    pub(super) pages: HashMap<u32, PageImageEntries>,
    pub(super) image_count: usize,
}

pub(super) fn parse_pdfimages_listing(listing: &str) -> PdfImageListing {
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
        // `pdfimages -png` écrit aussi un fichier par stencil : l'omettre
        // décalerait l'index et ferait lire à Tesseract le mauvais fichier.
        if !matches!(image_kind, "image" | "mask" | "smask" | "stencil") {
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
pub(super) fn extract_embedded_images(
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

pub(super) fn collect_extracted_images(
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

pub(super) fn extracted_image_file_index(file_name: &OsStr, prefix_name: &str) -> Option<usize> {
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
