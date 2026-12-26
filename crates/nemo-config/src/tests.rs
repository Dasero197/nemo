//! Tests du chargement, de la migration et de la validation des defaults.

use crate::{
    DefaultsFile, defaults, initialize, load::EMBEDDED_DEFAULTS, validate::CURRENT_SCHEMA_VERSION,
};

#[test]
fn embedded_defaults_parse_and_validate() {
    let defaults = DefaultsFile::parse(EMBEDDED_DEFAULTS).unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(defaults.schema_version, CURRENT_SCHEMA_VERSION);
    assert_eq!(defaults.app.timezone, "Africa/Porto-Novo");
}

/// Les tests de tout le workspace partagent `defaults()` : s'ils lisaient le
/// defaults.json installé sur la machine, leur résultat dépendrait de la version de
/// Nemo installée. `.cargo/config.toml` pointe `NEMO_DEFAULTS_PATH` sur le dépôt.
#[test]
fn tests_read_the_repository_defaults_not_an_installed_copy()
-> Result<(), Box<dyn std::error::Error>> {
    let configured = std::env::var_os("NEMO_DEFAULTS_PATH")
        .ok_or("NEMO_DEFAULTS_PATH absent : lance les tests avec cargo depuis le dépôt")?;
    let repository = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../config/defaults.json")
        .canonicalize()?;
    assert_eq!(std::path::PathBuf::from(configured).canonicalize()?, repository);
    Ok(())
}

#[test]
fn retired_provider_settings_from_an_installed_file_are_ignored()
-> Result<(), Box<dyn std::error::Error>> {
    let mut value: serde_json::Value = serde_json::from_str(EMBEDDED_DEFAULTS)?;
    let ai = value.get_mut("ai").and_then(serde_json::Value::as_object_mut).ok_or("ai")?;
    let insert = |block: &mut serde_json::Map<String, serde_json::Value>,
                  group: &str,
                  key: &str,
                  retired: serde_json::Value|
     -> Result<(), Box<dyn std::error::Error>> {
        block
            .get_mut(group)
            .and_then(serde_json::Value::as_object_mut)
            .ok_or("groupe absent")?
            .insert(key.to_owned(), retired);
        Ok(())
    };
    insert(ai, "request_accounting", "multimodal_accounting", "unsupported".into())?;
    insert(ai, "output_estimation", "map_overlap_percent", 3.into())?;
    insert(ai, "token_budget", "map_overlap_divisor", 16.into())?;
    insert(ai, "token_budget", "output_escalation_multiplier", 2.into())?;
    let budget = ai
        .get_mut("token_budget")
        .and_then(serde_json::Value::as_object_mut)
        .ok_or("token_budget")?;
    let multiplier = budget.remove("reduce_fan_in_multiplier").ok_or("multiplicateur")?;
    budget.insert("reduce_output_group_balance_divisor".to_owned(), multiplier);

    let defaults = DefaultsFile::parse(&serde_json::to_string(&value)?)?;
    assert_eq!(defaults.ai.token_budget.reduce_fan_in_multiplier, 2);
    Ok(())
}

