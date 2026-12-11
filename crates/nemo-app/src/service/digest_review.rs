//! Revue, correction et adoption des éléments du Digest.

use super::*;

impl NemoApp {
    /// Cas d'usage typé de comparaison de deux runs Digest consécutifs d'une séance.
    #[tracing::instrument(skip_all, fields(operation = "digest.diff_runs"))]
    pub fn diff_digest_runs_use_case(
        &self,
        input: &crate::DiffDigestRunsInput,
    ) -> Result<ApplicationResult<DigestRunDiffOutcome>, AppError> {
        self.diff_digest_runs_with_previous(
            &input.run_reference,
            input.against_run_reference.as_deref(),
        )
        .map(ApplicationResult::ok)
    }

    /// Compare un run digest au précédent run réussi, ou à une base antérieure explicite de sa séance.
    ///
    /// Les éléments sont rapprochés uniquement par leur ID stable. Cette règle
    /// évite de présenter une similarité textuelle heuristique comme une identité
    /// sémantique. Les changements de couverture sont calculés depuis les preuves
    /// validées et les ressources présentes dans le manifeste de chaque run.
    pub fn diff_digest_runs(&self, run_reference: &str) -> Result<DigestRunDiffOutcome, AppError> {
        self.diff_digest_runs_with_previous(run_reference, None)
    }

    /// Compare un run à un run antérieur explicite, lorsqu'une base historique est choisie.
    /// Les deux runs doivent appartenir à la même séance et respecter l'ordre chronologique.
    fn diff_digest_runs_with_previous(
        &self,
        run_reference: &str,
        against_run_reference: Option<&str>,
    ) -> Result<DigestRunDiffOutcome, AppError> {
        let current = self.resolve_digest_run_location(run_reference)?;
        let previous = if let Some(reference) = against_run_reference {
            let previous = self.resolve_digest_run_location(reference)?;
            if previous.session_id != current.session_id {
                return Err(CoreError::Conflict(
                    "les deux runs digest comparés doivent appartenir à la même séance".to_owned(),
                )
                .into());
            }
            if previous.created_at > current.created_at
                || (previous.created_at == current.created_at && previous.run_id >= current.run_id)
            {
                return Err(CoreError::Conflict(
                    "le run de base doit être antérieur au run cible".to_owned(),
                )
                .into());
            }
            previous
        } else {
            self.find_previous_digest_run_location(&current)?
        };

        let (added_items, removed_items, changed_items, unchanged_items) =
            diff_digest_items(&previous.digest, &current.digest);
        let source_coverage = diff_digest_source_coverage(
            &previous.digest,
            &previous.source_ids,
            &current.digest,
            &current.source_ids,
        )?;

        Ok(DigestRunDiffOutcome {
            session_id: current.session_id.clone(),
            session_title: current.session.title.clone(),
            previous_run: digest_run_summary(&previous),
            current_run: digest_run_summary(&current),
            added_items,
            removed_items,
            changed_items,
            unchanged_items,
            source_coverage,
        })
    }

    /// Cas d'usage typé de lecture d'une revue Digest.
    #[tracing::instrument(skip_all, fields(operation = "digest.review.load"))]
    pub fn load_digest_review_use_case(
        &self,
        input: &crate::LoadDigestReviewInput,
    ) -> Result<ApplicationResult<DigestReviewDraft>, AppError> {
        self.load_digest_review(&input.run_reference).map(ApplicationResult::ok)
    }

