//! Normalisation déterministe d'un extrait : mise en forme d'origine, hésitations, césures et préfixe temporel.

use serde::{Deserialize, Serialize};

/// Version de la normalisation déterministe ; toute règle nouvelle l'incrémente.
pub(super) const NORMALISATION_VERSION: &str = "normalisation@3";

/// Hésitations retirées d'une transcription d'oral, telles que l'utilisateur les règle
/// (`transcript.hesitations`) : minuscules, sans doublon, triées. Aucune n'est connue du
/// code ; la liste livrée vient de la configuration des valeurs par défaut.
#[must_use]
pub(crate) fn hesitation_words(setting: &str) -> Vec<String> {
    let mut words = nemo_config::parse_word_list(
        setting,
        nemo_config::MAX_WORD_LIST_WORDS,
        nemo_config::MAX_WORD_LIST_WORD_CHARS,
    )
    .unwrap_or_default();
    words.sort_unstable();
    words
}

/// Hésitations livrées avec Nemo (configuration des valeurs par défaut).
#[must_use]
pub(crate) fn shipped_hesitation_words() -> Vec<String> {
    hesitation_words(
        nemo_config::defaults()
            .user_defaults
            .get(nemo_config::TRANSCRIPT_HESITATIONS_KEY)
            .map_or("", String::as_str),
    )
}

/// Version de la normalisation d'un extrait, à tracer avec lui : la version des règles, suivie
/// d'une empreinte de la liste d'hésitations quand elle diffère de la liste livrée. Ainsi une
/// liste modifiée invalide les paquets préparés avec une autre, et la liste livrée garde la
/// version historique.
#[must_use]
pub(crate) fn normalisation_version(hesitations: &[String]) -> String {
    if hesitations == shipped_hesitation_words().as_slice() {
        return NORMALISATION_VERSION.to_owned();
    }
    let digest = super::record::sha256_text(&hesitations.join(","));
    format!("{NORMALISATION_VERSION}+hesitations-{}", digest.get(..8).unwrap_or(&digest))
}

/// Sépare le préfixe temporel `[début-fin ms] ` d'un extrait de transcription.
#[must_use]
pub(super) fn split_timestamp_prefix(content: &str) -> (&str, &str) {
    let Some(rest) = content.strip_prefix('[') else { return ("", content) };
    let Some(end) = rest.find(" ms] ") else { return ("", content) };
    let range = rest.get(..end).unwrap_or_default();
    let is_range = range.split_once('-').is_some_and(|(start, finish)| {
        !start.is_empty()
            && !finish.is_empty()
            && start.bytes().all(|byte| byte.is_ascii_digit())
            && finish.bytes().all(|byte| byte.is_ascii_digit())
    });
    if !is_range {
        return ("", content);
    }
    // `[` + plage + ` ms] `.
    let prefix_len = end.saturating_add(6);
    match (content.get(..prefix_len), content.get(prefix_len..)) {
        (Some(prefix), Some(body)) => (prefix, body),
        _ => ("", content),
    }
}

/// Mise en forme d'origine d'un extrait : elle décide des règles de
/// normalisation qui ne détruisent pas son contenu.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextLayout {
    /// Transcription d'oral : hésitations isolées retirées (les répétitions
    /// de mots sont gardées : « had had », « nous nous » sont grammaticaux).
    Spoken,
    /// Page PDF : retours de mise en page et césures recollés.
    Paged,
    /// Fichier texte : lignes et indentation gardées telles quelles.
    #[default]
    Plain,
}

impl TextLayout {
    /// Mise en forme d'un extrait d'après son `source_format`.
    #[must_use]
    pub fn of(source_format: &str) -> Self {
        match source_format {
            "approved_transcript" => Self::Spoken,
            "pdf_page" => Self::Paged,
            _ => Self::Plain,
        }
    }
}

/// Plus courte ligne considérée comme un en-tête répété quand elle se
/// reproduit à l'identique (une ligne de table ou de code reste intacte).
const MIN_REPEATED_LINE_CHARS: usize = 20;

