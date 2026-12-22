//! Lecture et persistance des instantanés de revue d'un run Digest.

use super::*;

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
        let mut total_bytes = 0_u64;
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
            let file_metadata = entry.metadata().map_err(|error| {
                CoreError::Persistence(format!("inspection taille révision de revue : {error}"))
            })?;
            total_bytes = total_bytes.checked_add(file_metadata.len()).ok_or_else(|| {
                CoreError::Conflict("taille des révisions de revue débordée".to_owned())
            })?;
            if total_bytes > MAX_DIGEST_REVIEW_SCAN_BYTES
                || entries.len() >= MAX_DIGEST_REVIEW_SNAPSHOTS
            {
                return Err(CoreError::Conflict(
                    "historique de revue trop volumineux ; archive les anciennes révisions"
                        .to_owned(),
                )
                .into());
            }
            entries.push((revision, entry.path()));
        }
        entries.sort_by_key(|(revision, _)| *revision);
        if entries.is_empty() {
            return Ok(None);
        }
        let mut previous_sha256: Option<String> = None;
        let mut latest = None;
        for (index, (revision, absolute)) in entries.into_iter().enumerate() {
            let expected_revision = u64::try_from(index.saturating_add(1)).unwrap_or(u64::MAX);
            if revision != expected_revision {
                return Err(CoreError::Conflict(
                    "l'historique de revue contient un trou ou un doublon de révision".to_owned(),
                )
                .into());
            }
            let fingerprint_before = Vault::fingerprint_file(&absolute)?;
            let bytes = read_regular_file_limited(&absolute, MAX_DIGEST_REVIEW_ARTIFACT_BYTES)?;
            let fingerprint_after = Vault::fingerprint_file(&absolute)?;
            if fingerprint_before.sha256 != fingerprint_after.sha256
                || fingerprint_before.size_bytes != fingerprint_after.size_bytes
            {
                return Err(CoreError::Conflict(
                    "une révision de revue a changé pendant sa lecture".to_owned(),
                )
                .into());
            }
            let snapshot: StoredDigestReviewSnapshot =
                serde_json::from_slice(&bytes).map_err(|error| {
                    CoreError::Persistence(format!("révision de revue JSON invalide : {error}"))
                })?;
            if snapshot.schema_version != 1
                || snapshot.artifact_kind != "digest_review_snapshot"
                || snapshot.run_id != run_id
                || snapshot.digest_sha256 != digest_sha256
                || snapshot.revision != revision
                || snapshot.previous_sha256 != previous_sha256
                || DateTime::parse_from_rfc3339(&snapshot.created_at).is_err()
            {
                return Err(CoreError::Conflict(
                    "chaîne de révisions de revue incohérente avec le digest source".to_owned(),
                )
                .into());
            }
            validate_stored_review_items(&snapshot.items)?;
            validate_review_item_ids(&snapshot.items, digest)?;
            previous_sha256 = Some(fingerprint_before.sha256.clone());
            let relative = absolute.strip_prefix(self.vault.root()).map_err(|_| {
                CoreError::Conflict("une révision de revue est hors du vault".to_owned())
            })?;
            latest = Some(LoadedDigestReviewSnapshot {
                snapshot,
                relative_path: relative.to_string_lossy().replace('\\', "/"),
                sha256: fingerprint_before.sha256,
            });
        }
        Ok(latest)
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
        if revision == 0
            || revision > u64::try_from(MAX_DIGEST_REVIEW_SNAPSHOTS).unwrap_or(u64::MAX)
        {
            return Err(CoreError::Conflict(
                "nombre maximal de révisions de revue atteint".to_owned(),
            )
            .into());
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
        let bytes = serde_json::to_vec_pretty(&snapshot).map_err(|error| {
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
                relative.display()
            ))
            .into()),
        }
    }
}
