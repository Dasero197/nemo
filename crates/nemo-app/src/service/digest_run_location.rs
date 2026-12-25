//! Sélection et résolution de l'emplacement des runs Digest d'une séance.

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
                return Err(no_digest_run_error(session));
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
            return Err(no_digest_run_error(session));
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

    /// Variante pour une modification (revue, édition, adoption) : refusée si le
    /// cours du run est archivé.
    pub(super) fn resolve_digest_run_location_for_write(
        &self,
        run_reference: &str,
    ) -> Result<DigestRunLocation, AppError> {
        let location = self.resolve_digest_run_location(run_reference)?;
        ensure_course_accepts_operations(&location.course)?;
        Ok(location)
    }

    /// Dossiers de runs Digest dont l'identifiant correspond à `query`, avec
    /// leur séance, par parcours du disque : il ne dépend pas du nombre de jobs
    /// du dépôt et trouve aussi un run arrêté avant d'avoir écrit son manifeste.
    pub(super) fn scan_digest_run_directories(
        &self,
        query: &str,
    ) -> Result<Vec<(RunId, String, PathBuf)>, AppError> {
        let root_relative = PathBuf::from(".nemo/digests/runs");
        let root = self.vault.resolve_relative(&root_relative)?;
        let root_metadata = match fs::symlink_metadata(&root) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Vec::new());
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
        Ok(matches)
    }

    pub(super) fn resolve_digest_run_location(
        &self,
        run_reference: &str,
    ) -> Result<DigestRunLocation, AppError> {
        let query = run_reference.trim();
        if query.is_empty() {
            return Err(CoreError::InvalidArgument(
                "la référence du run digest est vide ; `nemo digest runs list` montre les existants"
                    .to_owned(),
            )
            .into());
        }
        let matches = self.scan_digest_run_directories(query)?;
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
        // Un run arrêté avant son manifeste, ou remplacé par une reprise, n'a rien
        // à relire : on le dit, sans exposer l'erreur système ni un chemin absolu.
        if matches!(
            fs::symlink_metadata(&manifest_absolute),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound
        ) {
            return Err(CoreError::Conflict(format!(
                "le run {} n'a pas de manifeste : il a été arrêté avant de l'écrire ; `nemo digest runs list` montre les runs reprenables",
                run_id.short_ref()
            ))
            .into());
        }
        let manifest_bytes =
            read_regular_file_limited(&manifest_absolute, MAX_DIGEST_REVIEW_ARTIFACT_BYTES)?;
        let manifest: serde_json::Value =
            serde_json::from_slice(&manifest_bytes).map_err(|error| {
                CoreError::Persistence(format!("manifeste du run digest invalide : {error}"))
            })?;
        let manifest_status = manifest.get("status").and_then(serde_json::Value::as_str);
        if manifest.get("artifact_kind").and_then(serde_json::Value::as_str)
            == Some("digest_run_manifest")
            && manifest.get("run_id").and_then(serde_json::Value::as_str)
                == Some(run_id.to_string().as_str())
            && let Some(status) = manifest_status.filter(|status| *status != "needs_review")
        {
            return Err(CoreError::Conflict(format!(
                "le run {} n'est pas un digest en attente de revue (état : {}) ; `nemo digest runs list` montre les runs reprenables",
                run_id.short_ref(),
                match status {
                    "failed" => "échoué",
                    "interrupted" => "interrompu",
                    "running" => "en cours",
                    "completed" => "terminé",
                    "approved" => "approuvé",
                    other => other,
                }
            ))
            .into());
        }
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
                CoreError::Conflict("le manifeste du run digest est incomplet (date de création absente) ; lance `nemo doctor` pour le diagnostiquer".to_owned())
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
                CoreError::Conflict("le manifeste du run digest déclare trop de sources ; lance `nemo doctor` pour le diagnostiquer".to_owned()).into()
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
            .ok_or_else(|| CoreError::Conflict("le manifeste du run digest est incomplet (identifiant de tâche absent) ; lance `nemo doctor` pour le diagnostiquer".to_owned()))?;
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
}

/// Refus quand une séance n'a aucun run digest à relire : la séance est nommée
/// (pas un identifiant de run) et la commande qui crée le digest est indiquée.
fn no_digest_run_error(session: &Session) -> AppError {
    AppError::Refused(format!(
        "aucun digest à relire pour la séance « {} » ; génère-le avec `nemo digest run`, ou consulte les runs existants avec `nemo digest runs list`",
        session.title
    ))
}