/// Normalisation déterministe d'un texte selon sa mise en forme d'origine.
///
/// Toujours : caractères invisibles et de contrôle retirés, lignes vides
/// consécutives réduites à une. Les fins de ligne (`\r\n`, `\r` seul) valent
/// toutes un saut de ligne ; le joint de largeur nulle (U+200D) et le
/// non-joint (U+200C) sont gardés, ils portent le sens (persan, emojis
/// composés). Les règles qui pourraient altérer un contenu sont limitées à la
/// mise en forme qu'elles visent : hésitations pour l'oral, recollage des
/// lignes et des césures prouvées par le texte pour les pages PDF, en-têtes
/// répétés pour l'oral et le PDF. Un fichier texte garde ses lignes et son
/// indentation (code, tableaux, formules).
#[must_use]
pub fn normalize_text(text: &str, layout: TextLayout, hesitations: &[String]) -> String {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let cleaned = text
        .chars()
        .filter_map(|character| match character {
            character if nemo_search::is_invisible_format(character) => None,
            '\n' => Some('\n'),
            '\t' if layout == TextLayout::Plain => Some('\t'),
            character if character.is_whitespace() => Some(' '),
            character if character.is_control() => None,
            character => Some(character),
        })
        .collect::<String>();
    let paragraphs = match layout {
        TextLayout::Plain => {
            cleaned.split('\n').map(|line| line.trim_end().to_owned()).collect::<Vec<_>>()
        }
        TextLayout::Paged => join_lines(&paged_lines(&cleaned), true),
        TextLayout::Spoken => join_lines(
            &cleaned
                .split('\n')
                .map(|line| clean_spoken_words(&collapse_spaces(line.trim()), hesitations))
                .collect::<Vec<_>>(),
            false,
        ),
    };
    let mut output: Vec<String> = Vec::new();
    for paragraph in paragraphs {
        if paragraph.trim().is_empty() {
            if output.last().is_some_and(|last| !last.is_empty()) {
                output.push(String::new());
            }
            continue;
        }
        if layout != TextLayout::Plain
            && output.last().is_some_and(|last| *last == paragraph)
            && is_repeated_header_candidate(&paragraph)
        {
            continue;
        }
        output.push(paragraph);
    }
    while output.last().is_some_and(String::is_empty) {
        output.pop();
    }
    while output.first().is_some_and(String::is_empty) {
        output.remove(0);
    }
    output.join("\n")
}

/// Une ligne répétée n'est retirée que si elle ressemble à un en-tête : assez
/// longue et faite de mots, pas une ligne de chiffres ou de symboles.
fn is_repeated_header_candidate(line: &str) -> bool {
    line.chars().count() >= MIN_REPEATED_LINE_CHARS
        && line.chars().filter(|character| character.is_alphabetic()).count()
            >= MIN_REPEATED_LINE_CHARS / 2
}

fn collapse_spaces(line: &str) -> String {
    let mut collapsed = String::with_capacity(line.len());
    let mut previous_space = false;
    for character in line.chars() {
        if character == ' ' {
            if !previous_space {
                collapsed.push(' ');
            }
            previous_space = true;
        } else {
            collapsed.push(character);
            previous_space = false;
        }
    }
    collapsed
}

/// Lettres du mot, sans ponctuation attenante, en minuscules et sous leur forme de
/// compatibilité Unicode (`ofﬁce` donne `office`, comme le texte recollé d'une césure) ;
/// vide s'il n'en reste rien. Les accents sont conservés.
fn bare_word(word: &str) -> String {
    nemo_domain::lexicon_key(word.trim_matches(|character: char| !character.is_alphanumeric()))
}

