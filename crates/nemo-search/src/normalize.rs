//! Normalisation du texte : minuscules, sans accents, découpé en mots.

use unicode_normalization::UnicodeNormalization;

/// Met le texte en minuscules et retire les accents des lettres latines.
///
/// Les ligatures `œ`, `æ` et `ß` sont développées. Les accents sont retirés qu'ils
/// soient précomposés (« é ») ou décomposés (« e » suivi d'une marque combinante, forme
/// des noms de fichiers macOS). Les autres caractères sont conservés en minuscules.
#[must_use]
pub fn normalize(text: &str) -> String {
    let mut normalized = String::with_capacity(text.len());
    let stripped: String = if text.is_ascii() {
        text.to_owned()
    } else {
        text.nfd().filter(|character| !is_combining_accent(*character)).nfc().collect()
    };
    for character in stripped.chars().flat_map(char::to_lowercase) {
        match fold(character) {
            Folded::One(folded) => normalized.push(folded),
            Folded::Two(first, second) => {
                normalized.push(first);
                normalized.push(second);
            }
        }
    }
    normalized
}

/// Renvoie, séparés par des espaces, les mots de `text` que la normalisation de Nemo
/// replie en autre chose que leur forme en minuscules sans marque combinante : ceux qui
/// portent une ligature ou une lettre barrée (`œ`, `æ`, `ß`, `ø`, `ł`...).
///
/// Un index plein texte qui replie déjà la casse et les accents (comme le tokenizer
/// `unicode61` de SQLite) ne trouve pas « coeur » dans « cœur » ; il suffit de lui
/// ajouter ces mots repliés pour que la requête normalisée les retrouve.
#[must_use]
pub fn fold_supplement(text: &str) -> String {
    let mut words = Vec::new();
    for word in text.split_whitespace() {
        if word.is_ascii() {
            continue;
        }
        let folded = normalize(word);
        let plain: String = word
            .nfd()
            .filter(|character| !is_combining_accent(*character))
            .nfc()
            .flat_map(char::to_lowercase)
            .collect();
        if folded != plain {
            words.push(folded);
        }
    }
    words.join(" ")
}

/// Indique si deux textes désignent le même nom pour l'utilisateur : même texte à la
/// casse, aux accents et aux ligatures près.
///
/// C'est la règle commune de toutes les références par nom (cours, séances, notions,
/// alias) : « économie », « Economie » et « ÉCONOMIE » sont le même nom.
#[must_use]
pub fn same_term(left: &str, right: &str) -> bool {
    normalize(left.trim()) == normalize(right.trim())
}

fn is_combining_accent(character: char) -> bool {
    ('\u{0300}'..='\u{036F}').contains(&character)
}

/// Indique si le caractère fait partie d'un mot : une lettre, un chiffre, ou une marque
/// combinante de n'importe quelle écriture (voyelles et signes du devanagari, du thaï,
/// du bengali, du tamoul...), qui ne doit jamais couper un mot en deux.
fn is_word_character(character: char) -> bool {
    character.is_alphanumeric() || is_combining_mark(character)
}

/// Marque combinante (catégories Mn et Mc) qui n'est pas déjà une lettre. Les caractères
/// de la propriété « continuation d'identifiant » qui ne sont pas des marques (tiret bas,
/// connecteurs, point médian, chiffres éthiopiens) sont écartés.
fn is_combining_mark(character: char) -> bool {
    !character.is_ascii()
        && unicode_ident::is_xid_continue(character)
        && !character.is_alphanumeric()
        && !matches!(
            character,
            '\u{b7}'
                | '\u{387}'
                | '\u{1369}'..='\u{1371}'
                | '\u{19da}'
                | '\u{203f}'
                | '\u{2040}'
                | '\u{2054}'
                | '\u{fe33}'
                | '\u{fe34}'
                | '\u{fe4d}'..='\u{fe4f}'
                | '\u{ff3f}'
        )
}

/// Découpe un texte normalisé en mots (lettres, chiffres et leurs marques combinantes).
#[must_use]
pub fn tokens(text: &str) -> Vec<String> {
    normalize(text)
        .split(|character: char| !is_word_character(character))
        .filter(|token| !token.is_empty())
        .map(str::to_owned)
        .collect()
}

enum Folded {
    One(char),
    Two(char, char),
}

fn fold(character: char) -> Folded {
    let folded = match character {
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' | 'ă' | 'ą' => 'a',
        'ç' | 'ć' | 'ĉ' | 'ċ' | 'č' => 'c',
        'ď' | 'đ' | 'ð' => 'd',
        'ł' => 'l',
        'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ĕ' | 'ė' | 'ę' | 'ě' => 'e',
        'ĝ' | 'ğ' | 'ġ' | 'ģ' => 'g',
        'ì' | 'í' | 'î' | 'ï' | 'ĩ' | 'ī' | 'ĭ' | 'į' | 'ı' => 'i',
        'ñ' | 'ń' | 'ņ' | 'ň' => 'n',
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' | 'ŏ' | 'ő' => 'o',
        'ŕ' | 'ř' => 'r',
        'ś' | 'ŝ' | 'ş' | 'š' => 's',
        'ţ' | 'ť' => 't',
        'ù' | 'ú' | 'û' | 'ü' | 'ũ' | 'ū' | 'ŭ' | 'ů' | 'ű' | 'ų' => 'u',
        'ý' | 'ÿ' => 'y',
        'ź' | 'ż' | 'ž' => 'z',
        'œ' => return Folded::Two('o', 'e'),
        'æ' => return Folded::Two('a', 'e'),
        'ß' => return Folded::Two('s', 's'),
        other => other,
    };
    Folded::One(folded)
}