#[test]
fn ai_defaults_are_available_and_legacy_defaults_remain_readable() {
    let defaults = DefaultsFile::parse(EMBEDDED_DEFAULTS)
        .unwrap_or_else(|error| panic!("defaults IA invalides : {error}"));
    assert_eq!(defaults.ai.generation.timeout_seconds, 120);
    assert_eq!(defaults.ai.token_budget.map_input_context_divisor, 32);

    let mut legacy: serde_json::Value = serde_json::from_str(EMBEDDED_DEFAULTS)
        .unwrap_or_else(|error| panic!("JSON historique invalide : {error}"));
    let root = legacy.as_object_mut().unwrap_or_else(|| panic!("racine JSON invalide"));
    root.remove("ai");
    legacy["llm"]["generation"]["timeout_seconds"] = serde_json::json!(245);
    legacy["llm"]["generation"]["temperature"] = serde_json::json!(0.75);
    legacy["llm"]["base_urls"]["ollama"] = serde_json::json!("http://127.0.0.1:11435");
    legacy["llm"]["runtime"]["max_requests_per_minute"] = serde_json::json!(73);
    legacy["llm"]["runtime"]["max_concurrent_requests"] = serde_json::json!(4);
    legacy["llm"]["tokenizer"]["backend"] = serde_json::json!("tiktoken");
    legacy["llm"]["tokenizer"]["encoding"] = serde_json::json!("cl100k_base");
    legacy["llm"]["request_accounting"]["fixed_overhead_tokens"] = serde_json::json!(12);
    legacy["llm"]["output_estimation"]["map_output_percent"] = serde_json::json!(31);
    legacy["llm"]["model_contract"]["context_utilization_percent"] = serde_json::json!(72);
    legacy["llm"]["model_contract"]["max_estimation_error_percent"] = serde_json::json!(25);
    legacy["llm"]["digest_budget"]["map_input_context_divisor"] = serde_json::json!(19);
    legacy["llm"]["retry"]["max_attempts"] = serde_json::json!(8);
    legacy["llm"]["retry"]["base_delay_ms"] = serde_json::json!(700);

    let old_defaults = DefaultsFile::parse(&legacy.to_string())
        .unwrap_or_else(|error| panic!("anciens defaults non migrables : {error}"));
    assert_eq!(old_defaults.ai.generation.timeout_seconds, 245);
    assert!((old_defaults.ai.generation.temperature - 0.75).abs() < f32::EPSILON);
    assert_eq!(old_defaults.ai.base_urls.ollama, "http://127.0.0.1:11435");
    assert_eq!(old_defaults.ai.runtime.max_requests_per_minute, Some(73));
    assert_eq!(old_defaults.ai.runtime.max_concurrent_requests, 4);
    assert_eq!(old_defaults.ai.tokenizer.backend, "tiktoken");
    assert_eq!(old_defaults.ai.tokenizer.encoding.as_deref(), Some("cl100k_base"));
    assert_eq!(old_defaults.ai.request_accounting.fixed_overhead_tokens, 12);
    assert_eq!(old_defaults.ai.output_estimation.map_output_percent, 31);
    assert_eq!(old_defaults.ai.model_contract.context_utilization_percent, 72);
    assert_eq!(old_defaults.ai.token_budget.map_input_context_divisor, 19);
    assert_eq!(old_defaults.ai.retry.max_attempts, 8);
    assert_eq!(old_defaults.ai.retry.base_delay_ms, 700);
}

#[test]
fn explicit_ai_defaults_are_not_overwritten_by_legacy_llm_values()
-> Result<(), Box<dyn std::error::Error>> {
    // Un fichier installé par 0.5.x porte `ai` et `llm` : `ai` fait foi, `llm` est ignoré.
    let mut value: serde_json::Value = serde_json::from_str(EMBEDDED_DEFAULTS)?;
    value["llm"] = value["ai"].clone();
    let budget =
        value["llm"].as_object_mut().ok_or("llm")?.remove("token_budget").ok_or("budget")?;
    value["llm"]["digest_budget"] = budget;
    value["llm"]["generation"]["timeout_seconds"] = serde_json::json!(240);
    value["ai"]["generation"]["timeout_seconds"] = serde_json::json!(90);

    let defaults = DefaultsFile::parse(&value.to_string())?;
    assert_eq!(defaults.ai.generation.timeout_seconds, 90);
    Ok(())
}

#[test]
fn the_shipped_defaults_no_longer_carry_the_llm_block() -> Result<(), Box<dyn std::error::Error>> {
    let value: serde_json::Value = serde_json::from_str(EMBEDDED_DEFAULTS)?;
    assert!(value.get("llm").is_none());
    let schema: serde_json::Value =
        serde_json::from_str(include_str!("../../../schemas/defaults.schema.json"))?;
    assert!(schema["properties"].get("llm").is_none());
    assert!(!schema["required"].as_array().ok_or("required")?.iter().any(|key| key == "llm"));
    Ok(())
}

#[test]
fn invalid_ai_runtime_defaults_are_rejected() -> Result<(), Box<dyn std::error::Error>> {
    let mut value: serde_json::Value = serde_json::from_str(EMBEDDED_DEFAULTS)?;
    value["ai"]["runtime"]["max_concurrent_requests"] = serde_json::json!(0);
    assert!(DefaultsFile::parse(&value.to_string()).is_err());
    Ok(())
}

