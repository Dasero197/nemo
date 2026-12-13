//! Polices fournies avec Nemo et intégrées à chaque PDF.
//!
//! Le rendu n'utilise que ces polices (et celles d'un thème personnalisé) :
//! ni les polices du système ni celles embarquées dans Typst. Un même
//! document produit donc le même PDF sur toutes les machines.

/// Police de texte du thème par défaut.
pub const BODY_FONT_FAMILY: &str = "Inter";
/// Complément pour les seuls caractères absents de la police du thème
/// (symboles mathématiques ∈ ∀ ∃ ℝ ⊂ ∪…), toujours placé après elle.
pub const GLYPH_COMPLEMENT_FONT_FAMILY: &str = "DejaVu Sans";
/// Police des blocs de code et des formules LaTeX affichées telles quelles.
pub const MONOSPACE_FONT_FAMILY: &str = "DejaVu Sans Mono";

/// Fichier de police intégré au binaire de Nemo.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BundledFont {
    /// Chemin relatif sous le dossier des polices de compilation.
    pub path: &'static str,
    pub bytes: &'static [u8],
}

macro_rules! bundled_font {
    ($path:literal) => {
        BundledFont { path: $path, bytes: include_bytes!(concat!("../../../assets/fonts/", $path)) }
    };
}

/// Polices et licences intégrées (Inter 4.1, OFL 1.1 ; DejaVu 2.37, licence
/// Bitstream Vera). Les licences accompagnent les fichiers de police.
pub const BUNDLED_FONTS: &[BundledFont] = &[
    bundled_font!("inter/Inter-Regular.ttf"),
    bundled_font!("inter/Inter-Italic.ttf"),
    bundled_font!("inter/Inter-Medium.ttf"),
    bundled_font!("inter/Inter-MediumItalic.ttf"),
    bundled_font!("inter/Inter-Bold.ttf"),
    bundled_font!("inter/Inter-BoldItalic.ttf"),
    bundled_font!("inter/LICENSE.txt"),
    bundled_font!("dejavu/DejaVuSans.ttf"),
    bundled_font!("dejavu/DejaVuSans-Bold.ttf"),
    bundled_font!("dejavu/DejaVuSansMono.ttf"),
    bundled_font!("dejavu/DejaVuSansMono-Bold.ttf"),
    bundled_font!("dejavu/LICENSE"),
];

/// Familles disponibles sans police fournie par le thème.
pub const BUNDLED_FONT_FAMILIES: &[&str] =
    &[BODY_FONT_FAMILY, GLYPH_COMPLEMENT_FONT_FAMILY, MONOSPACE_FONT_FAMILY];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_fonts_are_real_font_files_with_their_licenses() {
        for font in BUNDLED_FONTS {
            if font.path.ends_with(".ttf") {
                // En-tête TrueType (version 1.0).
                assert_eq!(font.bytes.get(..4), Some(&[0, 1, 0, 0][..]), "{}", font.path);
            } else {
                assert!(font.bytes.len() > 1000, "{}", font.path);
            }
        }
        for family in ["inter/", "dejavu/"] {
            assert!(
                BUNDLED_FONTS
                    .iter()
                    .any(|font| font.path.starts_with(family) && font.path.contains("LICENSE"))
            );
        }
    }
}
