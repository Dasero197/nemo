#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SemanticBoundary {
    Source,
    Paragraph,
    Sentence,
    Continuation,
}

impl SemanticBoundary {
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Source => "source",
            Self::Paragraph => "paragraph",
            Self::Sentence => "sentence",
            Self::Continuation => "continuation",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SemanticRange {
    pub(crate) start_byte: usize,
    pub(crate) end_byte: usize,
    pub(crate) boundary_before: SemanticBoundary,
}

/// Découpe un texte en respectant d'abord les paragraphes et les phrases,
/// puis les mots. Le découpage par caractères n'est utilisé qu'en dernier
/// recours pour un token isolé plus grand que la limite.
#[cfg(test)]
pub(crate) fn split_semantic_text_by_chars(text: &str, max_chars: usize) -> Vec<String> {
    if max_chars == 0 || text.is_empty() {
        return Vec::new();
    }

    let mut bounded = Vec::new();
    for range in semantic_ranges(text) {
        bounded.extend(split_range_by_chars(text, range, max_chars));
    }

    let mut parts = Vec::new();
    let mut current = String::new();
    let mut current_chars = 0_usize;
    for range in bounded {
        let part = &text[range.start_byte..range.end_byte];
        let part_chars = part.chars().count();
        if !current.is_empty() && current_chars.saturating_add(part_chars) > max_chars {
            parts.push(std::mem::take(&mut current));
            current_chars = 0;
        }
        current.push_str(part);
        current_chars = current_chars.saturating_add(part_chars);
    }
    if !current.is_empty() {
        parts.push(current);
    }
    parts
}

pub(crate) fn semantic_ranges(text: &str) -> Vec<SemanticRange> {
    if text.is_empty() {
        return Vec::new();
    }

    let mut boundaries = Vec::<(usize, SemanticBoundary)>::new();
    let mut whitespace_run = false;
    let mut newline_count = 0_usize;
    let mut previous_non_whitespace: Option<char> = None;

    for (byte_index, character) in text.char_indices() {
        if character.is_whitespace() {
            whitespace_run = true;
            if character == '\n' {
                newline_count = newline_count.saturating_add(1);
            }
            continue;
        }

        if whitespace_run {
            let is_sentence_end = previous_non_whitespace
                .is_some_and(|previous| matches!(previous, '.' | '!' | '?' | '。' | '！' | '？'));
            let boundary = if newline_count >= 2 {
                Some(SemanticBoundary::Paragraph)
            } else if is_sentence_end {
                Some(SemanticBoundary::Sentence)
            } else {
                None
            };
            if let Some(boundary) = boundary {
                boundaries.push((byte_index, boundary));
            }
            whitespace_run = false;
            newline_count = 0;
        }

        previous_non_whitespace = Some(character);
    }

    let mut ranges = Vec::with_capacity(boundaries.len().saturating_add(1));
    let mut start_byte = 0_usize;
    let mut next_boundary = SemanticBoundary::Source;
    for (end_byte, boundary_after) in boundaries {
        if end_byte > start_byte {
            ranges.push(SemanticRange { start_byte, end_byte, boundary_before: next_boundary });
            start_byte = end_byte;
            next_boundary = boundary_after;
        }
    }
    if start_byte < text.len() {
        ranges.push(SemanticRange {
            start_byte,
            end_byte: text.len(),
            boundary_before: next_boundary,
        });
    }
    ranges
}

pub(crate) fn split_range_by_tokens(
    text: &str,
    range: SemanticRange,
    max_tokens: u32,
    tokens_per_byte_numerator: u32,
    tokens_per_byte_denominator: u32,
) -> Vec<SemanticRange> {
    if tokens_per_byte_numerator == 0 || tokens_per_byte_denominator == 0 {
        return Vec::new();
    }
    let max_bytes = u64::from(max_tokens)
        .saturating_mul(u64::from(tokens_per_byte_denominator))
        / u64::from(tokens_per_byte_numerator);
    split_range(text, range, max_bytes, true)
}

pub(crate) fn split_range_by_token_counter<F>(
    text: &str,
    range: SemanticRange,
    max_tokens: u64,
    count_upper_bound: &mut F,
) -> Result<Vec<SemanticRange>, String>
where
    F: FnMut(&str) -> Result<u64, String>,
{
    if range.start_byte >= range.end_byte || max_tokens == 0 {
        return Ok(Vec::new());
    }
    let source = text.get(range.start_byte..range.end_byte)
        .ok_or_else(|| "plage sémantique UTF-8 invalide".to_owned())?;
    if count_upper_bound(source)? <= max_tokens {
        return Ok(vec![range]);
    }
    let endpoints = source.char_indices().map(|(start, character)| {
        (start.saturating_add(character.len_utf8()), character)
    }).collect::<Vec<_>>();
    let mut result = Vec::new();
    let mut char_start = 0_usize;
    let mut boundary_before = range.boundary_before;
    while char_start < endpoints.len() {
        let local_start_byte = if char_start == 0 {
            0
        } else {
            endpoints[char_start - 1].0
        };
        let mut low = char_start + 1;
        let mut high = endpoints.len();
        let mut best = char_start;
        while low <= high {
            let middle = low + (high - low) / 2;
            let end = endpoints[middle - 1].0;
            if count_upper_bound(&source[local_start_byte..end])? <= max_tokens {
                best = middle;
                low = middle.saturating_add(1);
            } else {
                if middle == 0 {
                    break;
                }
                high = middle - 1;
            }
        }
        if best == char_start {
            return Err("un caractère dépasse le budget token de segmentation".to_owned());
        }
        let mut chosen = best;
        if best < endpoints.len() {
            if let Some(whitespace_end) = (char_start + 1..=best)
                .rev()
                .find(|index| endpoints[index - 1].1.is_whitespace())
            {
                chosen = whitespace_end;
            }
        }
        let end_byte = endpoints[chosen - 1].0;
        result.push(SemanticRange {
            start_byte: range.start_byte.saturating_add(local_start_byte),
            end_byte: range.start_byte.saturating_add(end_byte),
            boundary_before,
        });
        boundary_before = SemanticBoundary::Continuation;
        char_start = chosen;
    }
    Ok(result)
}

#[cfg(test)]
fn split_range_by_chars(text: &str, range: SemanticRange, max_chars: usize) -> Vec<SemanticRange> {
    split_range(text, range, u64::try_from(max_chars).unwrap_or(u64::MAX), false)
}

/// `limit` représente des octets en mode token, ou des caractères en mode
/// caractères. Chaque découpe préfère une frontière de mot.
fn split_range(
    text: &str,
    range: SemanticRange,
    limit: u64,
    byte_measure: bool,
) -> Vec<SemanticRange> {
    if range.start_byte >= range.end_byte || limit == 0 {
        return Vec::new();
    }

    let source = &text[range.start_byte..range.end_byte];
    let total_measure = if byte_measure {
        u64::try_from(source.len()).unwrap_or(u64::MAX)
    } else {
        u64::try_from(source.chars().count()).unwrap_or(u64::MAX)
    };
    if total_measure <= limit {
        return vec![range];
    }

    let mut result = Vec::new();
    let mut local_start = 0_usize;
    let mut boundary_before = range.boundary_before;
    while local_start < source.len() {
        let mut measured = 0_u64;
        let mut last_boundary = local_start;
        let mut last_whitespace_boundary = None;

        for (relative_index, character) in source[local_start..].char_indices() {
            let character_end =
                local_start.saturating_add(relative_index).saturating_add(character.len_utf8());
            let increment = if byte_measure {
                u64::try_from(character.len_utf8()).unwrap_or(u64::MAX)
            } else {
                1
            };
            if measured.saturating_add(increment) > limit {
                break;
            }
            measured = measured.saturating_add(increment);
            last_boundary = character_end;
            if character.is_whitespace() {
                last_whitespace_boundary = Some(character_end);
            }
        }

        let mut local_end = if last_boundary < source.len() {
            last_whitespace_boundary.unwrap_or(last_boundary)
        } else {
            source.len()
        };
        if local_end <= local_start {
            // La limite est plus petite qu'un caractère UTF-8 ; consommer un
            // caractère complet garantit une progression sans couper Unicode.
            let next = source[local_start..].chars().next().map(char::len_utf8).unwrap_or(0);
            local_end = local_start.saturating_add(next);
        }

        result.push(SemanticRange {
            start_byte: range.start_byte.saturating_add(local_start),
            end_byte: range.start_byte.saturating_add(local_end),
            boundary_before,
        });
        local_start = local_end;
        boundary_before = SemanticBoundary::Continuation;
    }
    result
}

#[cfg(test)]
mod tests {
    use super::{SemanticBoundary, semantic_ranges, split_semantic_text_by_chars};

