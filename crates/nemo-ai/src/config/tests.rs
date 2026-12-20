//! Tests du magasin de configuration IA : migration, sécurité du répertoire et écriture atomique.
use super::*;
use crate::{AiCapability, ProviderKind, ProviderProfile};

/// Dossier temporaire dont le chemin ne traverse aucun lien symbolique.
///
/// Sur macOS, le dossier temporaire est sous `/var`, lien vers `/private/var` :
/// la garde de répertoires le refuserait, comme tout chemin hors du dossier de
/// configuration de l'utilisateur qui traverse un lien.
struct TestDir {
    _guard: tempfile::TempDir,
    path: PathBuf,
}

impl TestDir {
    fn path(&self) -> &Path {
        &self.path
    }
}

fn tempdir() -> std::io::Result<TestDir> {
    let guard = tempfile::tempdir()?;
    #[cfg(unix)]
    let path = guard.path().canonicalize()?;
    #[cfg(not(unix))]
    let path = guard.path().to_path_buf();
    Ok(TestDir { _guard: guard, path })
}

#[test]
fn migrates_legacy_registry_once_and_preserves_the_source() -> Result<(), Box<dyn std::error::Error>>
{
    let directory = tempdir()?;
    let legacy_path = directory.path().join("providers.toml");
    let target_path = directory.path().join("ai").join("providers.toml");
    // Forme historique de nemo-llm : pas de capacités par profil, champ
    // `max_output_tokens` et registre v1 avec `default_provider`.
    let legacy_content = r#"
 schema_version = 1
 default_provider = "legacy-local"

 [[providers]]
 id = "legacy-local"
 kind = "ollama"
 model = "qwen-test"
 max_output_tokens = 4096
 "#;
    fs::write(&legacy_path, legacy_content)?;

    let store = AiConfigStore::new(&target_path).with_legacy_path(&legacy_path);
    let migrated = store.load()?;
    let profile = migrated
        .providers
        .get("legacy-local")
        .ok_or_else(|| std::io::Error::other("profil migré absent"))?;
    assert_eq!(profile.model, "qwen-test");
    assert_eq!(profile.legacy_max_output_tokens, Some(4096));
    assert!(profile.supports(AiCapability::TextGeneration));
    // Sans connexion, la migration s'arrête à la version minimale qui décrit le registre.
    assert_eq!(migrated.providers.schema_version, ProviderRegistry::PRE_CONNECTIONS_SCHEMA_VERSION);
    assert_eq!(
        migrated.providers.default_providers.get(&AiCapability::TextGeneration).map(String::as_str),
        Some("legacy-local")
    );
    assert_eq!(fs::read_to_string(&legacy_path)?, legacy_content);
    assert!(target_path.is_file());

    let serialized_target = fs::read_to_string(&target_path)?;
    assert!(!serialized_target.contains("max_output_tokens"));

    let reopened = store.load()?;
    let reopened_profile = reopened
        .providers
        .get("legacy-local")
        .ok_or_else(|| std::io::Error::other("profil migré absent après réouverture"))?;
    assert_eq!(reopened_profile.model, "qwen-test");
    assert!(reopened_profile.supports(AiCapability::TextGeneration));
    // Le champ historique est lisible pendant la migration, mais n'est pas
    // recopié dans le schéma courant : les budgets sont désormais calculés.
    assert_eq!(reopened_profile.legacy_max_output_tokens, None);
    Ok(())
}

