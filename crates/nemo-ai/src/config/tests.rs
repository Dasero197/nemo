//! Tests du magasin de configuration IA : migration, sécurité du répertoire et écriture atomique.
use super::*;
use crate::{AiCapability, ProviderKind, ProviderProfile};

/// Dossier temporaire dont le chemin ne traverse aucun lien symbolique.
///
/// Sur macOS, le dossier temporaire est sous `/var`, lien vers `/private/var` :
/// la garde de répertoires le refuserait, comme tout chemin hors du dossier de
/// configuration de l'utilisateur qui traverse un lien.
pub(super) struct TestDir {
    _guard: tempfile::TempDir,
    path: PathBuf,
}

impl TestDir {
    pub(super) fn path(&self) -> &Path {
        &self.path
    }
}

pub(super) fn tempdir() -> std::io::Result<TestDir> {
    let guard = tempfile::tempdir()?;
    #[cfg(unix)]
    let path = guard.path().canonicalize()?;
    #[cfg(not(unix))]
    let path = guard.path().to_path_buf();
    Ok(TestDir { _guard: guard, path })
}

#[test]
fn a_legacy_registry_is_migrated_in_memory_and_written_on_the_first_save()
-> Result<(), Box<dyn std::error::Error>> {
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
    // Lire n'écrit rien : la migration devient durable au premier enregistrement.
    assert!(!target_path.exists());
    assert_eq!(store.load()?, migrated);
    assert!(!target_path.exists());

    store.save(&migrated)?;
    assert_eq!(fs::read_to_string(&legacy_path)?, legacy_content);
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
    // Hors du nouveau répertoire : le chemin migré, une fois enregistré, reste
    // absolu et stable.
    store.save(&migrated)?;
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
fn an_old_schema_is_read_without_rewriting_and_saved_as_v4()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempdir()?;
    let target_path = directory.path().join("ai").join("providers.toml");
    let target_parent =
        target_path.parent().ok_or_else(|| std::io::Error::other("répertoire parent absent"))?;
    fs::create_dir_all(target_parent)?;
    fs::write(
        &target_path,
        "schema_version = 1\n\n[providers]\nschema_version = 2\nproviders = []\n",
    )?;

    let before = (fs::read(&target_path)?, fs::metadata(&target_path)?.modified()?);
    let store = AiConfigStore::new(&target_path);
    let migrated = store.load()?;
    assert_eq!(migrated.providers.schema_version, ProviderRegistry::PRE_CONNECTIONS_SCHEMA_VERSION);
    assert_eq!((fs::read(&target_path)?, fs::metadata(&target_path)?.modified()?), before);

    // Sans connexion ni valeur découverte, le fichier enregistré reste en v4 :
    // un Nemo antérieur aux connexions le relit.
    store.save(&migrated)?;
    let persisted = fs::read_to_string(&target_path)?;
    assert!(persisted.contains(&format!(
        "schema_version = {}",
        ProviderRegistry::PRE_CONNECTIONS_SCHEMA_VERSION
    )));
    Ok(())
}

#[test]
fn retired_profile_settings_are_ignored_on_read_and_dropped_on_save()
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

    let original = fs::read_to_string(&target_path)?;
    let store = AiConfigStore::new(&target_path);
    let loaded = store.load()?;
    let profile = loaded.providers.get("local").ok_or("profil absent")?;
    assert_eq!(profile.token_budget_ratios.reduce_fan_in_multiplier, 3);
    assert_eq!(fs::read_to_string(&target_path)?, original);

    store.save(&loaded)?;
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

fn profile(id: &str) -> ProviderProfile {
    ProviderProfile::new(id.to_owned(), ProviderKind::Ollama, "qwen-test".to_owned())
}