/// Retire d'une transcription les hésitations isolées de la liste réglée. Une répétition de mot
/// reste : rien dans le texte ne distingue « had had » ou « nous nous » d'un
/// bégaiement ; le mode `nettoyage` (IA) en juge avec le contexte.
fn clean_spoken_words(line: &str, hesitations: &[String]) -> String {
    let mut kept: Vec<&str> = Vec::new();
    for word in line.split(' ').filter(|word| !word.is_empty()) {
        let bare = bare_word(word);
        if !bare.is_empty() && hesitations.contains(&bare) {
            continue;
        }
        kept.push(word);
    }
    let mut joined = kept.join(" ");
    // Une hésitation retirée peut laisser « , , » ou une virgule initiale.
    while joined.contains(" ,") {
        joined = joined.replace(" ,", ",");
    }
    while joined.contains(",,") {
        joined = joined.replace(",,", ",");
    }
    joined.trim_start_matches([',', ' ']).to_owned()
}

/// Retrait minimal, par rapport au reste de la page, d'une ligne de code, de
/// formule ou de colonne : en dessous, c'est du bruit de mise en page.
const MIN_STRUCTURAL_INDENT: usize = 2;

/// Plus longue ligne d'une liste ou d'une colonne de tableau, en caractères.
const MAX_ITEM_CHARS: usize = 20;

/// Plus grand nombre de mots d'un élément de liste ou de colonne.
const MAX_ITEM_WORDS: usize = 3;

/// Plus petite suite de lignes brèves qui forme une liste ou une colonne.
const MIN_ITEM_RUN: usize = 3;

/// Lignes d'une page PDF : espaces multiples réduits. Le retrait de tête est
/// gardé, relatif à la ligne la plus à gauche de la page, seulement pour une
/// bloc de lignes nettement en retrait (au moins deux colonnes, même retrait)
/// qui porte un second signe de structure : contenu de code ou de formule,
/// introduction par une ligne qui finit par `:` ou une ouverture, ou suite
/// directe d'un bloc déjà gardé (formule en colonne, code imbriqué). Chaque bloc
/// est jugé seul. Un retrait seul (première ligne d'un paragraphe, paragraphe
/// décalé, centrage) est du bruit de mise en page et disparaît : le texte
/// courant se recolle.
fn paged_lines(text: &str) -> Vec<String> {
    let lines = text.split('\n').collect::<Vec<_>>();
    let indent_of = |line: &str| line.len().saturating_sub(line.trim_start_matches(' ').len());
    let baseline =
        lines.iter().filter(|line| !line.trim().is_empty()).map(|line| indent_of(line)).min();
    let baseline = baseline.unwrap_or(0);
    let bodies = lines.iter().map(|line| collapse_spaces(line.trim())).collect::<Vec<_>>();
    let indents = lines
        .iter()
        .zip(&bodies)
        .map(
            |(line, body)| {
                if body.is_empty() { 0 } else { indent_of(line).saturating_sub(baseline) }
            },
        )
        .collect::<Vec<_>>();
    let mut keep = vec![false; lines.len()];
    let mut start = 0;
    // Le bloc précédent, s'il touche le bloc courant et a été gardé.
    let mut previous_kept_until: Option<usize> = None;
    while start < lines.len() {
        if indents.get(start).copied().unwrap_or(0) < MIN_STRUCTURAL_INDENT {
            start += 1;
            continue;
        }
        // Un bloc est une suite de lignes de même retrait (à une colonne près) :
        // un paragraphe décalé voisin d'une ligne centrée reste un autre bloc.
        let mut end = start + 1;
        while indents.get(end).is_some_and(|indent| {
            *indent >= MIN_STRUCTURAL_INDENT
                && indent.abs_diff(indents.get(end - 1).copied().unwrap_or(0))
                    < MIN_STRUCTURAL_INDENT
        }) {
            end += 1;
        }
        let code_content =
            bodies.get(start..end).unwrap_or_default().iter().any(|body| has_code_content(body));
        let introduced = start
            .checked_sub(1)
            .and_then(|previous| bodies.get(previous))
            .is_some_and(|previous| previous.ends_with([':', '{', '(', '[', '=']));
        // Une structure imbriquée (formule en colonne, code) enchaîne des blocs
        // de retraits différents : un bloc collé à un bloc gardé est gardé.
        let continues = previous_kept_until == Some(start);
        if code_content || introduced || continues {
            for flag in keep.iter_mut().take(end).skip(start) {
                *flag = true;
            }
            previous_kept_until = Some(end);
        }
        start = end;
    }
    bodies
        .into_iter()
        .zip(indents)
        .zip(keep)
        .map(
            |((body, indent), kept)| {
                if kept { format!("{}{body}", " ".repeat(indent)) } else { body }
            },
        )
        .collect()
}