    /// Charge un digest validé et son historique de revue, sans modifier le run IA.
    pub fn load_digest_review(&self, run_reference: &str) -> Result<DigestReviewDraft, AppError> {
        let location = self.resolve_digest_run_location(run_reference)?;
        let latest = self.load_latest_digest_review_snapshot(
            &location.run_directory,
            &location.run_id.to_string(),
            &location.digest_sha256,
            &location.digest,
        )?;
        let states =
            latest.as_ref().map(|loaded| loaded.snapshot.items.as_slice()).unwrap_or_default();
        let mut items = Vec::with_capacity(location.digest.items.len());
        let mut approved_count = 0_usize;
        let mut rejected_count = 0_usize;
        let mut pending_count = 0_usize;
        for item in &location.digest.items {
            let state = states.iter().find(|state| state.item_id == item.id);
            let review_state = state.map(|value| value.review_state.clone()).unwrap_or_else(|| {
                match item.review_state {
                    nemo_domain::digest::DigestReviewState::NeedsReview => {
                        "needs_review".to_owned()
                    }
                    nemo_domain::digest::DigestReviewState::Unsupported => "unsupported".to_owned(),
                }
            });
            let mut reviewed_item = item.clone();
            if let Some(content) = state.and_then(|value| value.content_override.as_ref()) {
                reviewed_item.content.clone_from(content);
            }
            if let Some(latex) = state.and_then(|value| value.latex_override.as_ref()) {
                reviewed_item.latex = Some(latex.clone());
            }
            if let Some(explanation) = state.and_then(|value| value.explanation_override.as_ref()) {
                reviewed_item.explanation = Some(explanation.clone());
            }
            match review_state.as_str() {
                "approved" => approved_count = approved_count.saturating_add(1),
                "rejected" => rejected_count = rejected_count.saturating_add(1),
                _ => pending_count = pending_count.saturating_add(1),
            }
            items.push(DigestReviewItem {
                item: reviewed_item,
                review_state,
                review_reason: state.and_then(|value| value.reason.clone()),
            });
        }
        Ok(DigestReviewDraft {
            run_id: location.run_id.to_string(),
            run_reference: location.run_id.short_ref(),
            session_id: location.session_id,
            session_title: location.session.title,
            digest_path: location.digest_path,
            review_revision: latest.as_ref().map(|value| value.snapshot.revision).unwrap_or(0),
            review_snapshot_path: latest.map(|value| value.relative_path),
            approved_count,
            rejected_count,
            pending_count,
            items,
        })
    }

    /// Cas d'usage typé de consultation du catalogue exportable d'une séance.
    #[tracing::instrument(skip_all, fields(operation = "digest.export.catalog"))]
    pub fn load_digest_export_catalog_use_case(
        &self,
        input: &crate::LoadDigestExportCatalogInput,
    ) -> Result<ApplicationResult<DigestExportCatalog>, AppError> {
        self.load_digest_export_catalog_with_resources(
            &input.session_reference,
            input.run_reference.as_deref(),
            &input.resource_references,
        )
        .map(ApplicationResult::ok)
    }

    /// Construit le catalogue PDF depuis le dernier run réussi d'une séance.
    pub fn load_digest_export_catalog(
        &self,
        session_reference: &str,
    ) -> Result<DigestExportCatalog, AppError> {
        self.load_digest_export_catalog_with_resources(session_reference, None, &[])
    }

    /// Construit le catalogue du run explicite ou du dernier run valide,
    /// limité aux ressources sélectionnées lorsqu'une liste est fournie.
    pub fn load_digest_export_catalog_with_resources(
        &self,
        session_reference: &str,
        run_reference: Option<&str>,
        resource_references: &[String],
    ) -> Result<DigestExportCatalog, AppError> {
        let session = self.resolve_session(session_reference)?;
        let location = resolve_digest_export_run(self, &session, run_reference)?;
        let review = self.load_digest_review(&location.run_id.to_string())?;
        let selected_resources =
            resolve_digest_export_resources(self, &location, resource_references)?;
        let reviewed_items = select_reviewed_items_by_resources(
            export_reviewed_items(&review)?,
            &selected_resources,
        );
        Ok(DigestExportCatalog {
            run_reference: review.run_reference,
            session_id: review.session_id,
            session_title: review.session_title,
            review_revision: review.review_revision,
            catalog: ElementCatalog::from_reviewed_items(&reviewed_items),
        })
    }

    /// Cas d'usage typé de construction du document Digest approuvé.
    #[tracing::instrument(skip_all, fields(operation = "digest.export.build"))]
    pub fn build_digest_export_document_use_case(
        &self,
        input: &crate::BuildDigestExportDocumentInput,
    ) -> Result<ApplicationResult<nemo_export::ApprovedDigestDocument>, AppError> {
        self.build_digest_export_document_with_resources(
            &input.session_reference,
            input.run_reference.as_deref(),
            &input.resource_references,
            &input.options,
        )
        .map(ApplicationResult::ok)
    }

    /// Construit le modèle normalisé du dernier run réussi d'une séance.
    pub fn build_digest_export_document(
        &self,
        session_reference: &str,
        options: &nemo_export::SelectionOptions,
    ) -> Result<nemo_export::ApprovedDigestDocument, AppError> {
        self.build_digest_export_document_with_resources(session_reference, None, &[], options)
    }

