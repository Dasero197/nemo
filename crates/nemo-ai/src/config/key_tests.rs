//! Tests des clés liées à leur cible : lecture, retrait quand l'adresse change,
//! enregistrement, copie et nouvelle liaison.
use std::{error::Error, sync::Arc};

use super::tests::{TestDir, tempdir};
use super::*;
use crate::{
    CredentialKeyringStatus, CredentialResolver, CredentialSource, MemorySecretStore,
    ProviderConnection, ProviderKind, ProviderProfile, SecretStoreFailure,
};

const OLD: &str = "https://ancienne.example/v1";
const NEW: &str = "https://nouvelle.example/v1";
const SLOT: &str = "provider:openai-main";

struct Fixture {
    _directory: TestDir,
    store: AiConfigStore,
    secrets: Arc<MemorySecretStore>,
}

fn fixture() -> Result<Fixture, Box<dyn Error>> {
    let directory = tempdir()?;
    let secrets = Arc::new(MemorySecretStore::default());
    let store = AiConfigStore::new(directory.path().join("ai").join("providers.toml"))
        .with_secret_store(Arc::clone(&secrets) as Arc<dyn SecretStore>);
    Ok(Fixture { _directory: directory, store, secrets })
}

fn openai(url: &str) -> ProviderProfile {
    let mut profile =
        ProviderProfile::new("openai-main".to_owned(), ProviderKind::OpenAi, "gpt-test".to_owned());
    profile.base_url = Some(url.to_owned());
    profile
}

fn gemini(id: &str) -> ProviderProfile {
    ProviderProfile::new(id.to_owned(), ProviderKind::Gemini, "gemini-test".to_owned())
}

fn set_profile(
    store: &AiConfigStore,
    profile: ProviderProfile,
) -> Result<CredentialCleanup, ProviderConfigError> {
    store.update(|config| config.providers.upsert(profile)).map(|((), cleanup)| cleanup)
}

fn resolve(store: &AiConfigStore, id: &str) -> Result<Option<String>, ProviderConfigError> {
    let config = store.load()?;
    let profile =
        config.providers.get(id).ok_or_else(|| ProviderConfigError::NotFound(id.to_owned()))?;
    store.credential_resolver().resolve(profile)
}

fn bound_elsewhere(bound: &str, live: &str) -> ProviderConfigError {
    ProviderConfigError::CredentialBoundElsewhere {
        owner: "openai-main".to_owned(),
        bound_url: bound.to_owned(),
        live_url: live.to_owned(),
    }
}

#[test]
fn a_stored_key_is_read_back_and_serves_its_profile() -> Result<(), Box<dyn Error>> {
    let Fixture { store, secrets, .. } = &fixture()?;
    set_profile(store, openai(OLD))?;
    store.store_profile_credential("openai-main", "  sk-test  ")?;
    assert_eq!(secrets.secret(SLOT).as_deref(), Some("sk-test"));
    assert_eq!(resolve(store, "openai-main")?.as_deref(), Some("sk-test"));
    let inspection = store.credential_resolver().inspect_profile(&openai(OLD));
    assert_eq!(inspection.source, CredentialSource::SystemKeyring);
    assert_eq!(inspection.keyring, CredentialKeyringStatus::Present);

    for refused in ["   ", "sk\u{7}test"] {
        assert!(matches!(
            store.store_profile_credential("openai-main", refused),
            Err(ProviderConfigError::Invalid(_))
        ));
    }
    assert_eq!(secrets.secret(SLOT).as_deref(), Some("sk-test"));
    assert!(matches!(
        store.store_profile_credential("absent", "sk-test"),
        Err(ProviderConfigError::NotFound(_))
    ));
    Ok(())
}

#[test]
fn an_attached_profile_reads_its_connection_key() -> Result<(), Box<dyn Error>> {
    let Fixture { store, .. } = &fixture()?;
    store.update(|config| {
        config.providers.upsert_connection(ProviderConnection::new(
            "google".to_owned(),
            ProviderKind::Gemini,
        ))?;
        config.providers.upsert(gemini("gemini-flash"))?;
        config.providers.attach_connection("gemini-flash", "google")
    })?;
    store.store_connection_credential("google", "gemini-key")?;
    assert_eq!(resolve(store, "gemini-flash")?.as_deref(), Some("gemini-key"));
    let config = store.load()?;
    let connection = config.providers.connection("google").ok_or("connexion absente")?;
    assert_eq!(
        store.credential_resolver().resolve_connection(connection)?.as_deref(),
        Some("gemini-key")
    );
    // Un profil rattaché n'a pas d'entrée propre à remplir.
    assert!(matches!(
        store.store_profile_credential("gemini-flash", "own-key"),
        Err(ProviderConfigError::Invalid(_))
    ));
    Ok(())
}