#[test]
fn ai_retry_defaults_do_not_have_the_legacy_ten_attempt_ceiling()
-> Result<(), Box<dyn std::error::Error>> {
    let mut value: serde_json::Value = serde_json::from_str(EMBEDDED_DEFAULTS)?;
    value["ai"]["retry"]["max_attempts"] = serde_json::json!(11);
    assert!(DefaultsFile::parse(&value.to_string()).is_ok());
    Ok(())
}

#[test]
fn ollama_window_presets_must_be_a_non_empty_increasing_list()
-> Result<(), Box<dyn std::error::Error>> {
    let mut value: serde_json::Value = serde_json::from_str(EMBEDDED_DEFAULTS)?;
    let shipped = DefaultsFile::parse(EMBEDDED_DEFAULTS)?;
    assert_eq!(shipped.ai.ollama.context_window_presets, [8_192, 32_768]);
    for invalid in [serde_json::json!([]), serde_json::json!([32768, 8192]), serde_json::json!([0])]
    {
        value["ai"]["ollama"]["context_window_presets"] = invalid.clone();
        assert!(DefaultsFile::parse(&value.to_string()).is_err(), "{invalid}");
    }
    Ok(())
}

#[test]
fn invalid_ai_token_budget_defaults_are_rejected() -> Result<(), Box<dyn std::error::Error>> {
    let mut value: serde_json::Value = serde_json::from_str(EMBEDDED_DEFAULTS)?;
    value["ai"]["token_budget"]["map_input_context_divisor"] = serde_json::json!(0);
    assert!(DefaultsFile::parse(&value.to_string()).is_err());
    Ok(())
}

#[test]
fn initialization_reuses_one_immutable_instance() {
    let first = initialize().unwrap_or_else(|error| panic!("defaults invalides : {error}"));
    let second = defaults();
    assert!(std::ptr::eq(first, second));
}

#[test]
fn invalid_default_limits_are_rejected() {
    let invalid = EMBEDDED_DEFAULTS.replace("\"search_limit\": 20", "\"search_limit\": 0");
    assert!(DefaultsFile::parse(&invalid).is_err());
}

#[test]
fn older_installed_defaults_receive_new_asr_keys_without_overwriting_existing_values()
-> Result<(), Box<dyn std::error::Error>> {
    let mut value: serde_json::Value = serde_json::from_str(EMBEDDED_DEFAULTS)?;
    let user_defaults = value
        .get_mut("user_defaults")
        .and_then(serde_json::Value::as_object_mut)
        .ok_or("user_defaults")?;
    for key in [
        "asr.default_engine",
        "asr.default_transcribe_set",
        "asr.language",
        "asr.timeout_seconds",
        "asr.whisper_cpp_program",
    ] {
        user_defaults.remove(key);
    }
    user_defaults.insert("asr.default_model".to_owned(), "tiny".into());

    let older = DefaultsFile::parse(&serde_json::to_string(&value)?)?;
    assert_eq!(
        older.user_defaults.get("asr.default_engine").map(String::as_str),
        Some("faster-whisper")
    );
    assert_eq!(older.user_defaults.get("asr.default_model").map(String::as_str), Some("tiny"));
    assert_eq!(
        older.user_defaults.get("asr.default_transcribe_set").map(String::as_str),
        Some("standard")
    );
    assert_eq!(
        older.user_defaults.get("asr.whisper_cpp_program").map(String::as_str),
        Some("whisper-cli")
    );
    Ok(())
}

/// Le fichier livré est la seule source des valeurs : une clé absente d'un
/// fichier installé plus ancien vient du fichier embarqué, à toute profondeur,
/// et une valeur présente n'est jamais remplacée.
#[test]
fn older_installed_defaults_are_completed_from_the_embedded_file_at_any_depth()
-> Result<(), Box<dyn std::error::Error>> {
    let shipped = DefaultsFile::parse(EMBEDDED_DEFAULTS)?;
    let mut value: serde_json::Value = serde_json::from_str(EMBEDDED_DEFAULTS)?;
    let ai = value.get_mut("ai").and_then(serde_json::Value::as_object_mut).ok_or("ai")?;
    ai.remove("provider_pages");
    let runtime =
        ai.get_mut("runtime").and_then(serde_json::Value::as_object_mut).ok_or("runtime")?;
    runtime.remove("max_quota_wait_seconds");
    runtime.insert("cooldown_base_seconds".to_owned(), 45.into());

    let older = DefaultsFile::parse(&serde_json::to_string(&value)?)?;
    assert_eq!(older.ai.provider_pages.gemini.api_keys, shipped.ai.provider_pages.gemini.api_keys);
    assert_eq!(older.ai.runtime.max_quota_wait_seconds, shipped.ai.runtime.max_quota_wait_seconds);
    assert_eq!(older.ai.runtime.cooldown_base_seconds, 45);
    Ok(())
}

