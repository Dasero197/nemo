//! Lecture et persistance des instantanés de revue d'un run Digest.

use super::*;
use nemo_fs::ReadablePath;

impl NemoApp {
    pub(super) fn load_latest_digest_review_snapshot(
        &self,
        run_directory: &Path,
        run_id: &str,
        digest_sha256: &str,
        digest: &nemo_domain::digest::DigestDraft,
    ) -> Result<Option<LoadedDigestReviewSnapshot>, AppError> {
        let review_relative = run_directory.join("reviews");
        let review_absolute = self.vault.resolve_relative(&review_relative)?;
        let metadata = match fs::symlink_metadata(&review_absolute) {
            Ok(value) => value,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => {
                return Err(CoreError::Persistence(format!(
                    "inspection des révisions de revue : {error}"
                ))
                .into());
            }
        };
        if metadata.file_type().is_symlink() || !metadata.is_dir() {
            return Err(CoreError::Conflict(
                "le dossier des révisions de revue doit être un répertoire réel".to_owned(),
            )
            .into());
        }
        let mut entries = Vec::new();
        for entry in fs::read_dir(&review_absolute).map_err(|error| {
            CoreError::Persistence(format!("lecture des révisions de revue : {error}"))
        })? {
            let entry = entry.map_err(|error| {
                CoreError::Persistence(format!("lecture d'une révision de revue : {error}"))
            })?;
            let file_type = entry.file_type().map_err(|error| {
                CoreError::Persistence(format!("inspection d'une révision de revue : {error}"))
            })?;
            if file_type.is_symlink() {
                return Err(CoreError::Conflict(
                    "un lien symbolique est interdit dans les révisions de revue".to_owned(),
                )
                .into());
            }
            if !file_type.is_file() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            let Some(number) =
                name.strip_prefix("revision-").and_then(|value| value.strip_suffix(".json"))
            else {
                continue;
            };
            let revision = number.parse::<u64>().map_err(|_| {
                CoreError::Conflict(format!("nom de révision de revue invalide : {name}"))
            })?;
            if revision == 0 {
                return Err(CoreError::Conflict(format!(
                    "numéro de révision de revue invalide : {name}"
                ))
                .into());
            }
            entries.push((revision, entry.path()));
        }
        entries.sort_by_key(|(revision, _)| *revision);
        if entries.is_empty() {
            return Ok(None);
        }
        for (index, (revision, _)) in entries.iter().enumerate() {
            let expected_revision = u64::try_from(index.saturating_add(1)).unwrap_or(u64::MAX);
            if *revision != expected_revision {
                return Err(CoreError::Conflict(
                    "l'historique de revue contient un trou ou un doublon de révision".to_owned(),
                )
                .into());
            }
        }

        // On remonte depuis la dernière révision jusqu'au dernier instantané complet : la
        // lecture coûte au plus une cinquantaine de petits fichiers, quelle que soit la
        // taille de l'historique. Les instantanés écrits avant les deltas sont tous complets.
        let mut records = Vec::new();
        let mut index = entries.len();
        let base_index = loop {
            index -= 1;
            let (revision, absolute) = &entries[index];
            let record = self.read_review_record(absolute, *revision)?;
            let is_full = matches!(record.body, ReviewRecordBody::Full(_));
            records.push(record);
            if is_full {
                break index;
            }
            if index == 0 {
                return Err(CoreError::Conflict(
                    "l'historique de revue ne commence pas par un instantané complet".to_owned(),
                )
                .into());
            }
        };
        records.reverse();

        let mut expected_previous = if base_index == 0 {
            None
        } else {
            Some(Vault::fingerprint_file(&entries[base_index - 1].1)?.sha256)
        };
        let mut items: Vec<StoredDigestReviewItem> = Vec::new();
        let mut latest = None;
        for record in records {
            let header = record.header();
            if header.schema_version != 1
                || header.run_id != *run_id
                || header.digest_sha256 != *digest_sha256
                || header.previous_sha256 != expected_previous
                || DateTime::parse_from_rfc3339(&header.created_at).is_err()
            {
                return Err(CoreError::Conflict(
                    "chaîne de révisions de revue incohérente avec le digest source".to_owned(),
                )
                .into());
            }
            match record.body {
                ReviewRecordBody::Full(snapshot) => items = snapshot.items,
                ReviewRecordBody::Delta(delta) => {
                    validate_stored_review_items(&delta.changes)?;
                    for change in delta.changes {
                        match items.iter_mut().find(|item| item.item_id == change.item_id) {
                            Some(slot) => *slot = change,
                            None => items.push(change),
                        }
                    }
                    items.sort_by(|left, right| left.item_id.cmp(&right.item_id));
                }
            }
            validate_stored_review_items(&items)?;
            validate_review_item_ids(&items, digest)?;
            expected_previous = Some(record.sha256.clone());
            let relative = record.path.strip_prefix(self.vault.root()).map_err(|_| {
                CoreError::Conflict("une révision de revue est hors du vault".to_owned())
            })?;
            latest = Some(LoadedDigestReviewSnapshot {
                snapshot: StoredDigestReviewSnapshot {
                    schema_version: 1,
                    artifact_kind: "digest_review_snapshot".to_owned(),
                    run_id: run_id.to_owned(),
                    digest_sha256: digest_sha256.to_owned(),
                    revision: record.revision,
                    previous_sha256: header.previous_sha256.clone(),
                    created_at: header.created_at.clone(),
                    items: items.clone(),
                },
                relative_path: relative.to_string_lossy().replace('\\', "/"),
                sha256: record.sha256,
            });
        }
        Ok(latest)
    }