#[test]
fn keys_copy_between_targets_that_match_and_delete() -> Result<(), Box<dyn Error>> {
    let Fixture { store, secrets, .. } = &fixture()?;
    store.update(|config| {
        config.providers.upsert_connection(ProviderConnection::new(
            "google".to_owned(),
            ProviderKind::Gemini,
        ))?;
        let mut proxy = ProviderConnection::new("proxy".to_owned(), ProviderKind::Gemini);
        proxy.base_url = Some("https://proxy.example".to_owned());
        config.providers.upsert_connection(proxy)?;
        config.providers.upsert(gemini("gemini-main"))?;
        config.providers.upsert(gemini("gemini-other"))
    })?;
    assert!(!store.copy_profile_credential_to_connection("gemini-main", "google")?);
    store.store_profile_credential("gemini-main", "own-key")?;
    assert!(store.credential_resolver().has_own_credential(&gemini("gemini-main"))?);
    assert!(store.copy_profile_credential_to_connection("gemini-main", "google")?);
    assert_eq!(secrets.secret("connection:google").as_deref(), Some("own-key"));
    assert!(store.copy_connection_credential_to_profile("google", "gemini-other")?);
    assert_eq!(secrets.secret("provider:gemini-other").as_deref(), Some("own-key"));

    // Une clé n'est jamais recopiée vers une autre adresse.
    assert!(matches!(
        store.copy_profile_credential_to_connection("gemini-main", "proxy"),
        Err(ProviderConfigError::CredentialBoundElsewhere { .. })
    ));
    assert_eq!(secrets.secret("connection:proxy"), None);

    assert!(store.delete_profile_credential("gemini-main")?);
    assert!(!store.delete_profile_credential("gemini-main")?);
    assert!(store.delete_connection_credential("google")?);
    assert_eq!(secrets.accounts(), ["provider:gemini-other"]);
    Ok(())
}

#[test]
fn a_failing_store_is_reported_and_the_environment_still_serves() -> Result<(), Box<dyn Error>> {
    let Fixture { store, secrets, .. } = &fixture()?;
    set_profile(store, openai(OLD))?;
    secrets.fail_on(SLOT);
    assert!(matches!(resolve(store, "openai-main"), Err(ProviderConfigError::CredentialStore(_))));
    assert!(matches!(
        store.store_profile_credential("openai-main", "sk-test"),
        Err(ProviderConfigError::CredentialStore(_))
    ));
    assert!(matches!(
        store.delete_profile_credential("openai-main"),
        Err(ProviderConfigError::CredentialStore(_))
    ));
    let inspection = store.credential_resolver().inspect_profile(&openai(OLD));
    assert_eq!(inspection.keyring, CredentialKeyringStatus::Unavailable);
    assert_eq!(inspection.keyring_failure, Some(SecretStoreFailure::Unavailable));
    assert!(inspection.keyring_error.is_some_and(|error| error.contains("en panne")));

    // La variable d'environnement prend le relais d'un coffre en panne.
    let mut with_variable = openai(OLD);
    with_variable.credential_env = Some("PATH".to_owned());
    set_profile(store, with_variable)?;
    assert!(resolve(store, "openai-main")?.is_some());
    Ok(())
}

/// P2 : changer l'adresse d'un profil retire la clé saisie pour l'ancienne.
#[test]
fn retargeting_a_profile_removes_the_key_entered_for_the_old_address() -> Result<(), Box<dyn Error>>
{
    let Fixture { store, secrets, .. } = &fixture()?;
    set_profile(store, openai(OLD))?;
    store.store_profile_credential("openai-main", "sk-old")?;

    let cleanup = set_profile(store, openai(NEW))?;
    assert_eq!(cleanup.removed, [RemovedKey { slot: SLOT.to_owned(), base_url: OLD.to_owned() }]);
    assert!(cleanup.kept.is_empty());
    assert_eq!(secrets.secret(SLOT), None);
    assert_eq!(
        resolve(store, "openai-main"),
        Err(ProviderConfigError::MissingProviderCredential("openai-main".to_owned()))
    );
    assert!(set_profile(store, openai(NEW))?.is_empty());
    Ok(())
}

