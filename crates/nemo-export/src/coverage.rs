//! Couverture des caractères par les polices : un PDF ne doit jamais contenir de case vide
//! à la place d'un caractère que les polices disponibles ne savent pas dessiner.
//!
//! Typst n'avertit pas quand un glyphe manque. Le contrôle se fait donc avant la
//! compilation, sur la table `cmap` des polices réellement utilisées (celles fournies par
//! Nemo et celles du dossier `assets/` du thème).

use std::{collections::BTreeSet, sync::OnceLock};

use crate::{ApprovedDigestDocument, BUNDLED_FONTS};

/// Plus grand nombre de caractères retenus par police : borne la mémoire face à une police
/// malformée ou malveillante.
const MAX_COVERED_CHARACTERS: usize = 400_000;

/// Marque `ttcf` d'une collection de polices (`.ttc`, `.otc`).
const COLLECTION_TAG: u32 = 0x7474_6366;

/// Plus grand nombre de polices lues dans une collection.
const MAX_COLLECTION_FONTS: usize = 256;

/// Ensemble des caractères qu'une ou plusieurs polices savent dessiner.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FontCoverage {
    covered: BTreeSet<u32>,
}

impl FontCoverage {
    /// Couverture des seules polices fournies par Nemo (Inter, DejaVu).
    #[must_use]
    pub fn bundled() -> &'static Self {
        static BUNDLED: OnceLock<FontCoverage> = OnceLock::new();
        BUNDLED.get_or_init(|| {
            let mut coverage = Self::default();
            for font in BUNDLED_FONTS.iter().filter(|font| font.path.ends_with(".ttf")) {
                if let Some(font_coverage) = Self::from_font_bytes(font.bytes) {
                    coverage.extend(&font_coverage);
                }
            }
            coverage
        })
    }

    /// Lit la table `cmap` d'un fichier TrueType ou OpenType, ou de toutes les polices d'une
    /// collection (`.ttc`, `.otc`) ; `None` si le fichier n'est pas une police lisible
    /// (fichier tronqué ou malformé, collection sans aucune police lisible).
    #[must_use]
    pub fn from_font_bytes(bytes: &[u8]) -> Option<Self> {
        let mut covered = BTreeSet::new();
        if u32_at(bytes, 0)? == COLLECTION_TAG {
            // Une collection porte plusieurs polices ; Typst les charge toutes, la couverture
            // est donc leur union. Une police illisible de la collection ne couvre rien.
            let count = usize::try_from(u32_at(bytes, 8)?).ok()?.min(MAX_COLLECTION_FONTS);
            let mut usable = false;
            for index in 0..count {
                let Some(start) = u32_at(bytes, 12 + index * 4) else { break };
                let Ok(start) = usize::try_from(start) else { continue };
                usable |= read_cmap(bytes, start, &mut covered).is_some();
            }
            usable.then_some(())?;
        } else {
            read_cmap(bytes, 0, &mut covered)?;
        }
        Some(Self { covered })
    }

    /// Ajoute les caractères d'une autre police : une chaîne de polices couvre l'union.
    pub fn extend(&mut self, other: &Self) {
        self.covered.extend(other.covered.iter().copied());
    }

    #[must_use]
    pub fn contains(&self, character: char) -> bool {
        self.covered.contains(&u32::from(character))
    }
}

/// Un caractère qui ne demande aucun glyphe : séparateur, contrôle, ou format invisible
/// (liaison de séquence ZWJ, sélecteur de variante, marque de direction…), selon la table
/// unique de Nemo.
fn needs_no_glyph(character: char) -> bool {
    character.is_whitespace() || character.is_control() || nemo_domain::is_without_glyph(character)
}

/// Où se trouve un texte non couvert.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TextLocation {
    /// Un champ de l'en-tête du document (titre, cours, séance, date, référence du digest).
    Document(&'static str),
    /// Le titre d'une section.
    Section(String),
    /// Un champ d'un élément.
    Item { id: String, field: &'static str },
}

/// Caractères d'un texte qu'aucune police disponible ne couvre, dans l'ordre d'apparition,
/// sans doublon.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UncoveredText {
    pub location: TextLocation,
    pub characters: Vec<char>,
}

