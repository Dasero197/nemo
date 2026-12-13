//! Découpage du texte natif en pages et assemblage page par page avec l'OCR.

use super::ocr::OcrCandidate;
use super::*;

pub(super) fn split_pages(text: &str) -> Vec<String> {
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

pub(super) fn assemble_page(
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