/// Une ligne ressemble à un élément de liste ou de colonne : très courte,
/// quelques mots, sans ponctuation de phrase ni coupure de mot.
fn looks_like_item(line: &str) -> bool {
    let text = line.trim();
    !text.is_empty()
        && text.chars().count() <= MAX_ITEM_CHARS
        && text.split(' ').count() <= MAX_ITEM_WORDS
        && !text.ends_with(['.', '?', '!', ':', ';', '-', ','])
}

/// Marque les lignes qui font partie d'une suite de lignes brèves (liste,
/// colonne de tableau) : elles ne se recollent ni entre elles ni à leurs voisines.
fn item_runs(lines: &[String]) -> Vec<bool> {
    let mut marks = vec![false; lines.len()];
    let mut start = 0;
    while start < lines.len() {
        let mut end = start;
        while lines.get(end).is_some_and(|line| looks_like_item(line)) {
            end += 1;
        }
        if end.saturating_sub(start) >= MIN_ITEM_RUN {
            for mark in marks.iter_mut().take(end).skip(start) {
                *mark = true;
            }
        }
        start = end.max(start.saturating_add(1));
    }
    marks
}

/// Une ligne qui ressemble à du code ou à une formule ne se recolle pas.
fn looks_like_code_or_formula(line: &str) -> bool {
    line.starts_with("  ") || has_code_content(line)
}

/// Signes de code ou de formule dans le contenu d'une ligne, hors retrait.
fn has_code_content(line: &str) -> bool {
    line.contains(" = ")
        || line.contains("==")
        || line.ends_with(['{', '}', ';', '=', '(', '['])
        || line.starts_with(['}', ')', ']'])
}

type Words = std::collections::HashSet<String>;

/// Mots du document, pour décider si une césure est une coupure typographique.
fn document_words(lines: &[String]) -> Words {
    lines
        .iter()
        .flat_map(|line| line.split(' '))
        .map(bare_word)
        .filter(|token| !token.is_empty())
        .collect()
}

/// Une coupure de fin de ligne n'est recollée (sans trait d'union) que si le
/// document lui-même la prouve : la forme recollée y apparaît ailleurs et la
/// forme avec trait d'union n'y apparaît nulle part. Sinon le trait d'union
/// reste (« peut-être », « week-end ») et seul le saut de ligne disparaît.
fn hyphen_is_a_line_break(current: &str, next_line: &str, words: &Words) -> bool {
    let head = current.rsplit(' ').next().map(bare_word).unwrap_or_default();
    let tail = next_line.split(' ').next().map(bare_word).unwrap_or_default();
    if head.is_empty() || tail.is_empty() {
        return false;
    }
    words.contains(&format!("{head}{tail}")) && !words.contains(&format!("{head}-{tail}"))
}

/// Dernier mot (lettres seulement) avant un tiret de fin de ligne.
fn letters_before_trailing_hyphen(line: &str) -> usize {
    line.trim_end_matches('-')
        .chars()
        .rev()
        .take_while(|character| character.is_alphabetic())
        .count()
}

