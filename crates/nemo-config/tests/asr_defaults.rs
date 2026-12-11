use nemo_config::DefaultsRegistry;

#[test]
fn asr_preferences_are_supported_as_non_secret_defaults() -> Result<(), Box<dyn std::error::Error>>
{
    let mut registry = DefaultsRegistry::default();
    registry.set("asr.default_engine", "whisper.cpp")?;
    registry.set("asr.default_model", "large-v3")?;
    registry.set("asr.default_transcribe_set", "standard-cpu")?;
    registry.set("asr.language", "fr")?;
    registry.set("asr.timeout_seconds", "7200")?;
    registry.validate()?;
    assert_eq!(registry.values.len(), 5);
    Ok(())
}

#[test]
fn invalid_asr_default_values_are_rejected() {
    let invalid = [
        ("asr.default_engine", "whisper"),
        ("asr.default_model", "max"),
        ("asr.default_model", "large-v3-turbo"),
        ("asr.default_transcribe_set", "../escape"),
        ("asr.language", "français"),
        ("asr.timeout_seconds", "0"),
    ];
    for (key, value) in invalid {
        let mut registry = DefaultsRegistry::default();
        assert!(registry.set(key, value).is_err(), "{key}={value} doit être refusé");
    }
}
