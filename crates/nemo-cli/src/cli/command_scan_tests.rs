//! Toute commande `nemo …` écrite dans le code ou la documentation existe.
//!
//! Le test lit chaque chaîne littérale de `crates/*/src` (hors tests) et chaque
//! page de `README.md` et `docs/`, sauf `docs/releases/`, qui raconte
//! l'histoire, et `docs/specification/`, dossier de conception dont les
//! commandes sont des propositions. Il en extrait les commandes : les extraits entre
//! accents graves qui commencent par `nemo `, et dans le code les chaînes
//! entières qui commencent ainsi. Chaque commande passe par le vrai parseur de
//! la CLI. Une commande construite à l'exécution ne se voit pas ici : elle passe
//! par `cli/shell.rs` et le catalogue des aides.
//!
//! Notation acceptée dans un extrait :
//! - les noms déclarés dans [`PLACEHOLDERS`], `<nom>`, `N`, `…` : une valeur ;
//! - `<nom>…` : une ou plusieurs valeurs ;
//! - `a|b` : chaque variante est vérifiée ;
//! - `[…]` : partie facultative, ignorée ;
//! - `…` final : la suite est laissée au lecteur.
//!
//! Nommer une commande sans ses arguments obligatoires (« voir `nemo doc show` »)
//! est admis : le test refuse ce qui n'existe pas ou est mal placé.
//!
//! Une forme retirée se cite sans `nemo ` (« l'ancienne commande `find` ») :
//! elle n'est alors pas lue comme une commande. Une forme déplacée (table
//! [`Moved`]) reste reconnue par le parseur, mais le test la refuse, sauf dans
//! un paragraphe de la documentation qui la présente comme ancienne (« les
//! anciennes formes… ») : partout ailleurs, c'est la nouvelle forme qui s'écrit.

use std::path::{Path, PathBuf};

use clap::Parser;
use clap::error::{ContextKind, ContextValue, ErrorKind};

use super::Cli;
use super::moved::Moved;

/// Valeur substituée à un emplacement : la refuser en tant que valeur prouve que
/// la commande est bien formée jusque-là.
const SAMPLE: &str = "valeur-exemple";

/// Emplacements `{nom}` admis dans une commande écrite en dur, chacun dans un
/// seul fichier. Toute autre valeur passe par le catalogue des aides
/// (`cli/hints.rs`), qui la cite pour le shell : n'entre ici qu'une valeur qui
/// n'a jamais besoin de guillemets, dans une crate qui ne voit pas la CLI.
const PLACEHOLDERS: &[(&str, &str)] = &[
    // Capacité IA : un mot-clé fixe.
    ("crates/nemo-ai/src/providers/registry.rs", "capability"),
    // Identifiant d'un artefact auxiliaire du catalogue ASR (`silero-vad`).
    ("crates/nemo-asr/src/auxiliary.rs", "id"),
    // Identifiant d'un outil du catalogue (`tesseract`) : un mot-clé fixe.
    ("crates/nemo-app/src/external_resources.rs", "tool"),
    // Identifiant d'un modèle ASR du catalogue (`AsrModelId`).
    ("crates/nemo-app/src/service/lifecycle.rs", "model"),
    // Modèle et moteur ASR du catalogue (`small`, `whisper.cpp`) : mots-clés fixes.
    ("crates/nemo-asr/src/model_download.rs", "model"),
    ("crates/nemo-asr/src/model_download.rs", "engine"),
    // Références courtes (`short_ref`) : chiffres hexadécimaux.
    ("crates/nemo-app/src/service/audio_capture/recovery_scan.rs", "course_ref"),
    ("crates/nemo-app/src/service/resource_helpers.rs", "course_ref"),
    ("crates/nemo-app/src/service/resource_helpers.rs", "session_ref"),
    ("crates/nemo-app/src/service/audio/transcribe.rs", "job_ref"),
    ("crates/nemo-app/src/service/digest_resume.rs", "run_ref"),
    ("crates/nemo-app/src/service/digest_sources.rs", "material_ref"),
    ("crates/nemo-app/src/service/digest_sources.rs", "session_ref"),
    ("crates/nemo-app/src/service/pdf_extraction.rs", "reference"),
    ("crates/nemo-app/src/service/audio/inspect.rs", "material_ref"),
    ("crates/nemo-app/src/service/materials.rs", "material_ref"),
    ("crates/nemo-app/src/service/fs_guard.rs", "material_ref"),
    // Identifiant d'un traitement : un UUID.
    ("crates/nemo-store/src/sqlite/materials.rs", "job_id"),
    // Chemins de commande que vérifient les tests de `moved.rs`.
    ("crates/nemo-cli/src/cli/moved.rs", "old"),
    ("crates/nemo-cli/src/cli/moved.rs", "replacement"),
];

