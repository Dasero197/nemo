use super::*;
use nemo_fs::ReadablePath;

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

/// Ce que `nemo doc list` a listé : le titre et le message d'une liste vide
/// doivent le dire, sinon « Documents du vault / Aucun document » laisse croire
/// que le vault est vide alors que seule la séance courante l'est.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum DocListScope {
    Vault,
    Course(String),
    Session(String),
}

impl DocListScope {
    pub(crate) fn title(&self) -> String {
        match self {
            Self::Vault => "Documents du vault".to_owned(),
            Self::Course(name) => format!("Documents du cours « {name} »"),
            Self::Session(title) => format!("Documents de la séance « {title} »"),
        }
    }

    pub(crate) fn empty_message(&self) -> String {
        match self {
            Self::Vault => "Aucun document.".to_owned(),
            Self::Course(_) | Self::Session(_) => {
                let place =
                    if matches!(self, Self::Course(_)) { "ce cours" } else { "cette séance" };
                format!(
                    "Aucun document dans {place}. `nemo doc list --all` liste aussi les documents non liés ; `nemo doc link <doc>` en associe un à une séance."
                )
            }
        }
    }
}

#[cfg(test)]
pub(crate) fn list_doc_entries(app: &NemoApp, args: &DocListArgs) -> Result<Vec<DocListEntry>> {
    Ok(list_doc_entries_with_scope(app, args)?.0)
}

pub(crate) fn list_doc_entries_with_scope(
    app: &NemoApp,
    args: &DocListArgs,
) -> Result<(Vec<DocListEntry>, DocListScope)> {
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
    let session_scope = |reference: &str| -> Result<DocListScope> {
        Ok(DocListScope::Session(
            app.show_session_use_case(&ShowSessionInput {
                session_reference: reference.to_owned(),
            })?
            .data
            .title,
        ))
    };
    let course_scope = |reference: &str| -> Result<DocListScope> {
        Ok(DocListScope::Course(
            app.show_course_use_case(&ShowCourseInput { course_reference: reference.to_owned() })?
                .data
                .name,
        ))
    };
    let explicit_scope = |course: Option<&str>, session: Option<&str>| match (session, course) {
        (Some(session), _) => session_scope(session).map(Some),
        (None, Some(course)) => course_scope(course).map(Some),
        (None, None) => Ok(None),
    };
    let mut scope = DocListScope::Vault;
    let materials = if args.archived {
        if let Some(found) = explicit_scope(course_reference, session_reference)? {
            scope = found;
        }
        app.list_archived_materials_use_case(&ListArchivedMaterialsInput {
            course_reference: course_reference.map(str::to_owned),
            session_reference: session_reference.map(str::to_owned),
        })?
        .data
    } else if args.all {
        list_materials(app, None, None)?
    } else if args.course.is_some() || args.session.is_some() {
        if let Some(found) = explicit_scope(course_reference, session_reference)? {
            scope = found;
        }
        list_materials(app, course_reference, session_reference)?
    } else {
        match (current_session.as_deref(), current_course.as_deref()) {
            (Some(session), _) => {
                scope = session_scope(session)?;
                list_materials(app, None, Some(session))?
            }
            (None, Some(course)) => {
                scope = course_scope(course)?;
                list_materials(app, Some(course), None)?
            }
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

    let entries = materials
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
                sensitive: material.sensitive,
                original_removed: material.original_removed,
                created_at: material.created_at.to_rfc3339(),
                sessions,
                archived_at: archived_at.clone(),
                open_command: archived_at
                    .is_none()
                    .then(|| crate::cli::hints::doc_open(&reference).to_string()),
            })
        })
        .collect::<Result<Vec<_>>>()?;
    Ok((entries, scope))
}