/// Le trousseau refuse le retrait : la clé reste, n'est plus jamais lue, et le
/// retrait est retenté à chaque modification.
#[test]
fn a_key_the_keyring_keeps_is_never_read_and_removed_later() -> Result<(), Box<dyn Error>> {
    let Fixture { store, secrets, .. } = &fixture()?;
    set_profile(store, openai(OLD))?;
    store.store_profile_credential("openai-main", "sk-old")?;
    secrets.fail_on_with(SLOT, SecretStoreFailure::Locked);

    let cleanup = set_profile(store, openai(NEW))?;
    assert!(cleanup.removed.is_empty());
    let [kept] = cleanup.kept.as_slice() else {
        return Err(format!("une clé gardée attendue : {cleanup:?}").into());
    };
    assert_eq!((kept.slot.as_str(), kept.base_url.as_str()), (SLOT, OLD));
    assert_eq!(kept.failure, SecretStoreFailure::Locked);

    secrets.heal(SLOT);
    assert_eq!(resolve(store, "openai-main"), Err(bound_elsewhere(OLD, NEW)));
    let inspection = store.credential_resolver().inspect_profile(&openai(NEW));
    assert_eq!(inspection.keyring, CredentialKeyringStatus::BoundElsewhere);
    assert_eq!(inspection.source, CredentialSource::None);
    assert_eq!(inspection.bound_url.as_deref(), Some(OLD));

    // La variable reste un recours ; la modification suivante retire la clé
    // sans la signaler une seconde fois.
    let mut with_variable = openai(NEW);
    with_variable.credential_env = Some("PATH".to_owned());
    let cleanup = set_profile(store, with_variable)?;
    assert_eq!(cleanup.removed.len(), 1);
    assert_eq!(secrets.secret(SLOT), None);
    assert!(resolve(store, "openai-main")?.is_some());
    Ok(())
}

/// Sans service de secrets, rien ne dit qu'une clé existe : aucun avertissement,
/// mais la liaison tient, et la clé part dès que le trousseau répond.
#[test]
fn without_a_keyring_service_the_binding_alone_guards_the_key() -> Result<(), Box<dyn Error>> {
    let Fixture { store, secrets, .. } = &fixture()?;
    set_profile(store, openai(OLD))?;
    store.store_profile_credential("openai-main", "sk-old")?;
    secrets.fail_on(SLOT);
    assert!(set_profile(store, openai(NEW))?.is_empty());
    secrets.heal(SLOT);
    assert_eq!(resolve(store, "openai-main"), Err(bound_elsewhere(OLD, NEW)));
    let mut renamed = openai(NEW);
    renamed.model = "gpt-other".to_owned();
    let cleanup = set_profile(store, renamed)?;
    assert_eq!(cleanup.removed, [RemovedKey { slot: SLOT.to_owned(), base_url: OLD.to_owned() }]);
    assert_eq!(secrets.secret(SLOT), None);
    Ok(())
}

#[test]
fn returning_to_the_old_address_before_removal_keeps_the_key() -> Result<(), Box<dyn Error>> {
    let Fixture { store, secrets, .. } = &fixture()?;
    set_profile(store, openai(OLD))?;
    store.store_profile_credential("openai-main", "sk-old")?;
    secrets.fail_on_with(SLOT, SecretStoreFailure::Locked);
    assert_eq!(set_profile(store, openai(NEW))?.kept.len(), 1);
    assert!(set_profile(store, openai(OLD))?.is_empty());
    secrets.heal(SLOT);
    assert_eq!(resolve(store, "openai-main")?.as_deref(), Some("sk-old"));
    assert!(set_profile(store, openai(OLD))?.is_empty());
    assert_eq!(secrets.secret(SLOT).as_deref(), Some("sk-old"));
    Ok(())
}

/// Une clé enregistrée avant les liaisons reste lue, se lie à la première
/// modification, puis suit la règle commune.
#[test]
fn a_key_from_before_bindings_is_bound_then_follows_the_rule() -> Result<(), Box<dyn Error>> {
    let Fixture { store, secrets, .. } = &fixture()?;
    set_profile(store, openai(OLD))?;
    secrets.set(SLOT, "sk-legacy")?;
    assert_eq!(resolve(store, "openai-main")?.as_deref(), Some("sk-legacy"));

    let mut renamed = openai(OLD);
    renamed.model = "gpt-other".to_owned();
    assert!(set_profile(store, renamed)?.is_empty());
    let ledger = fs::read_to_string(store.bindings_path())?;
    assert!(ledger.contains(SLOT) && ledger.contains(OLD), "{ledger}");

    let cleanup = set_profile(store, openai(NEW))?;
    assert_eq!(cleanup.removed.len(), 1);
    assert_eq!(secrets.secret(SLOT), None);
    Ok(())
}

