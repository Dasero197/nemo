//! Caractères sans rendu : la table unique de Nemo.
//!
//! Tout ce que Nemo accepte, compare ou affiche comme texte passe par ces deux fonctions
//! (noms, énoncés, noms de fichiers d'un échange, listes de modèles, polices du PDF,
//! recherche). Une table de plus ailleurs serait une règle de plus qui diverge.

/// Indique si le caractère est un caractère de format sans rendu qui change l'ordre,
/// la jonction ou la largeur du texte affiché, ou qui se confond avec une espace : trait
/// d'union conditionnel, séparateurs de largeur nulle, marques et formes de mise en
/// page bidirectionnelle, joint de mots, remplisseurs (hangul, khmer, braille), marque
/// d'ordre des octets, annotations interlinéaires et caractères d'étiquette.
///
/// Les liants `U+200C` et `U+200D` et les sélecteurs de variante n'en font pas partie
/// ([`is_joiner_or_selector`]) : l'écriture de plusieurs langues et les émojis composés
/// en ont besoin.
#[must_use]
pub const fn is_invisible_format(character: char) -> bool {
    matches!(
        character,
        '\u{00ad}'
            | '\u{034f}'
            | '\u{061c}'
            | '\u{115f}'..='\u{1160}'
            | '\u{17b4}'..='\u{17b5}'
            | '\u{180e}'
            | '\u{200b}'
            | '\u{200e}'
            | '\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}'
            | '\u{2800}'
            | '\u{3164}'
            | '\u{feff}'
            | '\u{ffa0}'
            | '\u{fff9}'..='\u{fffb}'
            | '\u{e0000}'..='\u{e00ff}'
            | '\u{e01f0}'..='\u{e0fff}'
    )
}

/// Liant de largeur nulle (`U+200C`, `U+200D`) ou sélecteur de variante (propriété
/// Unicode `Variation_Selector` : `U+FE00` à `U+FE0F` pour les émojis, `U+E0100` à
/// `U+E01EF` pour les variantes d'idéogrammes, `U+180B` à `U+180D` et `U+180F` pour le
/// mongol) : invisibles, mais porteurs de sens dans certaines écritures et dans les
/// émojis composés ; acceptés dans un texte, ignorés quand deux noms sont comparés.
#[must_use]
pub const fn is_joiner_or_selector(character: char) -> bool {
    matches!(
        character,
        '\u{180b}'..='\u{180d}'
            | '\u{180f}'
            | '\u{200c}'
            | '\u{200d}'
            | '\u{fe00}'..='\u{fe0f}'
            | '\u{e0100}'..='\u{e01ef}'
    )
}

/// Indique si le caractère ne demande aucun glyphe à l'affichage : un caractère de
/// format invisible, un liant ou un sélecteur de variante.
#[must_use]
pub const fn is_without_glyph(character: char) -> bool {
    is_invisible_format(character) || is_joiner_or_selector(character)
}