#[test]
fn update_makes_a_migration_durable_and_an_error_writes_nothing()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempdir()?;
    let path = directory.path().join("ai").join("providers.toml");
    fs::create_dir_all(directory.path().join("ai"))?;
    let old = "schema_version = 1\n\n[providers]\nschema_version = 2\nproviders = []\n";
    fs::write(&path, old)?;
    let store = AiConfigStore::new(&path);

    let refused = store.update(|config| {
        config.providers.upsert(profile("refused"))?;
        Err::<(), _>(ProviderConfigError::Invalid("refusé".to_owned()))
    });
    assert!(refused.is_err());
    assert_eq!(fs::read_to_string(&path)?, old);

    store.update(|_| Ok::<_, ProviderConfigError>(()))?;
    let persisted = fs::read_to_string(&path)?;
    assert!(persisted.contains(&format!(
        "schema_version = {}",
        ProviderRegistry::PRE_CONNECTIONS_SCHEMA_VERSION
    )));

    // Une transaction qui ne change rien ne réécrit pas le fichier.
    let modified = fs::metadata(&path)?.modified()?;
    std::thread::sleep(std::time::Duration::from_millis(20));
    store.update(|_| Ok::<_, ProviderConfigError>(()))?;
    assert_eq!(fs::metadata(&path)?.modified()?, modified);
    Ok(())
}

/// Deux commandes qui ajoutent chacune un profil au même moment : aucune ne
/// perd l'ajout de l'autre.
#[test]
fn concurrent_updates_keep_every_change() -> Result<(), Box<dyn std::error::Error>> {
    let directory = tempdir()?;
    let path = directory.path().join("ai").join("providers.toml");
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(8));
    let workers: Vec<_> = (0..8)
        .map(|index| {
            let path = path.clone();
            let barrier = std::sync::Arc::clone(&barrier);
            std::thread::spawn(move || {
                barrier.wait();
                AiConfigStore::new(&path).update(|config| {
                    let fresh = config.providers.providers.len();
                    // Laisse aux autres le temps de lire : sans verrou, ils
                    // repartiraient tous du même registre.
                    std::thread::sleep(std::time::Duration::from_millis(5));
                    config.providers.upsert(profile(&format!("p{index}")))?;
                    Ok::<_, ProviderConfigError>(fresh)
                })
            })
        })
        .collect();
    for worker in workers {
        worker.join().map_err(|_| "thread paniqué")??;
    }
    assert_eq!(AiConfigStore::new(&path).load()?.providers.providers.len(), 8);
    Ok(())
}

#[test]
fn a_held_lock_gives_up_with_a_french_message() -> Result<(), Box<dyn std::error::Error>> {
    let directory = tempdir()?;
    let path = directory.path().join("ai").join("providers.toml");
    let store = AiConfigStore::new(&path).with_lock_wait(std::time::Duration::from_millis(200));
    store.update(|_| Ok::<_, ProviderConfigError>(()))?;
    let _held = nemo_fs::lock::try_exclusive(&directory.path().join("ai").join(".providers.lock"))?
        .ok_or("verrou déjà pris")?;
    let Err(error) = store.update(|_| Ok::<_, ProviderConfigError>(())) else {
        return Err("la mise à jour aurait dû attendre puis abandonner".into());
    };
    assert_eq!(error, ProviderConfigError::Busy);
    assert!(error.to_string().starts_with("une autre commande Nemo modifie"), "{error}");
    Ok(())
}

/// Filet de sécurité : une modification qui change la cible d'un profil sans
/// passer par `reset_after_target_change` efface quand même ses valeurs
/// rafraîchies, qui décrivaient l'ancienne cible.
#[test]
fn update_forgets_refreshed_values_of_a_former_target() -> Result<(), Box<dyn std::error::Error>> {
    let directory = tempdir()?;
    let store = AiConfigStore::new(directory.path().join("ai").join("providers.toml"));
    let mut refreshed = profile("local");
    refreshed.max_context_tokens = Some(8_192);
    refreshed.discovered.max_context_tokens = Some(8_192);
    store.update(|config| config.providers.upsert(refreshed.clone()))?;

    // Même cible : les valeurs rafraîchies restent.
    let mut same = refreshed.clone();
    same.temperature = 0.1;
    store.update(|config| config.providers.upsert(same))?;
    assert!(!store.load()?.providers.get("local").ok_or("profil absent")?.discovered.is_empty());

    let mut moved = refreshed;
    moved.model = "autre-modele".to_owned();
    store.update(|config| config.providers.upsert(moved))?;
    let saved = store.load()?;
    let saved = saved.providers.get("local").ok_or("profil absent")?;
    assert!(saved.discovered.is_empty());
    assert_eq!(saved.max_context_tokens, Some(8_192), "le filet ne touche que l'origine");
    Ok(())
}