/// Une adresse changée hors de Nemo (fichier édité à la main) : la clé est
/// refusée sans être retirée, et `rebind` la rend à la nouvelle cible.
#[test]
fn a_target_changed_outside_nemo_is_refused_until_rebound() -> Result<(), Box<dyn Error>> {
    let Fixture { store, secrets, .. } = &fixture()?;
    set_profile(store, openai(OLD))?;
    store.store_profile_credential("openai-main", "sk-old")?;
    let mut edited = store.load()?;
    edited.providers.upsert(openai(NEW))?;
    store.save(&edited)?;

    assert!(store.update(|_| Ok::<_, ProviderConfigError>(()))?.1.is_empty());
    assert_eq!(secrets.secret(SLOT).as_deref(), Some("sk-old"));
    assert_eq!(resolve(store, "openai-main"), Err(bound_elsewhere(OLD, NEW)));

    let rebinding = store.profile_rebinding("openai-main")?;
    assert_eq!(rebinding.previous.as_ref().map(|target| target.base_url.as_str()), Some(OLD));
    assert_eq!(rebinding.target.base_url, NEW);
    store.rebind(&rebinding)?;
    assert_eq!(resolve(store, "openai-main")?.as_deref(), Some("sk-old"));
    Ok(())
}

#[test]
fn a_rebinding_is_refused_once_the_target_moved_again() -> Result<(), Box<dyn Error>> {
    let Fixture { store, .. } = &fixture()?;
    set_profile(store, openai(OLD))?;
    store.store_profile_credential("openai-main", "sk-old")?;
    let rebinding = store.profile_rebinding("openai-main")?;
    let mut edited = store.load()?;
    edited.providers.upsert(openai(NEW))?;
    store.save(&edited)?;
    assert!(matches!(store.rebind(&rebinding), Err(ProviderConfigError::Invalid(_))));
    assert_eq!(resolve(store, "openai-main"), Err(bound_elsewhere(OLD, NEW)));
    Ok(())
}

#[test]
fn storing_a_key_replaces_one_bound_elsewhere() -> Result<(), Box<dyn Error>> {
    let Fixture { store, secrets, .. } = &fixture()?;
    set_profile(store, openai(OLD))?;
    store.store_profile_credential("openai-main", "sk-old")?;
    let mut edited = store.load()?;
    edited.providers.upsert(openai(NEW))?;
    store.save(&edited)?;

    store.store_profile_credential("openai-main", "sk-new")?;
    assert_eq!(secrets.secret(SLOT).as_deref(), Some("sk-new"));
    assert_eq!(resolve(store, "openai-main")?.as_deref(), Some("sk-new"));
    assert_eq!(
        store.profile_rebinding("openai-main")?.previous.map(|target| target.base_url),
        Some(NEW.to_owned())
    );
    Ok(())
}

/// Un profil retiré sans que sa clé parte, puis recréé vers une autre adresse,
/// n'hérite pas de l'ancienne clé.
#[test]
fn a_profile_recreated_elsewhere_does_not_inherit_the_old_key() -> Result<(), Box<dyn Error>> {
    let Fixture { store, secrets, .. } = &fixture()?;
    set_profile(store, openai(OLD))?;
    store.store_profile_credential("openai-main", "sk-old")?;
    store.update(|config| config.providers.remove("openai-main"))?;
    let cleanup = set_profile(store, openai(NEW))?;
    assert_eq!(cleanup.removed, [RemovedKey { slot: SLOT.to_owned(), base_url: OLD.to_owned() }]);
    assert_eq!(secrets.secret(SLOT), None);
    Ok(())
}

