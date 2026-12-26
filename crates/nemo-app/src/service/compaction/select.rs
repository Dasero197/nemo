//! Fusion des fragments de transcription et choix de la compaction de chaque extrait à la préparation.

use chrono::{DateTime, Utc};

use super::normalisation::{
    TextLayout, normalisation_version, normalize_chunk_content, normalize_text,
    split_timestamp_prefix,
};
use super::record::{CompactionLookup, lookup_compaction, sha256_text};
use super::*;

/// Taille visée d'un bloc de transcription (segments consécutifs fusionnés).
pub(super) const COMPACTION_TRANSCRIPT_BLOCK_CHARS: usize = 1_500;

/// Regroupe les segments de transcription consécutifs d'une même révision
/// approuvée en blocs d'au plus `block_chars` caractères de texte (un segment
/// plus long forme un bloc à lui seul). Les autres extraits sont inchangés.
#[must_use]
pub(super) fn merge_transcript_fragments(
    chunks: Vec<DigestContextChunk>,
    block_chars: usize,
) -> Vec<DigestContextChunk> {
    let mut merged: Vec<DigestContextChunk> = Vec::new();
    let mut block_numbers: std::collections::HashMap<String, usize> =
        std::collections::HashMap::new();
    let mut pending: Option<(DigestContextChunk, String)> = None;
    let flush = |pending: &mut Option<(DigestContextChunk, String)>,
                 merged: &mut Vec<DigestContextChunk>,
                 block_numbers: &mut std::collections::HashMap<String, usize>| {
        if let Some((mut block, body)) = pending.take() {
            let number = block_numbers.entry(block.source_id.clone()).or_insert(0);
            *number = number.saturating_add(1);
            let start = block.start_ms.unwrap_or_default();
            let end = block.end_ms.unwrap_or_default();
            block.chunk_id = format!("{}:t{start}-{end}:b{number}", block.source_id);
            block.content = format!("[{start}-{end} ms] {body}");
            merged.push(block);
        }
    };
    for chunk in chunks {
        if chunk.source_format != "approved_transcript"
            || chunk.start_ms.is_none()
            || chunk.end_ms.is_none()
        {
            flush(&mut pending, &mut merged, &mut block_numbers);
            merged.push(chunk);
            continue;
        }
        let body = split_timestamp_prefix(&chunk.content).1.trim().to_owned();
        let joins = pending.as_ref().is_some_and(|(block, text)| {
            block.source_id == chunk.source_id
                && block.source_revision_id == chunk.source_revision_id
                && text.chars().count().saturating_add(1).saturating_add(body.chars().count())
                    <= block_chars
        });
        if joins {
            if let Some((block, text)) = pending.as_mut() {
                text.push(' ');
                text.push_str(&body);
                block.end_ms = chunk.end_ms;
            }
        } else {
            flush(&mut pending, &mut merged, &mut block_numbers);
            pending = Some((chunk, body));
        }
    }
    flush(&mut pending, &mut merged, &mut block_numbers);
    merged
}

/// Compactions IA enregistrées mais écartées d'une préparation parce qu'elles ne passent plus
/// les contrôles de fidélité (fichier modifié, seuils ou version changés) : l'extrait garde
/// sa normalisation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UnusableCompaction {
    pub mode: CompactionMode,
    /// Nombre d'extraits dont la compaction de ce mode est écartée.
    pub count: usize,
}

/// Fusionne les fragments puis remplace le contenu de chaque extrait par sa
/// compaction retenue ; un extrait vide après normalisation est retiré. Retourne aussi les
/// compactions enregistrées qui n'ont pas pu servir. `hesitations` est la liste réglée par
/// l'utilisateur : elle entre dans la version de la normalisation tracée avec chaque extrait.
pub(crate) fn apply_compaction(
    vault: &Vault,
    chunks: Vec<DigestContextChunk>,
    selection: CompactionSelection,
    hesitations: &[String],
) -> Result<(Vec<DigestContextChunk>, Vec<UnusableCompaction>), AppError> {
    let mut compacted = Vec::new();
    let mut unusable_counts: Vec<UnusableCompaction> = Vec::new();
    let version = normalisation_version(hesitations);
    for mut chunk in merge_transcript_fragments(chunks, COMPACTION_TRANSCRIPT_BLOCK_CHARS) {
        let source_sha256 = sha256_text(&chunk.content);
        let layout = TextLayout::of(&chunk.source_format);
        let source = normalize_text(split_timestamp_prefix(&chunk.content).1, layout, hesitations);
        // Un enregistrement (importé, édité) n'est servi au Digest que s'il
        // repasse les contrôles de fidélité et porte une date valide.
        let mut usable =
            |mode: CompactionMode| -> Result<Option<(DateTime<Utc>, CompactionRecord)>, AppError> {
                match lookup_compaction(vault, mode, &source_sha256, &source)? {
                    CompactionLookup::Absent => Ok(None),
                    CompactionLookup::Unusable(reason) => {
                        tracing::warn!(mode = mode.as_str(), %reason, "compaction ignorée");
                        match unusable_counts.iter_mut().find(|entry| entry.mode == mode) {
                            Some(entry) => entry.count = entry.count.saturating_add(1),
                            None => unusable_counts.push(UnusableCompaction { mode, count: 1 }),
                        }
                        Ok(None)
                    }
                    CompactionLookup::Usable(found) => Ok(Some(*found)),
                }
            };
        let record = match selection {
            CompactionSelection::Only(CompactionMode::Normalisation) => None,
            CompactionSelection::Only(mode) => usable(mode)?.map(|(_, record)| record),
            CompactionSelection::Auto => {
                let mut latest: Option<(DateTime<Utc>, CompactionRecord)> = None;
                for mode in CompactionMode::AI_MODES {
                    if let Some((created_at, record)) = usable(mode)?
                        && latest.as_ref().is_none_or(|(current, _)| created_at > *current)
                    {
                        latest = Some((created_at, record));
                    }
                }
                latest.map(|(_, record)| record)
            }
        };
        let (prefix, _) = split_timestamp_prefix(&chunk.content);
        let (content, mode, mode_version) = match record {
            Some(record) => {
                (format!("{prefix}{}", record.text.trim()), record.mode, record.mode_version)
            }
            None => (
                normalize_chunk_content(
                    &chunk.content,
                    TextLayout::of(&chunk.source_format),
                    hesitations,
                ),
                CompactionMode::Normalisation,
                version.clone(),
            ),
        };
        if split_timestamp_prefix(&content).1.trim().is_empty() {
            continue;
        }
        chunk.content = content;
        chunk.compaction = Some(ChunkCompaction { mode, mode_version, source_sha256 });
        compacted.push(chunk);
    }
    Ok((compacted, unusable_counts))
}