fn backups(directory: &Path) -> Result<Vec<PathBuf>, Box<dyn std::error::Error>> {
    let folder = directory.join("ai").join("backups");
    if !folder.exists() {
        return Ok(Vec::new());
    }
    let mut copies: Vec<PathBuf> = fs::read_dir(folder)?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<Result<_, _>>()?;
    copies.sort();
    Ok(copies)
}

/// Un retrait copie d'abord le registre tel qu'il était ; un ajout ne copie rien.
#[test]
fn a_removal_backs_up_the_registry_first() -> Result<(), Box<dyn std::error::Error>> {
    let directory = tempdir()?;
    let path = directory.path().join("ai").join("providers.toml");
    let store = AiConfigStore::new(&path);
    let ((), added) = store.update(|config| {
        config.providers.upsert(profile("kept"))?;
        config.providers.upsert(profile("gone"))
    })?;
    assert!(added.backup.is_none());
    assert!(backups(directory.path())?.is_empty(), "un ajout ne retire rien");
    let before = fs::read_to_string(&path)?;

    let ((), removed) = store.update(|config| config.providers.remove("gone"))?;
    let backup = removed.backup.ok_or("une copie était attendue")?;
    assert_eq!(backups(directory.path())?, std::slice::from_ref(&backup.path));
    assert_eq!(fs::read_to_string(&backup.path)?, before, "la copie est le fichier d'avant");
    assert!(backup.prune_error.is_none());
    let name = backup.path.file_name().and_then(|name| name.to_str()).unwrap_or_default();
    assert!(name.starts_with("providers-") && name.ends_with("Z.toml"), "{name}");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        assert_eq!(fs::metadata(&backup.path)?.permissions().mode() & 0o777, 0o600);
        let folder = backup.path.parent().ok_or("dossier des copies")?;
        assert_eq!(fs::metadata(folder)?.permissions().mode() & 0o777, 0o700);
    }

    // Retirer une connexion est aussi un retrait.
    let connection = crate::ProviderConnection::new("local".to_owned(), ProviderKind::Ollama);
    store.update(|config| config.providers.upsert_connection(connection).map(|_| ()))?;
    let ((), detached) = store.update(|config| config.providers.remove_connection("local"))?;
    assert!(detached.backup.is_some());
    Ok(())
}

#[test]
fn only_the_newest_backups_are_kept() -> Result<(), Box<dyn std::error::Error>> {
    let directory = tempdir()?;
    let path = directory.path().join("ai").join("providers.toml");
    let store = AiConfigStore::new(&path);
    let kept = nemo_config::defaults().ai.registry.backups_kept;
    let mut written = Vec::new();
    for round in 0..kept + 2 {
        let id = format!("p{round}");
        store.update(|config| config.providers.upsert(profile(&id)))?;
        let ((), report) = store.update(|config| config.providers.remove(&id))?;
        written.push(report.backup.ok_or("une copie était attendue")?.path);
    }
    assert_eq!(backups(directory.path())?, written[2..], "les plus anciennes partent");
    Ok(())
}