    /// Construit un document depuis le run explicite ou le dernier run valide,
    /// en limitant les preuves et les éléments aux ressources sélectionnées.
    pub fn build_digest_export_document_with_resources(
        &self,
        session_reference: &str,
        run_reference: Option<&str>,
        resource_references: &[String],
        options: &nemo_export::SelectionOptions,
    ) -> Result<nemo_export::ApprovedDigestDocument, AppError> {
        let session = self.resolve_session(session_reference)?;
        let location = resolve_digest_export_run(self, &session, run_reference)?;
        let review = self.load_digest_review(&location.run_id.to_string())?;
        let selected_resources =
            resolve_digest_export_resources(self, &location, resource_references)?;
        let reviewed_items = select_reviewed_items_by_resources(
            export_reviewed_items(&review)?,
            &selected_resources,
        );
        let metadata = nemo_export::DocumentMetadata {
            title: location.session.title.clone(),
            course_title: Some(location.course.name.clone()),
            session_title: Some(location.session.title.clone()),
            session_date: Some(location.session.session_date.to_string()),
            digest_run_ref: review.run_reference,
            digest_schema_version: location.digest.schema_version,
            review_revision: review.review_revision,
        };
        let mut document =
            nemo_export::ApprovedDigestDocument::build(metadata, &reviewed_items, options)?;
        let resource_titles = self
            .repository
            .list_materials(Some(location.course.id))?
            .into_iter()
            .map(|material| (material.id.to_string(), material.original_name))
            .collect::<BTreeMap<_, _>>();
        for evidence in document
            .sections
            .iter_mut()
            .flat_map(|section| &mut section.items)
            .flat_map(|item| &mut item.evidence)
        {
            if let Some(title) = resource_titles.get(&evidence.resource_id) {
                evidence.resource_title = Some(title.clone());
            }
        }
        Ok(document)
    }

    /// Cas d'usage typé d'une décision humaine sur un élément de digest.
    #[tracing::instrument(skip_all, fields(operation = "digest.review_item"))]
    pub fn review_digest_item_use_case(
        &self,
        input: &crate::ReviewDigestItemInput,
    ) -> Result<ApplicationResult<DigestReviewOutcome>, AppError> {
        let decision = match input.decision {
            crate::DigestReviewAction::Approve => DigestReviewDecision::Approve,
            crate::DigestReviewAction::Reject => DigestReviewDecision::Reject,
        };
        self.review_digest_item(
            &input.run_reference,
            &input.item_id,
            decision,
            input.reason.as_deref(),
        )
        .map(ApplicationResult::ok)
    }

    /// Approuve ou rejette un élément avec une nouvelle révision immuable de revue.
    pub fn review_digest_item(
        &self,
        run_reference: &str,
        item_id: &str,
        decision: DigestReviewDecision,
        reason: Option<&str>,
    ) -> Result<DigestReviewOutcome, AppError> {
        let location = self.resolve_digest_run_location(run_reference)?;
        let item =
            location.digest.items.iter().find(|item| item.id == item_id).ok_or_else(|| {
                CoreError::NotFound { entity: "élément de digest", reference: item_id.to_owned() }
            })?;
        let (review_state, action, normalized_reason) = match decision {
            DigestReviewDecision::Approve => ("approved", "approve", None),
            DigestReviewDecision::Reject => {
                let reason = reason.unwrap_or(DEFAULT_DIGEST_REVIEW_REJECTION_REASON).trim();
                if reason.is_empty()
                    || reason.chars().count() > MAX_DIGEST_REVIEW_REASON_CHARS
                    || reason.chars().any(char::is_control)
                {
                    return Err(CoreError::Conflict(format!(
                        "le motif de rejet doit contenir entre 1 et {MAX_DIGEST_REVIEW_REASON_CHARS} caractères sans caractères de contrôle"
                    )).into());
                }
                ("rejected", "reject", Some(reason.to_owned()))
            }
        };
        let latest = self.load_latest_digest_review_snapshot(
            &location.run_directory,
            &location.run_id.to_string(),
            &location.digest_sha256,
            &location.digest,
        )?;
        let mut states =
            latest.as_ref().map(|loaded| loaded.snapshot.items.clone()).unwrap_or_default();
        let existing = states.iter_mut().find(|state| state.item_id == item.id);
        if existing.as_ref().is_some_and(|state| state.review_state == review_state) {
            return Err(CoreError::Conflict(format!(
                "l'élément `{}` est déjà `{review_state}`",
                item.id
            ))
            .into());
        }
        let now = Utc::now().to_rfc3339();
        if let Some(state) = existing {
            state.review_state = review_state.to_owned();
            state.reason = normalized_reason;
            state.last_action = action.to_owned();
            state.updated_at = now;
        } else {
            states.push(StoredDigestReviewItem {
                item_id: item.id.clone(),
                review_state: review_state.to_owned(),
                content_override: None,
                latex_override: None,
                explanation_override: None,
                reason: normalized_reason,
                last_action: action.to_owned(),
                updated_at: now,
            });
        }
        states.sort_by(|left, right| left.item_id.cmp(&right.item_id));
        let saved = self.persist_digest_review_snapshot(&location, latest, states)?;
        Ok(DigestReviewOutcome {
            run_reference: location.run_id.short_ref(),
            session_id: location.session_id.clone(),
            item_id: item.id.clone(),
            review_state: review_state.to_owned(),
            review_revision: saved.snapshot.revision,
            snapshot_path: saved.relative_path,
        })
    }