struct Found {
    origin: String,
    span: String,
    /// Mention hors accents graves : impossible à délimiter, donc à vérifier.
    bare: bool,
    /// Le texte présente une ancienne forme comme telle (« ancienne », « anciens »…).
    former: bool,
}

/// Sous-commandes de premier niveau, alias compris.
fn top_level_commands() -> Vec<String> {
    use clap::CommandFactory;
    Cli::command()
        .get_subcommands()
        .flat_map(|command| {
            std::iter::once(command.get_name().to_owned())
                .chain(command.get_all_aliases().map(str::to_owned))
        })
        .collect()
}

/// `nemo <sous-commande>` écrit hors accents graves : la commande n'a pas de fin
/// lisible et le test ne peut pas la vérifier.
fn bare_mentions(text: &str, commands: &[String]) -> Vec<String> {
    let mut mentions = Vec::new();
    for (index, outside) in text.split('`').enumerate() {
        if index % 2 == 1 {
            continue;
        }
        let mut start = 0;
        while let Some(found) = outside[start..].find("nemo ") {
            let position = start + found;
            start = position + 5;
            let before = outside[..position].chars().next_back();
            if before.is_some_and(|c| c.is_alphanumeric() || "-_/.'\"".contains(c)) {
                continue;
            }
            let word: String = outside[position + 5..]
                .chars()
                .take_while(|c| c.is_ascii_lowercase() || *c == '-')
                .collect();
            if commands.contains(&word) {
                let end = outside[position..]
                    .find(['\n', '.', ';', '('])
                    .map_or(outside.len(), |end| position + end);
                mentions.push(outside[position..end].trim_end().to_owned());
            }
        }
    }
    mentions
}

pub(super) fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Vrai pour un fichier ou dossier de tests, indépendamment du séparateur de chemin.
pub(super) fn is_test_source_path(path: &Path) -> bool {
    let file_name = path.file_name().and_then(|name| name.to_str()).unwrap_or_default();
    file_name.starts_with("test")
        || file_name.ends_with("tests.rs")
        || path.components().any(|component| {
            let Some(name) = component.as_os_str().to_str() else { return false };
            name == "tests" || name.ends_with("_tests")
        })
}

pub(super) fn files_under(directory: &Path, extension: &str, found: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(directory) else { return };
    let mut entries: Vec<_> = entries.filter_map(Result::ok).map(|entry| entry.path()).collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            files_under(&path, extension, found);
        } else if path.extension().is_some_and(|value| value == extension) {
            found.push(path);
        }
    }
}