pub(crate) fn emit_doc_list(
    json: bool,
    app: &NemoApp,
    entries: &[DocListEntry],
    archived_only: bool,
    scope: &DocListScope,
) -> Result<()> {
    let title = match (archived_only, scope) {
        (true, DocListScope::Vault) => "Ressources archivées".to_owned(),
        (true, other) => format!("Ressources archivées · {}", other.title()),
        (false, other) => other.title(),
    };
    let mut model = presentation_from_data(&title, entries)?;
    if entries.is_empty() {
        model.add_paragraph(if archived_only {
            "Aucune ressource archivée.".to_owned()
        } else {
            scope.empty_message()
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
            media_kind_text(&entry.media_kind),
            source_kind_text(&entry.source_kind),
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
            .add("Ajouté le", format_instant_text(&entry.created_at))
            .add("État", if archived { "Archivé" } else { "Actif" })
            .add("Type", media_kind_text(&entry.media_kind))
            .add("Provenance", source_kind_text(&entry.source_kind))
            .add("Taille", format_size_bytes(entry.size_bytes))
            .add("SHA-256", entry.sha256.clone());
        if let Some(archived_at) = &entry.archived_at {
            metadata.add("Archivée le", format_instant_text(archived_at));
            metadata.add(
                "Ancien chemin",
                app.vault().display_root().join(&entry.stored_path).readable(),
            );
        } else {
            metadata.add("Fichier", app.vault().display_root().join(&entry.stored_path).readable());
            if let Some(open_command) = &entry.open_command {
                metadata.add("Ouvrir", open_command.clone());
            }
        }
        model.add_key_values(metadata);

        if archived {
            model.add_paragraph(format!(
                "Le fichier source a été retiré du vault. Pour réactiver cette ressource avec le même identifiant et conserver sa provenance, réimporte le fichier original : `{}`. Son SHA-256 doit correspondre à {}.",
                crate::cli::hints::ingest_add_again(
                    &entry.source_kind,
                    &short_ref_from_str(&entry.course_id).unwrap_or_else(|| entry.course_id.clone()),
                ),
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
                    session_status_label(&session.status),
                    session.pages.clone().unwrap_or_else(|| "toutes".to_owned()),
                    short_ref_from_str(&session.id).unwrap_or_else(|| session.id.clone()),
                ]);
            }
            model.add_table(sessions);
        }
    }

    emit_presentation(json, &model)
}

/// Résultat de `nemo doc refresh` : ce qui a changé, et ce qu'il reste à refaire.
pub(crate) fn emit_material_refresh(json: bool, refresh: &nemo_app::MaterialRefresh) -> Result<()> {
    let material = &refresh.material;
    let reference = material.id.short_ref();
    let name = &material.original_name;
    let data = serde_json::json!({
        "status": if refresh.changed { "refreshed" } else { "unchanged" },
        "resource": material.id,
        "original_name": name,
        "sha256": material.sha256,
        "size_bytes": material.size_bytes,
        "previous_sha256": refresh.previous_sha256,
        "previous_size_bytes": refresh.previous_size_bytes,
    });
    if !refresh.changed {
        let model = outcome_model(
            "Original déjà à jour",
            presentation::PresentationBadge::success("À JOUR"),
            [format!(
                "L'original de « {name} » est identique à celui enregistré : rien n'a changé."
            )],
            &data,
        )?;
        return emit_presentation(json, &model);
    }
    let mut sentences = vec![format!(
        "Le contenu actuel de l'original de « {name} » est enregistré ({}, contre {} avant). Les extractions, transcriptions et digests faits sur l'ancien contenu sont conservés mais ne sont plus réutilisés.",
        format_size_bytes(material.size_bytes),
        format_size_bytes(refresh.previous_size_bytes),
    )];
    sentences.push(match material.media_kind {
        MediaKind::Pdf => format!(
            "Pour le refaire : `{}`, puis `nemo digest prepare` pour les séances qui l'utilisent.",
            crate::cli::hints::extract(&reference)
        ),
        MediaKind::Audio => format!(
            "Pour le refaire : `{}`, puis `nemo digest prepare` pour les séances qui l'utilisent.",
            crate::cli::hints::transcribe(&reference)
        ),
        _ => "Relance `nemo digest prepare` pour les séances qui l'utilisent.".to_owned(),
    });
    if let Some(warning) = &refresh.text_not_indexed {
        sentences.push(capitalized_sentence(warning));
    }
    let model = outcome_model(
        "Original actualisé",
        presentation::PresentationBadge::success("ENREGISTRÉ"),
        sentences,
        &data,
    )?;
    emit_presentation(json, &model)
}

pub(crate) fn emit_ingest_next_actions(
    app: &NemoApp,
    material: &nemo_domain::Material,
) -> Result<()> {
    let reference = material.id.short_ref();
    let mut model = PresentationModel::with_title("Étape suivante");
    let next_command = |reference: &str| match material.media_kind {
        MediaKind::Pdf => crate::cli::hints::extract(reference),
        MediaKind::Audio => crate::cli::hints::transcribe(reference),
        _ => crate::cli::hints::doc_show(reference),
    };
    let main_action = match material.media_kind {
        MediaKind::Pdf => format!("Extraire ce PDF : `{}`", next_command(&reference)),
        MediaKind::Audio => format!("Transcrire cet audio : `{}`", next_command(&reference)),
        _ => format!("Consulter la ressource : `{}`", next_command(&reference)),
    };
    // Toutes les étapes tiennent dans une seule liste à puces.
    let mut actions = vec![main_action];
    let mut others_section = None;

    if let Ok(result) = app.current_context_use_case(&CurrentContextInput {})
        && let Some(session_id) = result.data.session_id
    {
        let session_reference = session_id.short_ref();
        actions.push(format!(
            "Préparer le contexte de digest : `{}`",
            crate::cli::hints::digest_prepare(&session_reference)
        ));
        if let Ok(result) = app.list_materials_use_case(&ListMaterialsInput {
            course_reference: None,
            session_reference: Some(session_id.to_string()),
        }) {
            let others = result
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
                    let verb = if material.media_kind == MediaKind::Audio {
                        "Transcrire"
                    } else {
                        "Extraire"
                    };
                    format!(
                        "{verb} « {} » ({}) : `{}`",
                        candidate.original_name,
                        candidate.id.short_ref(),
                        next_command(&candidate.id.short_ref())
                    )
                })
                .collect::<Vec<_>>();
            if !others.is_empty() {
                others_section =
                    Some((format!("Autres ressources de la séance {session_reference}"), others));
            }
        }
    }

    model.add_list(PresentationList::bullet(actions));
    if let Some((heading, others)) = others_section {
        model.add_heading(heading);
        model.add_list(PresentationList::bullet(others));
    }
    emit_presentation(false, &model)
}

