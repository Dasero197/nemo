//! Émission des résultats structurés : données de présentation, références courtes et tables.
use super::*;

fn add_short_references(value: &mut serde_json::Value) {
    match value {
        serde_json::Value::Array(items) => {
            for item in items {
                add_short_references(item);
            }
        }
        serde_json::Value::Object(fields) => {
            if let Some(serde_json::Value::String(id)) = fields.get("id")
                && let Some(reference) = short_ref_from_str(id)
            {
                fields.insert("ref".to_owned(), serde_json::Value::String(reference));
            }
            for child in fields.values_mut() {
                add_short_references(child);
            }
        }
        _ => {}
    }
}

pub(crate) fn emit<T: Serialize>(json: bool, value: &T) -> Result<()> {
    let value = presentation_data_value(value)?;
    let model = presentation::presentation_model(&value);
    emit_presentation(json, &model)
}

/// Prépare les données métier à associer au modèle commun. Les références courtes sont
/// des identifiants de navigation du contrat applicatif, pas une couche de compatibilité.
pub(crate) fn presentation_data_value<T: Serialize + ?Sized>(
    value: &T,
) -> Result<serde_json::Value> {
    let mut value = serde_json::to_value(value)?;
    add_short_references(&mut value);
    Ok(value)
}

pub(crate) fn presentation_from_data<T: Serialize + ?Sized>(
    title: impl Into<String>,
    value: &T,
) -> Result<nemo_core::PresentationModel> {
    Ok(nemo_core::PresentationModel::with_title(title).with_data(presentation_data_value(value)?))
}

/// Résultat d'une commande de configuration : un titre, un badge et une phrase
/// par fait à retenir, sans table de champs internes. Les données complètes
/// restent dans le document `--json`.
pub(crate) fn outcome_model<T: Serialize + ?Sized>(
    title: impl Into<String>,
    badge: nemo_core::PresentationBadge,
    sentences: impl IntoIterator<Item = String>,
    data: &T,
) -> Result<nemo_core::PresentationModel> {
    let mut model = presentation_from_data(title, data)?.with_badge(badge);
    for sentence in sentences {
        model.add_paragraph(sentence);
    }
    Ok(model)
}

/// Résultat d'un réglage enregistré : un titre, le badge « ENREGISTRÉ » et une
/// phrase par fait, le document complet restant dans `--json`.
pub(crate) fn emit_saved<T: Serialize + ?Sized>(
    json: bool,
    title: &str,
    sentences: Vec<String>,
    data: &T,
) -> Result<()> {
    emit_presentation(
        json,
        &outcome_model(
            title,
            nemo_core::PresentationBadge::success("ENREGISTRÉ"),
            sentences,
            data,
        )?,
    )
}

/// Résultat d'une opération qui n'a rien à montrer d'autre que sa conclusion : un titre,
/// un badge et des phrases, les données complètes restant dans `--json`.
pub(crate) fn emit_outcome<T: Serialize + ?Sized>(
    json: bool,
    title: &str,
    badge: nemo_core::PresentationBadge,
    sentences: Vec<String>,
    data: &T,
) -> Result<()> {
    emit_presentation(json, &outcome_model(title, badge, sentences, data)?)
}

/// Une remarque en minuscules devient une phrase : majuscule initiale et point final.
pub(crate) fn capitalized_sentence(text: &str) -> String {
    let mut chars = text.chars();
    let mut sentence: String = match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => return String::new(),
    };
    if !sentence.ends_with(['.', '!', '?']) {
        sentence.push('.');
    }
    sentence
}

/// Émet un modèle via le point de sortie commun, indépendamment du domaine métier.
pub(crate) fn emit_presentation(json: bool, model: &nemo_core::PresentationModel) -> Result<()> {
    super::output::emit_model(json, model)
}

#[allow(dead_code)]
pub(crate) fn emit_table(
    json: bool,
    title: impl Into<String>,
    headers: &[&str],
    rows: &[Vec<String>],
    status_columns: &[usize],
) -> Result<()> {
    let mut model = nemo_core::PresentationModel::with_title(title);
    let mut table = nemo_core::PresentationTable::new(headers.iter().copied());
    table.status_columns = status_columns.to_vec();
    for row in rows {
        table.add_row(row.iter().cloned());
    }
    model.add_table(table);
    emit_presentation(json, &model)
}

/// Signale sur stderr les avertissements d'un cas d'usage réussi (alias retirés par le
/// plafond, date hors de l'année...), après le résultat : le document `--json` de stdout
/// reste intact.
pub(crate) fn emit_warning_notices(json: bool, label: &str, warnings: &[String]) -> Result<()> {
    for warning in warnings {
        crate::cli::output::emit_notice_to_stderr(
            json,
            crate::cli::output::PresentationEventClass::Warning,
            warning,
            label,
            nemo_core::BadgeTone::Warning,
        )?;
    }
    Ok(())
}