    /// Lit une révision (instantané complet ou delta) en vérifiant qu'elle ne change pas
    /// pendant la lecture.
    fn read_review_record(&self, absolute: &Path, revision: u64) -> Result<ReviewRecord, AppError> {
        let fingerprint_before = Vault::fingerprint_file(absolute)?;
        let bytes = read_regular_file_limited(absolute, MAX_DIGEST_REVIEW_ARTIFACT_BYTES)?;
        let fingerprint_after = Vault::fingerprint_file(absolute)?;
        if fingerprint_before.sha256 != fingerprint_after.sha256
            || fingerprint_before.size_bytes != fingerprint_after.size_bytes
        {
            return Err(CoreError::Conflict(
                "une révision de revue a changé pendant sa lecture".to_owned(),
            )
            .into());
        }
        let invalid = |error: serde_json::Error| {
            CoreError::Persistence(format!("révision de revue JSON invalide : {error}"))
        };
        let value: serde_json::Value = serde_json::from_slice(&bytes).map_err(invalid)?;
        let kind = value.get("artifact_kind").and_then(serde_json::Value::as_str);
        let body = match kind {
            Some("digest_review_snapshot") => {
                ReviewRecordBody::Full(serde_json::from_value(value).map_err(invalid)?)
            }
            Some("digest_review_delta") => {
                ReviewRecordBody::Delta(serde_json::from_value(value).map_err(invalid)?)
            }
            _ => {
                return Err(CoreError::Conflict(
                    "chaîne de révisions de revue incohérente avec le digest source".to_owned(),
                )
                .into());
            }
        };
        let record = ReviewRecord {
            revision,
            path: absolute.to_path_buf(),
            sha256: fingerprint_before.sha256,
            body,
        };
        if record.header().revision != revision {
            return Err(CoreError::Conflict(
                "chaîne de révisions de revue incohérente avec le digest source".to_owned(),
            )
            .into());
        }
        Ok(record)
    }