/// Chaînes littérales d'un fichier Rust, décodées, avec leur ligne de départ.
/// Commentaires et caractères sont sautés ; une continuation `\` en fin de ligne
/// est recollée comme le fait le compilateur.
pub(super) fn string_literals(source: &str) -> Vec<(usize, String)> {
    let bytes: Vec<char> = source.chars().collect();
    let mut literals = Vec::new();
    let mut index = 0;
    let mut line = 1;
    let advance = |index: &mut usize, line: &mut usize, count: usize, bytes: &[char]| {
        for offset in 0..count {
            if bytes.get(*index + offset) == Some(&'\n') {
                *line += 1;
            }
        }
        *index += count;
    };
    while index < bytes.len() {
        let current = bytes[index];
        let next = bytes.get(index + 1).copied();
        match current {
            '/' if next == Some('/') => {
                while index < bytes.len() && bytes[index] != '\n' {
                    index += 1;
                }
            }
            '/' if next == Some('*') => {
                let mut depth = 0;
                while index < bytes.len() {
                    if bytes[index] == '/' && bytes.get(index + 1) == Some(&'*') {
                        depth += 1;
                        advance(&mut index, &mut line, 2, &bytes);
                    } else if bytes[index] == '*' && bytes.get(index + 1) == Some(&'/') {
                        depth -= 1;
                        advance(&mut index, &mut line, 2, &bytes);
                        if depth == 0 {
                            break;
                        }
                    } else {
                        advance(&mut index, &mut line, 1, &bytes);
                    }
                }
            }
            '\'' => {
                // Caractère (`'x'`, `'\n'`, `'\''`) ou durée de vie (`'a`).
                if next == Some('\\') {
                    index += 2;
                    while index < bytes.len() && bytes[index] != '\'' {
                        index += 1;
                    }
                    index += 1;
                } else if bytes.get(index + 2) == Some(&'\'') {
                    index += 3;
                } else {
                    index += 1;
                }
            }
            'r' if (next == Some('"') || next == Some('#'))
                && !bytes
                    .get(index.wrapping_sub(1))
                    .is_some_and(|c| c.is_alphanumeric() || *c == '_') =>
            {
                let mut hashes = 0;
                let mut cursor = index + 1;
                while bytes.get(cursor) == Some(&'#') {
                    hashes += 1;
                    cursor += 1;
                }
                if bytes.get(cursor) != Some(&'"') {
                    index += 1;
                    continue;
                }
                let start_line = line;
                let skipped = cursor + 1 - index;
                advance(&mut index, &mut line, skipped, &bytes);
                let mut text = String::new();
                while let Some(&character) = bytes.get(index) {
                    if character == '"'
                        && (0..hashes).all(|offset| bytes.get(index + 1 + offset) == Some(&'#'))
                    {
                        advance(&mut index, &mut line, 1 + hashes, &bytes);
                        break;
                    }
                    text.push(character);
                    advance(&mut index, &mut line, 1, &bytes);
                }
                literals.push((start_line, text));
            }
            '"' => {
                let start_line = line;
                advance(&mut index, &mut line, 1, &bytes);
                let mut text = String::new();
                while let Some(&character) = bytes.get(index) {
                    match character {
                        '"' => {
                            index += 1;
                            break;
                        }
                        '\\' => {
                            let escaped = bytes.get(index + 1).copied();
                            match escaped {
                                Some('\n') => {
                                    // Continuation : saut de ligne et indentation retirés.
                                    advance(&mut index, &mut line, 2, &bytes);
                                    while bytes.get(index).is_some_and(|c| c.is_whitespace()) {
                                        advance(&mut index, &mut line, 1, &bytes);
                                    }
                                    continue;
                                }
                                Some('n') => text.push('\n'),
                                Some('t') => text.push('\t'),
                                Some('0') => text.push('\0'),
                                Some('u') => {
                                    // `\u{…}` : remplacé par un caractère neutre.
                                    let mut cursor = index + 2;
                                    while bytes.get(cursor).is_some_and(|c| *c != '}') {
                                        cursor += 1;
                                    }
                                    text.push('?');
                                    index = cursor + 1;
                                    continue;
                                }
                                Some(other) => text.push(other),
                                None => {}
                            }
                            index += 2;
                        }
                        _ => {
                            text.push(character);
                            advance(&mut index, &mut line, 1, &bytes);
                        }
                    }
                }
                literals.push((start_line, text));
            }
            _ => advance(&mut index, &mut line, 1, &bytes),
        }
    }
    literals
}

/// Code d'un fichier sans son module de tests final.
pub(super) fn without_test_module(source: &str) -> &str {
    let mut cut = source.len();
    for marker in ["#[cfg(test)]", "#[cfg(all(test, unix))]", "#[cfg(all(test, windows))]"] {
        let mut start = 0;
        while let Some(found) = source[start..].find(marker) {
            let position = start + found;
            if opens_inline_module(&source[position + marker.len()..]) {
                cut = cut.min(position);
            }
            start = position + marker.len();
        }
    }
    &source[..cut]
}

