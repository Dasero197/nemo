use super::*;
use nemo_domain::{PageRanges, PageSelection};

impl MaterialRepository for SqliteStore {
    fn set_material_sensitive(&self, id: MaterialId, sensitive: bool) -> CoreResult<bool> {
        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        let changed = connection.execute(
            "UPDATE materials SET sensitive=?1 WHERE sha256=(SELECT sha256 FROM materials WHERE id=?2)",
            params![sensitive, id.to_string()],
        ).map_err(map_sql_error)?;
        Ok(changed > 0)
    }

    fn set_material_original_removed(&self, id: MaterialId, removed: bool) -> CoreResult<bool> {
        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        let changed = connection
            .execute(
                "UPDATE materials SET original_removed=?1 WHERE id=?2",
                params![removed, id.to_string()],
            )
            .map_err(map_sql_error)?;
        Ok(changed > 0)
    }

    fn find_material_by_hash(
        &self,
        course_id: CourseId,
        sha256: &str,
    ) -> CoreResult<Option<Material>> {
        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        connection
            .query_row(
                "SELECT id,course_id,source_kind,media_kind,original_name,stored_path,sha256,size_bytes,metadata_json,created_at,archived_at,sensitive,original_removed
                 FROM materials WHERE course_id=?1 AND sha256=?2",
                params![course_id.to_string(), sha256.to_ascii_lowercase()],
                row_to_material,
            )
            .optional()
            .map_err(map_sql_error)
    }

    fn get_material(&self, id: MaterialId) -> CoreResult<Option<Material>> {
        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        connection
            .query_row(
                "SELECT id,course_id,source_kind,media_kind,original_name,stored_path,sha256,size_bytes,metadata_json,created_at,archived_at,sensitive,original_removed
                 FROM materials WHERE id=?1 AND archived_at IS NULL",
                params![id.to_string()],
                row_to_material,
            )
            .optional()
            .map_err(map_sql_error)
    }

    fn list_materials(&self, course_id: Option<CourseId>) -> CoreResult<Vec<Material>> {
        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        let mut statement = connection.prepare(
            "SELECT id,course_id,source_kind,media_kind,original_name,stored_path,sha256,size_bytes,metadata_json,created_at,archived_at,sensitive,original_removed
             FROM materials WHERE archived_at IS NULL AND (?1 IS NULL OR course_id=?1)
             ORDER BY created_at DESC,id DESC",
        ).map_err(map_sql_error)?;
        collect_rows(
            statement
                .query_map(params![course_id.map(|value| value.to_string())], row_to_material)
                .map_err(map_sql_error)?,
        )
    }

    fn list_archived_materials(
        &self,
        course_id: Option<CourseId>,
        session_id: Option<SessionId>,
    ) -> CoreResult<Vec<Material>> {
        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        let mut statement = connection.prepare(
            "SELECT m.id,m.course_id,m.source_kind,m.media_kind,m.original_name,m.stored_path,m.sha256,m.size_bytes,m.metadata_json,m.created_at,m.archived_at,m.sensitive,m.original_removed
             FROM materials m
             WHERE m.archived_at IS NOT NULL
               AND (?1 IS NULL OR m.course_id=?1)
               AND (?2 IS NULL OR EXISTS(
                   SELECT 1 FROM session_materials sm
                   WHERE sm.material_id=m.id AND sm.session_id=?2
               ))
             ORDER BY m.archived_at DESC,m.created_at DESC,m.id DESC",
        ).map_err(map_sql_error)?;
        collect_rows(
            statement
                .query_map(
                    params![
                        course_id.map(|value| value.to_string()),
                        session_id.map(|value| value.to_string()),
                    ],
                    row_to_material,
                )
                .map_err(map_sql_error)?,
        )
    }

