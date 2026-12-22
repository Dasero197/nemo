//! `schemas/defaults.schema.json` décrit exactement `config/defaults.json`.
//!
//! Un petit validateur fermé couvre les seuls mots-clés que le schéma emploie et
//! refuse tout autre mot-clé : un schéma qui en ajouterait un sans que ce test le
//! vérifie échoue au lieu d'être ignoré en silence.

use serde_json::{Map, Value};

use crate::{
    RetiredAudioProfile,
    legacy::{
        migrate_legacy_llm_defaults, strip_retired_audio_defaults, strip_retired_provider_defaults,
    },
    load::EMBEDDED_DEFAULTS,
};

const SCHEMA: &str = include_str!("../../../schemas/defaults.schema.json");

const SUPPORTED_KEYWORDS: [&str; 18] = [
    "$schema",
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
    "propertyNames",
    "items",
    "minItems",
    "maxItems",
];

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn parse(text: &str) -> Result<Value, serde_json::Error> {
    serde_json::from_str(text)
}

fn schema_object<'a>(
    schema: &'a Value,
    path: &str,
    errors: &mut Vec<String>,
) -> Option<&'a Map<String, Value>> {
    let Some(object) = schema.as_object() else {
        errors.push(format!("{path} : le schéma doit être un objet"));
        return None;
    };
    for keyword in object.keys() {
        if !SUPPORTED_KEYWORDS.contains(&keyword.as_str()) {
            errors.push(format!("{path} : mot-clé `{keyword}` non vérifié par ce test"));
        }
    }
    Some(object)
}

fn has_type(value: &Value, name: &str) -> bool {
    match name {
        "object" => value.is_object(),
        "array" => value.is_array(),
        "string" => value.is_string(),
        "boolean" => value.is_boolean(),
        "null" => value.is_null(),
        "number" => value.is_number(),
        "integer" => value.is_i64() || value.is_u64(),
        _ => false,
    }
}

fn validate(schema: &Value, value: &Value, path: &str, errors: &mut Vec<String>) {
    let Some(rules) = schema_object(schema, path, errors) else {
        return;
    };
    if let Some(expected) = rules.get("type") {
        let names: Vec<&str> = match expected {
            Value::String(name) => vec![name.as_str()],
            Value::Array(names) => names.iter().filter_map(Value::as_str).collect(),
            _ => Vec::new(),
        };
        if !names.iter().any(|name| has_type(value, name)) {
            errors.push(format!("{path} : type attendu {expected}, valeur {value}"));
            return;
        }
    }
    if let Some(choices) = rules.get("enum").and_then(Value::as_array)
        && !choices.contains(value)
    {
        errors.push(format!("{path} : {value} hors de {}", Value::Array(choices.clone())));
    }
    if let Some(constant) = rules.get("const")
        && constant != value
    {
        errors.push(format!("{path} : {value} au lieu de {constant}"));
    }
    if let Some(number) = value.as_f64() {
        if let Some(minimum) = rules.get("minimum").and_then(Value::as_f64)
            && number < minimum
        {
            errors.push(format!("{path} : {number} < minimum {minimum}"));
        }
        if let Some(maximum) = rules.get("maximum").and_then(Value::as_f64)
            && number > maximum
        {
            errors.push(format!("{path} : {number} > maximum {maximum}"));
        }
    }
    if let Some(text) = value.as_str() {
        validate_string(rules, text, path, errors);
    }
    if let Some(object) = value.as_object() {
        validate_object(rules, object, path, errors);
    }
    if let Some(items) = value.as_array() {
        validate_array(rules, items, path, errors);
    }
}

fn validate_array(
    rules: &Map<String, Value>,
    items: &[Value],
    path: &str,
    errors: &mut Vec<String>,
) {
    let count = items.len() as u64;
    if rules.get("minItems").and_then(Value::as_u64).is_some_and(|minimum| count < minimum) {
        errors.push(format!("{path} : {count} élément(s), moins que le minimum"));
    }
    if rules.get("maxItems").and_then(Value::as_u64).is_some_and(|maximum| count > maximum) {
        errors.push(format!("{path} : {count} élément(s), plus que le maximum"));
    }
    if let Some(schema) = rules.get("items") {
        for (index, item) in items.iter().enumerate() {
            validate(schema, item, &format!("{path}[{index}]"), errors);
        }
    }
}