    #[test]
    fn semantic_ranges_preserve_all_text_and_detect_sentences_and_paragraphs() {
        let text = "Première phrase. Deuxième phrase.\n\nNouveau paragraphe.";
        let ranges = semantic_ranges(text);
        let reconstructed = ranges.iter().fold(String::new(), |mut output, range| {
            output.push_str(&text[range.start_byte..range.end_byte]);
            output
        });

        assert_eq!(reconstructed, text);
        assert_eq!(ranges.len(), 3);
        assert_eq!(ranges[0].boundary_before, SemanticBoundary::Source);
        assert_eq!(ranges[1].boundary_before, SemanticBoundary::Sentence);
        assert_eq!(ranges[2].boundary_before, SemanticBoundary::Paragraph);
    }

    #[test]
    fn semantic_character_chunks_prefer_word_boundaries_and_preserve_unicode() {
        let text = "Une définition importante. Une deuxième phrase.";
        let parts = split_semantic_text_by_chars(text, 18);
        assert!(parts.iter().all(|part| part.chars().count() <= 18));
        assert_eq!(parts.join(""), text);
        assert!(parts.iter().any(|part| part.ends_with('.')));

        let unicode = split_semantic_text_by_chars("é中a", 2);
        assert_eq!(unicode, vec!["é中", "a"]);
    }

    #[test]
    fn zero_limit_returns_no_chunks() {
        assert!(split_semantic_text_by_chars("texte", 0).is_empty());
    }
}