    fn list_session_materials(&self, session_id: SessionId) -> CoreResult<Vec<Material>> {
        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        let mut statement = connection.prepare(
            "SELECT m.id,m.course_id,m.source_kind,m.media_kind,m.original_name,m.stored_path,m.sha256,m.size_bytes,m.metadata_json,m.created_at,m.archived_at,m.sensitive,m.original_removed
             FROM materials m JOIN session_materials sm ON sm.material_id=m.id
             WHERE sm.session_id=?1 AND m.archived_at IS NULL ORDER BY sm.linked_at DESC,m.id",
        ).map_err(map_sql_error)?;
        collect_rows(
            statement
                .query_map(params![session_id.to_string()], row_to_material)
                .map_err(map_sql_error)?,
        )
    }

    fn list_session_material_page_ranges(
        &self,
        session_id: SessionId,
    ) -> CoreResult<Vec<(MaterialId, PageRanges)>> {
        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        let mut statement = connection
            .prepare(
                "SELECT material_id,page_ranges FROM session_materials
                 WHERE session_id=?1 AND page_ranges IS NOT NULL ORDER BY material_id",
            )
            .map_err(map_sql_error)?;
        let rows = statement
            .query_map(params![session_id.to_string()], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(map_sql_error)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(map_sql_error)?;
        rows.into_iter()
            .map(|(material_id, ranges)| {
                let ranges = ranges.parse::<PageRanges>().map_err(|error| {
                    CoreError::Persistence(format!(
                        "portion de pages invalide pour la ressource {material_id} : {error}"
                    ))
                })?;
                Ok((parse_id::<MaterialId>(&material_id)?, ranges))
            })
            .collect()
    }

    fn list_material_session_page_ranges(
        &self,
        material_id: MaterialId,
    ) -> CoreResult<Vec<(SessionId, Option<PageRanges>)>> {
        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        let mut statement = connection
            .prepare(
                "SELECT sm.session_id,sm.page_ranges FROM session_materials sm
                 JOIN sessions s ON s.id=sm.session_id
                 WHERE sm.material_id=?1 AND s.status<>'archived' ORDER BY sm.session_id",
            )
            .map_err(map_sql_error)?;
        let rows = statement
            .query_map(params![material_id.to_string()], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
            })
            .map_err(map_sql_error)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(map_sql_error)?;
        rows.into_iter()
            .map(|(session_id, ranges)| {
                let ranges = ranges.map(|value| value.parse::<PageRanges>()).transpose().map_err(
                    |error| {
                        CoreError::Persistence(format!(
                            "portion de pages invalide pour la séance {session_id} : {error}"
                        ))
                    },
                )?;
                Ok((parse_id::<SessionId>(&session_id)?, ranges))
            })
            .collect()
    }

    fn register_material(
        &self,
        material: &Material,
        session_id: Option<SessionId>,
        pages: Option<&PageSelection>,
    ) -> CoreResult<MaterialRegistration> {
        let mut connection = self.lock_store().map_err(CoreError::Persistence)?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sql_error)?;

        // Dernier rempart : seul un cours en cours accepte une source (nouvelle ou réactivée).
        let course_status = transaction
            .query_row(
                "SELECT status FROM courses WHERE id=?1",
                params![material.course_id.to_string()],
                |row| row.get::<_, String>(0),
            )
            .optional()
            .map_err(map_sql_error)?;
        match course_status.as_deref() {
            Some("active") => {}
            Some("ended") => {
                return Err(CoreError::Conflict(
                    "le cours est terminé : sa liste de documents est figée ; rouvre-le avec `nemo course reopen <cours>`".to_owned(),
                ));
            }
            Some(_) => {
                return Err(CoreError::Conflict(
                    "le cours est archivé : on ne peut pas y importer ; rouvre-le avec `nemo course reopen <cours>`".to_owned(),
                ));
            }
            None => {
                return Err(CoreError::NotFound {
                    entity: "cours",
                    reference: material.course_id.to_string(),
                });
            }
        }