/// Sans copie possible, le retrait n'a pas lieu.
#[test]
fn a_removal_without_a_backup_writes_nothing() -> Result<(), Box<dyn std::error::Error>> {
    let directory = tempdir()?;
    let path = directory.path().join("ai").join("providers.toml");
    let store = AiConfigStore::new(&path);
    store.update(|config| config.providers.upsert(profile("kept")))?;
    let before = fs::read_to_string(&path)?;
    // Un fichier occupe la place du dossier des copies.
    fs::write(directory.path().join("ai").join("backups"), "pas un dossier")?;
    let refused = store.update(|config| config.providers.remove("kept"));
    assert!(refused.is_err(), "{refused:?}");
    assert_eq!(fs::read_to_string(&path)?, before);
    Ok(())
}

#[test]
fn a_registry_written_by_0_5_2_loads_and_is_rewritten_unchanged()
-> Result<(), Box<dyn std::error::Error>> {
    // Fichier produit par le vrai binaire 0.5.2 (`config providers add ... --default`).
    let fixture = include_str!("../../tests/fixtures/v0_5_2/ai-registry.toml");
    let directory = tempdir()?;
    let path = directory.path().join("ai").join("providers.toml");
    fs::create_dir_all(path.parent().ok_or("dossier parent")?)?;
    fs::write(&path, fixture)?;

    let store = AiConfigStore::new(&path);
    let config = store.load()?;
    let profile = config
        .providers
        .get("local-ollama")
        .ok_or_else(|| std::io::Error::other("profil 0.5.2 absent"))?;
    assert_eq!(profile.model, "qwen");
    assert_eq!(profile.max_context_tokens, Some(32_768));
    assert!(profile.supports(AiCapability::TextGeneration));
    assert_eq!(
        config
            .providers
            .default_for(AiCapability::TextGeneration)
            .map(|profile| profile.id.as_str()),
        Some("local-ollama")
    );

    // Une écriture sans changement laisse le fichier 0.5.2 intact, octet pour octet :
    // le toml actuel sérialise comme celui de 0.5.2.
    store.update(|_| Ok::<(), ProviderConfigError>(()))?;
    assert_eq!(fs::read_to_string(&path)?, fixture);
    Ok(())
}

#[test]
fn a_loaded_config_names_the_credential_variables_it_refers_to()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempdir()?;
    let path = directory.path().join("ai").join("providers.toml");
    fs::create_dir_all(directory.path().join("ai"))?;
    fs::write(
        &path,
        r#"
schema_version = 1

[providers]
schema_version = 1

[[providers.providers]]
id = "custom"
kind = "ollama"
model = "qwen-test"
credential_env = "NEMO_TEST_LOAD_REGISTERED_TOKEN"
"#,
    )?;

    let config = AiConfigStore::new(&path).load()?;

    assert_eq!(config.credential_variable_names(), vec!["NEMO_TEST_LOAD_REGISTERED_TOKEN"]);
    Ok(())
}

#[test]
fn toml_errors_of_the_configuration_files_are_french_with_their_position()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempdir()?;
    let malformed = directory.path().join("providers.toml");
    fs::write(&malformed, "schema_version = 4\nproviders = [\n")?;
    let message = AiConfigStore::new(&malformed).load().err().ok_or("erreur attendue")?.to_string();
    assert!(message.contains("configuration IA illisible (ligne"), "{message}");
    assert!(message.contains("syntaxe TOML invalide"), "{message}");
    assert!(!message.contains("TOML parse error") && !message.contains('\n'), "{message}");

    fs::write(&malformed, "schema_version = \"quatre\"\n")?;
    let message = AiConfigStore::new(&malformed).load().err().ok_or("erreur attendue")?.to_string();
    assert!(message.contains("une valeur n'a pas le bon type"), "{message}");
    assert!(!message.contains("invalid type"), "{message}");

    let bindings = directory.path().join("bindings.toml");
    fs::write(&bindings, "schema_version = 1\nslots = {\n")?;
    let message =
        bindings::CredentialBindings::load(&bindings).err().ok_or("erreur attendue")?.to_string();
    assert!(message.contains("illisible (ligne"), "{message}");
    assert!(!message.contains("TOML parse error") && !message.contains('\n'), "{message}");
    Ok(())
}