    /// Cas d'usage typé de correction versionnée d'un élément de digest.
    #[tracing::instrument(skip_all, fields(operation = "digest.edit_item"))]
    pub fn edit_digest_item_use_case(
        &self,
        input: &crate::EditDigestItemInput,
    ) -> Result<ApplicationResult<DigestReviewOutcome>, AppError> {
        self.edit_digest_item_fields(
            &input.run_reference,
            &input.item_id,
            input.content.as_deref(),
            input.latex.as_deref(),
            input.explanation.as_deref(),
        )
        .map(ApplicationResult::ok)
    }

    /// Corrige le contenu, le LaTeX et/ou l'explication ; toute correction repasse en revue.
    pub fn edit_digest_item_fields(
        &self,
        run_reference: &str,
        item_id: &str,
        content: Option<&str>,
        latex: Option<&str>,
        explanation: Option<&str>,
    ) -> Result<DigestReviewOutcome, AppError> {
        if content.is_none() && latex.is_none() && explanation.is_none() {
            return Err(CoreError::Conflict(
                "indique au moins un champ à corriger : --content, --latex ou --explanation"
                    .to_owned(),
            )
            .into());
        }
        let content = content.map(str::trim);
        let latex = latex.map(str::trim);
        let explanation = explanation.map(str::trim);
        if content.is_some_and(|value| {
            value.is_empty()
                || value.chars().count() > MAX_DIGEST_REVIEW_CONTENT_CHARS
                || value.chars().any(|character| {
                    character.is_control() && !matches!(character, '\n' | '\r' | '\t')
                })
        }) {
            return Err(CoreError::Conflict(format!(
                "le contenu corrigé doit contenir entre 1 et {MAX_DIGEST_REVIEW_CONTENT_CHARS} caractères sans caractères de contrôle"
            )).into());
        }
        if latex.is_some_and(|value| {
            value.is_empty()
                || value.chars().count() > 20_000
                || value.chars().any(|character| {
                    character.is_control() && !matches!(character, '\n' | '\r' | '\t')
                })
        }) {
            return Err(CoreError::Conflict("le LaTeX corrigé doit contenir entre 1 et 20000 caractères sans caractères de contrôle".to_owned()).into());
        }
        if explanation.is_some_and(|value| {
            value.is_empty()
                || value.chars().count() > 20_000
                || value.chars().any(|character| {
                    character.is_control() && !matches!(character, '\n' | '\r' | '\t')
                })
        }) {
            return Err(CoreError::Conflict("l'explication corrigée doit contenir entre 1 et 20000 caractères sans caractères de contrôle".to_owned()).into());
        }
        let location = self.resolve_digest_run_location(run_reference)?;
        let item =
            location.digest.items.iter().find(|item| item.id == item_id).ok_or_else(|| {
                CoreError::NotFound { entity: "élément de digest", reference: item_id.to_owned() }
            })?;
        let latest = self.load_latest_digest_review_snapshot(
            &location.run_directory,
            &location.run_id.to_string(),
            &location.digest_sha256,
            &location.digest,
        )?;
        let mut states =
            latest.as_ref().map(|loaded| loaded.snapshot.items.clone()).unwrap_or_default();
        let now = Utc::now().to_rfc3339();
        if let Some(state) = states.iter_mut().find(|state| state.item_id == item.id) {
            let unchanged = state.review_state == "needs_review"
                && content.is_none_or(|value| state.content_override.as_deref() == Some(value))
                && latex.is_none_or(|value| state.latex_override.as_deref() == Some(value))
                && explanation
                    .is_none_or(|value| state.explanation_override.as_deref() == Some(value));
            if unchanged {
                return Err(CoreError::Conflict(
                    "les corrections indiquées sont déjà enregistrées et attendent une approbation"
                        .to_owned(),
                )
                .into());
            }
            if let Some(value) = content {
                state.content_override = Some(value.to_owned());
            }
            if let Some(value) = latex {
                state.latex_override = Some(value.to_owned());
            }
            if let Some(value) = explanation {
                state.explanation_override = Some(value.to_owned());
            }
            state.review_state = "needs_review".to_owned();
            state.reason = None;
            state.last_action = "edit".to_owned();
            state.updated_at = now;
        } else {
            states.push(StoredDigestReviewItem {
                item_id: item.id.clone(),
                review_state: "needs_review".to_owned(),
                content_override: content.map(str::to_owned),
                latex_override: latex.map(str::to_owned),
                explanation_override: explanation.map(str::to_owned),
                reason: None,
                last_action: "edit".to_owned(),
                updated_at: now,
            });
        }
        states.sort_by(|left, right| left.item_id.cmp(&right.item_id));
        let saved = self.persist_digest_review_snapshot(&location, latest, states)?;
        Ok(DigestReviewOutcome {
            run_reference: location.run_id.short_ref(),
            session_id: location.session_id.clone(),
            item_id: item.id.clone(),
            review_state: "needs_review".to_owned(),
            review_revision: saved.snapshot.revision,
            snapshot_path: saved.relative_path,
        })
    }

