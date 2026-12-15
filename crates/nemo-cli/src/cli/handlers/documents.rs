use super::*;

fn list_materials(
    app: &NemoApp,
    course_reference: Option<&str>,
    session_reference: Option<&str>,
) -> Result<Vec<nemo_domain::Material>> {
    Ok(app
        .list_materials_use_case(&ListMaterialsInput {
            course_reference: course_reference.map(str::to_owned),
            session_reference: session_reference.map(str::to_owned),
        })?
        .data)
}

pub(crate) fn list_doc_entries(app: &NemoApp, args: &DocListArgs) -> Result<Vec<DocListEntry>> {
    // `doc list` lit le contexte sans filtre, ou avec un filtre vide
    // (`--session`, `--course` sans valeur) : cet emploi est annoncé.
    let empty_flag = |flag: Option<&str>| flag.is_some_and(|value| value.trim().is_empty());
    let uses_context = empty_flag(args.course.as_deref())
        || empty_flag(args.session.as_deref())
        || (!args.archived && !args.all && args.course.is_none() && args.session.is_none());
    let context = if uses_context {
        app.context_for_resolution()?
    } else {
        app.current_context_use_case(&CurrentContextInput {})?.data
    };
    let current_session = context.session_id.map(|id| id.to_string());
    let current_course = match context.course_id {
        Some(id) => Some(id.to_string()),
        None => context
            .session_id
            .map(|id| {
                app.show_session_use_case(&ShowSessionInput { session_reference: id.to_string() })
                    .map(|result| result.data.course_id.to_string())
            })
            .transpose()?,
    };
    let course_reference = match args.course.as_deref() {
        Some(reference) if !reference.trim().is_empty() => Some(reference),
        Some(_) => Some(current_course.as_deref().with_context(
            || "aucun cours courant ; utilise `nemo context use <cours>` ou passe `--course <réf>`",
        )?),
        None => None,
    };
    let session_reference = match args.session.as_deref() {
        Some(reference) if !reference.trim().is_empty() => Some(reference),
        Some(_) => Some(current_session.as_deref().with_context(
            || "aucune séance courante ; utilise `nemo context use <séance>` ou passe `--session <réf>`",
        )?),
        None => None,
    };
    let materials = if args.archived {
        app.list_archived_materials_use_case(&ListArchivedMaterialsInput {
            course_reference: course_reference.map(str::to_owned),
            session_reference: session_reference.map(str::to_owned),
        })?
        .data
    } else if args.all {
        list_materials(app, None, None)?
    } else if args.course.is_some() || args.session.is_some() {
        list_materials(app, course_reference, session_reference)?
    } else {
        match (current_session.as_deref(), current_course.as_deref()) {
            (Some(session), _) => list_materials(app, None, Some(session))?,
            (None, Some(course)) => list_materials(app, Some(course), None)?,
            (None, None) => {
                bail!(
                    "aucun cours ni séance courant ; utilise `nemo context use <cours|séance>`, `nemo doc list --all` ou `nemo doc list --archived`"
                )
            }
        }
    };
    let material_ids =
        materials.iter().map(|material| material.id.to_string()).collect::<BTreeSet<_>>();
    let course_ids =
        materials.iter().map(|material| material.course_id.to_string()).collect::<BTreeSet<_>>();
    let mut course_names = BTreeMap::new();
    let mut sessions_by_material = BTreeMap::<String, Vec<DocListSession>>::new();

    for course_id in course_ids {
        let course = app
            .show_course_use_case(&ShowCourseInput { course_reference: course_id.clone() })?
            .data;
        course_names.insert(course_id.clone(), course.name);

        for session in app
            .list_sessions_use_case(&ListSessionsInput {
                course_reference: Some(course_id.clone()),
            })?
            .data
        {
            let session_id = session.id.to_string();
            let session_pages = if args.archived {
                Vec::new()
            } else {
                app.session_material_page_ranges(&session_id)?
            };
            let linked_materials = if args.archived {
                app.list_archived_materials_use_case(&ListArchivedMaterialsInput {
                    course_reference: None,
                    session_reference: Some(session_id.clone()),
                })?
                .data
            } else {
                list_materials(app, None, Some(&session_id))?
            };
            for linked_material in linked_materials {
                let material_id = linked_material.id.to_string();
                if material_ids.contains(&material_id) {
                    sessions_by_material.entry(material_id).or_default().push(DocListSession {
                        id: session_id.clone(),
                        title: session.title.clone(),
                        session_date: session.session_date.to_string(),
                        status: session.status.as_str().to_owned(),
                        pages: session_pages
                            .iter()
                            .find(|(id, _)| *id == linked_material.id)
                            .map(|(_, ranges)| ranges.to_string()),
                    });
                }
            }
        }
    }

    materials
        .into_iter()
        .map(|material| {
            let id = material.id.to_string();
            let course_id = material.course_id.to_string();
            let course_name = course_names
                .get(&course_id)
                .cloned()
                .with_context(|| format!("nom absent pour le cours {course_id}"))?;
            let mut sessions = sessions_by_material.remove(&id).unwrap_or_default();
            sessions.sort_by(|left, right| {
                (&left.session_date, &left.title, &left.id).cmp(&(
                    &right.session_date,
                    &right.title,
                    &right.id,
                ))
            });
            let reference = material.id.short_ref();
            let archived_at = material.archived_at.map(|value| value.to_rfc3339());
            Ok(DocListEntry {
                id,
                original_name: material.original_name,
                course_id,
                course_name,
                source_kind: material.source_kind.as_str().to_owned(),
                media_kind: material.media_kind.as_str().to_owned(),
                stored_path: material.stored_path,
                sha256: material.sha256,
                size_bytes: material.size_bytes,
                metadata: material.metadata,
                created_at: material.created_at.to_rfc3339(),
                sessions,
                archived_at: archived_at.clone(),
                open_command: archived_at.is_none().then(|| format!("nemo doc open {reference}")),
            })
        })
        .collect()
}

