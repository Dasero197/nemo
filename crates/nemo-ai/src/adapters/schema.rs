//! Normalisation du JSON Schema aux capacités des API fournisseurs.

use serde_json::{Map, Value, json};

use crate::LlmError;

/// Produit le sous-ensemble de schéma accepté par le protocole du fournisseur.
///
/// Les contraintes non portables (conditions, bornes textuelles ou exclusivités
/// complexes) sont contrôlées par le consommateur métier après la réponse. Les propriétés
/// optionnelles deviennent obligatoires et nullables pour satisfaire les modes stricts
/// OpenAI/Anthropic ; Gemini utilise un tableau JSON Schema `type` incluant `null`.
pub(super) fn normalized_provider_schema(schema: &Value, gemini: bool) -> Result<Value, LlmError> {
    normalize_schema_node(schema, schema, gemini, 0)
}

fn normalize_schema_node(
    node: &Value,
    root: &Value,
    gemini: bool,
    depth: usize,
) -> Result<Value, LlmError> {
    if depth > 24 {
        return Err(LlmError::InvalidRequest(
            "le schéma fournisseur dépasse la profondeur maximale de références".to_owned(),
        ));
    }
    let object = node.as_object().ok_or_else(|| {
        LlmError::InvalidRequest("chaque nœud du schéma fournisseur doit être un objet".to_owned())
    })?;

    if let Some(reference) = object.get("$ref").and_then(Value::as_str) {
        let pointer = reference.strip_prefix('#').ok_or_else(|| {
            LlmError::InvalidRequest("référence de schéma externe non prise en charge".to_owned())
        })?;
        let target = root.pointer(pointer).ok_or_else(|| {
            LlmError::InvalidRequest(format!("référence de schéma introuvable : {reference}"))
        })?;
        return normalize_schema_node(target, root, gemini, depth + 1);
    }

    let mut output = Map::new();
    match object.get("type") {
        Some(Value::String(schema_type)) => {
            output.insert("type".to_owned(), Value::String(schema_type.clone()));
        }
        Some(Value::Array(types)) => {
            if types.is_empty()
                || types.iter().any(|value| {
                    !value.as_str().is_some_and(|schema_type| {
                        matches!(
                            schema_type,
                            "array"
                                | "boolean"
                                | "integer"
                                | "null"
                                | "number"
                                | "object"
                                | "string"
                        )
                    })
                })
            {
                return Err(LlmError::InvalidRequest(
                    "tableau de types JSON Schema invalide".to_owned(),
                ));
            }
            if gemini {
                // Gemini attend explicitement le tableau de types pour les unions
                // nullables ; ne pas le perdre lors de la normalisation.
                output.insert("type".to_owned(), Value::Array(types.clone()));
            } else {
                // Les sorties strictes OpenAI/Anthropic expriment les unions via
                // anyOf plutôt qu'avec un tableau JSON Schema `type`.
                output.insert(
                    "anyOf".to_owned(),
                    Value::Array(
                        types.iter().map(|schema_type| json!({"type": schema_type})).collect(),
                    ),
                );
            }
        }
        _ => {
            if let Some(inferred_type) = object.get("const").map(json_scalar_type) {
                output.insert("type".to_owned(), Value::String(inferred_type.to_owned()));
            }
        }
    }

    if let Some(constant) = object.get("const") {
        output.insert("enum".to_owned(), Value::Array(vec![constant.clone()]));
    } else if let Some(enumeration) = object.get("enum") {
        output.insert("enum".to_owned(), enumeration.clone());
    }

    for key in ["title", "description", "format"] {
        if let Some(value) = object.get(key) {
            output.insert(key.to_owned(), value.clone());
        }
    }

    if let Some(properties) = object.get("properties").and_then(Value::as_object) {
        let source_required =
            object.get("required").and_then(Value::as_array).cloned().unwrap_or_default();
        let mut normalized_properties = Map::new();
        let mut required = Vec::with_capacity(properties.len());
        for (name, property) in properties {
            let normalized = normalize_schema_node(property, root, gemini, depth + 1)?;
            let originally_required =
                source_required.iter().any(|value| value.as_str() == Some(name.as_str()));
            let property_schema =
                if originally_required { normalized } else { make_nullable(normalized, gemini)? };
            normalized_properties.insert(name.clone(), property_schema);
            required.push(Value::String(name.clone()));
        }
        output.insert("properties".to_owned(), Value::Object(normalized_properties));
        output.insert("required".to_owned(), Value::Array(required));
        // Les modes structurés stricts exigent explicitement l'absence de clés libres.
        output.insert("additionalProperties".to_owned(), Value::Bool(false));
    } else if let Some(required) = object.get("required") {
        output.insert("required".to_owned(), required.clone());
    }

    if let Some(items) = object.get("items") {
        output.insert("items".to_owned(), normalize_schema_node(items, root, gemini, depth + 1)?);
    }

    if let Some(additional) = object.get("additionalProperties") {
        if additional == &Value::Bool(false) {
            output.insert("additionalProperties".to_owned(), Value::Bool(false));
        }
    }

    // oneOf/allOf/not/if/then et les contraintes de longueur/min-max sont omis :
    // la validation métier Nemo reste l'autorité et les API ne partagent pas leur support.
    // L'enum, les types, les objets, les tableaux et les références fournissent le
    // squelette portable de la sortie structurée.
    Ok(Value::Object(output))
}

fn json_scalar_type(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(number) if number.is_i64() || number.is_u64() => "integer",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

fn make_nullable(schema: Value, gemini: bool) -> Result<Value, LlmError> {
    let mut object = schema.as_object().cloned().ok_or_else(|| {
        LlmError::InvalidRequest("une propriété optionnelle doit avoir un schéma objet".to_owned())
    })?;
    if gemini {
        let nullable_type = match object.remove("type") {
            Some(Value::String(schema_type)) => json!([schema_type, "null"]),
            Some(Value::Array(mut types)) => {
                if !types.iter().any(|item| item.as_str() == Some("null")) {
                    types.push(Value::String("null".to_owned()));
                }
                Value::Array(types)
            }
            _ => {
                return Err(LlmError::InvalidRequest(
                    "une propriété Gemini optionnelle doit déclarer son type".to_owned(),
                ));
            }
        };
        object.insert("type".to_owned(), nullable_type);
        return Ok(Value::Object(object));
    }
    let already_nullable = object.get("anyOf").and_then(Value::as_array).is_some_and(|branches| {
        branches.iter().any(|branch| branch.get("type").and_then(Value::as_str) == Some("null"))
    }) || object
        .get("type")
        .and_then(Value::as_array)
        .is_some_and(|types| types.iter().any(|value| value.as_str() == Some("null")));
    if already_nullable {
        return Ok(Value::Object(object));
    }
    Ok(json!({
        "anyOf": [
            Value::Object(object),
            {"type": "null"}
        ]
    }))
}
