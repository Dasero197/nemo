//! Règles communes à l'import et à l'export : chemins portables, extensions refusées,
//! programmes exécutables et collisions de chemins.

use super::super::resource_helpers::{is_windows_reserved, unreserved_segment};
use super::plan::refuse;
use super::*;

/// Extensions des fichiers textuels susceptibles de contenir des références.
pub(super) const TEXT_EXTENSIONS: &[&str] =
    &["json", "jsonl", "md", "txt", "csv", "toml", "yaml", "yml", "srt", "vtt"];
/// Extensions refusées : programmes et lanceurs qu'un double-clic exécuterait.
/// Les sources (`.py`, `.js`, `.sh`…) restent admises : ce sont des supports
/// de cours, écrits sans droit d'exécution.
const EXECUTABLE_EXTENSIONS: &[&str] = &[
    "exe", "dll", "scr", "msi", "msix", "com", "bat", "cmd", "ps1", "psm1", "vbs", "vbe", "wsf",
    "lnk", "cpl", "sys", "jar", "apk", "appimage", "deb", "rpm", "dmg", "pkg", "so", "dylib",
    "command", "desktop", "hta", "jse", "pif", "reg", "scf", "url", "msc", "run",
];

/// Chemin du package pour un chemin du vault : le dossier d'année d'un vault
/// créé avant que Nemo écarte les noms réservés par Windows (`academic-years/aux/…`)
/// est exporté sous son nom portable, l'import range de toute façon le contenu
/// sous le dossier du cours final.
pub(super) fn portable_vault_path(relative: &str) -> String {
    let mut segments: Vec<String> = relative.split('/').map(str::to_owned).collect();
    if segments.len() > 2 && segments[0] == "academic-years" {
        segments[1] = unreserved_segment(&segments[1]);
    }
    segments.join("/")
}

pub(super) fn parent_directory(path: &str) -> String {
    path.rsplit_once('/').map(|(directory, _)| directory.to_owned()).unwrap_or_default()
}

pub(super) fn extension_of(path: &str) -> String {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.rsplit_once('.').map(|(_, extension)| extension.to_ascii_lowercase()).unwrap_or_default()
}

/// Chemin relatif bien formé, portable et sans élément dangereux.
pub(super) fn well_formed(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 1024
        && !path.starts_with('/')
        && path.split('/').all(|segment| {
            !segment.is_empty()
                && segment != "."
                && segment != ".."
                && !segment.ends_with('.')
                && !segment.ends_with(' ')
                && !segment.chars().any(|character| {
                    character.is_control()
                        || nemo_search::is_invisible_format(character)
                        || matches!(character, '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
                })
                && !is_windows_reserved(segment)
        })
}

/// Nom d'un programme ou d'un script qu'un double-clic exécuterait.
pub(super) fn is_executable_name(path: &str) -> bool {
    EXECUTABLE_EXTENSIONS.contains(&extension_of(path).as_str())
}

/// Clé de comparaison de deux noms de fichier : insensible à la casse et à la forme de
/// normalisation Unicode, comme APFS, HFS+ et NTFS. `é` composé (NFC) et `e` suivi de
/// l'accent combinant (NFD) désignent le même fichier sur macOS.
pub(super) fn collision_key(name: &str) -> String {
    use unicode_normalization::UnicodeNormalization as _;
    name.nfc().collect::<String>().to_lowercase().nfc().collect()
}

/// Chemin qu'un système de fichiers insensible à la casse confondrait avec un
/// autre, ou fichier dont le chemin est aussi le dossier d'un autre fichier :
/// l'import échouerait au milieu de l'application, il est refusé au plan.
pub(super) fn refuse_path_collisions<'a>(
    paths: impl Iterator<Item = &'a str>,
) -> Result<(), AppError> {
    let mut folded: BTreeMap<String, &str> = BTreeMap::new();
    for path in paths {
        if let Some(other) = folded.insert(collision_key(path), path)
            && other != path
        {
            return Err(refuse(format!(
                "deux fichiers ne diffèrent que par la casse ou la forme des accents : {other} et {path}"
            )));
        }
    }
    for (key, path) in &folded {
        let directory = format!("{key}/");
        let nested = folded
            .range(directory.clone()..)
            .next()
            .filter(|(nested_key, _)| nested_key.starts_with(&directory));
        if let Some((_, nested)) = nested {
            return Err(refuse(format!(
                "{path} est à la fois un fichier et le dossier de {nested}"
            )));
        }
    }
    Ok(())
}

/// Programme natif reconnu à sa signature (ELF, PE, Mach-O, classe Java).
pub(super) fn is_native_executable(path: &Path) -> Result<bool, AppError> {
    use std::io::Read as _;
    let mut head = [0_u8; 512];
    let mut file = fs::File::open(path)
        .map_err(|error| CoreError::Persistence(format!("contenu extrait illisible : {error}")))?;
    let mut read = 0;
    while read < head.len() {
        match file.read(&mut head[read..]) {
            Ok(0) => break,
            Ok(count) => read = read.saturating_add(count),
            Err(error) => {
                return Err(
                    CoreError::Persistence(format!("contenu extrait illisible : {error}")).into()
                );
            }
        }
    }
    let head = &head[..read];
    let magic = |bytes: &[u8]| head.starts_with(bytes);
    if magic(b"\x7fELF")
        || magic(&[0xfe, 0xed, 0xfa, 0xce])
        || magic(&[0xfe, 0xed, 0xfa, 0xcf])
        || magic(&[0xce, 0xfa, 0xed, 0xfe])
        || magic(&[0xcf, 0xfa, 0xed, 0xfe])
        || magic(&[0xca, 0xfe, 0xba, 0xbe])
    {
        return Ok(true);
    }
    // PE : en-tête MZ puis signature PE à l'offset indiqué en 0x3c.
    if magic(b"MZ") && head.len() >= 0x40 {
        let offset = u32::from_le_bytes([head[0x3c], head[0x3d], head[0x3e], head[0x3f]]);
        let offset = usize::try_from(offset).unwrap_or(usize::MAX);
        if offset.checked_add(4).is_some_and(|end| end <= head.len())
            && head.get(offset..offset.saturating_add(4)) == Some(b"PE\0\0".as_slice())
        {
            return Ok(true);
        }
    }
    Ok(false)
}

#[cfg(test)]
mod invisible_tests {
    use super::well_formed;

    #[test]
    fn a_path_with_an_invisible_character_is_not_well_formed() {
        assert!(well_formed("notes/cours.pdf"));
        for character in [
            '\u{00ad}',
            '\u{034f}',
            '\u{115f}',
            '\u{17b4}',
            '\u{180e}',
            '\u{206a}',
            '\u{2800}',
            '\u{3164}',
            '\u{ffa0}',
            '\u{fff9}',
            '\u{e0041}',
            '\u{200e}',
            '\u{202e}',
        ] {
            assert!(
                !well_formed(&format!("notes/cours{character}.pdf")),
                "U+{:04X}",
                u32::from(character)
            );
        }
    }
}