    /// Raccourci source-compatible pour corriger uniquement le contenu textuel.
    pub fn edit_digest_item_content(
        &self,
        run_reference: &str,
        item_id: &str,
        content: &str,
    ) -> Result<DigestReviewOutcome, AppError> {
        self.edit_digest_item_fields(run_reference, item_id, Some(content), None, None)
    }

    /// Exporte uniquement les éléments explicitement approuvés en une note versionnée.
    /// Un fichier préexistant n'est jamais remplacé, même si le contenu est identique.
    /// Cas d'usage typé d'adoption des notes approuvées d'un run.
    #[tracing::instrument(skip_all, fields(operation = "digest.adopt_notes"))]
    pub fn adopt_digest_notes_use_case(
        &self,
        input: &crate::AdoptDigestNotesInput,
    ) -> Result<ApplicationResult<DigestNotesAdoptionOutcome>, AppError> {
        self.adopt_digest_notes(&input.run_reference).map(ApplicationResult::ok)
    }

    pub fn adopt_digest_notes(
        &self,
        run_reference: &str,
    ) -> Result<DigestNotesAdoptionOutcome, AppError> {
        let _guard = nemo_shutdown::protect("adoption des notes du digest");
        let location = self.resolve_digest_run_location(run_reference)?;
        let review = self.load_digest_review(run_reference)?;
        let approved =
            review.items.iter().filter(|item| item.review_state == "approved").collect::<Vec<_>>();
        if approved.is_empty() {
            return Err(CoreError::Conflict(
                "aucun élément approuvé à adopter ; utilise `nemo review <run> approve <item-id>` après revue".to_owned()
            ).into());
        }
        let review_revision = review.review_revision;
        if review_revision == 0 {
            return Err(CoreError::Conflict(
                "aucune décision humaine n'a été enregistrée".to_owned(),
            )
            .into());
        }
        let year_segment = safe_path_segment(&location.year.label);
        let course_segment = format!(
            "{}_{}",
            location.course.id.short_ref(),
            safe_path_segment(&location.course.slug)
        );
        let session_segment =
            format!("{}_{}", location.session.session_date, location.session.id.short_ref());
        let notes_directory = PathBuf::from("academic-years")
            .join(year_segment)
            .join("courses")
            .join(course_segment)
            .join("sessions")
            .join(session_segment)
            .join("notes");
        let note_filename =
            format!("digest-{}-r{:06}.md", location.run_id.short_ref(), review_revision);
        let note_relative = notes_directory.join(note_filename);
        let markdown = render_approved_digest_markdown(
            &location.session,
            &location.course,
            &location.year,
            &location.run_id.to_string(),
            review_revision,
            &approved,
        );
        if markdown.len() > MAX_ADOPTED_NOTES_BYTES {
            return Err(CoreError::Conflict(format!(
                "la note générée dépasse la limite d'indexation de {} Mio ; réduis le nombre d'éléments approuvés",
                MAX_ADOPTED_NOTES_BYTES / (1024 * 1024),
            )).into());
        }
        self.vault.ensure_directory(&notes_directory)?;
        let note_absolute = self.vault.resolve_relative(&note_relative)?;
        let created = match fs::symlink_metadata(&note_absolute) {
            Ok(metadata) if metadata.is_file() && !metadata.file_type().is_symlink() => {
                let existing =
                    read_regular_file_limited(&note_absolute, MAX_DIGEST_REVIEW_ARTIFACT_BYTES)?;
                if existing != markdown.as_bytes() {
                    return Err(CoreError::Conflict(
                        "la note de cette révision existe déjà avec un contenu différent ; elle ne sera pas écrasée".to_owned(),
                    ).into());
                }
                false
            }
            Ok(_) => {
                return Err(CoreError::Conflict(
                    "la destination de la note existe mais n'est pas un fichier régulier"
                        .to_owned(),
                )
                .into());
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                self.write_new_digest_artifact(&note_relative, markdown.as_bytes())?;
                true
            }
            Err(error) => {
                return Err(CoreError::Persistence(format!(
                    "inspection de la note adoptée : {error}"
                ))
                .into());
            }
        };
        let fingerprint = match Vault::fingerprint_file(&note_absolute) {
            Ok(value) => value,
            Err(error) => {
                if created {
                    let _ = self.vault.remove_file(&note_relative);
                }
                return Err(error.into());
            }
        };
        let title = format!("{} — notes approuvées", location.session.title);
        let target_id = format!("{}:r{review_revision}", location.run_id);
        if let Err(error) =
            self.search_repository.index_document("note", &target_id, &title, &markdown)
        {
            if created {
                let _ = self.vault.remove_file(&note_relative);
            }
            return Err(error.into());
        }
        Ok(DigestNotesAdoptionOutcome {
            run_reference: location.run_id.short_ref(),
            session_id: location.session_id,
            review_revision,
            approved_items: approved.len(),
            path: note_relative.to_string_lossy().replace('\\', "/"),
            sha256: fingerprint.sha256,
        })
    }
}