    pub(super) fn persist_digest_review_snapshot(
        &self,
        location: &DigestRunLocation,
        latest: Option<LoadedDigestReviewSnapshot>,
        items: Vec<StoredDigestReviewItem>,
    ) -> Result<LoadedDigestReviewSnapshot, AppError> {
        let _guard = nemo_shutdown::protect("enregistrement de la revue du digest");
        validate_stored_review_items(&items)?;
        validate_review_item_ids(&items, &location.digest)?;
        let review_directory = location.run_directory.join("reviews");
        self.vault.ensure_directory(&review_directory)?;
        let previous_sha256 = latest.as_ref().map(|value| value.sha256.clone());
        let revision =
            latest.as_ref().map(|value| value.snapshot.revision.saturating_add(1)).unwrap_or(1);
        if revision == 0 {
            return Err(
                CoreError::Conflict("numéro de révision de revue invalide".to_owned()).into()
            );
        }
        let snapshot = StoredDigestReviewSnapshot {
            schema_version: 1,
            artifact_kind: "digest_review_snapshot".to_owned(),
            run_id: location.run_id.to_string(),
            digest_sha256: location.digest_sha256.clone(),
            revision,
            previous_sha256,
            created_at: Utc::now().to_rfc3339(),
            items,
        };
        // Une action sur 50 écrit l'état complet ; les autres n'écrivent que les éléments
        // modifiés, pour que l'historique grandisse linéairement.
        let full =
            (revision - 1).is_multiple_of(DIGEST_REVIEW_FULL_SNAPSHOT_EVERY) || latest.is_none();
        let bytes = if full {
            serde_json::to_vec_pretty(&snapshot)
        } else {
            let before =
                latest.as_ref().map(|value| value.snapshot.items.as_slice()).unwrap_or(&[]);
            let changes = snapshot
                .items
                .iter()
                .filter(|item| !before.iter().any(|old| old == *item))
                .cloned()
                .collect::<Vec<_>>();
            serde_json::to_vec_pretty(&StoredDigestReviewDelta {
                schema_version: 1,
                artifact_kind: "digest_review_delta".to_owned(),
                run_id: snapshot.run_id.clone(),
                digest_sha256: snapshot.digest_sha256.clone(),
                revision,
                previous_sha256: snapshot.previous_sha256.clone(),
                created_at: snapshot.created_at.clone(),
                changes,
            })
        }
        .map_err(|error| {
            CoreError::Persistence(format!("sérialisation d'une révision de revue : {error}"))
        })?;
        if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > MAX_DIGEST_REVIEW_ARTIFACT_BYTES {
            return Err(CoreError::Conflict(format!(
                "la révision de revue dépasse la limite de {} Mio",
                MAX_DIGEST_REVIEW_ARTIFACT_BYTES / (1024 * 1024),
            ))
            .into());
        }
        let relative = review_directory.join(format!("revision-{revision:06}.json"));
        self.write_new_review_revision(&relative, &bytes)?;
        let absolute = self.vault.resolve_relative(&relative)?;
        let fingerprint = match Vault::fingerprint_file(&absolute) {
            Ok(value) => value,
            Err(error) => {
                let _ = self.vault.remove_file(&relative);
                return Err(error.into());
            }
        };
        Ok(LoadedDigestReviewSnapshot {
            snapshot,
            relative_path: relative.to_string_lossy().replace('\\', "/"),
            sha256: fingerprint.sha256,
        })
    }

    /// Publie la révision N de la revue. Deux commandes de revue lancées en même
    /// temps lisent la même révision N-1 : la seconde trouve la révision N déjà
    /// publiée. Rien n'est perdu ni remplacé, mais sa décision n'est pas appliquée :
    /// le message le dit et nomme la suite.
    pub(super) fn write_new_review_revision(
        &self,
        relative: &Path,
        bytes: &[u8],
    ) -> Result<(), AppError> {
        let _guard = nemo_shutdown::protect("écriture d'une révision de revue");
        match self.vault.write_new(relative, bytes) {
            Ok(_) => Ok(()),
            Err(nemo_vault::VaultError::FileExists(_)) => Err(CoreError::Conflict(
                "la revue de ce digest a été modifiée par une autre commande en même temps ; \
                 ta décision n'est pas appliquée : consulte l'état avec `nemo review <run>`, \
                 puis recommence"
                    .to_owned(),
            )
            .into()),
            Err(error) => Err(CoreError::Persistence(format!(
                "création d'un artefact digest immuable {} : {error}",
                relative.readable()
            ))
            .into()),
        }
    }
}

/// Révision lue sur disque, avant reconstruction de l'état.
struct ReviewRecord {
    revision: u64,
    path: PathBuf,
    sha256: String,
    body: ReviewRecordBody,
}

enum ReviewRecordBody {
    Full(StoredDigestReviewSnapshot),
    Delta(StoredDigestReviewDelta),
}

/// Champs communs aux deux formes d'enregistrement.
struct ReviewRecordHeader {
    schema_version: u32,
    run_id: String,
    digest_sha256: String,
    revision: u64,
    previous_sha256: Option<String>,
    created_at: String,
}

impl ReviewRecord {
    fn header(&self) -> ReviewRecordHeader {
        match &self.body {
            ReviewRecordBody::Full(value) => ReviewRecordHeader {
                schema_version: value.schema_version,
                run_id: value.run_id.clone(),
                digest_sha256: value.digest_sha256.clone(),
                revision: value.revision,
                previous_sha256: value.previous_sha256.clone(),
                created_at: value.created_at.clone(),
            },
            ReviewRecordBody::Delta(value) => ReviewRecordHeader {
                schema_version: value.schema_version,
                run_id: value.run_id.clone(),
                digest_sha256: value.digest_sha256.clone(),
                revision: value.revision,
                previous_sha256: value.previous_sha256.clone(),
                created_at: value.created_at.clone(),
            },
        }
    }
}