        let existing = transaction
            .query_row(
                "SELECT id,course_id,source_kind,media_kind,original_name,stored_path,sha256,size_bytes,metadata_json,created_at,archived_at,sensitive,original_removed
                 FROM materials WHERE course_id=?1 AND sha256=?2",
                params![material.course_id.to_string(), material.sha256],
                row_to_material,
            )
            .optional()
            .map_err(map_sql_error)?;

        let (registered, created) = if let Some(existing) = existing {
            if existing.archived_at.is_some() {
                transaction
                    .execute(
                        "UPDATE materials
                     SET source_kind=?1,media_kind=?2,original_name=?3,stored_path=?4,
                         size_bytes=?5,metadata_json=?6,archived_at=NULL
                     WHERE id=?7 AND archived_at IS NOT NULL",
                        params![
                            material.source_kind.as_str(),
                            material.media_kind.as_str(),
                            material.original_name,
                            material.stored_path,
                            i64::try_from(material.size_bytes).map_err(|_| CoreError::Conflict(
                                "la taille de la ressource dépasse les limites de la base ; lance `nemo doctor` pour le diagnostiquer".to_owned()
                            ))?,
                            serde_json::to_string(&material.metadata)
                                .map_err(|error| CoreError::Persistence(error.to_string()))?,
                            existing.id.to_string(),
                        ],
                    )
                    .map_err(map_sql_error)?;
                transaction
                    .execute(
                        "UPDATE sessions SET status='sources_added',updated_at=?1
                         WHERE status='new' AND id IN (
                             SELECT session_id FROM session_materials WHERE material_id=?2
                         )",
                        params![Utc::now().to_rfc3339(), existing.id.to_string()],
                    )
                    .map_err(map_sql_error)?;
                let restored = transaction.query_row(
                    "SELECT id,course_id,source_kind,media_kind,original_name,stored_path,sha256,size_bytes,metadata_json,created_at,archived_at,sensitive,original_removed
                     FROM materials WHERE id=?1 AND archived_at IS NULL",
                    params![existing.id.to_string()],
                    row_to_material,
                ).map_err(map_sql_error)?;
                (restored, true)
            } else {
                (existing, false)
            }
        } else {
            transaction.execute(
                "INSERT INTO materials(id,course_id,source_kind,media_kind,original_name,stored_path,sha256,size_bytes,metadata_json,created_at,sensitive)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,COALESCE((SELECT MAX(sensitive) FROM materials WHERE sha256=?7),0))",
                params![
                    material.id.to_string(),
                    material.course_id.to_string(),
                    material.source_kind.as_str(),
                    material.media_kind.as_str(),
                    material.original_name,
                    material.stored_path,
                    material.sha256,
                    i64::try_from(material.size_bytes).map_err(|_| CoreError::Conflict("la taille de la ressource dépasse les limites de la base ; lance `nemo doctor` pour le diagnostiquer".to_owned()))?,
                    serde_json::to_string(&material.metadata).map_err(|error| CoreError::Persistence(error.to_string()))?,
                    material.created_at.to_rfc3339(),
                ],
            ).map_err(map_sql_error)?;
            let inserted = transaction
                .query_row(
                    "SELECT id,course_id,source_kind,media_kind,original_name,stored_path,sha256,size_bytes,metadata_json,created_at,archived_at,sensitive,original_removed
                     FROM materials WHERE id=?1",
                    params![material.id.to_string()],
                    row_to_material,
                )
                .map_err(map_sql_error)?;
            (inserted, true)
        };