#[test]
fn tokenizer_paths_are_relative_to_the_declaring_configuration_file()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempdir()?;
    let legacy_path = directory.path().join("providers.toml");
    let target_path = directory.path().join("ai").join("providers.toml");
    let sha = "a".repeat(64);
    // Chemin historique relatif au répertoire de l'ancien registre.
    fs::write(
        &legacy_path,
        format!(
            r#"
 schema_version = 2

 [[providers]]
 id = "local"
 kind = "ollama"
 model = "qwen-test"

 [providers.model_contract.tokenizer]
 backend = "hugging_face"
 tokenizer_file = "models/tokenizer.json"
 sha256 = "{sha}"
 "#
        ),
    )?;
    let store = AiConfigStore::new(&target_path).with_legacy_path(&legacy_path);
    let migrated = store.load()?;
    let expected_legacy = fs::canonicalize(directory.path())?.join("models/tokenizer.json");
    let tokenizer_of = |config: &AiConfig| {
        config
            .providers
            .get("local")
            .and_then(|profile| profile.model_contract.tokenizer.tokenizer_file.clone())
    };
    assert_eq!(tokenizer_of(&migrated), Some(expected_legacy.to_string_lossy().into_owned()));
    // Hors du nouveau répertoire : le chemin migré reste absolu et stable.
    assert_eq!(tokenizer_of(&store.load()?), tokenizer_of(&migrated));

    // Sous le répertoire de configuration : persisté en relatif, relu en absolu.
    let mut config = migrated;
    let inside = fs::canonicalize(directory.path().join("ai"))?.join("tok/tokenizer.json");
    if let Some(profile) =
        config.providers.providers.iter_mut().find(|profile| profile.id == "local")
    {
        profile.model_contract.tokenizer.tokenizer_file =
            Some(inside.to_string_lossy().into_owned());
    }
    store.save(&config)?;
    assert!(fs::read_to_string(&target_path)?.contains("tokenizer_file = \"tok/tokenizer.json\""));
    assert_eq!(tokenizer_of(&store.load()?), Some(inside.to_string_lossy().into_owned()));
    Ok(())
}

#[test]
fn migrates_an_existing_ai_config_schema_durably() -> Result<(), Box<dyn std::error::Error>> {
    let directory = tempdir()?;
    let target_path = directory.path().join("ai").join("providers.toml");
    let target_parent =
        target_path.parent().ok_or_else(|| std::io::Error::other("répertoire parent absent"))?;
    fs::create_dir_all(target_parent)?;
    fs::write(
        &target_path,
        "schema_version = 1\n\n[providers]\nschema_version = 2\nproviders = []\n",
    )?;

    let store = AiConfigStore::new(&target_path);
    let migrated = store.load()?;
    assert_eq!(migrated.providers.schema_version, ProviderRegistry::PRE_CONNECTIONS_SCHEMA_VERSION);
    let persisted = fs::read_to_string(&target_path)?;
    assert!(persisted.contains(&format!(
        "schema_version = {}",
        ProviderRegistry::PRE_CONNECTIONS_SCHEMA_VERSION
    )));
    Ok(())
}

#[test]
fn retired_profile_settings_are_dropped_and_the_file_rewritten()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempdir()?;
    let target_path = directory.path().join("ai").join("providers.toml");
    fs::create_dir_all(directory.path().join("ai"))?;
    fs::write(
        &target_path,
        format!(
            r#"schema_version = 1

[providers]
schema_version = {}

[[providers.providers]]
id = "local"
kind = "ollama"
model = "qwen-test"

[providers.providers.model_contract.request_accounting]
multimodal_accounting = "provider_reported"

[providers.providers.model_contract.output_estimation]
map_overlap_percent = 3

[providers.providers.token_budget_ratios]
map_overlap_divisor = 16
output_escalation_multiplier = 2
reduce_output_group_balance_divisor = 3
"#,
            ProviderRegistry::CURRENT_SCHEMA_VERSION
        ),
    )?;

    let loaded = AiConfigStore::new(&target_path).load()?;
    let profile = loaded.providers.get("local").ok_or("profil absent")?;
    assert_eq!(profile.token_budget_ratios.reduce_fan_in_multiplier, 3);
    let persisted = fs::read_to_string(&target_path)?;
    for retired in [
        "multimodal_accounting",
        "map_overlap_percent",
        "map_overlap_divisor",
        "reduce_output_group_balance_divisor",
    ] {
        assert!(!persisted.contains(retired), "{retired} doit disparaître du fichier");
    }
    assert!(persisted.contains("reduce_fan_in_multiplier = 3"));
    Ok(())
}

#[test]
fn invalid_new_config_does_not_fall_back_to_legacy_registry()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempdir()?;
    let legacy_path = directory.path().join("providers.toml");
    let target_path = directory.path().join("ai").join("providers.toml");
    let target_parent = target_path.parent().ok_or_else(|| {
        std::io::Error::other("répertoire parent de la configuration cible absent")
    })?;
    fs::create_dir_all(target_parent)?;
    fs::write(&legacy_path, "schema_version = 1\nproviders = []\n")?;
    fs::write(&target_path, "schema_version = 999\n")?;

    let store = AiConfigStore::new(&target_path).with_legacy_path(&legacy_path);
    assert!(store.load().is_err());
    Ok(())
}