/// `nemo doc show` : rassemble le nom du cours et les séances liées avant d'afficher la fiche.
pub(crate) fn emit_doc_show(
    app: &NemoApp,
    json: bool,
    material: &nemo_domain::Material,
) -> Result<()> {
    let course_id = material.course_id.to_string();
    let course_name = app
        .show_course_use_case(&ShowCourseInput { course_reference: course_id.clone() })?
        .data
        .name;
    let mut linked = Vec::new();
    if material.archived_at.is_none() {
        for session in app
            .list_sessions_use_case(&ListSessionsInput { course_reference: Some(course_id) })?
            .data
        {
            let session_id = session.id.to_string();
            if list_materials(app, None, Some(&session_id))?
                .iter()
                .any(|candidate| candidate.id == material.id)
            {
                let pages = app
                    .session_material_page_ranges(&session_id)?
                    .into_iter()
                    .find(|(id, _)| *id == material.id)
                    .map(|(_, ranges)| ranges.to_string());
                linked.push(LinkedSession {
                    title: session.title,
                    date: session.session_date.to_string(),
                    pages,
                });
            }
        }
        linked.sort_by(|left, right| (&left.date, &left.title).cmp(&(&right.date, &right.title)));
    }
    emit_material_card(json, material, Some(&course_name), &linked)
}

fn media_kind_text(raw: &str) -> String {
    raw.parse::<nemo_domain::MediaKind>()
        .map_or_else(|_| raw.to_owned(), |kind| kind.label().to_owned())
}

fn source_kind_text(raw: &str) -> String {
    raw.parse::<nemo_domain::SourceKind>()
        .map_or_else(|_| raw.to_owned(), |kind| kind.label().to_owned())
}

/// Libellé français de l'état d'une séance (valeur stockée) ; le même que dans `nemo session list`.
fn session_status_label(stored: &str) -> String {
    stored
        .parse::<nemo_domain::SessionStatus>()
        .map_or_else(|_| stored.to_owned(), |status| status.label().to_owned())
}

#[cfg(test)]
mod session_status_tests {
    use super::session_status_label;

    #[test]
    fn a_session_state_reads_like_in_session_list() {
        assert_eq!(session_status_label("sources_added"), "sources ajoutées");
        assert_eq!(session_status_label("ready_for_revision"), "prête pour la révision");
        assert_eq!(session_status_label("inconnu"), "inconnu");
    }
}