fn validate_string(rules: &Map<String, Value>, text: &str, path: &str, errors: &mut Vec<String>) {
    let length = text.chars().count() as u64;
    if rules.get("minLength").and_then(Value::as_u64).is_some_and(|minimum| length < minimum) {
        errors.push(format!("{path} : « {text} » trop court"));
    }
    if rules.get("maxLength").and_then(Value::as_u64).is_some_and(|maximum| length > maximum) {
        errors.push(format!("{path} : « {text} » trop long"));
    }
    if let Some(pattern) = rules.get("pattern").and_then(Value::as_str) {
        match regex::Regex::new(pattern) {
            Ok(expression) if expression.is_match(text) => {}
            Ok(_) => errors.push(format!("{path} : « {text} » ne suit pas {pattern}")),
            Err(error) => errors.push(format!("{path} : motif {pattern} invalide : {error}")),
        }
    }
}

fn validate_object(
    rules: &Map<String, Value>,
    object: &Map<String, Value>,
    path: &str,
    errors: &mut Vec<String>,
) {
    for required in rules.get("required").and_then(Value::as_array).into_iter().flatten() {
        if let Some(name) = required.as_str()
            && !object.contains_key(name)
        {
            errors.push(format!("{path} : clé requise `{name}` absente"));
        }
    }
    let properties = rules.get("properties").and_then(Value::as_object);
    for (name, child) in object {
        let child_path = format!("{path}.{name}");
        if let Some(names) = rules.get("propertyNames") {
            validate(names, &Value::String(name.clone()), &format!("{child_path} (nom)"), errors);
        }
        match (
            properties.and_then(|properties| properties.get(name)),
            rules.get("additionalProperties"),
        ) {
            (Some(child_schema), _) => validate(child_schema, child, &child_path, errors),
            (None, Some(Value::Bool(false))) => {
                errors.push(format!("{child_path} : clé inconnue du schéma"));
            }
            (None, Some(additional)) if additional.is_object() => {
                validate(additional, child, &child_path, errors);
            }
            (None, _) => {}
        }
    }
}

fn errors_for(value: &Value) -> Result<Vec<String>, serde_json::Error> {
    let schema = parse(SCHEMA)?;
    let mut errors = Vec::new();
    validate(&schema, value, "$", &mut errors);
    Ok(errors)
}