#[cfg(unix)]
#[test]
fn rejects_symlinked_config_files() -> Result<(), Box<dyn std::error::Error>> {
    use std::os::unix::fs::symlink;

    let directory = tempdir()?;
    let target = directory.path().join("target.toml");
    let link = directory.path().join("providers.toml");
    fs::write(&target, "schema_version = 1\n")?;
    symlink(&target, &link)?;

    let store = AiConfigStore::new(&link);
    assert!(store.load().is_err());
    assert!(store.save(&AiConfig::default()).is_err());
    assert_eq!(fs::read_to_string(&target)?, "schema_version = 1\n");
    Ok(())
}

#[test]
fn rejects_invalid_legacy_registry_without_modifying_it() -> Result<(), Box<dyn std::error::Error>>
{
    let directory = tempdir()?;
    let legacy_path = directory.path().join("providers.toml");
    let target_path = directory.path().join("ai").join("providers.toml");
    let invalid_legacy = "schema_version = 99\nproviders = []\n";
    fs::write(&legacy_path, invalid_legacy)?;

    let store = AiConfigStore::new(&target_path).with_legacy_path(&legacy_path);
    assert!(store.load().is_err());
    assert_eq!(fs::read_to_string(&legacy_path)?, invalid_legacy);
    assert!(!target_path.exists());
    Ok(())
}

#[test]
fn load_returns_default_without_creating_missing_directories()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempdir()?;
    let target_path = directory.path().join("missing").join("ai").join("providers.toml");
    let loaded = AiConfigStore::new(&target_path).load()?;
    assert_eq!(loaded, AiConfig::default());
    assert!(!target_path.parent().ok_or("parent absent")?.exists());
    Ok(())
}

#[test]
fn rejects_oversized_configuration_files() -> Result<(), Box<dyn std::error::Error>> {
    let directory = tempdir()?;
    let path = directory.path().join("providers.toml");
    fs::write(&path, vec![b' '; (MAX_AI_CONFIG_BYTES + 1) as usize])?;
    assert!(AiConfigStore::new(&path).load().is_err());
    Ok(())
}

#[test]
fn save_replaces_existing_file_and_publishes_private_permissions()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempdir()?;
    let path = directory.path().join("nested").join("ai").join("providers.toml");
    let store = AiConfigStore::new(&path);
    let first = AiConfig::default();
    store.save(&first)?;
    let mut second = AiConfig::default();
    second.providers.upsert(ProviderProfile::new(
        "local-test".to_owned(),
        ProviderKind::Ollama,
        "qwen-test".to_owned(),
    ))?;
    store.save(&second)?;
    let reopened = store.load()?;
    assert_eq!(reopened, second);
    assert!(reopened.providers.get("local-test").is_some());

    let parent = path.parent().ok_or("parent absent")?;
    let entries = fs::read_dir(parent)?.count();
    assert_eq!(entries, 1, "aucun fichier temporaire ne doit rester après publication");

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&path)?.permissions().mode() & 0o777;
        assert_eq!(
            mode & 0o077,
            0,
            "la configuration ne doit pas être lisible par le groupe ou les autres"
        );
    }
    Ok(())
}

#[test]
fn rejects_malformed_and_non_regular_configuration_files() -> Result<(), Box<dyn std::error::Error>>
{
    let directory = tempdir()?;
    let malformed = directory.path().join("malformed.toml");
    fs::write(&malformed, "schema_version = [")?;
    assert!(AiConfigStore::new(&malformed).load().is_err());

    let directory_path = directory.path().join("directory.toml");
    fs::create_dir(&directory_path)?;
    assert!(AiConfigStore::new(&directory_path).load().is_err());
    assert!(AiConfigStore::new(&directory_path).save(&AiConfig::default()).is_err());
    Ok(())
}

#[cfg(unix)]
#[test]
fn rejects_symlinked_parent_directories_for_load_and_save() -> Result<(), Box<dyn std::error::Error>>
{
    use std::os::unix::fs::symlink;

    let directory = tempdir()?;
    let actual = directory.path().join("actual");
    let linked = directory.path().join("linked");
    fs::create_dir(&actual)?;
    symlink(&actual, &linked)?;

    let load_path = linked.join("providers.toml");
    fs::write(actual.join("providers.toml"), "schema_version = 1")?;
    assert!(AiConfigStore::new(&load_path).load().is_err());

    let save_path = linked.join("ai").join("providers.toml");
    assert!(AiConfigStore::new(&save_path).save(&AiConfig::default()).is_err());
    assert!(!actual.join("ai").exists());
    Ok(())
}
