//! Persistance, export et résolution des artefacts Digest.

use super::*;

impl NemoApp {
    /// Sélectionne un run Digest précis d'une séance ou le dernier run valide.
    #[tracing::instrument(skip_all, fields(operation = "digest.select_run"))]
    pub fn select_digest_run_use_case(
        &self,
        input: &crate::SelectDigestRunInput,
    ) -> Result<ApplicationResult<DigestRunSummary>, AppError> {
        let session = self.resolve_session(&input.session_reference)?;
        let location = if let Some(run_reference) = input.run_reference.as_deref() {
            let resolved = self.resolve_digest_run_location(run_reference)?;
            if resolved.session.id != session.id {
                return Err(CoreError::NotFound {
                    entity: "run digest dans cette séance",
                    reference: run_reference.to_owned(),
                }
                .into());
            }
            resolved
        } else {
            self.find_latest_digest_run_location(&session)?
        };
        Ok(ApplicationResult::ok(digest_run_summary(&location)))
    }

    pub(super) fn find_latest_digest_run_location(
        &self,
        session: &Session,
    ) -> Result<DigestRunLocation, AppError> {
        let session_directory = PathBuf::from(".nemo/digests/runs").join(session.id.to_string());
        let session_directory_absolute = self.vault.resolve_relative(&session_directory)?;
        let session_metadata = match fs::symlink_metadata(&session_directory_absolute) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Err(CoreError::NotFound {
                    entity: "run digest",
                    reference: session.id.to_string(),
                }
                .into());
            }
            Err(error) => {
                return Err(CoreError::Persistence(format!(
                    "inspection du dossier de séance digest : {error}"
                ))
                .into());
            }
        };
        if !session_metadata.is_dir() || session_metadata.file_type().is_symlink() {
            return Err(CoreError::Conflict(
                "le dossier de séance des runs digest doit être un répertoire réel".to_owned(),
            )
            .into());
        }

        let mut successful_runs = Vec::new();
        let mut scanned = 0_usize;
        for entry in fs::read_dir(&session_directory_absolute).map_err(|error| {
            CoreError::Persistence(format!("lecture des runs de la séance : {error}"))
        })? {
            scanned = scanned.saturating_add(1);
            if scanned > MAX_DIGEST_RUN_DIRECTORIES {
                return Err(CoreError::Conflict(format!(
                    "plus de {MAX_DIGEST_RUN_DIRECTORIES} dossiers de runs digest pour cette séance"
                ))
                .into());
            }
            let entry = entry.map_err(|error| {
                CoreError::Persistence(format!("lecture d'une entrée de run digest : {error}"))
            })?;
            let file_type = entry.file_type().map_err(|error| {
                CoreError::Persistence(format!("inspection d'une entrée de run digest : {error}"))
            })?;
            if file_type.is_symlink() {
                return Err(CoreError::Conflict(
                    "un lien symbolique est interdit dans les runs digest".to_owned(),
                )
                .into());
            }
            if !file_type.is_dir() {
                continue;
            }
            let dirname = entry.file_name().to_string_lossy().into_owned();
            let Some(run_id_text) = dirname.strip_prefix("run-") else {
                continue;
            };
            let Ok(run_id) = run_id_text.parse::<RunId>() else {
                continue;
            };
            let manifest_path = entry.path().join("manifest.json");
            let manifest_metadata = match fs::symlink_metadata(&manifest_path) {
                Ok(metadata) => metadata,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => {
                    return Err(CoreError::Persistence(format!(
                        "inspection du manifeste d'un run digest : {error}"
                    ))
                    .into());
                }
            };
            if !manifest_metadata.is_file() || manifest_metadata.file_type().is_symlink() {
                return Err(CoreError::Conflict(
                    "le manifeste d'un run digest doit être un fichier régulier".to_owned(),
                )
                .into());
            }
            let manifest_bytes =
                read_regular_file_limited(&manifest_path, MAX_DIGEST_REVIEW_ARTIFACT_BYTES)?;
            let manifest: serde_json::Value =
                serde_json::from_slice(&manifest_bytes).map_err(|error| {
                    CoreError::Persistence(format!("manifeste d'un run digest invalide : {error}"))
                })?;
            if manifest.get("artifact_kind").and_then(serde_json::Value::as_str)
                != Some("digest_run_manifest")
                || manifest.get("status").and_then(serde_json::Value::as_str)
                    != Some("needs_review")
            {
                continue;
            }
            if manifest.get("run_id").and_then(serde_json::Value::as_str)
                != Some(run_id.to_string().as_str())
                || manifest.get("session_id").and_then(serde_json::Value::as_str)
                    != Some(session.id.to_string().as_str())
            {
                return Err(CoreError::Conflict(
                    "le manifeste d'un run digest ne correspond pas à son dossier".to_owned(),
                )
                .into());
            }
            let created_at_text = manifest
                .get("created_at")
                .and_then(serde_json::Value::as_str)
                .ok_or_else(|| {
                    CoreError::Conflict("created_at absent du manifeste d'un run digest".to_owned())
                })?;
            let created_at = DateTime::parse_from_rfc3339(created_at_text).map_err(|error| {
                CoreError::Conflict(format!(
                    "created_at invalide dans un manifeste digest : {error}"
                ))
            })?;
            successful_runs.push((created_at, run_id));
        }

        successful_runs.sort_by_key(|(created_at, run_id)| (created_at.to_owned(), *run_id));
        let Some((_, latest_run_id)) = successful_runs.pop() else {
            return Err(CoreError::NotFound {
                entity: "run digest",
                reference: session.id.to_string(),
            }
            .into());
        };
        self.resolve_digest_run_location(&latest_run_id.to_string())
    }

    pub(super) fn find_previous_digest_run_location(
        &self,
        current: &DigestRunLocation,
    ) -> Result<DigestRunLocation, AppError> {
        let session_directory = current.run_directory.parent().ok_or_else(|| {
            CoreError::Conflict("dossier de séance du run digest absent".to_owned())
        })?;
        let session_directory_absolute = self.vault.resolve_relative(session_directory)?;
        let session_metadata =
            fs::symlink_metadata(&session_directory_absolute).map_err(|error| {
                CoreError::Persistence(format!("inspection du dossier de séance digest : {error}"))
            })?;
        if !session_metadata.is_dir() || session_metadata.file_type().is_symlink() {
            return Err(CoreError::Conflict(
                "le dossier de séance des runs digest doit être un répertoire réel".to_owned(),
            )
            .into());
        }

        let mut previous_runs = Vec::new();
        let mut scanned = 0_usize;
        for entry in fs::read_dir(&session_directory_absolute).map_err(|error| {
            CoreError::Persistence(format!("lecture des runs de la séance : {error}"))
        })? {
            scanned = scanned.saturating_add(1);
            if scanned > MAX_DIGEST_RUN_DIRECTORIES {
                return Err(CoreError::Conflict(format!(
                    "plus de {MAX_DIGEST_RUN_DIRECTORIES} dossiers de runs digest pour cette séance"
                ))
                .into());
            }
            let entry = entry.map_err(|error| {
                CoreError::Persistence(format!("lecture d'une entrée de run digest : {error}"))
            })?;
            let file_type = entry.file_type().map_err(|error| {
                CoreError::Persistence(format!("inspection d'une entrée de run digest : {error}"))
            })?;
            if file_type.is_symlink() {
                return Err(CoreError::Conflict(
                    "un lien symbolique est interdit dans les runs digest".to_owned(),
                )
                .into());
            }
            if !file_type.is_dir() {
                continue;
            }
            let dirname = entry.file_name().to_string_lossy().into_owned();
            let Some(run_id_text) = dirname.strip_prefix("run-") else {
                continue;
            };
            let Ok(candidate_run_id) = run_id_text.parse::<RunId>() else {
                continue;
            };
            if candidate_run_id == current.run_id {
                continue;
            }

            let manifest_path = entry.path().join("manifest.json");
            let manifest_metadata = match fs::symlink_metadata(&manifest_path) {
                Ok(metadata) => metadata,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => {
                    return Err(CoreError::Persistence(format!(
                        "inspection du manifeste d'un run digest : {error}"
                    ))
                    .into());
                }
            };
            if !manifest_metadata.is_file() || manifest_metadata.file_type().is_symlink() {
                return Err(CoreError::Conflict(
                    "le manifeste d'un run digest doit être un fichier régulier".to_owned(),
                )
                .into());
            }
            let manifest_bytes =
                read_regular_file_limited(&manifest_path, MAX_DIGEST_REVIEW_ARTIFACT_BYTES)?;
            let manifest: serde_json::Value =
                serde_json::from_slice(&manifest_bytes).map_err(|error| {
                    CoreError::Persistence(format!("manifeste d'un run digest invalide : {error}"))
                })?;
            if manifest.get("artifact_kind").and_then(serde_json::Value::as_str)
                != Some("digest_run_manifest")
                || manifest.get("status").and_then(serde_json::Value::as_str)
                    != Some("needs_review")
            {
                // Les runs échoués ou non validés ne peuvent pas servir de base.
                continue;
            }
            let candidate_run_id_text = candidate_run_id.to_string();
            if manifest.get("run_id").and_then(serde_json::Value::as_str)
                != Some(candidate_run_id_text.as_str())
                || manifest.get("session_id").and_then(serde_json::Value::as_str)
                    != Some(current.session_id.as_str())
            {
                return Err(CoreError::Conflict(
                    "le manifeste d'un run précédent ne correspond pas à son dossier".to_owned(),
                )
                .into());
            }
            let created_at_text = manifest
                .get("created_at")
                .and_then(serde_json::Value::as_str)
                .ok_or_else(|| {
                    CoreError::Conflict("created_at absent du manifeste d'un run digest".to_owned())
                })?;
            let created_at = DateTime::parse_from_rfc3339(created_at_text).map_err(|error| {
                CoreError::Conflict(format!(
                    "created_at invalide dans un manifeste digest : {error}"
                ))
            })?;
            let is_before_current = created_at < current.created_at
                || (created_at == current.created_at && candidate_run_id < current.run_id);
            if is_before_current {
                previous_runs.push((created_at, candidate_run_id));
            }
        }

        previous_runs.sort_by_key(|(created_at, run_id)| (created_at.to_owned(), *run_id));
        let Some((_, previous_run_id)) = previous_runs.pop() else {
            return Err(CoreError::NotFound {
                entity: "run digest précédent réussi",
                reference: current.run_id.short_ref(),
            }
            .into());
        };
        self.resolve_digest_run_location(&previous_run_id.to_string())
    }

    pub(super) fn resolve_digest_run_location(
        &self,
        run_reference: &str,
    ) -> Result<DigestRunLocation, AppError> {
        let query = run_reference.trim();
        if query.is_empty() {
            return Err(CoreError::Conflict("référence de run digest vide".to_owned()).into());
        }
        let root_relative = PathBuf::from(".nemo/digests/runs");
        let root = self.vault.resolve_relative(&root_relative)?;
        let root_metadata = match fs::symlink_metadata(&root) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Err(CoreError::NotFound {
                    entity: "run digest",
                    reference: query.to_owned(),
                }
                .into());
            }
            Err(error) => {
                return Err(CoreError::Persistence(format!(
                    "lecture du dossier des digests : {error}"
                ))
                .into());
            }
        };
        if !root_metadata.is_dir() || root_metadata.file_type().is_symlink() {
            return Err(CoreError::Conflict(
                "le dossier des runs digest doit être un répertoire réel".to_owned(),
            )
            .into());
        }
        let mut matches = Vec::new();
        let mut scanned = 0_usize;
        for session_entry in fs::read_dir(&root).map_err(|error| {
            CoreError::Persistence(format!("lecture des séances digest : {error}"))
        })? {
            let session_entry = session_entry.map_err(|error| {
                CoreError::Persistence(format!("lecture d'une entrée digest : {error}"))
            })?;
            let session_type = session_entry.file_type().map_err(|error| {
                CoreError::Persistence(format!("inspection d'une entrée digest : {error}"))
            })?;
            if session_type.is_symlink() {
                return Err(CoreError::Conflict(
                    "un lien symbolique est interdit dans le dossier des runs digest".to_owned(),
                )
                .into());
            }
            if !session_type.is_dir() {
                continue;
            }
            let session_id = session_entry.file_name().to_string_lossy().into_owned();
            if session_id.parse::<nemo_domain::SessionId>().is_err() {
                continue;
            }
            for run_entry in fs::read_dir(session_entry.path()).map_err(|error| {
                CoreError::Persistence(format!("lecture des runs digest : {error}"))
            })? {
                scanned = scanned.saturating_add(1);
                if scanned > MAX_DIGEST_RUN_DIRECTORIES {
                    return Err(CoreError::Conflict(format!("plus de {MAX_DIGEST_RUN_DIRECTORIES} dossiers de runs digest ; archive les anciens runs")).into());
                }
                let run_entry = run_entry.map_err(|error| {
                    CoreError::Persistence(format!("lecture d'un run digest : {error}"))
                })?;
                let run_type = run_entry.file_type().map_err(|error| {
                    CoreError::Persistence(format!("inspection d'un run digest : {error}"))
                })?;
                if run_type.is_symlink() {
                    return Err(CoreError::Conflict(
                        "un lien symbolique est interdit dans les runs digest".to_owned(),
                    )
                    .into());
                }
                if !run_type.is_dir() {
                    continue;
                }
                let dirname = run_entry.file_name().to_string_lossy().into_owned();
                let Some(run_id_text) = dirname.strip_prefix("run-") else {
                    continue;
                };
                let Ok(run_id) = run_id_text.parse::<RunId>() else {
                    continue;
                };
                if id_matches(&run_id.to_string(), query) {
                    matches.push((run_id, session_id.clone(), run_entry.path()));
                }
            }
        }
        let (run_id, session_id, run_directory) = match matches.as_slice() {
            [] => {
                return Err(CoreError::NotFound {
                    entity: "run digest",
                    reference: query.to_owned(),
                }
                .into());
            }
            [one] => one.clone(),
            _ => {
                return Err(CoreError::AmbiguousReference {
                    reference: query.to_owned(),
                    matches: matches.iter().map(|(id, _, _)| id.short_ref()).collect(),
                }
                .into());
            }
        };
        let run_relative = run_directory.strip_prefix(self.vault.root()).map_err(|_| {
            CoreError::Conflict("le dossier du run digest est hors du vault".to_owned())
        })?;
        let run_relative = PathBuf::from(run_relative);
        let manifest_relative = run_relative.join("manifest.json");
        let manifest_absolute = self.vault.resolve_relative(&manifest_relative)?;
        let manifest_bytes =
            read_regular_file_limited(&manifest_absolute, MAX_DIGEST_REVIEW_ARTIFACT_BYTES)?;
        let manifest: serde_json::Value =
            serde_json::from_slice(&manifest_bytes).map_err(|error| {
                CoreError::Persistence(format!("manifeste du run digest invalide : {error}"))
            })?;
        if manifest.get("artifact_kind").and_then(serde_json::Value::as_str)
            != Some("digest_run_manifest")
            || manifest.get("run_id").and_then(serde_json::Value::as_str)
                != Some(run_id.to_string().as_str())
            || manifest.get("session_id").and_then(serde_json::Value::as_str)
                != Some(session_id.as_str())
            || manifest.get("status").and_then(serde_json::Value::as_str) != Some("needs_review")
        {
            return Err(CoreError::Conflict(
                "le manifeste ne correspond pas à un run digest validé en attente de revue"
                    .to_owned(),
            )
            .into());
        }
        let created_at_text =
            manifest.get("created_at").and_then(serde_json::Value::as_str).ok_or_else(|| {
                CoreError::Conflict("created_at absent du manifeste digest".to_owned())
            })?;
        let created_at = DateTime::parse_from_rfc3339(created_at_text).map_err(|error| {
            CoreError::Conflict(format!("created_at invalide dans le manifeste digest : {error}"))
        })?;
        let required_manifest_string = |key: &str| -> Result<String, AppError> {
            let value = manifest
                .get(key)
                .and_then(serde_json::Value::as_str)
                .filter(|value| !value.trim().is_empty())
                .ok_or_else(|| {
                    CoreError::Conflict(format!(
                        "{key} absent ou invalide dans le manifeste digest"
                    ))
                })?;
            Ok(value.to_owned())
        };
        let provider_profile_id = required_manifest_string("provider_profile_id")?;
        let provider_kind = required_manifest_string("provider_kind")?;
        let model = required_manifest_string("model")?;
        let source_id_values =
            manifest.get("source_ids").and_then(serde_json::Value::as_array).ok_or_else(|| {
                CoreError::Conflict(
                    "source_ids absent ou invalide dans le manifeste digest".to_owned(),
                )
            })?;
        if source_id_values.len() > 10_000 {
            return Err(
                CoreError::Conflict("trop de sources dans le manifeste digest".to_owned()).into()
            );
        }
        let mut source_ids = Vec::with_capacity(source_id_values.len());
        let mut unique_source_ids = HashSet::with_capacity(source_id_values.len());
        for value in source_id_values {
            let source_id =
                value.as_str().filter(|value| !value.trim().is_empty()).ok_or_else(|| {
                    CoreError::Conflict("source_id invalide dans le manifeste digest".to_owned())
                })?;
            if !unique_source_ids.insert(source_id.to_owned()) {
                return Err(CoreError::Conflict(
                    "source_id dupliqué dans le manifeste digest".to_owned(),
                )
                .into());
            }
            source_ids.push(source_id.to_owned());
        }
        source_ids.sort();
        let expected_digest_relative = run_relative.join("digest.json");
        let expected_digest_text = expected_digest_relative.to_string_lossy().replace('\\', "/");
        if manifest.pointer("/files/digest").and_then(serde_json::Value::as_str)
            != Some(expected_digest_text.as_str())
        {
            return Err(CoreError::Conflict(
                "le chemin du digest dans le manifeste est incohérent".to_owned(),
            )
            .into());
        }
        let job_id = manifest
            .get("job_id")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| CoreError::Conflict("job_id absent du manifeste digest".to_owned()))?;
        let details = self.show_processing_job(job_id)?;
        if details.job.job_type != ProcessingJobType::Digest
            || details.job.target.target_type() != "session"
            || details.job.target.target_id() != session_id
        {
            return Err(CoreError::Conflict(
                "le job SQLite ne correspond pas à ce run digest".to_owned(),
            )
            .into());
        }
        let run = details.runs.iter().find(|run| run.id == run_id).ok_or_else(|| {
            CoreError::NotFound { entity: "tentative digest", reference: run_id.to_string() }
        })?;
        if run.state != ProcessingRunState::Succeeded
            || run.validation_state != RunValidationState::Valid
        {
            return Err(CoreError::Conflict(
                "seul un run digest réussi et validé peut être relu".to_owned(),
            )
            .into());
        }
        let digest_absolute = self.vault.resolve_relative(&expected_digest_relative)?;
        let digest_before = Vault::fingerprint_file(&digest_absolute)?;
        if let Some(expected_sha256) = manifest.get("digest_sha256") {
            let expected_sha256 = expected_sha256.as_str().ok_or_else(|| {
                CoreError::Conflict(
                    "l'empreinte SHA-256 du digest dans le manifeste est invalide".to_owned(),
                )
            })?;
            if expected_sha256 != digest_before.sha256 {
                return Err(CoreError::Conflict(
                    "le digest ne correspond plus à l'empreinte enregistrée dans le manifeste immuable".to_owned(),
                ).into());
            }
        }
        let digest_bytes =
            read_regular_file_limited(&digest_absolute, MAX_DIGEST_REVIEW_ARTIFACT_BYTES)?;
        let digest_after = Vault::fingerprint_file(&digest_absolute)?;
        if digest_before.sha256 != digest_after.sha256
            || digest_before.size_bytes != digest_after.size_bytes
        {
            return Err(
                CoreError::Conflict("le digest a changé pendant sa lecture".to_owned()).into()
            );
        }
        let digest: nemo_domain::digest::DigestDraft = serde_json::from_slice(&digest_bytes)
            .map_err(|error| {
                CoreError::Persistence(format!("artefact digest JSON invalide : {error}"))
            })?;
        if !supports_digest_schema_version(digest.schema_version)
            || digest.items.is_empty()
            || digest.items.len() > 500
        {
            return Err(CoreError::Conflict(
                "version ou nombre d'éléments du digest invalide".to_owned(),
            )
            .into());
        }
        let session = self.show_session(&session_id)?;
        let course = self.repository.get_course(session.course_id)?.ok_or_else(|| {
            CoreError::NotFound { entity: "cours", reference: session.course_id.to_string() }
        })?;
        let year = self.repository.get_year(course.academic_year_id)?.ok_or_else(|| {
            CoreError::NotFound {
                entity: "année académique",
                reference: course.academic_year_id.to_string(),
            }
        })?;
        Ok(DigestRunLocation {
            run_id,
            session_id,
            run_directory: run_relative,
            digest_path: expected_digest_text,
            digest_sha256: digest_before.sha256,
            digest,
            created_at,
            provider_profile_id,
            provider_kind,
            model,
            source_ids,
            session,
            course,
            year,
        })
    }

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
            let expected_revision = u64::try_from(index + 1).unwrap_or(u64::MAX);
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
        self.write_new_digest_artifact(&relative, &bytes)?;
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

    pub(super) fn load_prepared_digest_packet(
        &self,
        session_id: &str,
        packet_reference: Option<&str>,
    ) -> Result<(DigestPreparedPacket, String, String), AppError> {
        let directory_relative = PathBuf::from(".nemo/digests/prepared").join(session_id);
        let directory = self.vault.resolve_relative(&directory_relative)?;
        let metadata = fs::symlink_metadata(&directory).map_err(|error| {
            CoreError::Persistence(format!(
                "aucun paquet digest préparé pour cette séance : {error}"
            ))
        })?;
        if !metadata.is_dir() || metadata.file_type().is_symlink() {
            return Err(CoreError::Conflict(
                "le dossier des paquets digest doit être un répertoire réel".to_owned(),
            )
            .into());
        }

        let entries = fs::read_dir(&directory).map_err(|error| {
            CoreError::Persistence(format!("lecture des paquets digest : {error}"))
        })?;
        let mut candidates = Vec::new();
        let mut entries_seen = 0_usize;
        let mut scan_bytes = 0_u64;
        for entry in entries {
            entries_seen = entries_seen.saturating_add(1);
            if entries_seen > MAX_PREPARED_PACKET_FILES {
                return Err(CoreError::Conflict(format!(
                    "plus de {MAX_PREPARED_PACKET_FILES} entrées dans les paquets digest ; archive les anciens paquets"
                ))
                .into());
            }
            let entry = entry.map_err(|error| {
                CoreError::Persistence(format!("lecture d'un paquet digest : {error}"))
            })?;
            let file_type = entry.file_type().map_err(|error| {
                CoreError::Persistence(format!("inspection d'un paquet digest : {error}"))
            })?;
            if !file_type.is_file() {
                continue;
            }
            let path = entry.path();
            if path.extension().and_then(|extension| extension.to_str()) != Some("json") {
                continue;
            }
            let entry_metadata = entry.metadata().map_err(|error| {
                CoreError::Persistence(format!(
                    "inspection de la taille d'un paquet digest : {error}"
                ))
            })?;
            scan_bytes = scan_bytes.checked_add(entry_metadata.len()).ok_or_else(|| {
                CoreError::Conflict("la taille cumulée des paquets digest déborde".to_owned())
            })?;
            if scan_bytes > MAX_PREPARED_PACKET_SCAN_BYTES {
                return Err(CoreError::Conflict(format!(
                    "l'analyse des paquets digest dépasse la limite de {} Mio ; sélectionne ou archive des paquets",
                    MAX_PREPARED_PACKET_SCAN_BYTES / (1024 * 1024)
                ))
                .into());
            }
            let relative = directory_relative.join(entry.file_name());
            let absolute = self.vault.resolve_relative(&relative)?;
            let fingerprint_before = Vault::fingerprint_file(&absolute)?;
            let bytes = read_regular_file_limited(&absolute, MAX_PREPARED_PACKET_BYTES)?;
            let fingerprint_after = Vault::fingerprint_file(&absolute)?;
            if fingerprint_before.sha256 != fingerprint_after.sha256
                || fingerprint_before.size_bytes != fingerprint_after.size_bytes
            {
                return Err(CoreError::Conflict(
                    "le paquet digest a été modifié pendant sa lecture".to_owned(),
                )
                .into());
            }
            let packet: DigestPreparedPacket = serde_json::from_slice(&bytes).map_err(|error| {
                CoreError::Persistence(format!("paquet digest JSON invalide : {error}"))
            })?;
            let filename_id = path.file_stem().and_then(|value| value.to_str()).unwrap_or_default();
            if packet.packet_id != filename_id {
                return Err(CoreError::Conflict(
                    "l'identifiant du paquet ne correspond pas à son nom de fichier".to_owned(),
                )
                .into());
            }
            if packet.session_id != session_id
                || packet.schema_version != 2
                || packet.status != "prepared_for_ai_generation"
            {
                return Err(CoreError::Conflict(
                    "version, séance ou état du paquet digest incompatible".to_owned(),
                )
                .into());
            }
            let created_at = DateTime::parse_from_rfc3339(&packet.created_at).map_err(|error| {
                CoreError::Persistence(format!("date de paquet digest invalide : {error}"))
            })?;
            candidates.push(PreparedDigestPacketCandidate {
                created_at,
                packet_id: packet.packet_id,
                relative_path: relative.to_string_lossy().replace('\\', "/"),
                sha256: fingerprint_before.sha256,
            });
        }

        let selected = if let Some(reference) = packet_reference {
            let mut matches = candidates
                .into_iter()
                .filter(|candidate| id_matches(&candidate.packet_id, reference))
                .collect::<Vec<_>>();
            match matches.len() {
                0 => {
                    return Err(CoreError::NotFound {
                        entity: "paquet digest",
                        reference: reference.to_owned(),
                    }
                    .into());
                }
                1 => matches.pop().ok_or_else(|| {
                    CoreError::Conflict("sélection du paquet impossible".to_owned())
                })?,
                _ => return Err(CoreError::Conflict(format!(
                    "référence de paquet ambiguë : `{reference}` ; utilise un identifiant plus long"
                ))
                .into()),
            }
        } else if let Some(active) = self
            .read_prepared_packet_pointer(
                session_id,
                super::digest_context::PREPARED_PACKET_ACTIVE_FILE,
            )?
            .and_then(|pointer| {
                candidates.iter().position(|candidate| candidate.packet_id == pointer.packet_id)
            })
        {
            // Paquet actif : le dernier préparé ou réutilisé par `digest prepare`.
            candidates.swap_remove(active)
        } else {
            candidates
                .into_iter()
                .max_by(|left, right| {
                    left.created_at
                        .cmp(&right.created_at)
                        .then_with(|| left.packet_id.cmp(&right.packet_id))
                })
                .ok_or_else(|| CoreError::NotFound {
                    entity: "paquet digest préparé",
                    reference: session_id.to_owned(),
                })?
        };

        let selected_relative = PathBuf::from(&selected.relative_path);
        let selected_absolute = self.vault.resolve_relative(&selected_relative)?;
        let selected_fingerprint_before = Vault::fingerprint_file(&selected_absolute)?;
        if selected_fingerprint_before.sha256 != selected.sha256 {
            return Err(CoreError::Conflict(
                "le paquet digest sélectionné a changé depuis son inspection".to_owned(),
            )
            .into());
        }
        let selected_bytes =
            read_regular_file_limited(&selected_absolute, MAX_PREPARED_PACKET_BYTES)?;
        let selected_fingerprint_after = Vault::fingerprint_file(&selected_absolute)?;
        if selected_fingerprint_before.sha256 != selected_fingerprint_after.sha256
            || selected_fingerprint_before.size_bytes != selected_fingerprint_after.size_bytes
        {
            return Err(CoreError::Conflict(
                "le paquet digest sélectionné a été modifié pendant sa lecture".to_owned(),
            )
            .into());
        }
        let packet: DigestPreparedPacket =
            serde_json::from_slice(&selected_bytes).map_err(|error| {
                CoreError::Persistence(format!("paquet digest sélectionné invalide : {error}"))
            })?;
        if packet.packet_id != selected.packet_id
            || packet.session_id != session_id
            || packet.schema_version != 2
            || packet.status != "prepared_for_ai_generation"
        {
            return Err(CoreError::Conflict(
                "le paquet digest sélectionné ne correspond plus à son entrée inspectée".to_owned(),
            )
            .into());
        }
        Ok((packet, selected.relative_path, selected.sha256))
    }

    /// Remplace atomiquement un artefact digest mutable tout en conservant
    /// les permissions privées (0600) utilisées par les artefacts immuables.
    /// Cette variante est réservée aux index racine qui reflètent la dernière
    /// réponse reçue et peuvent donc être réécrits au cours d'une reprise.
    pub(super) fn write_digest_artifact_atomic(
        &self,
        relative: &Path,
        contents: &[u8],
    ) -> Result<(), AppError> {
        let _guard = nemo_shutdown::protect("écriture d'un artefact de digest");
        let destination = self.vault.resolve_relative(relative)?;
        self.vault.ensure_available_space(contents.len() as u64)?;
        let parent = destination.parent().ok_or_else(|| {
            CoreError::Persistence(format!(
                "répertoire parent absent pour l'artefact digest {}",
                relative.display()
            ))
        })?;
        fs::create_dir_all(parent).map_err(|error| {
            CoreError::Persistence(format!(
                "création du répertoire de l'artefact digest {} : {error}",
                parent.display()
            ))
        })?;
        let temporary = parent.join(format!(".nemo-digest-{}.partial", Uuid::now_v7()));
        let result = (|| -> Result<(), AppError> {
            let mut options = OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            let mut file = options.open(&temporary).map_err(|error| {
                CoreError::Persistence(format!(
                    "création du fichier temporaire {} : {error}",
                    temporary.display()
                ))
            })?;
            file.write_all(contents).and_then(|()| file.sync_all()).map_err(|error| {
                CoreError::Persistence(format!(
                    "écriture de l'artefact digest {} : {error}",
                    relative.display()
                ))
            })?;
            fs::rename(&temporary, &destination).map_err(|error| {
                CoreError::Persistence(format!(
                    "remplacement atomique de l'artefact digest {} : {error}",
                    relative.display()
                ))
            })?;
            if let Ok(directory) = File::open(parent) {
                let _ = directory.sync_all();
            }
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_file(&temporary);
        }
        result
    }

    pub(super) fn write_new_digest_artifact(
        &self,
        relative: &Path,
        contents: &[u8],
    ) -> Result<(), AppError> {
        let _guard = nemo_shutdown::protect("écriture d'un artefact de digest");
        let destination = self.vault.resolve_relative(relative)?;
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&destination).map_err(|error| {
            CoreError::Persistence(format!(
                "création d'un artefact digest immuable {} : {error}",
                relative.display()
            ))
        })?;
        let write_result = file.write_all(contents).and_then(|()| file.sync_all());
        if let Err(error) = write_result {
            drop(file);
            let _ = fs::remove_file(&destination);
            return Err(CoreError::Persistence(format!(
                "écriture ou synchronisation de l'artefact digest : {error}"
            ))
            .into());
        }
        if let Some(directory) = destination.parent().and_then(|parent| fs::File::open(parent).ok())
        {
            let _ = directory.sync_all();
        }
        Ok(())
    }

    pub(super) fn load_approved_transcription(
        &self,
        material: &Material,
    ) -> Result<Option<ApprovedTranscriptContext>, AppError> {
        let material_directory = Path::new(&material.stored_path)
            .parent()
            .ok_or_else(|| CoreError::Conflict("chemin de ressource audio invalide".to_owned()))?;
        let transcript_root_relative = material_directory.join("derived").join("transcripts");
        let transcript_root = self.vault.resolve_relative(&transcript_root_relative)?;
        match fs::symlink_metadata(&transcript_root) {
            Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {}
            Ok(_) => {
                return Err(CoreError::Conflict(
                    "le dossier des transcriptions doit être un répertoire réel".to_owned(),
                )
                .into());
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => {
                return Err(CoreError::Persistence(format!(
                    "inspection du dossier des transcriptions impossible : {error}"
                ))
                .into());
            }
        }
        let entries = match fs::read_dir(&transcript_root) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => {
                return Err(CoreError::Persistence(format!(
                    "lecture des runs de transcription impossible : {error}"
                ))
                .into());
            }
        };

        let mut latest: Option<(DateTime<chrono::FixedOffset>, ApprovedTranscriptContext)> = None;
        for entry in entries {
            let entry = entry.map_err(|error| {
                CoreError::Persistence(format!(
                    "lecture d'un run de transcription impossible : {error}"
                ))
            })?;
            let file_type = entry.file_type().map_err(|error| {
                CoreError::Persistence(format!(
                    "inspection d'un run de transcription impossible : {error}"
                ))
            })?;
            if file_type.is_symlink() {
                return Err(CoreError::Persistence(
                    "un lien symbolique inattendu existe dans les runs de transcription".to_owned(),
                )
                .into());
            }
            if !file_type.is_dir() {
                continue;
            }
            let run_name = entry.file_name().to_string_lossy().into_owned();
            if !run_name.starts_with("run-") {
                continue;
            }
            let run_relative = transcript_root_relative.join(&run_name);
            let transcript_relative = run_relative.join("transcript.json");
            let transcript_path = self.vault.resolve_relative(&transcript_relative)?;
            let transcript_metadata = match fs::symlink_metadata(&transcript_path) {
                Ok(metadata) => metadata,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => {
                    return Err(CoreError::Persistence(format!(
                        "inspection du transcript {} : {error}",
                        transcript_path.display()
                    ))
                    .into());
                }
            };
            if !transcript_metadata.is_file() || transcript_metadata.file_type().is_symlink() {
                return Err(CoreError::Conflict(format!(
                    "le transcript du run n'est pas un fichier régulier : {}",
                    transcript_path.display()
                ))
                .into());
            }
            let revisions_relative = run_relative.join("revisions");
            let revisions_path = self.vault.resolve_relative(&revisions_relative)?;
            match fs::symlink_metadata(&revisions_path) {
                Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {}
                Ok(_) => {
                    return Err(CoreError::Conflict(
                        "le dossier des révisions doit être un répertoire réel".to_owned(),
                    )
                    .into());
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => {
                    return Err(CoreError::Persistence(format!(
                        "inspection du dossier des révisions impossible : {error}"
                    ))
                    .into());
                }
            }
            let Some(revision) = load_latest_transcription_revision(&revisions_path)? else {
                // Le JSON ASR brut n'est jamais utilisé comme source de digest.
                continue;
            };
            if revision.material_id != material.id.to_string() {
                return Err(CoreError::Persistence(
                    "la révision de transcription référence une autre ressource".to_owned(),
                )
                .into());
            }
            let expected_transcript_path = transcript_relative.to_string_lossy().replace('\\', "/");
            if revision.source_transcript_path != expected_transcript_path {
                return Err(CoreError::Persistence(
                    "la révision ne référence pas le transcript de son dossier de run".to_owned(),
                )
                .into());
            }
            let expected_run_ref = nemo_domain::short_ref_from_str(&revision.source_run_id)
                .ok_or_else(|| {
                    CoreError::Persistence("UUID du run de transcription invalide".to_owned())
                })?;
            if run_name != format!("run-{expected_run_ref}") {
                return Err(CoreError::Persistence(
                    "l'identifiant du run ne correspond pas au chemin du transcript".to_owned(),
                )
                .into());
            }
            if transcript_metadata.len() > MAX_DIGEST_TRANSCRIPT_BYTES {
                return Err(CoreError::Conflict(format!(
                    "le transcript source dépasse la limite de {} octets",
                    MAX_DIGEST_TRANSCRIPT_BYTES
                ))
                .into());
            }
            let raw_bytes =
                read_regular_file_limited(&transcript_path, MAX_DIGEST_TRANSCRIPT_BYTES)?;
            let raw_sha256 = format!("{:x}", Sha256::digest(&raw_bytes));
            let metadata_after_read = fs::symlink_metadata(&transcript_path).map_err(|error| {
                CoreError::Persistence(format!(
                    "réinspection du transcript pendant le digest impossible : {error}"
                ))
            })?;
            let raw_size_bytes = u64::try_from(raw_bytes.len()).map_err(|error| {
                CoreError::Persistence(format!("taille du transcript non représentable : {error}"))
            })?;
            if !metadata_after_read.is_file()
                || metadata_after_read.file_type().is_symlink()
                || metadata_after_read.len() != raw_size_bytes
            {
                return Err(CoreError::Conflict(
                    "le transcript brut a changé pendant la préparation du digest".to_owned(),
                )
                .into());
            }
            if raw_sha256 != revision.source_transcript_sha256 {
                return Err(CoreError::Conflict(
                    "le transcript brut a changé depuis l'approbation de sa révision".to_owned(),
                )
                .into());
            }
            let artifact: serde_json::Value =
                serde_json::from_slice(&raw_bytes).map_err(|error| {
                    CoreError::Persistence(format!("JSON du transcript source invalide : {error}"))
                })?;
            let expected_material_id = material.id.to_string();
            let original_sha256 =
                artifact.pointer("/source/original_sha256").and_then(serde_json::Value::as_str);
            if artifact.get("artifact_kind").and_then(serde_json::Value::as_str)
                != Some("transcription")
                || artifact.get("material_id").and_then(serde_json::Value::as_str)
                    != Some(expected_material_id.as_str())
                || original_sha256 != Some(material.sha256.as_str())
            {
                return Err(CoreError::Persistence(
                    "le transcript brut ne correspond pas à la ressource attendue".to_owned(),
                )
                .into());
            }
            let audio_duration_ms =
                artifact.get("audio_duration_ms").and_then(serde_json::Value::as_u64);
            let mut terms = Vec::new();
            if let Some(values) = artifact
                .get("options")
                .and_then(|options| options.get("lexicon_terms"))
                .and_then(serde_json::Value::as_array)
            {
                for value in values {
                    if let Some(term) = value.as_str() {
                        let term = term.split_whitespace().collect::<Vec<_>>().join(" ");
                        if !term.is_empty()
                            && term.chars().count() <= 64
                            && !term.chars().any(char::is_control)
                            && !terms
                                .iter()
                                .any(|current: &String| current.eq_ignore_ascii_case(&term))
                        {
                            terms.push(term);
                        }
                    }
                }
            }
            let created_at =
                DateTime::parse_from_rfc3339(&revision.created_at).map_err(|error| {
                    CoreError::Persistence(format!("date de révision invalide : {error}"))
                })?;
            let candidate =
                ApprovedTranscriptContext { revision, lexicon_terms: terms, audio_duration_ms };
            if latest.as_ref().is_none_or(|(current, _)| {
                created_at.timestamp_millis() > current.timestamp_millis()
            }) {
                latest = Some((created_at, candidate));
            }
        }
        let Some((_, context)) = latest else {
            return Ok(None);
        };
        validate_stored_transcription_revision(&context.revision, context.audio_duration_ms)?;
        Ok(Some(context))
    }
}