#[test]
fn an_old_key_name_beside_its_new_name_is_refused() -> Result<(), Box<dyn std::error::Error>> {
    let mut value: serde_json::Value = serde_json::from_str(EMBEDDED_DEFAULTS)?;
    value
        .get_mut("cli")
        .and_then(serde_json::Value::as_object_mut)
        .ok_or("cli")?
        .insert("find_limit".to_owned(), 7.into());
    assert!(DefaultsFile::parse(&serde_json::to_string(&value)?).is_err());

    let cli = value.get_mut("cli").and_then(serde_json::Value::as_object_mut).ok_or("cli")?;
    cli.remove("search_limit");
    assert_eq!(DefaultsFile::parse(&serde_json::to_string(&value)?)?.cli.search_limit, 7);
    Ok(())
}

/// Aucune valeur par défaut n'est recopiée en Rust : elle divergerait du fichier
/// livré sans que rien ne le signale.
#[test]
fn the_defaults_model_holds_no_rust_copy_of_a_value() {
    let model = include_str!("model.rs");
    for forbidden in ["impl Default for", "serde(default", "serde(alias"] {
        assert!(!model.contains(forbidden), "`{forbidden}` dans model.rs");
    }
}

#[test]
fn an_installed_file_from_before_the_audio_preferences_still_loads()
-> Result<(), Box<dyn std::error::Error>> {
    let mut value: serde_json::Value = serde_json::from_str(EMBEDDED_DEFAULTS)?;
    value
        .get_mut("cli")
        .and_then(serde_json::Value::as_object_mut)
        .ok_or("cli")?
        .insert("audio_enhancement".to_owned(), "speech".into());
    value
        .pointer_mut("/audio/normalization")
        .and_then(serde_json::Value::as_object_mut)
        .ok_or("audio.normalization")?
        .insert("enhancement".to_owned(), "lecture_room".into());
    let user_defaults = value
        .get_mut("user_defaults")
        .and_then(serde_json::Value::as_object_mut)
        .ok_or("user_defaults")?;
    user_defaults.retain(|key, _| !key.starts_with("audio."));

    let older = DefaultsFile::parse(&serde_json::to_string(&value)?)?;
    assert_eq!(older.user_defaults.get("audio.profile").map(String::as_str), Some("speech"));
    assert_eq!(
        older.user_defaults.get("audio.voice_enhancement").map(String::as_str),
        Some("none")
    );
    // Le profil personnalisé est gardé pour être repris ; `speech`, la valeur que
    // 0.5.2 livrait, ne l'est pas.
    assert_eq!(
        older.retired_audio_profile,
        crate::RetiredAudioProfile {
            transcription: Some("lecture_room".to_owned()),
            normalize: None
        }
    );
    Ok(())
}

#[test]
fn the_shipped_file_carries_no_retired_audio_profile() {
    let shipped = DefaultsFile::parse(EMBEDDED_DEFAULTS).unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(shipped.retired_audio_profile, crate::RetiredAudioProfile::default());
}

#[test]
fn shipped_audio_preferences_are_validated() {
    for (valid, invalid) in [
        ("\"audio.profile\": \"speech\"", "\"audio.profile\": \"lecture_room\""),
        ("\"audio.voice_enhancement\": \"none\"", "\"audio.voice_enhancement\": \"deep_filter\""),
        ("\"audio.rnnoise.mix_percent\": \"50\"", "\"audio.rnnoise.mix_percent\": \"0\""),
        (
            "\"audio.deep_filter.attenuation_limit_db\": \"6\"",
            "\"audio.deep_filter.attenuation_limit_db\": \"101\"",
        ),
    ] {
        assert!(EMBEDDED_DEFAULTS.contains(valid), "{valid}");
        assert!(DefaultsFile::parse(&EMBEDDED_DEFAULTS.replace(valid, invalid)).is_err());
    }
}

