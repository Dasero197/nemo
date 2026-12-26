//! Petit validateur de schémas JSON pour les tests : il vérifie qu'un artefact
//! que Nemo écrit respecte le schéma publié dans `schemas/`.
//!
//! Il couvre les seuls mots-clés que ces schémas emploient et signale tout
//! autre mot-clé : un schéma qui en ajouterait un sans que ce validateur le
//! connaisse échoue au lieu d'être ignoré en silence.

use serde_json::Value;

const KNOWN_KEYWORDS: [&str; 27] = [
    "$schema",
    "$id",
    "$defs",
    "$ref",
    "title",
    "description",
    "type",
    "enum",
    "const",
    "minimum",
    "maximum",
    "minLength",
    "maxLength",
    "pattern",
    "required",
    "properties",
    "additionalProperties",
    "items",
    "oneOf",
    "minItems",
    "format",
    "allOf",
    "if",
    "then",
    "anyOf",
    "not",
    "uniqueItems",
];
const COUNT_KEYWORDS: [&str; 1] = ["maxItems"];

/// Erreurs de `value` face à `schema` (vide : l'artefact est conforme).
pub(crate) fn violations(schema: &Value, value: &Value) -> Vec<String> {
    let mut errors = Vec::new();
    check(schema, schema, value, "$", &mut errors);
    errors
}

fn type_matches(name: &str, value: &Value) -> bool {
    match name {
        "object" => value.is_object(),
        "array" => value.is_array(),
        "string" => value.is_string(),
        "boolean" => value.is_boolean(),
        "null" => value.is_null(),
        "integer" => value.is_i64() || value.is_u64(),
        "number" => value.is_number(),
        _ => false,
    }
}

fn check(root: &Value, schema: &Value, value: &Value, path: &str, errors: &mut Vec<String>) {
    let Some(object) = schema.as_object() else {
        // `true`, ou un schéma sans contrainte.
        return;
    };
    for keyword in object.keys() {
        if !KNOWN_KEYWORDS.contains(&keyword.as_str())
            && !COUNT_KEYWORDS.contains(&keyword.as_str())
        {
            errors.push(format!("{path} : mot-clé `{keyword}` non vérifié par ce test"));
        }
    }
    if let Some(reference) = object.get("$ref").and_then(Value::as_str) {
        match reference.strip_prefix('#').and_then(|pointer| root.pointer(pointer)) {
            Some(target) => check(root, target, value, path, errors),
            None => errors.push(format!("{path} : référence `{reference}` introuvable")),
        }
    }
    if let Some(one_of) = object.get("oneOf").and_then(Value::as_array) {
        let matching = one_of
            .iter()
            .filter(|branch| {
                let mut branch_errors = Vec::new();
                check(root, branch, value, path, &mut branch_errors);
                branch_errors.is_empty()
            })
            .count();
        if matching != 1 {
            errors.push(format!("{path} : {matching} branches oneOf valides au lieu d'une"));
        }
    }
    if let Some(branches) = object.get("anyOf").and_then(Value::as_array) {
        let any = branches.iter().any(|branch| {
            let mut branch_errors = Vec::new();
            check(root, branch, value, path, &mut branch_errors);
            branch_errors.is_empty()
        });
        if !any {
            errors.push(format!("{path} : aucune branche anyOf valide"));
        }
    }
    if let Some(forbidden) = object.get("not") {
        let mut forbidden_errors = Vec::new();
        check(root, forbidden, value, path, &mut forbidden_errors);
        if forbidden_errors.is_empty() {
            errors.push(format!("{path} : valeur interdite par `not`"));
        }
    }
    if let Some(branches) = object.get("allOf").and_then(Value::as_array) {
        for branch in branches {
            check(root, branch, value, path, errors);
        }
    }
    if let (Some(condition), Some(consequence)) = (object.get("if"), object.get("then")) {
        let mut condition_errors = Vec::new();
        check(root, condition, value, path, &mut condition_errors);
        if condition_errors.is_empty() {
            check(root, consequence, value, path, errors);
        }
    }
    if let Some(expected) = object.get("type") {
        let names: Vec<&str> = match expected {
            Value::String(name) => vec![name.as_str()],
            Value::Array(list) => list.iter().filter_map(Value::as_str).collect(),
            _ => Vec::new(),
        };
        if !names.iter().any(|name| type_matches(name, value)) {
            errors.push(format!("{path} : type attendu parmi {}", names.join(", ")));
            return;
        }
    }
    if let Some(constant) = object.get("const")
        && constant != value
    {
        errors.push(format!("{path} : valeur {constant} attendue, trouvé {value}"));
    }
    if let Some(allowed) = object.get("enum").and_then(Value::as_array)
        && !allowed.contains(value)
    {
        errors.push(format!("{path} : valeur {value} hors de l'énumération"));
    }
    check_scalars(object, value, path, errors);
    if let Some(map) = value.as_object() {
        check_object(root, object, map, path, errors);
    }
    if let Some(list) = value.as_array() {
        if let Some(min) = object.get("minItems").and_then(Value::as_u64)
            && (list.len() as u64) < min
        {
            errors.push(format!(
                "{path} : au moins {} attendu{}",
                nemo_core::count_noun(min, "élément", "éléments"),
                if min > 1 { "s" } else { "" }
            ));
        }
        if let Some(max) = object.get("maxItems").and_then(Value::as_u64)
            && (list.len() as u64) > max
        {
            errors.push(format!(
                "{path} : au plus {} attendu{}",
                nemo_core::count_noun(max, "élément", "éléments"),
                if max > 1 { "s" } else { "" }
            ));
        }
        if object.get("uniqueItems").and_then(Value::as_bool) == Some(true)
            && list.iter().enumerate().any(|(index, item)| list[..index].contains(item))
        {
            errors.push(format!("{path} : éléments en double"));
        }
        if let Some(items) = object.get("items") {
            for (index, item) in list.iter().enumerate() {
                check(root, items, item, &format!("{path}[{index}]"), errors);
            }
        }
    }
}

