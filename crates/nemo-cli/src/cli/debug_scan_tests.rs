//! Garde d'accord : un message destiné à l'utilisateur n'affiche jamais une valeur au format
//! Debug (`{x:?}`, `{:?}`, `{x:#?}`) : on y verrait un nom de variante Rust (`InProgress`)
//! ou une structure interne au lieu d'un libellé français. Ce balayage lit les chaînes de
//! tout le code de production du workspace ; les journaux techniques et les cas où le
//! Debug est voulu sont des exemptions justifiées.

use std::path::Path;

use super::command_scan_tests::{
    files_under, opens_inline_module, string_literals, without_test_module, workspace_root,
};

/// Chaînes où le format Debug est voulu : le premier champ est une partie du chemin du
/// fichier, le second un fragment de la chaîne, le troisième la raison.
const EXEMPTIONS: &[(&str, &str, &str)] = &[
    (
        "exchange/plan/validate.rs",
        "chemin de fichier non autorisé pour",
        "le chemin vient d'un paquet non fiable : le Debug échappe ses caractères de contrôle",
    ),
    (
        "nemo-deps/src/archive.rs",
        "chemin d'archive refusé",
        "le nom vient d'une archive non fiable : le Debug échappe ses caractères de contrôle",
    ),
    ("model_manifest.rs", "{:?}", "texte canonique dont dépend une empreinte, jamais affiché"),
];

/// Code de production d'un fichier : coupé avant son module de tests écrit en ligne, même
/// déclaré `pub(crate) mod tests {` ; une déclaration `mod tests;` ne coupe rien.
pub(super) fn production_code(source: &str) -> &str {
    without_test_module(source)
}

/// Marqueurs Debug (`:?`, `:#?`, `:>8?`, `:x?`...) dans les champs de `text`.
fn debug_placeholders(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut found = Vec::new();
    let mut index = 0;
    while index < chars.len() {
        if chars[index] != '{' {
            index += 1;
            continue;
        }
        // `{{` est une accolade littérale.
        if chars.get(index + 1) == Some(&'{') {
            index += 2;
            continue;
        }
        let Some(close) = chars[index..].iter().position(|c| *c == '}').map(|p| index + p) else {
            break;
        };
        let placeholder: String = chars[index + 1..close].iter().collect();
        // Le type de la spécification est son dernier caractère : `?`, `#?`, `x?`, `>8?`...
        if placeholder.rsplit_once(':').is_some_and(|(_, spec)| spec.ends_with('?')) {
            found.push(format!("{{{placeholder}}}"));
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
        if name.ends_with("tests.rs")
            || relative.contains("/tests/")
            || relative.contains("_tests/")
            || relative.contains("/tests.")
        {
            continue;
        }
        let Ok(source) = std::fs::read_to_string(&path) else { continue };
        for (line, text) in string_literals(production_code(&source)) {
            let exempted = EXEMPTIONS
                .iter()
                .any(|(file, fragment, _)| relative.ends_with(file) && text.contains(fragment));
            if exempted {
                continue;
            }
            for placeholder in debug_placeholders(&text) {
                problems.push(format!("{relative}:{line} : {placeholder} dans « {text} »"));
            }
        }
    }
    problems
}

#[test]
fn no_user_message_prints_a_debug_value() {
    let problems = violations(&workspace_root());
    assert!(
        problems.is_empty(),
        "valeur au format Debug dans une chaîne de production (écris un libellé, ou justifie une \
         exemption dans debug_scan_tests.rs) :\n{}",
        problems.join("\n")
    );
}

#[test]
fn the_scan_catches_debug_placeholders_and_accepts_the_rest() {
    assert_eq!(debug_placeholders("état {state:?}"), ["{state:?}"]);
    assert_eq!(debug_placeholders("{:?} et {x:#?}"), ["{:?}", "{x:#?}"]);
    assert!(debug_placeholders("{state} et {n:>4} et {{x:?}}").is_empty());
    assert!(debug_placeholders("{value:.2}").is_empty());
    assert_eq!(
        debug_placeholders("{x:>8?} {x:10?} {:02x?} {:#?}"),
        ["{x:>8?}", "{x:10?}", "{:02x?}", "{:#?}"]
    );
}

#[test]
fn a_test_module_declaration_does_not_hide_the_code_that_follows() {
    let declared = "mod a;\n#[cfg(test)]\nmod tests;\n\nfn production() { \"{x:?}\" }\n";
    assert_eq!(production_code(declared), declared);
    let named = "#[cfg(test)]\npub(crate) mod key_tests;\nfn production() {}\n";
    assert_eq!(production_code(named), named);

    let inline = "fn production() {}\n#[cfg(test)]\nmod tests {\n    fn t() {}\n}\n";
    assert_eq!(production_code(inline), "fn production() {}\n");
    let visible =
        "fn production() {}\n#[cfg(test)]\n#[allow(clippy::panic)]\npub(crate) mod tests {}\n";
    assert_eq!(production_code(visible), "fn production() {}\n");

    assert!(!opens_inline_module(" fn helper() {}"));
    assert!(!opens_inline_module("\nmod tests;\nfn later() {}"));
    assert!(opens_inline_module("\npub(super) mod scan {"));
}
