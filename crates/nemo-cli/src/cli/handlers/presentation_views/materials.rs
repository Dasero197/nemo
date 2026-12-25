//! Vues des ressources importées : fiche, import et opérations de catalogue.

use super::*;

/// Une séance liée à une ressource, avec la portion de pages retenue.
pub(crate) struct LinkedSession {
    pub(crate) title: String,
    pub(crate) date: String,
    pub(crate) pages: Option<String>,
}

fn material_key_values(
    material: &nemo_domain::Material,
    course_name: Option<&str>,
) -> KeyValueGroup {
    let mut kv = KeyValueGroup::new();
    kv.add("Nom", material.original_name.clone())
        .add("Référence", material.id.short_ref())
        .add("Cours", course_name.map_or_else(|| material.course_id.short_ref(), str::to_owned))
        .add("Type", material.media_kind.label())
        .add("Provenance", material.source_kind.label())
        .add("Taille", format_size_bytes(material.size_bytes))
        .add("Empreinte SHA-256", material.sha256.clone())
        .add("Confidentialité", if material.sensitive { "Confidentiel" } else { "Normal" })
        .add("Original", if material.original_removed { "Retiré" } else { "Présent" })
        .add("Importée le", crate::cli::format_instant(&material.created_at));
    if let Some(archived_at) = material.archived_at {
        kv.add("Archivée le", crate::cli::format_instant(&archived_at));
    }
    kv
}

/// `nemo doc show` : la fiche de la ressource, sans son chemin interne dans le vault.
pub(crate) fn emit_material_card(
    json: bool,
    material: &nemo_domain::Material,
    course_name: Option<&str>,
    sessions: &[LinkedSession],
) -> Result<()> {
    let mut model = presentation_from_data("Ressource", material)?;
    model.add_key_values(material_key_values(material, course_name));
    if material.archived_at.is_some() {
        model.add_paragraph(
            "Cette ressource est archivée : ses liens avec les séances ne sont plus actifs.",
        );
    } else if sessions.is_empty() {
        model.add_paragraph("Cette ressource n'est liée à aucune séance.");
    } else {
        model.add_heading("Séances liées");
        let mut table = PresentationTable::new(["Séance", "Date", "Pages retenues"]);
        for session in sessions {
            table.add_row([
                session.title.clone(),
                session.date.clone(),
                session.pages.clone().unwrap_or_else(|| "toutes".to_owned()),
            ]);
        }
        model.add_table(table);
    }
    emit_presentation(json, &model)
}

/// `nemo ingest add` et `nemo doc add` : la ressource importée, ou la ressource déjà
/// présente quand un fichier de même contenu existait.
pub(crate) fn emit_ingest_added(
    app: &NemoApp,
    json: bool,
    outcome: &nemo_app::IngestOutcome,
) -> Result<()> {
    let material = &outcome.material;
    let course_name = app
        .show_course_use_case(&ShowCourseInput {
            course_reference: material.course_id.to_string(),
        })?
        .data
        .name;
    let title = if outcome.created { "Ressource importée" } else { "Ressource déjà importée" };
    let mut model = presentation_from_data(title, outcome)?;
    model.add_key_values(material_key_values(material, Some(&course_name)));
    if !outcome.created {
        model.add_paragraph(format!(
            "Ce contenu existait déjà sous le nom « {} » (réf. {}) : rien n'a été copié.",
            material.original_name,
            material.id.short_ref()
        ));
    }
    if outcome.session_linked {
        model.add_paragraph("La ressource est liée à la séance.");
    }
    emit_presentation(json, &model)
}
