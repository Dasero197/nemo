//! Garde d'accord : un chemin montré à l'utilisateur passe par `ReadablePath::readable`, jamais
//! par `Path::display`. Sous Windows, `canonicalize` (donc la racine du vault et tout chemin
//! qui en dérive) porte le préfixe `\\?\`, que `readable` retire à l'affichage ; `display`
//! le laisserait voir. Les crates qui affichent des chemins du vault sont balayées ; le
//! code de test et l'aide elle-même en sont exclus.

use std::path::Path;

use super::command_scan_tests::{files_under, workspace_root};
use super::debug_scan_tests::production_code;

/// Crates dont le code de production affiche des chemins dérivés du vault ou résolus par
/// `canonicalize`.
const SCANNED_CRATES: &[&str] = &[
    "nemo-ai",
    "nemo-app",
    "nemo-asr",
    "nemo-cli",
    "nemo-core",
    "nemo-deps",
    "nemo-docs",
    "nemo-fs",
    "nemo-media",
    "nemo-package",
    "nemo-store",
    "nemo-vault",
];

/// Lignes de `source` qui appellent `.display()` hors commentaire.
fn display_calls(source: &str) -> Vec<(usize, String)> {
    source
        .lines()
        .enumerate()
        .filter(|(_, line)| !line.trim_start().starts_with("//") && line.contains(".display()"))
        .map(|(index, line)| (index + 1, line.trim().to_owned()))
        .collect()
}

fn violations(root: &Path) -> Vec<String> {
    let mut problems = Vec::new();
    for name in SCANNED_CRATES {
        let mut files = Vec::new();
        files_under(&root.join("crates").join(name).join("src"), "rs", &mut files);
        for path in files {
            let relative = path.strip_prefix(root).unwrap_or(&path).display().to_string();
            let file = path.file_name().and_then(|name| name.to_str()).unwrap_or_default();
            if file.ends_with("tests.rs")
                || file.starts_with("test")
                || relative.contains("/tests/")
                || relative.contains("_tests/")
                || relative.ends_with("nemo-fs/src/verbatim.rs")
            {
                continue;
            }
            let Ok(source) = std::fs::read_to_string(&path) else { continue };
            for (line, text) in display_calls(production_code(&source)) {
                problems.push(format!("{relative}:{line} : {text}"));
            }
        }
    }
    problems
}

#[test]
fn production_code_shows_paths_through_readable() {
    let problems = violations(&workspace_root());
    assert!(
        problems.is_empty(),
        "`.display()` sur un chemin : utilise `nemo_fs::ReadablePath::readable`, qui retire le \
         préfixe `\\\\?\\` de Windows :\n{}",
        problems.join("\n")
    );
}

#[test]
fn the_scan_flags_display_and_skips_comments() {
    assert_eq!(display_calls("let a = p.display();\n// p.display()\n").len(), 1);
    assert!(display_calls("let a = p.readable();").is_empty());
}