#[test]
fn load_from_path_accepts_the_repository_defaults() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../config/defaults.json");
    let loaded = crate::load_from_path(&path).unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(loaded.schema_version, CURRENT_SCHEMA_VERSION);
}

#[test]
fn load_from_path_refuses_an_oversized_file() {
    let directory = tempfile::tempdir().unwrap_or_else(|error| panic!("{error}"));
    let path = directory.path().join("defaults.json");
    let mut content = EMBEDDED_DEFAULTS.to_owned();
    content.push_str(&" ".repeat(1024 * 1024 + 1));
    std::fs::write(&path, content).unwrap_or_else(|error| panic!("{error}"));
    let error =
        crate::load_from_path(&path).err().map(|error| error.to_string()).unwrap_or_default();
    assert!(error.contains("dépasse la limite"), "{error}");
    assert!(error.contains(&path.display().to_string()), "{error}");
}

#[test]
fn load_from_path_refuses_a_directory() {
    let directory = tempfile::tempdir().unwrap_or_else(|error| panic!("{error}"));
    let error = crate::load_from_path(directory.path())
        .err()
        .map(|error| error.to_string())
        .unwrap_or_default();
    assert!(error.contains("fichier régulier non symbolique"), "{error}");
}

#[cfg(unix)]
#[test]
fn load_from_path_refuses_a_symlink() {
    let directory = tempfile::tempdir().unwrap_or_else(|error| panic!("{error}"));
    let target = directory.path().join("real.json");
    std::fs::write(&target, EMBEDDED_DEFAULTS).unwrap_or_else(|error| panic!("{error}"));
    let link = directory.path().join("defaults.json");
    std::os::unix::fs::symlink(&target, &link).unwrap_or_else(|error| panic!("{error}"));
    let error =
        crate::load_from_path(&link).err().map(|error| error.to_string()).unwrap_or_default();
    assert!(error.contains("fichier régulier non symbolique"), "{error}");
}

#[test]
fn load_from_path_reports_a_missing_file_as_a_read_error() {
    let directory = tempfile::tempdir().unwrap_or_else(|error| panic!("{error}"));
    let error = crate::load_from_path(&directory.path().join("absent.json"))
        .err()
        .unwrap_or_else(|| panic!("erreur attendue"));
    assert!(matches!(error, crate::DefaultsError::Read { .. }), "{error}");
}

#[test]
fn load_from_path_refuses_a_non_utf8_file() {
    let directory = tempfile::tempdir().unwrap_or_else(|error| panic!("{error}"));
    let path = directory.path().join("defaults.json");
    std::fs::write(&path, [0xff, 0xfe, 0x00]).unwrap_or_else(|error| panic!("{error}"));
    let error = crate::load_from_path(&path).err().unwrap_or_else(|| panic!("erreur attendue"));
    assert!(matches!(error, crate::DefaultsError::Invalid(_)), "{error}");
    let message = error.to_string();
    assert!(message.contains("UTF-8"), "{message}");
    assert!(message.contains(&path.display().to_string()), "{message}");
}

#[test]
fn deep_filter_timeout_factor_is_bounded() {
    for invalid in ["0", "101"] {
        let source = EMBEDDED_DEFAULTS.replace(
            "\"deep_filter_timeout_realtime_factor\": 2",
            &format!("\"deep_filter_timeout_realtime_factor\": {invalid}"),
        );
        assert!(DefaultsFile::parse(&source).is_err(), "{invalid}");
    }
}

#[test]
fn older_installed_defaults_receive_the_deep_filter_timeout_factor()
-> Result<(), Box<dyn std::error::Error>> {
    let mut value: serde_json::Value = serde_json::from_str(EMBEDDED_DEFAULTS)?;
    let audio = value.get_mut("audio").and_then(serde_json::Value::as_object_mut).ok_or("audio")?;
    audio.remove("deep_filter_timeout_realtime_factor");
    let older = DefaultsFile::parse(&serde_json::to_string(&value)?)?;
    assert_eq!(older.audio.deep_filter_timeout_realtime_factor, 2);
    Ok(())
}