/// Recolle les lignes d'un même paragraphe (retours de mise en page) et les
/// césures de fin de ligne ; une ligne vide reste une séparation. Pour une page
/// (`page`), une ligne en retrait ou faisant partie d'une liste ou d'une colonne
/// reste à sa place.
fn join_lines(lines: &[String], page: bool) -> Vec<String> {
    let words = document_words(lines);
    let in_item_run = if page { item_runs(lines) } else { vec![false; lines.len()] };
    let mut paragraphs: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut previous_line = "";
    let mut previous_in_run = false;
    for (index, line) in lines.iter().enumerate() {
        let line_in_run = in_item_run.get(index).copied().unwrap_or(false);
        if line.is_empty() {
            if !current.is_empty() {
                paragraphs.push(std::mem::take(&mut current));
            }
            paragraphs.push(String::new());
            previous_line = "";
            previous_in_run = false;
            continue;
        }
        if current.is_empty() {
            current.push_str(line);
            previous_line = line;
            previous_in_run = line_in_run;
            continue;
        }
        let starts_lowercase = line.chars().next().is_some_and(char::is_lowercase);
        let structured = looks_like_code_or_formula(previous_line)
            || looks_like_code_or_formula(line)
            || previous_in_run
            || line_in_run;
        let next_word_letters =
            line.chars().take_while(|character| character.is_alphabetic()).count();
        let hyphenated = !structured
            && current.ends_with('-')
            && letters_before_trailing_hyphen(&current) >= 2
            && next_word_letters >= 2
            && starts_lowercase;
        if hyphenated {
            if hyphen_is_a_line_break(&current, line, &words) {
                current.pop();
            }
            current.push_str(line);
        } else if !structured
            && starts_lowercase
            && !current.ends_with(['.', '?', '!', ':', ';', '-'])
        {
            current.push(' ');
            current.push_str(line);
        } else {
            paragraphs.push(std::mem::take(&mut current));
            current.push_str(line);
        }
        previous_line = line;
        previous_in_run = line_in_run;
    }
    if !current.is_empty() {
        paragraphs.push(current);
    }
    paragraphs
}