/// Parcourt tous les textes que le PDF affiche et relève ceux que `coverage` ne couvre pas.
#[must_use]
pub fn uncovered_text(
    document: &ApprovedDigestDocument,
    coverage: &FontCoverage,
) -> Vec<UncoveredText> {
    let mut found = Vec::new();
    let mut check = |location: TextLocation, text: &str| {
        let mut seen = BTreeSet::new();
        let characters: Vec<char> = text
            .chars()
            .filter(|character| !needs_no_glyph(*character) && !coverage.contains(*character))
            .filter(|character| seen.insert(*character))
            .collect();
        if !characters.is_empty() {
            found.push(UncoveredText { location, characters });
        }
    };

    let metadata = &document.metadata;
    check(TextLocation::Document("titre du document"), &metadata.title);
    if let Some(course) = &metadata.course_title {
        check(TextLocation::Document("titre du cours"), course);
    }
    if let Some(session) = &metadata.session_title {
        check(TextLocation::Document("titre de la séance"), session);
    }
    if let Some(date) = &metadata.session_date {
        check(TextLocation::Document("date de la séance"), date);
    }
    check(TextLocation::Document("référence du digest"), &metadata.digest_run_ref);

    for section in &document.sections {
        check(TextLocation::Section(section.title.clone()), &section.title);
        for item in &section.items {
            let mut field = |name: &'static str, text: &str| {
                check(TextLocation::Item { id: item.id.clone(), field: name }, text);
            };
            field("contenu", &item.content);
            // Le gabarit (`glossary_table`) affiche le texte d'origine quand l'élément n'a pas
            // d'explication : en niveau de détail compact ou détaillé, il diffère du contenu.
            if item.canonical_content != item.content {
                field("contenu canonique", &item.canonical_content);
            }
            if let Some(latex) = &item.latex {
                field("expression", latex);
            }
            if let Some(explanation) = &item.explanation {
                field("explication", explanation);
            }
            if let Some(subtype) = &item.subtype {
                field("sous-type", &subtype.to_uppercase());
            }
            for topic in &item.topic_ids {
                field("notion", topic);
            }
            for parent in &item.derived_from_item_ids {
                field("élément d'origine", parent);
            }
            for evidence in &item.evidence {
                field("référence : ressource", &evidence.resource_id);
                if let Some(title) = &evidence.resource_title {
                    field("référence : titre de la ressource", title);
                }
                if let Some(excerpt) = &evidence.quote_or_excerpt {
                    field("référence : extrait", excerpt);
                }
            }
        }
    }
    found
}

// --- Lecture de la table cmap -------------------------------------------------

fn u16_at(bytes: &[u8], offset: usize) -> Option<u16> {
    let end = offset.checked_add(2)?;
    Some(u16::from_be_bytes(bytes.get(offset..end)?.try_into().ok()?))
}

fn u32_at(bytes: &[u8], offset: usize) -> Option<u32> {
    let end = offset.checked_add(4)?;
    Some(u32::from_be_bytes(bytes.get(offset..end)?.try_into().ok()?))
}