        let link = if let Some(session_id) = session_id {
            link_material_in_transaction(
                &transaction,
                registered.course_id,
                registered.id,
                session_id,
                pages,
            )?
        } else {
            LinkChange::Unchanged
        };
        transaction.commit().map_err(map_sql_error)?;
        Ok(MaterialRegistration {
            material: registered,
            created,
            session_linked: link == LinkChange::Created,
            session_pages_updated: link == LinkChange::PagesUpdated,
        })
    }

    fn link_material_to_sessions(
        &self,
        material_id: MaterialId,
        session_ids: &[SessionId],
        pages: Option<&PageSelection>,
    ) -> CoreResult<MaterialLinkChanges> {
        let mut connection = self.lock_store().map_err(CoreError::Persistence)?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sql_error)?;
        let course_id = transaction
            .query_row(
                "SELECT course_id FROM materials WHERE id=?1 AND archived_at IS NULL",
                params![material_id.to_string()],
                |row| row.get::<_, String>(0),
            )
            .optional()
            .map_err(map_sql_error)?
            .ok_or_else(|| CoreError::NotFound {
                entity: "ressource",
                reference: material_id.to_string(),
            })?;
        let course_id = parse_id::<CourseId>(&course_id)?;
        let mut changes = MaterialLinkChanges::default();
        for session_id in session_ids {
            match link_material_in_transaction(
                &transaction,
                course_id,
                material_id,
                *session_id,
                pages,
            )? {
                LinkChange::Created => changes.created += 1,
                LinkChange::PagesUpdated => changes.pages_updated += 1,
                LinkChange::Unchanged => {}
            }
        }
        transaction.commit().map_err(map_sql_error)?;
        Ok(changes)
    }

    fn unlink_material_from_session(
        &self,
        material_id: MaterialId,
        session_id: SessionId,
    ) -> CoreResult<()> {
        let mut connection = self.lock_store().map_err(CoreError::Persistence)?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sql_error)?;
        let changed = transaction
            .execute(
                "DELETE FROM session_materials WHERE material_id=?1 AND session_id=?2",
                params![material_id.to_string(), session_id.to_string()],
            )
            .map_err(map_sql_error)?;
        if changed == 0 {
            return Err(CoreError::NotFound {
                entity: "association ressource-séance",
                reference: format!("{} -> {}", material_id, session_id),
            });
        }
        transaction
            .execute(
                "UPDATE sessions SET status='new',updated_at=?1
             WHERE id=?2 AND status='sources_added'
               AND NOT EXISTS(SELECT 1 FROM session_materials WHERE session_id=?2)",
                params![Utc::now().to_rfc3339(), session_id.to_string()],
            )
            .map_err(map_sql_error)?;
        transaction.commit().map_err(map_sql_error)?;
        Ok(())
    }

    fn refresh_material_fingerprint(
        &self,
        material_id: MaterialId,
        sha256: &str,
        size_bytes: u64,
    ) -> CoreResult<()> {
        let mut connection = self.lock_store().map_err(CoreError::Persistence)?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sql_error)?;
        let id = material_id.to_string();
        let course_id = transaction
            .query_row(
                "SELECT course_id FROM materials WHERE id=?1 AND archived_at IS NULL",
                params![&id],
                |row| row.get::<_, String>(0),
            )
            .optional()
            .map_err(map_sql_error)?
            .ok_or_else(|| CoreError::NotFound { entity: "ressource", reference: id.clone() })?;
        let active_job = transaction
            .query_row(
                "SELECT p.id, p.job_type FROM processing_jobs p
                    WHERE p.state IN ('queued','running')
                      AND p.target_type IN ('material','resource') AND p.target_id=?1
                 ORDER BY p.created_at, p.id LIMIT 1",
                params![&id],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
            )
            .optional()
            .map_err(map_sql_error)?;
        if let Some((job_id, job_type)) = active_job {
            return Err(CoreError::Conflict(format!(
                "la ressource possède un traitement en cours (job {job_id}, {job_type}) ; attends sa fin ou, s'il a été interrompu brutalement, annule-le avec `nemo jobs cancel {job_id}`"
            )));
        }
        let sha256 = sha256.to_ascii_lowercase();
        let twin = transaction
            .query_row(
                "SELECT id,original_name,archived_at IS NOT NULL FROM materials
                 WHERE course_id=?1 AND sha256=?2 AND id<>?3",
                params![course_id, &sha256, &id],
                |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, bool>(2)?))
                },
            )
            .optional()
            .map_err(map_sql_error)?;
        if let Some((twin_id, twin_name, archived)) = twin {
            let reference = nemo_domain::short_ref_from_str(&twin_id).unwrap_or(twin_id);
            return Err(CoreError::Conflict(if archived {
                format!(
                    "ce contenu est déjà celui de la ressource archivée « {twin_name} » ({reference}) du même cours ; importe le fichier avec `nemo ingest add <fichier> --source <type>` pour la rétablir"
                )
            } else {
                format!(
                    "ce contenu est déjà celui de « {twin_name} » ({reference}) dans le même cours ; retire l'un des deux documents avec `nemo doc remove`"
                )
            }));
        }
        transaction
            .execute(
                "UPDATE materials SET sha256=?1,size_bytes=?2 WHERE id=?3",
                params![
                    &sha256,
                    i64::try_from(size_bytes).map_err(|_| CoreError::Conflict(
                        "la taille de la ressource dépasse les limites de la base ; lance `nemo doctor` pour le diagnostiquer".to_owned()
                    ))?,
                    &id
                ],
            )
            .map_err(map_sql_error)?;
        search::delete_run_documents(&transaction, "extraction", &id, None)?;
        transaction.commit().map_err(map_sql_error)
    }

    fn archive_material(
        &self,
        material_id: MaterialId,
        archived_at: &chrono::DateTime<chrono::Utc>,
    ) -> CoreResult<bool> {
        let mut connection = self.lock_store().map_err(CoreError::Persistence)?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sql_error)?;
        let id = material_id.to_string();
        let exists = transaction
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM materials WHERE id=?1 AND archived_at IS NULL)",
                params![&id],
                |row| row.get::<_, bool>(0),
            )
            .map_err(map_sql_error)?;
        if !exists {
            return Ok(false);
        }

        // Le job est nommé : après un arrêt brutal (OOM, coupure), il reste `running` et
        // seul `nemo jobs cancel` le libère.
        let active_job = transaction
            .query_row(
                "SELECT p.id, p.job_type FROM processing_jobs p
                    WHERE p.state IN ('queued','running')
                      AND (
                          (p.target_type IN ('material','resource') AND p.target_id=?1)
                          OR (p.target_type='session' AND p.target_id IN (
                              SELECT sm.session_id FROM session_materials sm WHERE sm.material_id=?1
                          ))
                      )
                 ORDER BY p.created_at, p.id LIMIT 1",
                params![&id],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
            )
            .optional()
            .map_err(map_sql_error)?;
        if let Some((job_id, job_type)) = active_job {
            return Err(CoreError::Conflict(format!(
                "la ressource ou une séance liée possède un traitement en cours (job {job_id}, {job_type}) ; attends sa fin ou, s'il a été interrompu brutalement, annule-le avec `nemo jobs cancel {job_id}` avant le retrait"
            )));
        }

        let session_ids = transaction
            .prepare("SELECT session_id FROM session_materials WHERE material_id=?1")
            .map_err(map_sql_error)?
            .query_map(params![&id], |row| row.get::<_, String>(0))
            .map_err(map_sql_error)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(map_sql_error)?;

        // Les preuves, associations, topics, jobs et runs restent liés à la ressource tombstone.
        // Seule sa projection de recherche active est retirée.
        transaction
            .execute(
                "DELETE FROM search_documents WHERE target_type='material' AND target_id=?1",
                params![&id],
            )
            .map_err(map_sql_error)?;

        let changed = transaction
            .execute(
                "UPDATE materials SET archived_at=?1 WHERE id=?2 AND archived_at IS NULL",
                params![archived_at.to_rfc3339(), &id],
            )
            .map_err(map_sql_error)?;
        // Évaluer le statut après l'archivage : les liens historiques sont conservés,
        // mais ils ne comptent plus comme sources actives de la séance.
        for session_id in session_ids {
            transaction
                .execute(
                    "UPDATE sessions SET status='new',updated_at=?1
                     WHERE id=?2 AND status='sources_added'
                       AND NOT EXISTS(
                           SELECT 1 FROM session_materials sm
                           JOIN materials m ON m.id=sm.material_id
                           WHERE sm.session_id=?2 AND m.archived_at IS NULL
                       )",
                    params![Utc::now().to_rfc3339(), session_id],
                )
                .map_err(map_sql_error)?;
        }
        transaction.commit().map_err(map_sql_error)?;
        Ok(changed == 1)
    }
}

