//! Garde d'accord : un message qui place un nombre interpolé devant un nom au pluriel
//! figé écrit « 1 questions ». Le nombre doit passer par `nemo_core::count_noun` (ou choisir
//! le singulier). Ce balayage lit les chaînes de tout le code de production du workspace.

use std::path::Path;

use super::command_scan_tests::{
    files_under, string_literals, without_test_module, workspace_root,
};

/// Noms comptés dont la quantité peut valoir 0 ou 1 dans un message. Les unités de
/// grandeur (octets, jetons, tokens, ms) ne sont pas listées : elles servent à des tailles
/// ou des fenêtres, jamais à un compte d'objets de l'utilisateur.
const COUNTED_NOUNS: &[&str] = &[
    "questions",
    "segments",
    "ressources",
    "fichiers",
    "termes",
    "entrées",
    "éléments",
    "unités",
    "secondes",
    "minutes",
    "dossiers",
    "sources",
    "preuves",
    "mots",
    "frames",
    "autres",
    "valeurs",
    "thèmes",
    "suggestions",
    "révisions",
    "répétitions",
    "occurrences",
    "lettres",
    "jours",
    "enregistrements",
    "commits",
    "captures",
    "réponses",
    "caractères",
    "plages",
    "regroupements",
    "premiers",
];

/// Cas où le nombre est certainement au moins 2, avec la raison. Le premier champ est une
/// partie du chemin du fichier, le second un fragment de la chaîne.
const EXEMPTIONS: &[(&str, &str, &str)] = &[
    (
        "export.rs",
        "{handled}/{total_records} enregistrements",
        "affiché tous les 25 enregistrements : le total vaut au moins 25",
    ),
    (
        "diagnostics.rs",
        "seuls les {} premiers éléments",
        "la vérification n'est partielle qu'au-delà d'une borne de plusieurs éléments",
    ),
    (
        "topic_suggestions.rs",
        "le modèle propose {} suggestions",
        "message émis seulement quand le nombre dépasse la limite",
    ),
    ("probable.rs", "{echoed} mots sur {}", "écho retenu à partir d'un seuil de plusieurs mots"),
    (
        "probable.rs",
        "{foreign} lettres sur {}",
        "script étranger retenu à partir d'un seuil de plusieurs lettres",
    ),
    (
        "certain.rs",
        "({} occurrences consécutives)",
        "une boucle de décodage compte au moins trois occurrences",
    ),
    (
        "faster_whisper.rs",
        "dépassé le délai de {} secondes",
        "délai décimal écrit à la virgule (`1,5 secondes`) : le pluriel est le bon accord",
    ),
    (
        "whisper_json.rs",
        "limite de sécurité de {} segments",
        "limite de plusieurs milliers de segments",
    ),
    ("digest_enrichment.rs", "sa limite de {} éléments", "limite de plusieurs éléments"),
    ("audio.rs", "{} premiers segments", "construit seulement quand il y en a au moins deux"),
    (
        "digest_fragment.rs",
        "{quote_chars} caractères (maximum",
        "message émis seulement quand l'extrait dépasse la limite",
    ),
    (
        "questions.rs",
        "seules {compared} questions",
        "branche choisie après le test du singulier juste au-dessus",
    ),
    (
        "transcription_revision.rs",
        "plus de {} révisions",
        "limite de plusieurs centaines de révisions",
    ),
    ("archive.rs", "plus de {} entrées dans l'archive", "limite de plusieurs milliers d'entrées"),
    ("secret_store.rs", "{} entrées", "ambiguïté : au moins deux entrées par définition"),
];

/// Un nombre interpolé suivi d'un nom compté au pluriel dans `text`, hors constantes de
/// limite (`{MAX_X}`, `{maximum}`) qui valent plusieurs unités.
fn frozen_plurals(text: &str) -> Vec<String> {
    let mut found = Vec::new();
    let chars: Vec<char> = text.chars().collect();
    let mut index = 0;
    while index < chars.len() {
        if chars[index] != '{' {
            index += 1;
            continue;
        }
        let Some(close) = chars[index..].iter().position(|c| *c == '}').map(|p| index + p) else {
            break;
        };
        let placeholder: String = chars[index + 1..close].iter().collect();
        let mut cursor = close + 1;
        while chars.get(cursor).is_some_and(|c| *c == ' ' || *c == '\u{a0}') {
            cursor += 1;
        }
        let word: String =
            chars[cursor..].iter().take_while(|c| c.is_alphabetic() || **c == '-').collect();
        let lowered = placeholder.to_lowercase();
        let is_limit = lowered.contains("max")
            || lowered.contains("limit")
            || placeholder.chars().any(|c| c == '_') && placeholder == placeholder.to_uppercase();
        let spaced = cursor > close + 1;
        if spaced && !is_limit && COUNTED_NOUNS.contains(&word.as_str()) {
            let start = index.saturating_sub(20);
            let end = (cursor + word.chars().count() + 12).min(chars.len());
            found.push(chars[start..end].iter().collect::<String>());
        }
        index = close + 1;
    }
    found
}

fn violations(root: &Path) -> Vec<String> {
    let mut files = Vec::new();
    let mut crates: Vec<_> = std::fs::read_dir(root.join("crates"))
        .map(|entries| entries.filter_map(Result::ok).map(|entry| entry.path()).collect())
        .unwrap_or_default();
    crates.sort();
    for krate in crates {
        files_under(&krate.join("src"), "rs", &mut files);
    }
    let mut problems = Vec::new();
    for path in files {
        let relative = path.strip_prefix(root).unwrap_or(&path).display().to_string();
        let name = path.file_name().and_then(|name| name.to_str()).unwrap_or_default();
        if name.ends_with("tests.rs") || relative.contains("/tests/") {
            continue;
        }
        let Ok(source) = std::fs::read_to_string(&path) else { continue };
        for (line, text) in string_literals(without_test_module(&source)) {
            let exempted = EXEMPTIONS
                .iter()
                .any(|(file, fragment, _)| relative.ends_with(file) && text.contains(fragment));
            if exempted {
                continue;
            }
            for excerpt in frozen_plurals(&text) {
                problems.push(format!("{relative}:{line} : « …{excerpt}… »"));
            }
        }
    }
    problems
}

#[test]
fn no_message_puts_a_number_before_a_frozen_plural() {
    let problems = violations(&workspace_root());
    assert!(
        problems.is_empty(),
        "nombre interpolé devant un nom au pluriel figé (utilise nemo_core::count_noun) :\n{}",
        problems.join("\n")
    );
}

#[test]
fn the_scan_catches_a_frozen_plural_and_accepts_limits() {
    assert_eq!(frozen_plurals("Quiz : {} questions").len(), 1);
    assert_eq!(frozen_plurals("{count} sources citées").len(), 1);
    assert!(frozen_plurals("au plus {MAX_ITEMS} questions").is_empty());
    assert!(frozen_plurals("entre 1 et {maximum} caractères").is_empty());
    assert!(frozen_plurals("{} question").is_empty());
    assert!(frozen_plurals("Reste {} {}").is_empty());
}
