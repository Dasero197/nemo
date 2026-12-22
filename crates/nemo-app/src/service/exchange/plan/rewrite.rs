//! Réécriture des références (identifiants, chemins, empreintes) d'un package importé.

use super::*;

/// Taille maximale d'un fichier texte dont les références sont réécrites en mémoire.
pub(super) const MAX_REWRITE_BYTES: u64 = 32 << 20;

/// Remplacements simultanés, le plus long l'emportant (chemins avant identifiants). Une
/// correspondance identique est gardée : elle protège un emplacement d'une règle plus large.
pub(super) struct Rewriter {
    patterns: Vec<String>,
    replacements: Vec<String>,
    automaton: Option<AhoCorasick>,
}

impl Rewriter {
    pub(super) fn new(map: &BTreeMap<String, String>) -> Result<Self, AppError> {
        let (patterns, replacements): (Vec<_>, Vec<_>) = map
            .iter()
            .filter(|(from, _)| !from.is_empty())
            .map(|(from, to)| (from.clone(), to.clone()))
            .unzip();
        let automaton = if patterns.is_empty() {
            None
        } else {
            Some(
                AhoCorasick::builder()
                    .match_kind(MatchKind::LeftmostLongest)
                    .build(&patterns)
                    .map_err(|error| CoreError::Persistence(format!("réécriture : {error}")))?,
            )
        };
        Ok(Self { patterns, replacements, automaton })
    }

    fn is_empty(&self) -> bool {
        self.patterns.is_empty()
    }

    pub(super) fn text(&self, value: &str) -> String {
        match &self.automaton {
            Some(automaton) => automaton.replace_all(value, &self.replacements),
            None => value.to_owned(),
        }
    }

    pub(super) fn bytes(&self, value: &[u8]) -> Vec<u8> {
        match &self.automaton {
            Some(automaton) => automaton.replace_all_bytes(value, &self.replacements),
            None => value.to_vec(),
        }
    }

    pub(super) fn row(&self, row: &mut ExchangeRow) {
        if self.is_empty() {
            return;
        }
        for value in row.values_mut() {
            if let serde_json::Value::String(text) = value {
                *text = self.text(text);
            }
        }
    }
}

/// Réécrit les contenus textuels cités par `text_candidates` : calcule le point fixe des
/// empreintes (une révision cite l'empreinte de sa transcription, un digest celle de la
/// révision…) en complétant `map`, puis range les contenus réécrits dans `rewritten_dir`.
/// Renvoie, par empreinte d'origine, la nouvelle empreinte et la taille.
pub(super) fn rewrite_contents(
    package: &ExtractedPackage,
    text_candidates: &BTreeSet<String>,
    map: &mut BTreeMap<String, String>,
    rewritten_dir: &Path,
) -> Result<BTreeMap<String, (String, u64)>, AppError> {
    let read_blob = |sha: &str| -> Result<Vec<u8>, AppError> {
        let path = package.blob_path(sha).ok_or_else(|| refuse("contenu absent"))?;
        fs::read(&path).map_err(|error| {
            CoreError::Persistence(format!("contenu extrait illisible : {error}")).into()
        })
    };
    let mut rewritten: BTreeMap<String, (String, u64)> = BTreeMap::new();
    if !map.is_empty() {
        let mut stable = false;
        for _ in 0..16 {
            let rewriter = Rewriter::new(map)?;
            let mut added = false;
            for sha in text_candidates {
                let bytes = read_blob(sha)?;
                let output = rewriter.bytes(&bytes);
                if output != bytes {
                    let new_sha = hex::encode(sha2::Sha256::digest(&output));
                    if map.get(sha) != Some(&new_sha) {
                        map.insert(sha.clone(), new_sha);
                        added = true;
                    }
                }
            }
            if !added {
                stable = true;
                break;
            }
        }
        if !stable {
            return Err(refuse("références entre fichiers trop imbriquées pour être réécrites"));
        }
        let rewriter = Rewriter::new(map)?;
        for sha in text_candidates {
            let bytes = read_blob(sha)?;
            let output = rewriter.bytes(&bytes);
            if output != bytes {
                let new_sha = hex::encode(sha2::Sha256::digest(&output));
                let target = rewritten_dir.join(&new_sha);
                if !target.exists() {
                    nemo_fs::create_dir_all_private(rewritten_dir).map_err(|error| {
                        CoreError::Persistence(format!("répertoire de réécriture : {error}"))
                    })?;
                    // Écriture complète puis publication : un arrêt brutal ne laisse
                    // jamais un contenu tronqué sous l'empreinte attendue.
                    let persist_error = |error: std::io::Error| -> AppError {
                        CoreError::Persistence(format!("écriture d'un contenu réécrit : {error}"))
                            .into()
                    };
                    let staged =
                        rewritten_dir.join(format!(".{new_sha}.{}.partial", uuid::Uuid::now_v7()));
                    let staged_write = (|| {
                        let mut file = nemo_fs::private_create_new().open(&staged)?;
                        std::io::Write::write_all(&mut file, &output)?;
                        file.sync_all()
                    })();
                    let published = staged_write.and_then(|()| {
                        match nemo_core::publish_file_new(&staged, &target) {
                            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                                Ok(())
                            }
                            other => other,
                        }
                    });
                    // Sans effet si la publication a déjà déplacé le fichier.
                    let _ = fs::remove_file(&staged);
                    published.map_err(persist_error)?;
                }
                rewritten.insert(sha.clone(), (new_sha, output.len() as u64));
            }
        }
    }
    Ok(rewritten)
}