/// Effet d'une liaison sur un couple ressource ↔ séance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LinkChange {
    Created,
    PagesUpdated,
    Unchanged,
}

fn link_material_in_transaction(
    transaction: &rusqlite::Transaction<'_>,
    material_course_id: CourseId,
    material_id: MaterialId,
    session_id: SessionId,
    pages: Option<&PageSelection>,
) -> CoreResult<LinkChange> {
    let course_status = transaction
        .query_row(
            "SELECT status FROM courses WHERE id=?1",
            params![material_course_id.to_string()],
            |row| row.get::<_, String>(0),
        )
        .optional()
        .map_err(map_sql_error)?
        .ok_or_else(|| CoreError::NotFound {
            entity: "cours",
            reference: material_course_id.to_string(),
        })?;
    match course_status.as_str() {
        "active" => {}
        "ended" => {
            return Err(CoreError::Conflict(
                "le cours est terminé : sa liste de documents est figée ; rouvre-le pour lier des sources".to_owned(),
            ));
        }
        _ => {
            return Err(CoreError::Conflict(
                "impossible de lier une ressource appartenant à un cours archivé ; rouvre-le avec `nemo course reopen <cours>`".to_owned(),
            ));
        }
    }

    let (session_course_id, session_status) = transaction
        .query_row(
            "SELECT course_id,status FROM sessions WHERE id=?1",
            params![session_id.to_string()],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
        )
        .optional()
        .map_err(map_sql_error)?
        .ok_or_else(|| CoreError::NotFound {
            entity: "séance",
            reference: session_id.to_string(),
        })?;
    if session_status == "archived" {
        return Err(CoreError::Conflict(
            "impossible de lier une ressource à une séance archivée".to_owned(),
        ));
    }
    let session_course_id = parse_id::<CourseId>(&session_course_id)?;
    if session_course_id != material_course_id {
        return Err(CoreError::Conflict(
            "une ressource ne peut être liée qu'à une séance de son cours propriétaire".to_owned(),
        ));
    }
    let requested_ranges = pages.and_then(PageSelection::ranges).map(ToString::to_string);
    let existing = transaction
        .query_row(
            "SELECT page_ranges FROM session_materials WHERE session_id=?1 AND material_id=?2",
            params![session_id.to_string(), material_id.to_string()],
            |row| row.get::<_, Option<String>>(0),
        )
        .optional()
        .map_err(map_sql_error)?;
    match existing {
        Some(current) => {
            // Sans portion demandée, un lien existant garde la sienne.
            if pages.is_none() || current == requested_ranges {
                return Ok(LinkChange::Unchanged);
            }
            transaction
                .execute(
                    "UPDATE session_materials SET page_ranges=?3 WHERE session_id=?1 AND material_id=?2",
                    params![session_id.to_string(), material_id.to_string(), requested_ranges],
                )
                .map_err(map_sql_error)?;
            Ok(LinkChange::PagesUpdated)
        }
        None => {
            transaction.execute(
                "INSERT INTO session_materials(session_id,material_id,role,linked_at,page_ranges) VALUES (?1,?2,'source',?3,?4)",
                params![
                    session_id.to_string(),
                    material_id.to_string(),
                    Utc::now().to_rfc3339(),
                    requested_ranges,
                ],
            ).map_err(map_sql_error)?;
            transaction.execute(
                "UPDATE sessions SET status='sources_added',updated_at=?1 WHERE id=?2 AND status='new'",
                params![Utc::now().to_rfc3339(), session_id.to_string()],
            ).map_err(map_sql_error)?;
            Ok(LinkChange::Created)
        }
    }
}