pub(crate) fn emit_doc_list(
    json: bool,
    app: &NemoApp,
    entries: &[DocListEntry],
    archived_only: bool,
) -> Result<()> {
    let mut model = presentation_from_data(
        if archived_only { "Ressources archivées" } else { "Documents du vault" },
        entries,
    )?;
    if entries.is_empty() {
        model.add_paragraph(if archived_only {
            "Aucune ressource archivée."
        } else {
            "Aucun document."
        });
        return emit_presentation(json, &model);
    }

    let mut table = presentation::PresentationTable::new([
        "Réf.",
        "Document",
        "État",
        "Format",
        "Provenance",
        "Taille",
        "Cours",
        "Séances associées",
    ]);
    for entry in entries {
        let sessions = if entry.sessions.is_empty() {
            "Non lié".to_owned()
        } else {
            entry
                .sessions
                .iter()
                .map(|session| match &session.pages {
                    Some(pages) => {
                        format!("{} · {} (p. {pages})", session.title, session.session_date)
                    }
                    None => format!("{} · {}", session.title, session.session_date),
                })
                .collect::<Vec<_>>()
                .join(", ")
        };
        table.add_row([
            short_ref_from_str(&entry.id).unwrap_or_else(|| entry.id.clone()),
            entry.original_name.clone(),
            if entry.archived_at.is_some() { "Archivé" } else { "Actif" }.to_owned(),
            entry.media_kind.clone(),
            entry.source_kind.clone(),
            format_size_bytes(entry.size_bytes),
            entry.course_name.clone(),
            sessions,
        ]);
    }
    model.add_table(table);

    for entry in entries {
        let reference = short_ref_from_str(&entry.id).unwrap_or_else(|| entry.id.clone());
        let archived = entry.archived_at.is_some();
        model.add_heading(format!("{reference} · {}", entry.original_name));
        let mut metadata = presentation::KeyValueGroup::new();
        metadata
            .add(
                "Cours",
                format!(
                    "{} ({})",
                    entry.course_name,
                    short_ref_from_str(&entry.course_id).unwrap_or_else(|| entry.course_id.clone())
                ),
            )
            .add("Ajouté le", entry.created_at.clone())
            .add("État", if archived { "Archivé" } else { "Actif" })
            .add("Type", entry.media_kind.clone())
            .add("Provenance", entry.source_kind.clone())
            .add("Taille", format_size_bytes(entry.size_bytes))
            .add("SHA-256", entry.sha256.clone());
        if let Some(archived_at) = &entry.archived_at {
            metadata.add("Archivée le", archived_at.clone());
            metadata.add(
                "Ancien chemin",
                app.vault().root().join(&entry.stored_path).display().to_string(),
            );
        } else {
            metadata
                .add("Fichier", app.vault().root().join(&entry.stored_path).display().to_string());
            if let Some(open_command) = &entry.open_command {
                metadata.add("Ouvrir", open_command.clone());
            }
        }
        model.add_key_values(metadata);

        if archived {
            model.add_paragraph(format!(
                "Le fichier source a été retiré du vault. Pour réactiver cette ressource avec le même identifiant et conserver sa provenance, réimporte le fichier original : `nemo ingest add <fichier> --source {} --course {}`. Son SHA-256 doit correspondre à {}.",
                entry.source_kind,
                short_ref_from_str(&entry.course_id).unwrap_or_else(|| entry.course_id.clone()),
                entry.sha256,
            ));
        }

        if entry.sessions.is_empty() {
            model.add_paragraph("Séances : aucune (document non lié).");
        } else {
            let mut sessions = presentation::PresentationTable::new([
                "Séance",
                "Date",
                "État",
                "Pages",
                "Référence",
            ])
            .with_status_columns([2]);
            for session in &entry.sessions {
                sessions.add_row([
                    session.title.clone(),
                    session.session_date.clone(),
                    session.status.clone(),
                    session.pages.clone().unwrap_or_else(|| "toutes".to_owned()),
                    short_ref_from_str(&session.id).unwrap_or_else(|| session.id.clone()),
                ]);
            }
            model.add_table(sessions);
        }
    }

    emit_presentation(json, &model)
}