#[cfg(test)]
mod tests {
    use super::*;

    use super::super::normalisation::NORMALISATION_VERSION;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn transcript_chunk(source: &str, start: u64, end: u64, text: &str) -> DigestContextChunk {
        DigestContextChunk {
            chunk_id: format!("{source}:t{start}-{end}:s1"),
            source_id: source.to_owned(),
            source_kind: "upload".to_owned(),
            source_title: "cours.wav".to_owned(),
            source_media_kind: "audio".to_owned(),
            source_format: "approved_transcript".to_owned(),
            source_revision_id: Some("rev".to_owned()),
            page_number: None,
            start_ms: Some(start),
            end_ms: Some(end),
            content: format!("[{start}-{end} ms] {text}"),
            compaction: None,
        }
    }
    #[test]
    fn consecutive_segments_merge_into_bounded_blocks() {
        let chunks = vec![
            transcript_chunk("a", 0, 1_000, "Premier segment."),
            transcript_chunk("a", 1_000, 2_000, "Deuxième segment."),
            transcript_chunk("a", 2_000, 3_000, &"x".repeat(40)),
            transcript_chunk("b", 0, 500, "Autre ressource."),
        ];
        let merged = merge_transcript_fragments(chunks, 40);
        let ids = merged.iter().map(|chunk| chunk.chunk_id.as_str()).collect::<Vec<_>>();
        assert_eq!(ids, ["a:t0-2000:b1", "a:t2000-3000:b2", "b:t0-500:b1"]);
        assert_eq!(
            merged.first().map(|chunk| chunk.content.as_str()),
            Some("[0-2000 ms] Premier segment. Deuxième segment.")
        );
        assert_eq!(merged.first().and_then(|chunk| chunk.end_ms), Some(2_000));
    }

    #[test]
    fn the_preparation_uses_the_hesitation_list_and_traces_it_in_the_version() -> TestResult {
        let directory = tempfile::tempdir()?;
        let app = NemoApp::initialize(directory.path().join("vault"), None)?;
        let prepare = |hesitations: &[String]| -> Result<DigestContextChunk, AppError> {
            let chunk = transcript_chunk("a", 0, 1_000, "Alors euh, ben voilà.");
            let (chunks, _) =
                apply_compaction(app.vault(), vec![chunk], CompactionSelection::Auto, hesitations)?;
            chunks
                .into_iter()
                .next()
                .ok_or_else(|| AppError::from(CoreError::Conflict("extrait absent".to_owned())))
        };
        let shipped = prepare(&app.spoken_hesitations())?;
        assert_eq!(shipped.content, "[0-1000 ms] Alors ben voilà.");
        let version = |chunk: &DigestContextChunk| {
            chunk.compaction.as_ref().map(|compaction| compaction.mode_version.clone())
        };
        assert_eq!(version(&shipped).as_deref(), Some(NORMALISATION_VERSION));
        let custom = prepare(&["ben".to_owned()])?;
        assert_eq!(custom.content, "[0-1000 ms] Alors euh, voilà.");
        assert_ne!(version(&custom), version(&shipped));
        let none = prepare(&[])?;
        assert_eq!(none.content, "[0-1000 ms] Alors euh, ben voilà.");
        assert_ne!(version(&none), version(&custom));
        // La liste de l'application suit le réglage, validé.
        app.set_spoken_hesitations("Ben, ALORS");
        assert_eq!(app.spoken_hesitations(), ["alors", "ben"]);
        app.set_spoken_hesitations("pas valide 12");
        assert_eq!(app.spoken_hesitations(), ["alors", "ben"]);
        app.set_spoken_hesitations("");
        assert!(app.spoken_hesitations().is_empty());
        Ok(())
    }
}