fn check_scalars(
    object: &serde_json::Map<String, Value>,
    value: &Value,
    path: &str,
    errors: &mut Vec<String>,
) {
    if let Some(number) = value.as_f64() {
        if let Some(min) = object.get("minimum").and_then(Value::as_f64)
            && number < min
        {
            errors.push(format!("{path} : {number} sous le minimum {min}"));
        }
        if let Some(max) = object.get("maximum").and_then(Value::as_f64)
            && number > max
        {
            errors.push(format!("{path} : {number} au-dessus du maximum {max}"));
        }
    }
    if let Some(text) = value.as_str() {
        let length = text.chars().count() as u64;
        if let Some(min) = object.get("minLength").and_then(Value::as_u64)
            && length < min
        {
            errors.push(format!("{path} : texte plus court que {min}"));
        }
        if let Some(max) = object.get("maxLength").and_then(Value::as_u64)
            && length > max
        {
            errors.push(format!("{path} : texte plus long que {max}"));
        }
        match object.get("format").and_then(Value::as_str) {
            Some("uuid") if uuid::Uuid::parse_str(text).is_err() => {
                errors.push(format!("{path} : `{text}` n'est pas un UUID"));
            }
            Some("date-time") if chrono::DateTime::parse_from_rfc3339(text).is_err() => {
                errors.push(format!("{path} : `{text}` n'est pas une date RFC 3339"));
            }
            Some("uuid" | "date-time") | None => {}
            Some(other) => errors.push(format!("{path} : format `{other}` non vérifié")),
        }
        if let Some(pattern) = object.get("pattern").and_then(Value::as_str) {
            match regex::Regex::new(pattern) {
                Ok(regex) if !regex.is_match(text) => {
                    errors.push(format!("{path} : `{text}` ne respecte pas `{pattern}`"));
                }
                Ok(_) => {}
                Err(error) => errors.push(format!("{path} : motif invalide : {error}")),
            }
        }
    }
}

fn check_object(
    root: &Value,
    schema: &serde_json::Map<String, Value>,
    map: &serde_json::Map<String, Value>,
    path: &str,
    errors: &mut Vec<String>,
) {
    if let Some(required) = schema.get("required").and_then(Value::as_array) {
        for key in required.iter().filter_map(Value::as_str) {
            if !map.contains_key(key) {
                errors.push(format!("{path} : clé `{key}` absente"));
            }
        }
    }
    let properties = schema.get("properties").and_then(Value::as_object);
    for (key, member) in map {
        let child = format!("{path}.{key}");
        match properties.and_then(|known| known.get(key)) {
            Some(property_schema) => check(root, property_schema, member, &child, errors),
            None => match schema.get("additionalProperties") {
                Some(Value::Bool(false)) => errors.push(format!("{child} : clé non prévue")),
                Some(extra @ Value::Object(_)) => check(root, extra, member, &child, errors),
                _ => {}
            },
        }
    }
}
