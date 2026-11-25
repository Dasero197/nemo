use super::*;

pub(crate) fn list_doc_entries(app: &NemoApp, args: &DocListArgs) -> Result<Vec<DocListEntry>> {
    let context = app.current_context()?;
    let current_session = context.session_id.map(|id| id.to_string());
    let current_course = match context.course_id {
        Some(id) => Some(id.to_string()),
        None => context
            .session_id
            .map(|id| {
                app.show_session(&id.to_string()).map(|session| session.course_id.to_string())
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
    let materials = if args.all {
        app.list_materials(None, None)?
    } else if args.course.is_some() || args.session.is_some() {
        app.list_materials(course_reference, session_reference)?
    } else {
        match (current_session.as_deref(), current_course.as_deref()) {
            (Some(session), _) => app.list_materials(None, Some(session))?,
            (None, Some(course)) => app.list_materials(Some(course), None)?,
            (None, None) => {
                bail!(
                    "aucun cours ni séance courant ; utilise `nemo context use <cours|séance>` ou `nemo doc list --all`"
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
        let course = app.show_course(&course_id)?;
        course_names.insert(course_id.clone(), course.name);

        for session in app.list_sessions(Some(&course_id))? {
            let session_id = session.id.to_string();
            for linked_material in app.list_materials(None, Some(&session_id))? {
                let material_id = linked_material.id.to_string();
                if material_ids.contains(&material_id) {
                    sessions_by_material.entry(material_id).or_default().push(DocListSession {
                        id: session_id.clone(),
                        title: session.title.clone(),
                        session_date: session.session_date.to_string(),
                        status: session.status.as_str().to_owned(),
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
                open_command: format!("nemo doc open {reference}"),
            })
        })
        .collect()
}

pub(crate) fn print_doc_list(app: &NemoApp, entries: &[DocListEntry]) {
    if entries.is_empty() {
        println!("Aucun document.");
        return;
    }

    let rows = entries
        .iter()
        .map(|entry| {
            let sessions = if entry.sessions.is_empty() {
                "Non lié".to_owned()
            } else {
                entry
                    .sessions
                    .iter()
                    .map(|session| format!("{} · {}", session.title, session.session_date))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            vec![
                short_ref_from_str(&entry.id).unwrap_or_else(|| entry.id.clone()),
                entry.original_name.clone(),
                entry.media_kind.clone(),
                entry.source_kind.clone(),
                format!("{} o", entry.size_bytes),
                entry.course_name.clone(),
                sessions,
            ]
        })
        .collect::<Vec<_>>();
    print!(
        "{}",
        pretty::render_table(
            &["Réf.", "Document", "Format", "Provenance", "Taille", "Cours", "Séances associées"],
            &rows,
            &[],
        )
    );

    for entry in entries {
        let reference = short_ref_from_str(&entry.id).unwrap_or_else(|| entry.id.clone());
        println!("\n{reference} · {}", entry.original_name);
        println!(
            "  Cours : {} ({}) · ajouté le {}",
            entry.course_name,
            short_ref_from_str(&entry.course_id).unwrap_or_else(|| entry.course_id.clone()),
            entry.created_at
        );
        println!(
            "  Type : {} · provenance : {} · taille : {} octets",
            entry.media_kind, entry.source_kind, entry.size_bytes
        );
        println!("  SHA-256 : {}", entry.sha256);
        println!("  Fichier : {}", app.vault().root().join(&entry.stored_path).display());
        println!("  Ouvrir : {}", entry.open_command);
        if entry.sessions.is_empty() {
            println!("  Séances : aucune (document non lié)");
        } else {
            println!("  Séances :");
            for session in &entry.sessions {
                println!(
                    "    {} · {} · {} ({})",
                    session.title,
                    session.session_date,
                    session.status,
                    short_ref_from_str(&session.id).unwrap_or_else(|| session.id.clone())
                );
            }
        }
    }
}

pub(crate) fn print_ingest_next_actions(app: &NemoApp, material: &nemo_domain::Material) {
    let reference = material.id.short_ref();
    print!("{}", pretty::heading("Étape suivante"));
    match material.media_kind {
        MediaKind::Pdf => {
            println!("Extraire ce PDF : nemo extract {reference}");
        }
        MediaKind::Audio => {
            println!("Transcrire cet audio : nemo transcribe {reference}");
        }
        _ => {
            println!("Indexé comme ressource : nemo doc show {reference}");
        }
    }

    if let Ok(context) = app.current_context() {
        if let Some(session_id) = context.session_id {
            let session_reference = session_id.short_ref();
            if let Ok(materials) = app.list_materials(None, Some(&session_id.to_string())) {
                let remaining = materials
                    .iter()
                    .filter(|candidate| candidate.id != material.id)
                    .filter(|candidate| match material.media_kind {
                        MediaKind::Audio => candidate.media_kind == MediaKind::Audio,
                        MediaKind::Pdf => candidate.media_kind == MediaKind::Pdf,
                        _ => false,
                    })
                    .collect::<Vec<_>>();
                if !remaining.is_empty() {
                    println!("Autres ressources de la séance {session_reference} :");
                    for candidate in remaining.iter().take(5) {
                        let action = match material.media_kind {
                            MediaKind::Audio => "nemo transcribe",
                            MediaKind::Pdf => "nemo extract",
                            _ => "nemo doc show",
                        };
                        println!("  {} {}", action, candidate.id.short_ref());
                    }
                }
            }
            println!("Préparer le contexte de digest : nemo digest prepare {session_reference}");
        }
    }
}
