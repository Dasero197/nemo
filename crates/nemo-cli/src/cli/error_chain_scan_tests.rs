//! Garde de lisibilité : une erreur ne s'écrit jamais avec `{:#}` dans le code de
//! production. Ce format recopie chaque cause, et beaucoup d'erreurs répètent déjà leur
//! cause dans leur propre texte (« file is not a database: file is not a database »). Le
//! texte passe par `error_text` ou `typed_error_text`, qui n'écrivent chaque cause qu'une fois.

use std::path::Path;

use super::command_scan_tests::{files_under, without_test_module, workspace_root};

#[test]
fn production_code_never_formats_an_error_chain_with_the_alternate_flag() {
    let mut files = Vec::new();
    files_under(&workspace_root().join("crates/nemo-cli/src"), "rs", &mut files);
    let mut offenders = Vec::new();
    for path in files {
        let Ok(source) = std::fs::read_to_string(&path) else { continue };
        if is_test_file(&path) {
            continue;
        }
        let production = without_test_module(&source);
        for (number, line) in production.lines().enumerate() {
            if line.contains(":#}") {
                offenders.push(format!("{}:{}", path.display(), number + 1));
            }
        }
    }
    assert!(
        offenders.is_empty(),
        "`{{:#}}` répète les causes ; utilise `error_text` ou `typed_error_text` : {offenders:?}"
    );
}

fn is_test_file(path: &Path) -> bool {
    path.file_name().and_then(|name| name.to_str()).is_some_and(|name| {
        name.ends_with("_tests.rs") || name == "tests.rs" || name.starts_with("test_")
    })
}