/// Un profil détaché reprend sa clé propre seulement si elle vaut pour
/// l'adresse qu'il garde de la connexion.
#[test]
fn a_detached_profile_reuses_its_own_key_only_for_the_same_address() -> Result<(), Box<dyn Error>> {
    let Fixture { store, secrets, .. } = &fixture()?;
    let mut proxy = ProviderConnection::new("proxy".to_owned(), ProviderKind::Gemini);
    proxy.base_url = Some("https://proxy.example".to_owned());
    store.update(|config| {
        config.providers.upsert_connection(ProviderConnection::new(
            "google".to_owned(),
            ProviderKind::Gemini,
        ))?;
        config.providers.upsert_connection(proxy)?;
        config.providers.upsert(gemini("same"))?;
        config.providers.upsert(gemini("moved"))
    })?;
    store.store_profile_credential("same", "same-key")?;
    store.store_profile_credential("moved", "moved-key")?;

    let ((), attached) = store.update(|config| {
        config.providers.attach_connection("same", "google")?;
        config.providers.attach_connection("moved", "proxy").map(drop)
    })?;
    assert!(attached.is_empty(), "rattacher ne retire aucune clé : {attached:?}");

    let ((), detached) = store.update(|config| {
        config.providers.detach_connection("same")?;
        config.providers.detach_connection("moved").map(drop)
    })?;
    let default_url = gemini("moved").effective_base_url().to_owned();
    assert_eq!(
        detached.removed,
        [RemovedKey { slot: "provider:moved".to_owned(), base_url: default_url }]
    );
    assert_eq!(secrets.secret("provider:moved"), None);
    assert_eq!(resolve(store, "same")?.as_deref(), Some("same-key"));
    Ok(())
}

#[test]
fn a_slot_names_its_owner() {
    assert_eq!(KeySlotOwner::of_slot(SLOT), Some(KeySlotOwner::Profile("openai-main".to_owned())));
    assert_eq!(
        KeySlotOwner::of_slot(&connection_slot("google")),
        Some(KeySlotOwner::Connection("google".to_owned()))
    );
    assert_eq!(KeySlotOwner::of_slot("autre:x"), None);
}

/// Une liaison sans clé derrière (profil jamais muni de clé, sans trousseau)
/// n'alarme personne : l'entrée se lit absente, ou trousseau indisponible.
#[test]
fn a_binding_without_a_key_reads_as_missing() -> Result<(), Box<dyn Error>> {
    let Fixture { store, secrets, .. } = &fixture()?;
    set_profile(store, openai(OLD))?;
    secrets.fail_on(SLOT);
    set_profile(store, openai(NEW))?;
    let inspection = store.credential_resolver().inspect_profile(&openai(NEW));
    assert_eq!(inspection.keyring, CredentialKeyringStatus::Unavailable);
    secrets.heal(SLOT);
    let inspection = store.credential_resolver().inspect_profile(&openai(NEW));
    assert_eq!(inspection.keyring, CredentialKeyringStatus::Missing);
    assert_eq!(
        resolve(store, "openai-main"),
        Err(ProviderConfigError::MissingProviderCredential("openai-main".to_owned()))
    );
    Ok(())
}

/// Retiré puis recréé à la même adresse, un profil retrouve sa clé : elle vaut
/// toujours pour cette adresse.
#[test]
fn a_profile_recreated_at_the_same_address_keeps_its_key() -> Result<(), Box<dyn Error>> {
    let Fixture { store, .. } = &fixture()?;
    set_profile(store, openai(OLD))?;
    store.store_profile_credential("openai-main", "sk-old")?;
    store.update(|config| config.providers.remove("openai-main"))?;
    assert!(set_profile(store, openai(OLD))?.is_empty());
    assert_eq!(resolve(store, "openai-main")?.as_deref(), Some("sk-old"));
    Ok(())
}

/// L'entrée propre d'un profil rattaché n'est jamais liée d'office : rien ne dit
/// pour quelle adresse sa clé, si elle existe, a été saisie.
#[test]
fn the_own_slot_of_an_attached_profile_is_not_bound() -> Result<(), Box<dyn Error>> {
    let Fixture { store, .. } = &fixture()?;
    store.update(|config| {
        config.providers.upsert_connection(ProviderConnection::new(
            "google".to_owned(),
            ProviderKind::Gemini,
        ))?;
        config.providers.upsert(gemini("attached"))?;
        config.providers.attach_connection("attached", "google")
    })?;
    store.update(|_| Ok::<_, ProviderConfigError>(()))?;
    let ledger = fs::read_to_string(store.bindings_path())?;
    assert!(ledger.contains("connection:google"), "{ledger}");
    assert!(!ledger.contains("provider:attached"), "{ledger}");
    Ok(())
}
