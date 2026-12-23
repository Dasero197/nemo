use super::*;
use nemo_fs::ReadablePath;

const MAX_LEXICON_FILE_BYTES: u64 = 16 * 1024;
const MAX_LEXICON_TERMS: usize = 32;
use nemo_domain::MAX_LEXICON_TERM_CHARS;

/// Charge un lexique UTF-8 sans suivre les liens symboliques et avec des bornes strictes.
pub(crate) fn read_lexicon_file(path: &Path) -> Result<Vec<String>> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => bail!(
            "le fichier de lexique `{}` n'existe pas ; --lexicon attend un fichier texte, un terme par ligne",
            path.readable()
        ),
        Err(error) => {
            return Err(error).with_context(|| {
                format!("lecture des métadonnées du lexique {}", path.readable())
            });
        }
    };
    if metadata.file_type().is_symlink() {
        bail!("le lexique ne peut pas être un lien symbolique : {}", path.readable());
    }
    if !metadata.is_file() {
        bail!(
            "`{}` n'est pas un fichier ; --lexicon attend un fichier texte, un terme par ligne",
            path.readable()
        );
    }
    if metadata.len() > MAX_LEXICON_FILE_BYTES {
        bail!("le lexique dépasse la limite de {MAX_LEXICON_FILE_BYTES} octets");
    }
    let content = fs::read_to_string(path)
        .with_context(|| format!("lecture UTF-8 du lexique {}", path.readable()))?;
    parse_lexicon_contents(&content)
        .with_context(|| format!("validation du lexique {}", path.readable()))
}

pub(crate) fn parse_lexicon_contents(content: &str) -> Result<Vec<String>> {
    if content.len() as u64 > MAX_LEXICON_FILE_BYTES {
        bail!("le lexique dépasse la limite de {MAX_LEXICON_FILE_BYTES} octets");
    }
    let mut terms = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for (index, line) in content.lines().enumerate() {
        // Un éditeur peut ajouter une marque d'ordre des octets ou des caractères
        // invisibles : ils fausseraient le terme envoyé à la transcription et sa
        // comparaison avec les autres termes.
        let term = nemo_domain::clean_lexicon_term(line);
        if !nemo_domain::is_usable_lexicon_term(&term) {
            if term.chars().any(char::is_control) {
                bail!("caractère de contrôle interdit à la ligne {}", index + 1);
            }
            continue;
        }
        if term.chars().any(char::is_control) {
            bail!("caractère de contrôle interdit à la ligne {}", index + 1);
        }
        if term.chars().count() > MAX_LEXICON_TERM_CHARS {
            bail!("le terme à la ligne {} dépasse {MAX_LEXICON_TERM_CHARS} caractères", index + 1);
        }
        if !seen.insert(nemo_domain::lexicon_key(&term)) {
            continue;
        }
        if terms.len() >= MAX_LEXICON_TERMS {
            bail!("le lexique dépasse {MAX_LEXICON_TERMS} termes distincts");
        }
        terms.push(term);
    }
    if terms.is_empty() {
        bail!("le lexique ne contient aucun terme");
    }
    Ok(terms)
}

#[cfg(test)]
mod tests {
    use super::read_lexicon_file;

    #[test]
    fn a_directory_is_not_called_a_symbolic_link() -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let error = read_lexicon_file(directory.path()).err().ok_or("refus attendu")?.to_string();
        assert!(error.contains("n'est pas un fichier") && !error.contains("lien"), "{error}");
        Ok(())
    }
}