/// Le texte qui suit un attribut de test ouvre-t-il un module écrit en ligne
/// (`mod tests {`, `pub(crate) mod tests {`, éventuellement précédé d'autres attributs) ?
/// Une simple déclaration (`mod tests;`, `mod key_tests;`) renvoie à un autre fichier : elle
/// ne coupe rien, sinon tout le code de production qui la suit échapperait aux balayages.
pub(super) fn opens_inline_module(after_attribute: &str) -> bool {
    let mut rest = after_attribute.trim_start();
    while rest.starts_with("#[") {
        let Some(end) = rest.find(']') else {
            return false;
        };
        rest = rest[end + 1..].trim_start();
    }
    for visibility in ["pub(crate)", "pub(super)", "pub"] {
        if let Some(stripped) = rest.strip_prefix(visibility) {
            rest = stripped.trim_start();
            break;
        }
    }
    let Some(after_mod) = rest.strip_prefix("mod ") else {
        return false;
    };
    after_mod
        .trim_start()
        .trim_start_matches(|c: char| c.is_alphanumeric() || c == '_')
        .trim_start()
        .starts_with('{')
}

/// Extraits `nemo …` entre accents graves.
fn backticked_commands(text: &str) -> Vec<String> {
    let mut spans = Vec::new();
    let mut parts = text.split('`');
    // Les parties impaires sont entre accents graves.
    parts.next();
    while let Some(inside) = parts.next() {
        let normalized = inside.split_whitespace().collect::<Vec<_>>().join(" ");
        if normalized.starts_with("nemo ") {
            spans.push(normalized);
        }
        parts.next();
    }
    spans
}

fn rust_commands(root: &Path) -> Vec<Found> {
    let mut files = Vec::new();
    let mut crates: Vec<_> = std::fs::read_dir(root.join("crates"))
        .map(|entries| entries.filter_map(Result::ok).map(|entry| entry.path()).collect())
        .unwrap_or_default();
    crates.sort();
    for krate in crates {
        files_under(&krate.join("src"), "rs", &mut files);
    }
    let commands = top_level_commands();
    let mut found = Vec::new();
    for path in files {
        let relative = path.strip_prefix(root).unwrap_or(&path).display().to_string();
        if is_test_source_path(&path) {
            continue;
        }
        let Ok(source) = std::fs::read_to_string(&path) else { continue };
        for (line, text) in string_literals(without_test_module(&source)) {
            let origin = format!("{relative}:{line}");
            // Une ligne qui n'est qu'une commande (chaîne entière, exemple d'aide)
            // se lit jusqu'au bout ; ailleurs, la commande est entre accents graves.
            let mut rest = String::new();
            for text_line in text.lines() {
                let whole = text_line.trim();
                if whole.starts_with("nemo ")
                    && whole.chars().nth(5).is_some_and(|c| c.is_ascii_lowercase() || c == '-')
                    && !whole.contains('`')
                {
                    let span = whole.split_whitespace().collect::<Vec<_>>().join(" ");
                    found.push(Found { origin: origin.clone(), span, bare: false, former: false });
                } else {
                    rest.push_str(text_line);
                    rest.push('\n');
                }
            }
            for span in backticked_commands(&rest) {
                found.push(Found { origin: origin.clone(), span, bare: false, former: false });
            }
            for span in bare_mentions(&rest, &commands) {
                found.push(Found { origin: origin.clone(), span, bare: true, former: false });
            }
        }
    }
    found
}