#[test]
fn the_postpone_delay_is_shipped_bounded_and_filled_into_older_files()
-> Result<(), Box<dyn std::error::Error>> {
    let key = "onboarding.postpone_hours";
    let shipped = DefaultsFile::parse(EMBEDDED_DEFAULTS)?;
    assert_eq!(shipped.user_defaults.get(key).map(String::as_str), Some("24"));

    let mut value: serde_json::Value = serde_json::from_str(EMBEDDED_DEFAULTS)?;
    value["user_defaults"].as_object_mut().ok_or("user_defaults")?.remove(key);
    let older = DefaultsFile::parse(&serde_json::to_string(&value)?)?;
    assert_eq!(older.user_defaults.get(key).map(String::as_str), Some("24"));

    for invalid in ["0", "721", "un jour"] {
        value["user_defaults"][key] = invalid.into();
        assert!(DefaultsFile::parse(&value.to_string()).is_err(), "{invalid}");
    }
    value["user_defaults"][key] = "720".into();
    assert!(DefaultsFile::parse(&value.to_string()).is_ok());
    Ok(())
}

#[test]
fn the_workload_thresholds_are_shipped_bounded_and_filled_into_older_files()
-> Result<(), Box<dyn std::error::Error>> {
    let keys = [
        ("workload.warn_calls", "40", "1000001"),
        ("workload.confirm_calls", "500", "1000001"),
        ("workload.warn_amplification", "8", "1001"),
        ("workload.confirm_amplification", "20", "1001"),
    ];
    let shipped = DefaultsFile::parse(EMBEDDED_DEFAULTS)?;
    let mut value: serde_json::Value = serde_json::from_str(EMBEDDED_DEFAULTS)?;
    for (key, default, too_large) in keys {
        assert_eq!(shipped.user_defaults.get(key).map(String::as_str), Some(default), "{key}");
        // Un fichier écrit avant ces clés reçoit les valeurs livrées.
        let mut older = value.clone();
        older["user_defaults"].as_object_mut().ok_or("user_defaults")?.remove(key);
        let older = DefaultsFile::parse(&older.to_string())?;
        assert_eq!(older.user_defaults.get(key).map(String::as_str), Some(default), "{key}");
        for invalid in [too_large, "-1", "beaucoup"] {
            value["user_defaults"][key] = invalid.into();
            assert!(DefaultsFile::parse(&value.to_string()).is_err(), "{key} = {invalid}");
        }
        // Zéro désactive un seuil : il reste accepté.
        value["user_defaults"][key] = "0".into();
        assert!(DefaultsFile::parse(&value.to_string()).is_ok(), "{key} = 0");
        value["user_defaults"][key] = default.into();
    }
    Ok(())
}

#[test]
fn load_from_path_names_the_file_and_speaks_french_on_a_syntax_error() {
    let directory = tempfile::tempdir().unwrap_or_else(|error| panic!("{error}"));
    let path = directory.path().join("defaults.json");
    std::fs::write(&path, "{").unwrap_or_else(|error| panic!("{error}"));
    let error =
        crate::load_from_path(&path).err().map(|error| error.to_string()).unwrap_or_default();
    assert!(error.contains(&path.display().to_string()), "{error}");
    assert!(error.contains("le fichier se termine trop tôt"), "{error}");
    assert!(!error.contains("EOF"), "{error}");
    assert_eq!(
        error.matches("configuration des valeurs par défaut invalide").count(),
        1,
        "{error}"
    );
}

#[test]
fn the_hesitation_list_is_shipped_with_the_seven_words_and_filled_into_older_files()
-> Result<(), Box<dyn std::error::Error>> {
    let key = "transcript.hesitations";
    let shipped = DefaultsFile::parse(EMBEDDED_DEFAULTS)?;
    assert_eq!(
        shipped.user_defaults.get(key).map(String::as_str),
        Some("euh,heu,hum,hmm,mmh,uh,erm")
    );
    let mut value: serde_json::Value = serde_json::from_str(EMBEDDED_DEFAULTS)?;
    value["user_defaults"].as_object_mut().ok_or("user_defaults")?.remove(key);
    let older = DefaultsFile::parse(&value.to_string())?;
    assert_eq!(
        older.user_defaults.get(key).map(String::as_str),
        Some("euh,heu,hum,hmm,mmh,uh,erm")
    );
    value["user_defaults"][key] = "".into();
    assert!(DefaultsFile::parse(&value.to_string()).is_ok(), "liste vide");
    value["user_defaults"][key] = "euh,12".into();
    assert!(DefaultsFile::parse(&value.to_string()).is_err());
    Ok(())
}