/// Parcourt tout le schéma, même les branches qu'aucune valeur ne visite.
fn check_schema_shape(schema: &Value, path: &str, errors: &mut Vec<String>) {
    let Some(rules) = schema_object(schema, path, errors) else {
        return;
    };
    if let Some(properties) = rules.get("properties").and_then(Value::as_object) {
        if rules.get("additionalProperties") != Some(&Value::Bool(false)) {
            errors.push(format!("{path} : un objet décrit doit fermer `additionalProperties`"));
        }
        let required: Vec<&str> = rules
            .get("required")
            .and_then(Value::as_array)
            .map(|names| names.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        for name in properties.keys() {
            if !required.contains(&name.as_str()) {
                errors.push(format!("{path}.{name} : toute clé livrée est requise"));
            }
        }
        for name in &required {
            if !properties.contains_key(*name) {
                errors.push(format!("{path} : `{name}` requis mais non décrit"));
            }
        }
        for (name, child) in properties {
            check_schema_shape(child, &format!("{path}.{name}"), errors);
        }
    }
    for keyword in ["additionalProperties", "propertyNames", "items"] {
        if let Some(child) = rules.get(keyword).filter(|child| child.is_object()) {
            check_schema_shape(child, &format!("{path}[{keyword}]"), errors);
        }
    }
}

#[test]
fn the_shipped_defaults_satisfy_the_schema() -> TestResult {
    let errors = errors_for(&parse(EMBEDDED_DEFAULTS)?)?;
    assert!(errors.is_empty(), "{}", errors.join("\n"));
    Ok(())
}

#[test]
fn the_schema_is_closed_and_uses_only_checked_keywords() -> TestResult {
    let mut errors = Vec::new();
    check_schema_shape(&parse(SCHEMA)?, "$", &mut errors);
    assert!(errors.is_empty(), "{}", errors.join("\n"));
    Ok(())
}

#[test]
fn the_validator_rejects_missing_unknown_and_out_of_range_values() -> TestResult {
    let shipped = parse(EMBEDDED_DEFAULTS)?;

    let mut missing = shipped.clone();
    missing
        .pointer_mut("/ai/runtime")
        .and_then(Value::as_object_mut)
        .ok_or("ai.runtime")?
        .remove("cooldown_base_seconds");
    assert!(errors_for(&missing)?.iter().any(|error| error.contains("cooldown_base_seconds")));

    let mut unknown = shipped.clone();
    unknown
        .pointer_mut("/audio/normalization")
        .and_then(Value::as_object_mut)
        .ok_or("audio.normalization")?
        .insert("enhancement".to_owned(), Value::from("speech"));
    assert!(errors_for(&unknown)?.iter().any(|error| error.contains("enhancement")));

    let mut out_of_range = shipped.clone();
    *out_of_range
        .pointer_mut("/ai/runtime/max_concurrent_requests")
        .ok_or("max_concurrent_requests")? = Value::from(0);
    assert!(errors_for(&out_of_range)?.iter().any(|error| error.contains("minimum")));

    let mut wrong_type = shipped;
    *wrong_type.pointer_mut("/app/timezone").ok_or("app.timezone")? = Value::from(3);
    assert!(errors_for(&wrong_type)?.iter().any(|error| error.contains("type attendu")));
    Ok(())
}

#[test]
fn the_schema_states_the_url_schemes_the_loader_requires() -> TestResult {
    let shipped = parse(EMBEDDED_DEFAULTS)?;
    for (pointer, value) in [
        ("/ai/provider_pages/openai/api_keys", "http://example.test/keys"),
        ("/ai/base_urls/ollama", "ftp://example.test"),
    ] {
        let mut changed = shipped.clone();
        *changed.pointer_mut(pointer).ok_or(pointer)? = Value::from(value);
        assert!(
            errors_for(&changed)?.iter().any(|error| error.contains("ne suit pas")),
            "{pointer} : le schéma doit refuser {value}"
        );
    }
    let mut http = shipped;
    *http.pointer_mut("/ai/base_urls/ollama").ok_or("ollama")? = Value::from("http://h:1");
    assert!(errors_for(&http)?.is_empty());
    Ok(())
}

#[test]
fn the_schema_states_the_shape_of_the_timezone_and_the_tokenizer_hash() -> TestResult {
    let shipped = parse(EMBEDDED_DEFAULTS)?;
    for (pointer, value) in
        [("/app/timezone", ""), ("/app/timezone", "Not A Zone!"), ("/ai/tokenizer/sha256", "zz")]
    {
        let mut changed = shipped.clone();
        *changed.pointer_mut(pointer).ok_or(pointer)? = Value::from(value);
        assert!(!errors_for(&changed)?.is_empty(), "{pointer} : le schéma doit refuser {value:?}");
    }
    for (pointer, value) in [
        ("/app/timezone", "Etc/GMT+5"),
        ("/app/timezone", "America/Argentina/Buenos_Aires"),
        ("/app/timezone", "UTC"),
        ("/ai/tokenizer/sha256", &"ab".repeat(32)),
    ] {
        let mut changed = shipped.clone();
        *changed.pointer_mut(pointer).ok_or(pointer)? = Value::from(value);
        assert!(errors_for(&changed)?.is_empty(), "{pointer} : le schéma doit accepter {value}");
    }
    Ok(())
}

#[test]
fn the_validator_refuses_an_unchecked_keyword() -> TestResult {
    let mut schema = parse(SCHEMA)?;
    schema.as_object_mut().ok_or("racine")?.insert("oneOf".to_owned(), Value::Array(Vec::new()));
    let mut errors = Vec::new();
    check_schema_shape(&schema, "$", &mut errors);
    assert!(errors.iter().any(|error| error.contains("oneOf")));
    Ok(())
}

/// Les réglages retirés ne sont lus que dans les fichiers d'anciennes versions :
/// le fichier livré n'en contient plus aucun.
#[test]
fn the_legacy_normalisation_changes_nothing_in_the_shipped_file() -> TestResult {
    let shipped = parse(EMBEDDED_DEFAULTS)?;
    let mut normalised = shipped.clone();
    strip_retired_provider_defaults(&mut normalised);
    assert_eq!(strip_retired_audio_defaults(&mut normalised), RetiredAudioProfile::default());
    migrate_legacy_llm_defaults(&mut normalised)?;
    assert_eq!(normalised, shipped);
    Ok(())
}

#[test]
fn the_validator_checks_array_lengths_and_items() -> TestResult {
    let shipped = parse(EMBEDDED_DEFAULTS)?;
    let presets = "/ai/ollama/context_window_presets";
    for (invalid, expected) in [
        (serde_json::json!([]), "moins que le minimum"),
        (serde_json::json!([1, 2, 3, 4, 5, 6, 7, 8, 9]), "plus que le maximum"),
        (serde_json::json!(["8192"]), "type attendu"),
        (serde_json::json!([0]), "minimum"),
    ] {
        let mut value = shipped.clone();
        *value.pointer_mut(presets).ok_or("presets")? = invalid.clone();
        let errors = errors_for(&value)?;
        assert!(errors.iter().any(|error| error.contains(expected)), "{invalid} : {errors:?}");
    }
    Ok(())
}