fn doc_commands(root: &Path) -> Vec<Found> {
    let mut files = vec![root.join("README.md")];
    files_under(&root.join("docs"), "md", &mut files);
    let mut found = Vec::new();
    for path in files {
        let relative = path.strip_prefix(root).unwrap_or(&path).display().to_string();
        let path_from_root = path.strip_prefix(root).unwrap_or(&path);
        if path_from_root.starts_with(Path::new("docs/releases"))
            || path_from_root.starts_with(Path::new("docs/specification"))
        {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&path) else { continue };
        let mut in_fence = false;
        let mut paragraph: Vec<(usize, &str)> = Vec::new();
        let flush = |paragraph: &mut Vec<(usize, &str)>, found: &mut Vec<Found>| {
            if let Some((first, _)) = paragraph.first() {
                let joined = paragraph.iter().map(|(_, line)| *line).collect::<Vec<_>>().join(" ");
                let former = joined.to_lowercase().contains("ancien");
                for span in backticked_commands(&joined) {
                    found.push(Found {
                        origin: format!("{relative}:{first}"),
                        span,
                        bare: false,
                        former,
                    });
                }
            }
            paragraph.clear();
        };
        for (number, line) in text.lines().enumerate() {
            let number = number + 1;
            if line.trim_start().starts_with("```") {
                flush(&mut paragraph, &mut found);
                in_fence = !in_fence;
                continue;
            }
            if in_fence {
                continue;
            }
            if line.trim().is_empty() || line.starts_with('#') || line.starts_with('|') {
                flush(&mut paragraph, &mut found);
                if line.starts_with('#') || line.starts_with('|') {
                    paragraph.push((number, line));
                    flush(&mut paragraph, &mut found);
                }
                continue;
            }
            paragraph.push((number, line));
        }
        flush(&mut paragraph, &mut found);
    }
    found
}

/// Découpe façon shell POSIX : espaces, apostrophes et guillemets.
fn shell_words(text: &str) -> Result<Vec<String>, String> {
    let mut words = Vec::new();
    let mut current = String::new();
    let mut in_word = false;
    let mut characters = text.chars();
    while let Some(character) = characters.next() {
        match character {
            '\'' => {
                in_word = true;
                loop {
                    match characters.next() {
                        Some('\'') => break,
                        Some(other) => current.push(other),
                        None => return Err("apostrophe non fermée".to_owned()),
                    }
                }
            }
            '"' => {
                in_word = true;
                loop {
                    match characters.next() {
                        Some('"') => break,
                        Some('\\') => current.extend(characters.next()),
                        Some(other) => current.push(other),
                        None => return Err("guillemet non fermé".to_owned()),
                    }
                }
            }
            '\\' => {
                in_word = true;
                current.extend(characters.next());
            }
            character if character.is_whitespace() => {
                if in_word {
                    words.push(std::mem::take(&mut current));
                    in_word = false;
                }
            }
            other => {
                in_word = true;
                current.push(other);
            }
        }
    }
    if in_word {
        words.push(current);
    }
    Ok(words)
}

/// Remplace les emplacements ; refuse un `{…}` anonyme, inconnu ou collé à un mot.
fn substitute(span: &str, origin: &str) -> Result<String, String> {
    let portable_origin = origin.replace('\\', "/");
    let mut text = span.replace("{{", "\u{1}").replace("}}", "\u{2}");
    while let Some(start) = text.find('{') {
        let end = text[start..].find('}').map(|end| start + end).ok_or("accolade non fermée")?;
        let name = &text[start + 1..end];
        let before = text[..start].chars().next_back();
        let after = text[end + 1..].chars().next();
        let alone = before.is_none_or(|c| c.is_whitespace() || c == '=')
            && after.is_none_or(|c| c.is_whitespace() || c == '`' || c == '.' || c == ',');
        if !alone {
            return Err(format!(
                "emplacement `{{{name}}}` collé à un mot : construis cette commande avec le catalogue des aides (`cli/hints.rs`)"
            ));
        }
        let declared = PLACEHOLDERS.iter().any(|(file, declared)| {
            portable_origin.strip_prefix(file).is_some_and(|rest| rest.starts_with(':'))
                && *declared == name
        });
        if !declared {
            return Err(format!(
                "emplacement `{{{name}}}` : construis cette commande avec le catalogue des aides (`cli/hints.rs`)"
            ));
        }
        text.replace_range(start..=end, SAMPLE);
    }
    Ok(text.replace('\u{1}', "{").replace('\u{2}', "}"))
}