pub(crate) fn emit_ingest_next_actions(
    app: &NemoApp,
    material: &nemo_domain::Material,
) -> Result<()> {
    let reference = material.id.short_ref();
    let mut model = PresentationModel::with_title("Étape suivante");
    let mut actions = vec![match material.media_kind {
        MediaKind::Pdf => format!("Extraire ce PDF : nemo extract {reference}"),
        MediaKind::Audio => format!("Transcrire cet audio : nemo transcribe {reference}"),
        _ => format!("Consulter la ressource : nemo doc show {reference}"),
    }];

    if let Ok(result) = app.current_context_use_case(&CurrentContextInput {}) {
        if let Some(session_id) = result.data.session_id {
            let session_reference = session_id.short_ref();
            if let Ok(result) = app.list_materials_use_case(&ListMaterialsInput {
                course_reference: None,
                session_reference: Some(session_id.to_string()),
            }) {
                let remaining = result
                    .data
                    .iter()
                    .filter(|candidate| candidate.id != material.id)
                    .filter(|candidate| match material.media_kind {
                        MediaKind::Audio => candidate.media_kind == MediaKind::Audio,
                        MediaKind::Pdf => candidate.media_kind == MediaKind::Pdf,
                        _ => false,
                    })
                    .take(5)
                    .map(|candidate| {
                        let command = match material.media_kind {
                            MediaKind::Audio => "nemo transcribe",
                            MediaKind::Pdf => "nemo extract",
                            _ => "nemo doc show",
                        };
                        format!("{command} {}", candidate.id.short_ref())
                    })
                    .collect::<Vec<_>>();
                if !remaining.is_empty() {
                    model
                        .add_heading(format!("Autres ressources de la séance {session_reference}"));
                    actions.extend(remaining);
                }
            }
            model.add_paragraph(format!(
                "Préparer le contexte de digest : nemo digest prepare {session_reference}"
            ));
        }
    }

    model.add_list(PresentationList::bullet(actions));
    emit_presentation(false, &model)
}
