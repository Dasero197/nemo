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
            if let Some(serde_json::Value::String(id)) = fields.get("id") {
                if let Some(reference) = short_ref_from_str(id) {
                    fields.insert("ref".to_owned(), serde_json::Value::String(reference));
                }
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