/// Retire les parties facultatives `[…]` et remplace les `<…>` par une valeur.
fn simplify_notation(text: &str) -> Result<String, String> {
    let mut simplified = String::new();
    let mut depth = 0usize;
    let mut characters = text.chars();
    while let Some(character) = characters.next() {
        match character {
            '[' => depth += 1,
            ']' => depth = depth.checked_sub(1).ok_or("crochet fermant sans ouvrant")?,
            '<' if depth == 0 => {
                for inner in characters.by_ref() {
                    if inner == '>' {
                        break;
                    }
                }
                simplified.push_str(SAMPLE);
            }
            _ if depth > 0 => {}
            other => simplified.push(other),
        }
    }
    if depth > 0 {
        return Err("crochet non fermé".to_owned());
    }
    Ok(simplified)
}

/// Toutes les commandes d'un extrait : variantes `a|b` développées.
fn expand(span: &str, origin: &str) -> Result<Vec<Vec<String>>, String> {
    let text = simplify_notation(&substitute(span, origin)?)?;
    let mut words = shell_words(&text)?;
    // `…` final : la suite de la commande est laissée au lecteur.
    while words.last().is_some_and(|word| word == "…" || word == "...") {
        words.pop();
    }
    let mut variants: Vec<Vec<String>> = vec![Vec::new()];
    for word in words {
        let word = if word == "…" || word == "..." || word == "N" {
            SAMPLE.to_owned()
        } else {
            // `<outil>…` : la répétition d'une valeur, vérifiée une fois.
            word.strip_suffix('…').or_else(|| word.strip_suffix("...")).unwrap_or(&word).to_owned()
        };
        let alternatives: Vec<String> = if word.contains('|') && !word.contains("://") {
            word.split('|').map(str::to_owned).collect()
        } else {
            vec![word]
        };
        variants = variants
            .into_iter()
            .flat_map(|prefix| {
                alternatives.iter().map(move |alternative| {
                    let mut next = prefix.clone();
                    next.push(alternative.clone());
                    next
                })
            })
            .collect();
        if variants.len() > 64 {
            return Err("trop de variantes".to_owned());
        }
    }
    Ok(variants)
}

/// La commande existe : le parseur l'accepte, ne refuse que l'exemple de valeur,
/// ou n'attend que la suite. Nommer une commande sans ses arguments, ou une
/// option sans sa valeur, est une façon d'en parler, pas une erreur.
fn check(arguments: &[String]) -> Result<(), String> {
    let Err(error) = Cli::try_parse_from(arguments) else { return Ok(()) };
    let value_of = |wanted: ContextKind| {
        error.context().find_map(|(kind, value)| match value {
            ContextValue::String(text) if kind == wanted => Some(text.clone()),
            _ => None,
        })
    };
    let refused =
        value_of(ContextKind::InvalidValue).or_else(|| value_of(ContextKind::InvalidSubcommand));
    let ends_with_option = arguments.last().is_some_and(|word| word.starts_with('-'));
    match error.kind() {
        ErrorKind::DisplayHelp
        | ErrorKind::DisplayVersion
        | ErrorKind::MissingSubcommand
        | ErrorKind::MissingRequiredArgument
        | ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand => Ok(()),
        ErrorKind::InvalidValue | ErrorKind::ValueValidation | ErrorKind::InvalidSubcommand
            if refused.as_deref() == Some(SAMPLE) =>
        {
            Ok(())
        }
        ErrorKind::InvalidValue if refused.as_deref() == Some("") && ends_with_option => Ok(()),
        _ => Err(error.render().to_string().lines().next().unwrap_or_default().to_owned()),
    }
}

/// Le déplacement dont la commande reprend l'ancienne forme.
fn moved_form(arguments: &[String]) -> Option<Moved> {
    let path = arguments.get(1..)?;
    Moved::ALL.into_iter().find(|moved| {
        path.len() >= moved.old_path().len()
            && moved.old_path().iter().zip(path).all(|(old, word)| old == word)
    })
}

