//! Aucune phrase du code ni de la documentation ne promet que « tout reste »
//! sur l'ordinateur sans dire à quelles conditions.
//!
//! Plusieurs fonctions envoient des données : l'IA envoie du texte au
//! fournisseur choisi, la transcription à distance lui envoie l'audio, l'import
//! par tunnel passe par Cloudflare, et la vérification de version contacte
//! GitHub. Une promesse absolue serait fausse. Le test lit le texte de
//! `crates/*/src` (hors fichiers de tests), de `README.md` et de `docs/` (hors
//! `docs/releases/`, `docs/specification/` et le journal des versions). Une
//! formule absolue passe seulement si la même phrase la restreint : un mot de
//! [`QUALIFIERS`] entre le point ou le point-virgule qui la précède et celui
//! qui la suit.

use std::path::{Path, PathBuf};

/// Formules d'une promesse absolue, en minuscules.
const ABSOLUTE_CLAIMS: &[&str] = &[
    "rien ne quitte",
    "rien ne sort",
    "aucune donnée ne quitte",
    "ne quitte jamais",
    "ne sort jamais",
    "tout reste",
    "tout demeure",
    "seules les fonctions",
    "reste entièrement",
    "restent entièrement",
    "reste uniquement",
    "restent uniquement",
    "reste sur ton ordinateur",
    "reste sur ta machine",
    "restent sur ton ordinateur",
    "restent sur ta machine",
    "tout le reste fonctionne sans",
    "le reste fonctionne sans",
];

/// Mots qui bornent la promesse à un cas précis, en minuscules.
const QUALIFIERS: &[&str] = &[
    "tant que",
    "en local",
    "elle-même",
    "même machine",
    "même ordinateur",
    "sauf",
    "que quand",
    "n'en sortent",
    "hors la transcription",
    "ne quitte pas l'ordinateur sans",
    // Jeux de données de test et commentaires qui citent la formule pour la refuser.
    "formule absolue",
];

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn files_under(directory: &Path, extension: &str, found: &mut Vec<PathBuf>) {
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

fn scanned_files(root: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut crates: Vec<_> = std::fs::read_dir(root.join("crates"))
        .map(|entries| entries.filter_map(Result::ok).map(|entry| entry.path()).collect())
        .unwrap_or_default();
    crates.sort();
    for krate in crates {
        files_under(&krate.join("src"), "rs", &mut files);
    }
    files.retain(|path| {
        let name = path.file_name().and_then(|name| name.to_str()).unwrap_or_default();
        !name.ends_with("tests.rs") && !path.components().any(|part| part.as_os_str() == "tests")
    });
    files.push(root.join("README.md"));
    let mut docs = Vec::new();
    files_under(&root.join("docs"), "md", &mut docs);
    files.extend(docs.into_iter().filter(|path| {
        let relative = path.strip_prefix(root).unwrap_or(path);
        !relative.starts_with("docs/releases") && !relative.starts_with("docs/specification")
    }));
    files
}

/// Texte d'un fichier sur une ligne : marqueurs de commentaire, de citation et
/// de continuation retirés, espaces fusionnés, minuscules.
fn flattened(source: &str) -> String {
    let lines: Vec<String> = source
        .lines()
        .map(|line| {
            let line = line.trim_start();
            let line = line
                .trim_start_matches("//!")
                .trim_start_matches("///")
                .trim_start_matches("//")
                .trim_start_matches('>');
            line.trim_end_matches('\\').to_owned()
        })
        .collect();
    lines.join(" ").split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

/// Promesses absolues non restreintes d'un texte aplati.
fn unqualified_claims(text: &str) -> Vec<String> {
    let mut found = Vec::new();
    for claim in ABSOLUTE_CLAIMS {
        for (position, _) in text.match_indices(claim) {
            let start = text[..position].rfind(['.', ';']).map_or(0, |index| index + 1);
            let after = position + claim.len();
            let end = text[after..].find(['.', ';']).map_or(text.len(), |index| after + index);
            let window = &text[start..end];
            if !QUALIFIERS.iter().any(|qualifier| window.contains(qualifier)) {
                found.push(window.to_owned());
            }
        }
    }
    found.sort();
    found.dedup();
    found
}

#[test]
fn the_scan_refuses_an_absolute_claim_and_accepts_a_qualified_one() {
    assert_eq!(unqualified_claims("tout reste sur ton ordinateur.").len(), 1);
    assert_eq!(unqualified_claims("rien ne quitte ta machine.").len(), 1);
    assert_eq!(
        unqualified_claims(&flattened("/// Seules les fonctions\n/// d'IA envoient du texte."))
            .len(),
        1
    );
    assert!(
        unqualified_claims("rien ne quitte ta machine tant que le serveur tourne dessus.")
            .is_empty()
    );
    assert!(unqualified_claims("en local, tout reste sur ton ordinateur.").is_empty());
    // Un qualificatif d'une phrase voisine n'excuse pas la promesse.
    assert_eq!(unqualified_claims("tout reste sur ton ordinateur. en local, c'est vrai.").len(), 1);
    assert_eq!(unqualified_claims("tout le reste fonctionne sans ia.").len(), 1);
}

#[test]
fn no_source_or_document_makes_an_absolute_privacy_claim() {
    let root = workspace_root();
    let mut offenders = Vec::new();
    for path in scanned_files(&root) {
        let Ok(source) = std::fs::read_to_string(&path) else { continue };
        for window in unqualified_claims(&flattened(&source)) {
            let relative = path.strip_prefix(&root).unwrap_or(&path).display().to_string();
            offenders.push(format!("{relative} : « {window} »"));
        }
    }
    assert!(
        offenders.is_empty(),
        "promesse absolue sur ce qui quitte la machine ; dis ce qui part (texte, audio, fichier, version) et à qui :\n{}",
        offenders.join("\n")
    );
}