/// Applique la normalisation au contenu d'un extrait, préfixe temporel conservé.
#[must_use]
pub(super) fn normalize_chunk_content(
    content: &str,
    layout: TextLayout,
    hesitations: &[String],
) -> String {
    let (prefix, body) = split_timestamp_prefix(content);
    let normalized = normalize_text(body, layout, hesitations);
    if normalized.is_empty() { String::new() } else { format!("{prefix}{normalized}") }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Les tests de règles s'écrivent avec la liste livrée ; ceux de la liste réglable la
    /// passent explicitement.
    fn normalize_text(text: &str, layout: TextLayout) -> String {
        super::normalize_text(text, layout, &shipped_hesitation_words())
    }

    fn normalize_chunk_content(content: &str, layout: TextLayout) -> String {
        super::normalize_chunk_content(content, layout, &shipped_hesitation_words())
    }

    #[test]
    fn every_invisible_format_character_is_removed_but_joiners_are_kept() {
        for character in ['\u{ad}', '\u{200e}', '\u{202e}', '\u{2066}', '\u{206a}', '\u{3164}'] {
            assert_eq!(
                normalize_text(&format!("dé{character}finition"), TextLayout::Plain),
                "définition",
                "U+{:04X}",
                u32::from(character)
            );
        }
        assert_eq!(normalize_text("a\u{200d}b\u{200c}c", TextLayout::Plain), "a\u{200d}b\u{200c}c");
    }

    #[test]
    fn normalisation_cleans_layout_without_touching_words() {
        let text = "Le  théo-\nrème de\u{00A0}Pythagore\nrelie les côtés.\n\n\n\nLe théorème est utile.\nEuh, le le carré\u{200B} de l'hypoténuse.\nNous nous levons.\nChapitre 3 — Les triangles\nChapitre 3 — Les triangles\n";
        assert_eq!(
            normalize_text(text, TextLayout::Spoken),
            "Le théorème de Pythagore relie les côtés.\n\nLe théorème est utile.\nle le carré de l'hypoténuse.\nNous nous levons.\nChapitre 3 — Les triangles"
        );
    }

    #[test]
    fn normalisation_is_idempotent() {
        let text = "Une ligne\ncoupée en deux.\n\nUn autre   paragraphe, hum, ici.";
        for layout in [TextLayout::Spoken, TextLayout::Paged, TextLayout::Plain] {
            let once = normalize_text(text, layout);
            assert_eq!(normalize_text(&once, layout), once);
        }
        assert_eq!(
            normalize_text(text, TextLayout::Spoken),
            "Une ligne coupée en deux.\n\nUn autre paragraphe, ici."
        );
    }

    #[test]
    fn page_and_file_content_keeps_numbers_code_and_formulas() {
        let table = "0 0 0\n0 1 1\n1 1 0\n12\n12\n}\n}";
        assert_eq!(normalize_text(table, TextLayout::Paged), table);
        assert_eq!(normalize_text("x = 1\ny = 2\nx-\ny", TextLayout::Paged), "x = 1\ny = 2\nx-\ny");
        assert_eq!(normalize_text("Um dia, um livro.", TextLayout::Paged), "Um dia, um livro.");
        assert_eq!(normalize_text("He had had enough.", TextLayout::Paged), "He had had enough.");
        let code = "def f(x):\n    if x:\n\treturn 1   \n    return 0\n";
        assert_eq!(
            normalize_text(code, TextLayout::Plain),
            "def f(x):\n    if x:\n\treturn 1\n    return 0"
        );
        assert_eq!(normalize_text("1 1 0 0", TextLayout::Spoken), "1 1 0 0");
    }

    #[test]
    fn compound_words_keep_their_hyphen_when_the_line_breaks_there() {
        for (text, expected) in [
            ("Il est peut-\nêtre là.", "Il est peut-être là."),
            (
                "Un porte-\nmonnaie rouge, un week-\nend entier.",
                "Un porte-monnaie rouge, un week-end entier.",
            ),
            ("Les États-\nunis.", "Les États-unis."),
        ] {
            assert_eq!(normalize_text(text, TextLayout::Paged), expected);
            assert_eq!(normalize_text(text, TextLayout::Spoken), expected);
        }
    }

    #[test]
    fn a_hyphen_is_removed_only_when_the_document_proves_the_break() {
        // La forme recollée apparaît ailleurs : vraie césure.
        assert_eq!(
            normalize_text(
                "La dé-\nfinie ici.\nLa notion est définie plus bas.",
                TextLayout::Paged
            ),
            "La définie ici.\nLa notion est définie plus bas."
        );
        // Les deux formes apparaissent : le trait d'union est lexical.
        assert_eq!(
            normalize_text(
                "Un porte-\nmonnaie.\nLe portemonnaie et le porte-monnaie.",
                TextLayout::Paged
            ),
            "Un porte-monnaie.\nLe portemonnaie et le porte-monnaie."
        );
        // Aucune preuve : le trait d'union reste.
        assert_eq!(normalize_text("Une dé-\nfinie ici.", TextLayout::Paged), "Une dé-finie ici.");
    }

    #[test]
    fn a_ligature_in_the_proof_word_does_not_hide_the_break() {
        assert_eq!(
            normalize_text("Un of-\nfice ici.\nLe ofﬁce plus bas.", TextLayout::Paged),
            "Un office ici.\nLe ofﬁce plus bas."
        );
        assert_eq!(
            normalize_text("Un ofﬁ-\ncier ici.\nLe officier plus bas.", TextLayout::Paged),
            "Un ofﬁcier ici.\nLe officier plus bas."
        );
    }

    #[test]
    fn every_line_ending_is_a_line_break() {
        for text in ["un\r\ndeux\r\ntrois", "un\rdeux\rtrois", "un\r\ndeux\rtrois\n"] {
            assert_eq!(normalize_text(text, TextLayout::Plain), "un\ndeux\ntrois");
        }
        assert_eq!(
            normalize_text("Ligne un\rLigne deux\rfin.", TextLayout::Plain),
            "Ligne un\nLigne deux\nfin."
        );
    }

    #[test]
    fn joiners_that_carry_meaning_are_kept() {
        let persian = "می\u{200C}خواهم و کتاب\u{200C}ها.";
        let emoji = "Emoji : \u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467} famille.";
        for layout in [TextLayout::Plain, TextLayout::Paged, TextLayout::Spoken] {
            assert_eq!(normalize_text(persian, layout), persian);
            assert_eq!(normalize_text(emoji, layout), emoji);
        }
        assert_eq!(
            normalize_text("a\u{200B}b\u{2060}c\u{FEFF}d\u{AD}e", TextLayout::Plain),
            "abcde"
        );
    }

    #[test]
    fn spoken_text_keeps_repeated_words() {
        assert_eq!(
            normalize_text("He had had enough, bye bye.", TextLayout::Spoken),
            "He had had enough, bye bye."
        );
        assert_eq!(
            normalize_text("Nous nous levons, euh, vite.", TextLayout::Spoken),
            "Nous nous levons, vite."
        );
    }

    #[test]
    fn a_pdf_page_keeps_code_blocks_lists_and_columns_apart() {
        assert_eq!(
            normalize_text("Liste :\npommes\npoires\nbananes", TextLayout::Paged),
            "Liste :\npommes\npoires\nbananes"
        );
        assert_eq!(normalize_text("Nom\nage\nville", TextLayout::Paged), "Nom\nage\nville");
        // Formule en colonne puis code : le code n'est pas recollé à la formule
        // et son retrait relatif est gardé.
        let page = "Résultat :\n                        𝑥=\n                                    2𝑎\ndef f(x):\n    return x - 1";
        assert_eq!(normalize_text(page, TextLayout::Paged), page);
        // Le texte courant continue de se recoller, même avec un retrait parasite.
        assert_eq!(
            normalize_text("Une phrase qui\n continue ici,\npuis finit là.", TextLayout::Paged),
            "Une phrase qui continue ici, puis finit là."
        );
        // Une oralisation n'est pas touchée par ces règles.
        assert_eq!(normalize_text("oui\nd'accord\nbon", TextLayout::Spoken), "oui d'accord bon");
    }

    #[test]
    fn an_indented_paragraph_is_not_mistaken_for_code() {
        // Première ligne en retrait (extraction `pdftotext -layout`).
        let first_line = "Un premier paragraphe qui finit ici.\n    Un second paragraphe tout aussi long pour illustrer le\nretrait de première ligne et la manière dont il se recolle.";
        assert_eq!(
            normalize_text(first_line, TextLayout::Paged),
            "Un premier paragraphe qui finit ici.\nUn second paragraphe tout aussi long pour illustrer le retrait de première ligne et la manière dont il se recolle."
        );
        // Paragraphe entier décalé par rapport à un numéro de page à gauche.
        let shifted = "12\n      Un corps de texte plus à droite que le numéro\n      de page et qui continue\n      sur une troisième ligne.";
        assert_eq!(
            normalize_text(shifted, TextLayout::Paged),
            "12\nUn corps de texte plus à droite que le numéro de page et qui continue sur une troisième ligne."
        );
        // Un paragraphe décalé suivi d'une ligne centrée se recolle.
        let quote = "Intro.\n             Une citation décalée vers la droite qui doit rester\n             un seul paragraphe malgré son décalage, avec plusieurs\n             lignes de texte courant ici.\n                           Titre centré";
        assert_eq!(
            normalize_text(quote, TextLayout::Paged),
            "Intro.\nUne citation décalée vers la droite qui doit rester un seul paragraphe malgré son décalage, avec plusieurs lignes de texte courant ici.\nTitre centré"
        );
        // Le code introduit par une ligne en `:` garde son retrait.
        let code = "Exemple :\n    return x\n    return y";
        assert_eq!(normalize_text(code, TextLayout::Paged), code);
    }

    fn words(setting: &str) -> Vec<String> {
        hesitation_words(setting)
    }

    #[test]
    fn the_hesitation_list_is_the_one_that_is_set_not_a_fixed_one() {
        let text = "Alors euh, bon, ben voilà hum.";
        let spoken = |list: &[String]| super::normalize_text(text, TextLayout::Spoken, list);
        // Livrée : les sept mots d'origine.
        assert_eq!(spoken(&shipped_hesitation_words()), "Alors bon, ben voilà");
        // Mot ajouté : retiré (ponctuation de bord comprise, casse ignorée).
        assert_eq!(spoken(&words("euh,hum,Ben")), "Alors bon, voilà");
        // Mot retiré de la liste : gardé.
        assert_eq!(spoken(&words("hum")), "Alors euh, bon, ben voilà");
        // Liste vide : aucun retrait.
        assert_eq!(spoken(&[]), "Alors euh, bon, ben voilà hum.");
        // Un mot n'est retiré qu'isolé : « euh-bien » reste.
        assert_eq!(
            super::normalize_text("euh-bien euh", TextLayout::Spoken, &words("euh")),
            "euh-bien"
        );
        // Les autres mises en forme ne sont pas touchées par la liste.
        assert_eq!(super::normalize_text(text, TextLayout::Plain, &words("euh")), text);
    }

    #[test]
    fn normalisation_stays_idempotent_with_any_list() {
        let text = "euh, , hum ,\nben euh euh voilà, ben.";
        for list in ["", "euh", "euh,hum,ben"] {
            let list = words(list);
            let once = super::normalize_text(text, TextLayout::Spoken, &list);
            assert_eq!(super::normalize_text(&once, TextLayout::Spoken, &list), once);
        }
    }

    #[test]
    fn the_list_is_part_of_the_normalisation_version() {
        let shipped = shipped_hesitation_words();
        assert_eq!(normalisation_version(&shipped), NORMALISATION_VERSION);
        // Même liste écrite autrement : même version ; liste différente : autre version.
        assert_eq!(
            normalisation_version(&words("ERM, uh,mmh,hmm,hum,heu,euh,euh")),
            NORMALISATION_VERSION
        );
        let changed = normalisation_version(&words("euh,hum,ben"));
        let empty = normalisation_version(&[]);
        assert!(changed.starts_with(&format!("{NORMALISATION_VERSION}+hesitations-")), "{changed}");
        assert_ne!(changed, empty);
        assert_ne!(changed, NORMALISATION_VERSION);
        assert_eq!(changed, normalisation_version(&words("ben,hum,euh")));
    }

    #[test]
    fn normalisation_is_idempotent_on_generated_text() {
        const PIECES: &[&str] = &[
            "le",
            "il",
            "euh",
            ",",
            "co-",
            "-",
            "x = 1",
            "}",
            "def",
            "Pomme",
            "12",
            "–",
            ".",
            ":",
            "hum,",
            "un",
            "\n",
            "\n",
            "\n\n",
            "  ",
            "    ",
            "\t",
            "porte-",
            "monnaie",
            "portemonnaie",
            "pommes",
            "age",
            "Chapitre 3 — Les triangles",
            "\u{200C}",
            "\u{AD}",
        ];
        let mut state = 0x2545_F491_4F6C_DD1D_u64;
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            usize::try_from(state % 1_000_003).unwrap_or(0)
        };
        for _ in 0..4000 {
            let count = 1 + next() % 14;
            let mut text = String::new();
            for _ in 0..count {
                text.push_str(PIECES[next() % PIECES.len()]);
                if next() % 3 != 0 {
                    text.push(' ');
                }
            }
            for layout in [TextLayout::Spoken, TextLayout::Paged, TextLayout::Plain] {
                let once = normalize_text(&text, layout);
                assert_eq!(
                    normalize_text(&once, layout),
                    once,
                    "{layout:?} n'est pas idempotente pour {text:?}"
                );
            }
        }
    }

    #[test]
    fn the_timestamp_prefix_is_kept_apart() {
        assert_eq!(split_timestamp_prefix("[10-20 ms] bonjour"), ("[10-20 ms] ", "bonjour"));
        assert_eq!(split_timestamp_prefix("[note] bonjour"), ("", "[note] bonjour"));
        assert_eq!(
            normalize_chunk_content("[0-5 ms] euh  bonjour", TextLayout::Spoken),
            "[0-5 ms] bonjour"
        );
        assert_eq!(normalize_chunk_content("[0-5 ms] euh", TextLayout::Spoken), "");
    }
}