fn verify(found: &[Found]) -> Vec<String> {
    let mut failures = Vec::new();
    for Found { origin, span, bare, former } in found {
        if *bare {
            failures.push(format!(
                "{origin} : `{span}` → commande hors accents graves : écris-la entre accents graves pour qu'elle soit vérifiée"
            ));
            continue;
        }
        let outcome = expand(span, origin).and_then(|variants| {
            variants.iter().try_for_each(|variant| {
                if variant.first().map(String::as_str) != Some("nemo") {
                    return Err("ne commence pas par nemo".to_owned());
                }
                check(variant).map_err(|error| format!("{} : {error}", variant.join(" ")))?;
                match moved_form(variant) {
                    Some(moved) if !former => {
                        Err(format!("forme déplacée : écris `nemo {}`", moved.new_path().join(" ")))
                    }
                    _ => Ok(()),
                }
            })
        });
        if let Err(error) = outcome {
            failures.push(format!("{origin} : `{span}` → {error}"));
        }
    }
    failures
}

#[test]
fn every_written_nemo_command_exists() {
    let root = workspace_root();
    let mut found = rust_commands(&root);
    let in_code = found.len();
    found.extend(doc_commands(&root));
    // Garde-fou : le test lit bien le code et la documentation.
    assert!(in_code > 200, "{in_code} commandes trouvées dans le code");
    assert!(
        found.len() - in_code > 600,
        "{} commandes dans la documentation",
        found.len() - in_code
    );
    let failures = verify(&found);
    assert!(
        failures.is_empty(),
        "{} commandes invalides :\n{}",
        failures.len(),
        failures.join("\n")
    );
}

#[test]
fn the_scan_rejects_planted_mistakes() {
    let planted = |span: &str| Found {
        origin: "exemple".to_owned(),
        span: span.to_owned(),
        bare: false,
        former: false,
    };
    for bad in [
        "nemo config providers models gemini-main",
        "nemo deps instal",
        "nemo config providers connections {}-credential google",
        "nemo config asr engine set {engine}",
        "nemo doctor --nope",
        "nemo config providers set-credential {}",
        "nemo deps tools install typstt",
        "nemo deps install typst",
        "nemo config asr local model download small",
    ] {
        assert_eq!(verify(&[planted(bad)]).len(), 1, "{bad} aurait dû être refusée");
    }
    for good in [
        "nemo doctor",
        "nemo config defaults list|reset",
        "nemo config providers models --profile <id>",
        "nemo guide [page]",
        "nemo config asr …",
        "nemo year new \"2026-2027\"",
        "nemo config providers set-runtime <profil> --rpm N",
        "nemo deps tools install <outil>…",
    ] {
        assert!(
            verify(&[planted(good)]).is_empty(),
            "{good} aurait dû passer : {:?}",
            verify(&[planted(good)])
        );
    }
    // Une ancienne forme présentée comme telle se cite.
    let former = Found { former: true, ..planted("nemo deps install|remove|upgrade") };
    assert!(verify(&[former]).is_empty());
}

#[test]
fn literals_are_read_like_the_compiler() {
    let source = r##"
        // "nemo commentaire"
        let a = 'x'; let b = '"'; fn f<'a>(x: &'a str) {}
        let c = "nemo doctor \
                 --full";
        let d = r#"voir `nemo guide`"#;
    "##;
    let literals: Vec<String> = string_literals(source).into_iter().map(|(_, text)| text).collect();
    assert_eq!(literals, ["nemo doctor --full", "voir `nemo guide`"]);
}

/// Les champs JSON ajoutés par les commandes de connexion sont décrits dans la
/// documentation des fournisseurs (un nom renommé dans le code sans la page, ou
/// l'inverse, se voit ici).
#[test]
fn the_connection_json_fields_are_documented() -> std::io::Result<()> {
    let page = std::fs::read_to_string(workspace_root().join("docs/llm-providers.md"))?;
    for field in [
        "dropped_transport",
        "target_changes",
        "retargeted_profiles",
        "credential_cleanup",
        "next_step_advice",
        "keyring_failure",
        "truncation",
        "skipped",
    ] {
        assert!(page.contains(&format!("`{field}`")), "`{field}` n'est pas documenté");
    }
    Ok(())
}