/// Résout un run explicite ou le dernier run valide de la séance.
fn resolve_digest_export_run(
    app: &NemoApp,
    session: &super::Session,
    run_reference: Option<&str>,
) -> Result<super::DigestRunLocation, AppError> {
    match run_reference {
        Some(reference) => {
            let location = app.resolve_digest_run_location(reference)?;
            if location.session.id != session.id {
                return Err(CoreError::NotFound {
                    entity: "run digest dans cette séance",
                    reference: reference.to_owned(),
                }
                .into());
            }
            Ok(location)
        }
        None => app.find_latest_digest_run_location(session),
    }
}

/// Résout les références de ressources et s'assure qu'elles appartiennent
/// toutes au cours et au run Digest sélectionnés. Un filtre vide signifie
/// l'ensemble des sources du run.
fn resolve_digest_export_resources(
    app: &NemoApp,
    location: &super::DigestRunLocation,
    resource_references: &[String],
) -> Result<HashSet<String>, AppError> {
    if resource_references.len() > MAX_MATERIAL_FILTER_SIZE {
        return Err(CoreError::Conflict(format!(
            "la sélection est limitée à {MAX_MATERIAL_FILTER_SIZE} ressources"
        ))
        .into());
    }
    let mut selected = HashSet::with_capacity(resource_references.len());
    for reference in resource_references {
        let material = app.resolve_material(reference)?;
        if material.course_id != location.course.id {
            return Err(CoreError::Conflict(format!(
                "la ressource `{reference}` n'appartient pas au cours de la séance"
            ))
            .into());
        }
        let material_id = material.id.to_string();
        if !location.source_ids.iter().any(|source_id| source_id == &material_id) {
            return Err(CoreError::Conflict(format!(
                "la ressource `{reference}` ne fait pas partie du run Digest {}",
                location.run_id.short_ref()
            ))
            .into());
        }
        if !selected.insert(material_id) {
            return Err(CoreError::Conflict(format!(
                "la ressource `{reference}` apparaît plusieurs fois dans la sélection"
            ))
            .into());
        }
    }
    Ok(selected)
}

fn select_reviewed_items_by_resources(
    mut items: Vec<ReviewedDigestItem>,
    selected_resources: &HashSet<String>,
) -> Vec<ReviewedDigestItem> {
    if selected_resources.is_empty() {
        return items;
    }
    for reviewed in &mut items {
        reviewed
            .item
            .evidence
            .retain(|evidence| selected_resources.contains(&evidence.resource_id));
    }
    items.retain(|reviewed| !reviewed.item.evidence.is_empty());
    items
}