/// Remplit `covered` avec les caractères de tous les sous-tableaux `cmap` Unicode
/// (formats 4 et 12) ; `None` si la police est illisible ou n'a aucun sous-tableau utilisable.
fn read_cmap(font: &[u8], start: usize, covered: &mut BTreeSet<u32>) -> Option<()> {
    // 0x00010000 (TrueType), `OTTO` (CFF) et `true` ; `start` est le début de la police dans
    // le fichier (0, ou le décalage d'une police de collection : les décalages des tables
    // restent comptés depuis le début du fichier).
    let version = u32_at(font, start)?;
    if !matches!(version, 0x0001_0000 | 0x4F54_544F | 0x7472_7565) {
        return None;
    }
    let table_count = usize::from(u16_at(font, start.checked_add(4)?)?);
    let cmap = (0..table_count).find_map(|index| {
        let record = start.checked_add(12)?.checked_add(index * 16)?;
        (font.get(record..record.checked_add(4)?)? == b"cmap")
            .then(|| {
                Some((u32_at(font, record + 8)? as usize, u32_at(font, record + 12)? as usize))
            })
            .flatten()
    })?;
    let (cmap_offset, cmap_length) = cmap;
    let table = font.get(cmap_offset..cmap_offset.checked_add(cmap_length)?)?;
    let subtable_count = usize::from(u16_at(table, 2)?);
    let mut usable = false;
    for index in 0..subtable_count {
        let record = 4 + index * 8;
        let platform = u16_at(table, record)?;
        let encoding = u16_at(table, record + 2)?;
        let unicode = platform == 0 || (platform == 3 && matches!(encoding, 1 | 10));
        if !unicode {
            continue;
        }
        let offset = u32_at(table, record + 4)? as usize;
        let ok = match u16_at(table, offset)? {
            4 => read_format4(table, offset, covered),
            12 => read_format12(table, offset, covered),
            _ => None,
        };
        usable |= ok.is_some();
        if covered.len() > MAX_COVERED_CHARACTERS {
            return None;
        }
    }
    usable.then_some(())
}

fn read_format4(table: &[u8], base: usize, covered: &mut BTreeSet<u32>) -> Option<()> {
    let segment_count = usize::from(u16_at(table, base + 6)?) / 2;
    let end_codes = base + 14;
    let start_codes = end_codes + segment_count * 2 + 2;
    let deltas = start_codes + segment_count * 2;
    let range_offsets = deltas + segment_count * 2;
    for segment in 0..segment_count {
        let end = u32::from(u16_at(table, end_codes + segment * 2)?);
        let start = u32::from(u16_at(table, start_codes + segment * 2)?);
        let delta = u32::from(u16_at(table, deltas + segment * 2)?);
        let range_offset_position = range_offsets + segment * 2;
        let range_offset = usize::from(u16_at(table, range_offset_position)?);
        if start > end {
            continue;
        }
        for code in start..=end {
            if code == 0xFFFF {
                continue;
            }
            let glyph = if range_offset == 0 {
                (code + delta) & 0xFFFF
            } else {
                let position = range_offset_position + range_offset + 2 * (code - start) as usize;
                match u16_at(table, position) {
                    Some(0) | None => 0,
                    Some(glyph) => (u32::from(glyph) + delta) & 0xFFFF,
                }
            };
            if glyph != 0 {
                covered.insert(code);
            }
        }
        if covered.len() > MAX_COVERED_CHARACTERS {
            return None;
        }
    }
    Some(())
}

fn read_format12(table: &[u8], base: usize, covered: &mut BTreeSet<u32>) -> Option<()> {
    let group_count = u32_at(table, base + 12)? as usize;
    for group in 0..group_count {
        let record = base + 16 + group.checked_mul(12)?;
        let start = u32_at(table, record)?;
        let end = u32_at(table, record + 4)?;
        let first_glyph = u32_at(table, record + 8)?;
        if start > end || end > 0x10_FFFF {
            return None;
        }
        for code in start..=end {
            // Le glyphe 0 est `.notdef` : sa présence ne couvre rien.
            if first_glyph.saturating_add(code - start) != 0 {
                covered.insert(code);
            }
        }
        if covered.len() > MAX_COVERED_CHARACTERS {
            return None;
        }
    }
    Some(())
}

#[cfg(test)]
mod invisible_tests {
    use super::needs_no_glyph;

    #[test]
    fn every_character_of_the_shared_invisible_table_needs_no_glyph() {
        for character in [
            '\u{00ad}',
            '\u{034f}',
            '\u{115f}',
            '\u{17b4}',
            '\u{180e}',
            '\u{206a}',
            '\u{2800}',
            '\u{3164}',
            '\u{ffa0}',
            '\u{fff9}',
            '\u{e0041}',
            '\u{200e}',
            '\u{202e}',
        ] {
            assert!(needs_no_glyph(character), "U+{:04X}", u32::from(character));
        }
        assert!(needs_no_glyph('\u{200d}') && needs_no_glyph('\u{fe0f}'));
        assert!(!needs_no_glyph('é'));
    }
}
