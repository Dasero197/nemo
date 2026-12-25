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
    store.update(|config| config.providers.upsert(profile)).map(|((), report)| report.credentials)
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

/// Liaisons marquées « à retirer » mais registre inchangé (écriture du registre
/// échouée ou interrompue) : la clé reste envoyée, `doctor` n'annonce rien.
#[test]
fn a_mark_the_registry_never_followed_is_not_reported_as_pending() -> Result<(), Box<dyn Error>> {
    let Fixture { store, .. } = &fixture()?;
    set_profile(store, openai(OLD))?;
    store.store_profile_credential("openai-main", "sk-old")?;
    let path = store.bindings_path();
    let ledger = fs::read_to_string(&path)?;
    assert!(ledger.contains(SLOT), "{ledger}");
    let marked = ledger.replacen(
        &format!("base_url = \"{OLD}\""),
        &format!("base_url = \"{OLD}\"\npending_delete = true"),
        1,
    );
    assert_ne!(marked, ledger, "{ledger}");
    fs::write(&path, marked)?;

    let report = store.ledger_report()?;
    assert!(report.pending.is_empty(), "{report:?}");
    assert!(report.orphans.is_empty(), "{report:?}");
    Ok(())
}

/// Écriture du registre refusée après la préparation des liaisons : le fichier
/// de liaisons est rétabli, aucune marque « à retirer » ne reste.
#[test]
fn a_failed_registry_write_restores_the_bindings_unmarked() -> Result<(), Box<dyn Error>> {
    let Fixture { store, secrets, .. } = &fixture()?;
    set_profile(store, openai(OLD))?;
    store.store_profile_credential("openai-main", "sk-old")?;
    let before = fs::read_to_string(store.bindings_path())?;

    let registry = store.path.clone();
    let result = store.update(|config| {
        // Le registre devient un dossier après la lecture : `save` le refuse.
        fs::remove_file(&registry)
            .map_err(|error| ProviderConfigError::Invalid(error.to_string()))?;
        fs::create_dir(&registry)
            .map_err(|error| ProviderConfigError::Invalid(error.to_string()))?;
        config.providers.upsert(openai(NEW))
    });
    assert!(result.is_err());

    let after = fs::read_to_string(store.bindings_path())?;
    assert!(!after.contains("pending_delete"), "{after}");
    assert_eq!(after, before);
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

    assert!(store.update(|_| Ok::<_, ProviderConfigError>(()))?.1.credentials.is_empty());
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

    let ((), UpdateReport { credentials: attached, .. }) = store.update(|config| {
        config.providers.attach_connection("same", "google")?;
        config.providers.attach_connection("moved", "proxy").map(drop)
    })?;
    assert!(attached.is_empty(), "rattacher ne retire aucune clé : {attached:?}");

    let ((), UpdateReport { credentials: detached, .. }) = store.update(|config| {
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
    let Fixture { store, secrets, .. } = &fixture()?;
    store.update(|config| {
        config.providers.upsert_connection(ProviderConnection::new(
            "google".to_owned(),
            ProviderKind::Gemini,
        ))?;
        config.providers.upsert(gemini("attached"))?;
        config.providers.attach_connection("attached", "google")
    })?;
    secrets.set("connection:google", "shared")?;
    secrets.set("provider:attached", "own")?;
    store.update(|_| Ok::<_, ProviderConfigError>(()))?;
    let ledger = fs::read_to_string(store.bindings_path())?;
    assert!(ledger.contains("connection:google"), "{ledger}");
    assert!(!ledger.contains("provider:attached"), "{ledger}");
    Ok(())
}

/// Registre de détachement : connexion `google` (adresse du type) avec sa clé,
/// et trois profils rattachés dont la clé propre vaut pour cette adresse, pour
/// une autre, ou date d'avant les liaisons.
fn detach_fixture() -> Result<Fixture, Box<dyn Error>> {
    let fixture = fixture()?;
    let Fixture { store, secrets, .. } = &fixture;
    let mut elsewhere = gemini("elsewhere");
    elsewhere.base_url = Some("https://proxy.example".to_owned());
    store.update(|config| {
        config.providers.upsert_connection(ProviderConnection::new(
            "google".to_owned(),
            ProviderKind::Gemini,
        ))?;
        config.providers.upsert(gemini("valid"))?;
        config.providers.upsert(elsewhere)?;
        // Rattaché dès sa création : son entrée propre n'a jamais servi, donc
        // jamais été liée.
        config.providers.upsert(gemini("unknown"))?;
        config.providers.attach_connection("unknown", "google").map(drop)
    })?;
    store.store_profile_credential("valid", "valid-key")?;
    store.store_profile_credential("elsewhere", "proxy-key")?;
    store.update(|config| {
        for id in ["valid", "elsewhere"] {
            config.providers.attach_connection(id, "google")?;
        }
        Ok::<_, ProviderConfigError>(())
    })?;
    // Clé propre écrite par une version sans liaisons.
    SecretStore::set(secrets.as_ref(), "provider:unknown", "legacy-key")?;
    store.store_connection_credential("google", "shared-key")?;
    Ok(fixture)
}

fn detach(store: &AiConfigStore, ids: &[&str]) -> Result<CredentialCleanup, ProviderConfigError> {
    store
        .update(|config| {
            for id in ids {
                config.providers.detach_connection(id)?;
            }
            Ok::<_, ProviderConfigError>(())
        })
        .map(|((), report)| report.credentials)
}

/// Au détachement, une clé propre ne reste que si elle vaut pour l'adresse
/// gardée ; sinon la clé de la connexion la remplace. Deux clés valables et
/// différentes ne se départagent que sur demande.
#[test]
fn a_detached_profile_keeps_its_own_key_only_for_the_address_it_keeps() -> Result<(), Box<dyn Error>>
{
    let Fixture { store, secrets, .. } = &detach_fixture()?;
    let proxy = "https://proxy.example".to_owned();
    assert_eq!(
        store.detached_credential_preview("elsewhere", None)?,
        DetachedCredential::CopiedFromConnection { replaced: Some(FormerOwnKey::BoundTo(proxy)) }
    );
    assert_eq!(
        store.detached_credential_preview("unknown", None)?,
        DetachedCredential::CopiedFromConnection { replaced: Some(FormerOwnKey::UnknownAddress) }
    );
    assert_eq!(store.detached_credential_preview("valid", None)?, DetachedCredential::Ambiguous);
    assert_eq!(
        secrets.secret("provider:unknown").as_deref(),
        Some("legacy-key"),
        "aperçu sans écriture"
    );

    for id in ["elsewhere", "unknown"] {
        store.prepare_detached_credential(id, None)?;
        assert_eq!(secrets.secret(&format!("provider:{id}")).as_deref(), Some("shared-key"));
    }
    assert_eq!(store.prepare_detached_credential("valid", None)?, DetachedCredential::Ambiguous);
    assert_eq!(secrets.secret("provider:valid").as_deref(), Some("valid-key"));
    assert_eq!(
        store.prepare_detached_credential("valid", Some(DetachKey::Own))?,
        DetachedCredential::OwnKept
    );

    // Préparées avant le registre : tant qu'ils sont rattachés, rien ne change.
    assert_eq!(resolve(store, "unknown")?.as_deref(), Some("shared-key"));
    let cleanup = detach(store, &["valid", "elsewhere", "unknown"])?;
    assert!(cleanup.is_empty(), "{cleanup:?}");
    assert_eq!(resolve(store, "valid")?.as_deref(), Some("valid-key"));
    assert_eq!(resolve(store, "elsewhere")?.as_deref(), Some("shared-key"));
    assert_eq!(resolve(store, "unknown")?.as_deref(), Some("shared-key"));
    Ok(())
}

/// Sans clé de connexion, une clé propre d'adresse inconnue ou autre est
/// retirée, sauf `DetachKey::Own`, qui la lie à l'adresse gardée.
#[test]
fn without_a_connection_key_a_doubtful_own_key_stays_only_on_request() -> Result<(), Box<dyn Error>>
{
    let Fixture { store, secrets, .. } = &detach_fixture()?;
    store.delete_connection_credential("google")?;
    assert!(matches!(
        store.prepare_detached_credential("unknown", Some(DetachKey::Connection)),
        Err(ProviderConfigError::Invalid(_))
    ));
    assert_eq!(
        store.prepare_detached_credential("unknown", None)?,
        DetachedCredential::None { removed: Some(FormerOwnKey::UnknownAddress) }
    );
    assert_eq!(secrets.secret("provider:unknown"), None);
    assert_eq!(
        store.prepare_detached_credential("elsewhere", Some(DetachKey::Own))?,
        DetachedCredential::OwnKept
    );
    assert_eq!(
        store.prepare_detached_credential("valid", None)?,
        DetachedCredential::OwnKept,
        "une seule clé valable : rien à départager"
    );
    detach(store, &["unknown", "elsewhere", "valid"])?;
    assert!(matches!(
        resolve(store, "unknown"),
        Err(ProviderConfigError::MissingProviderCredential(_))
    ));
    assert_eq!(resolve(store, "elsewhere")?.as_deref(), Some("proxy-key"));
    Ok(())
}

#[test]
fn a_keyring_without_service_has_no_key_to_prepare() -> Result<(), Box<dyn Error>> {
    let Fixture { store, secrets, .. } = &detach_fixture()?;
    secrets.fail_on("provider:unknown");
    assert_eq!(
        store.prepare_detached_credential("unknown", None)?,
        DetachedCredential::KeyringUnavailable
    );
    secrets.fail_on_with("provider:valid", SecretStoreFailure::Locked);
    assert!(matches!(
        store.prepare_detached_credential("valid", None),
        Err(ProviderConfigError::CredentialStore(_))
    ));
    Ok(())
}

/// `--from-profile` recopie la clé que le profil envoie vraiment : celle de sa
/// connexion s'il est rattaché, jamais une entrée propre qu'il ne lit plus.
#[test]
fn a_profile_lends_the_key_it_really_sends() -> Result<(), Box<dyn Error>> {
    let Fixture { store, secrets, .. } = &detach_fixture()?;
    store.update(|config| {
        config.providers.upsert_connection(ProviderConnection::new(
            "google-bis".to_owned(),
            ProviderKind::Gemini,
        ))
    })?;
    assert!(store.copy_profile_credential_to_connection("unknown", "google-bis")?);
    assert_eq!(secrets.secret("connection:google-bis").as_deref(), Some("shared-key"));
    assert!(matches!(
        store.copy_profile_credential_to_connection("unknown", "google"),
        Err(ProviderConfigError::Invalid(_))
    ));
    Ok(())
}

/// Retirer un profil laisse sa clé, mais le dit ; une entrée vide quitte le
/// registre des liaisons, une entrée qui garde une clé y reste pour `doctor`.
#[test]
fn a_removed_owner_reports_the_key_it_leaves_behind() -> Result<(), Box<dyn Error>> {
    let Fixture { store, secrets, .. } = &fixture()?;
    store.update(|config| {
        config.providers.upsert(gemini("keyed"))?;
        config.providers.upsert(gemini("empty"))?;
        config
            .providers
            .upsert_connection(ProviderConnection::new("google".to_owned(), ProviderKind::Gemini))
    })?;
    store.store_profile_credential("keyed", "kept-key")?;
    store.store_connection_credential("google", "shared-key")?;
    let ((), UpdateReport { credentials: cleanup, .. }) = store.update(|config| {
        config.providers.remove("keyed")?;
        config.providers.remove("empty")?;
        config.providers.remove_connection("google")
    })?;
    let url = gemini("keyed").effective_base_url().to_owned();
    assert_eq!(
        cleanup.left,
        [
            LeftKey { slot: "provider:keyed".to_owned(), base_url: Some(url.clone()) },
            LeftKey { slot: "connection:google".to_owned(), base_url: Some(url.clone()) },
        ]
    );
    assert!(cleanup.removed.is_empty(), "rien n'est retiré sans demande : {cleanup:?}");
    assert_eq!(secrets.secret("provider:keyed").as_deref(), Some("kept-key"));
    let ledger = fs::read_to_string(store.bindings_path())?;
    assert!(!ledger.contains("provider:empty"), "{ledger}");

    let report = store.ledger_report()?;
    assert_eq!(report.orphans.len(), 2, "{report:?}");
    assert!(report.pending.is_empty());

    // Retirée ensuite, elle quitte aussi le registre des liaisons.
    assert!(store.delete_profile_credential("keyed")?);
    assert_eq!(store.ledger_report()?.orphans.len(), 1);
    Ok(())
}

/// L'entrée propre d'un profil rattaché peut garder une clé d'avant : son
/// retrait la signale aussi, sans adresse connue.
#[test]
fn removing_an_attached_profile_reports_its_own_leftover_key() -> Result<(), Box<dyn Error>> {
    let Fixture { store, secrets, .. } = &detach_fixture()?;
    let ((), UpdateReport { credentials: cleanup, .. }) =
        store.update(|config| config.providers.remove("unknown"))?;
    assert_eq!(cleanup.left, [LeftKey { slot: "provider:unknown".to_owned(), base_url: None }]);
    assert_eq!(secrets.secret("provider:unknown").as_deref(), Some("legacy-key"));
    Ok(())
}

/// Sans trousseau, rien n'est annoncé ; la liaison reste et `doctor` la liste.
#[test]
fn without_a_keyring_a_removed_owner_stays_in_the_ledger() -> Result<(), Box<dyn Error>> {
    let Fixture { store, secrets, .. } = &fixture()?;
    set_profile(store, gemini("keyed"))?;
    store.store_profile_credential("keyed", "key")?;
    store.update(|_| Ok::<_, ProviderConfigError>(()))?;
    secrets.fail_on("provider:keyed");
    let ((), UpdateReport { credentials: cleanup, .. }) =
        store.update(|config| config.providers.remove("keyed"))?;
    assert!(cleanup.is_empty(), "{cleanup:?}");
    assert_eq!(
        store.ledger_report()?.orphans.iter().map(|key| key.slot.as_str()).collect::<Vec<_>>(),
        ["provider:keyed"]
    );
    Ok(())
}

/// L'inventaire couvre clés partagées, propres, inutilisées, orphelines et
/// trouvées dans le trousseau ; il ignore ce qui n'est pas au format de Nemo.
#[test]
fn the_key_inventory_reaches_every_nemo_entry_and_only_those() -> Result<(), Box<dyn Error>> {
    let Fixture { store, secrets, .. } = &detach_fixture()?;
    set_profile(store, gemini("solo"))?;
    store.store_profile_credential("solo", "solo-key")?;
    set_profile(store, gemini("gone"))?;
    store.store_profile_credential("gone", "gone-key")?;
    store.update(|config| config.providers.remove("gone"))?;
    SecretStore::set(secrets.as_ref(), "provider:ancient", "old-key")?;
    SecretStore::set(secrets.as_ref(), "other-app", "foreign")?;
    secrets.fail_on_with("provider:elsewhere", SecretStoreFailure::Locked);

    let inventory = store.key_inventory()?;
    assert!(inventory.searched);
    let find = |slot: &str| inventory.keys.iter().find(|key| key.slot == slot);
    let shared = find("connection:google").ok_or("clé partagée")?;
    assert_eq!(shared.origin, StoredKeyOrigin::InUse);
    assert_eq!(shared.used_by, ["valid", "elsewhere", "unknown"]);
    assert_eq!(shared.state, StoredKeyState::Present);
    assert_eq!(find("provider:solo").map(|key| key.origin), Some(StoredKeyOrigin::InUse));
    assert_eq!(find("provider:unknown").map(|key| key.origin), Some(StoredKeyOrigin::Unused));
    assert_eq!(find("provider:gone").map(|key| key.origin), Some(StoredKeyOrigin::Orphan));
    assert_eq!(find("provider:ancient").map(|key| key.origin), Some(StoredKeyOrigin::Found));
    assert!(matches!(
        find("provider:elsewhere").map(|key| &key.state),
        Some(StoredKeyState::Unreadable { failure: SecretStoreFailure::Locked, .. })
    ));
    assert!(find("other-app").is_none(), "jamais l'entrée d'une autre application");

    assert!(store.delete_credential_slot("provider:ancient")?);
    assert!(matches!(
        store.delete_credential_slot("other-app"),
        Err(ProviderConfigError::Invalid(_))
    ));
    assert_eq!(secrets.secret("other-app").as_deref(), Some("foreign"));
    Ok(())
}

/// Magasin qui, au premier retrait, remplace le fichier des liaisons par un
/// dossier : l'écriture finale des liaisons échoue alors que le registre est publié.
struct BlockingStore {
    inner: Arc<MemorySecretStore>,
    bindings: std::path::PathBuf,
}

impl SecretStore for BlockingStore {
    fn get(&self, account: &str) -> Result<Option<String>, crate::SecretStoreError> {
        self.inner.get(account)
    }
    fn set(&self, account: &str, secret: &str) -> Result<(), crate::SecretStoreError> {
        self.inner.set(account, secret)
    }
    fn delete(&self, account: &str) -> Result<bool, crate::SecretStoreError> {
        let _ = fs::remove_file(&self.bindings);
        let _ = fs::create_dir(&self.bindings);
        self.inner.delete(account)
    }
}

#[test]
fn a_bindings_write_failing_after_the_registry_is_published_is_a_warning()
-> Result<(), Box<dyn Error>> {
    let directory = tempdir()?;
    let inner = Arc::new(MemorySecretStore::default());
    let path = directory.path().join("ai").join("providers.toml");
    let plain = AiConfigStore::new(path.clone())
        .with_secret_store(Arc::clone(&inner) as Arc<dyn SecretStore>);
    set_profile(&plain, openai(OLD))?;
    plain.store_profile_credential("openai-main", "sk-old")?;
    let store = AiConfigStore::new(path).with_secret_store(Arc::new(BlockingStore {
        inner: Arc::clone(&inner),
        bindings: plain.bindings_path(),
    }) as Arc<dyn SecretStore>);

    let ((), report) = store.update(|config| config.providers.upsert(openai(NEW)))?;
    assert!(report.bindings_error.is_some(), "{report:?}");
    assert_eq!(
        store.load()?.providers.get("openai-main").map(|p| p.effective_base_url()),
        Some(NEW)
    );
    Ok(())
}

/// Sans clé au trousseau (il répond qu'il n'en a pas), aucune liaison n'est créée :
/// elle ne garderait rien.
#[test]
fn a_profile_that_never_had_a_key_leaves_no_binding() -> Result<(), Box<dyn Error>> {
    let Fixture { store, .. } = &fixture()?;
    set_profile(store, openai(OLD))?;
    let cleanup = set_profile(store, openai(NEW))?;
    assert!(cleanup.is_empty(), "{cleanup:?}");
    let report = store.ledger_report()?;
    assert!(report.pending.is_empty() && report.orphans.is_empty(), "{report:?}");
    store.update(|config| config.providers.remove("openai-main"))?;
    let report = store.ledger_report()?;
    assert!(report.pending.is_empty() && report.orphans.is_empty(), "{report:?}");
    assert!(
        !store.bindings_path().exists()
            || !fs::read_to_string(store.bindings_path())?.contains(SLOT)
    );
    Ok(())
}

/// Une clé antérieure au registre des liaisons, un profil réorienté depuis une
/// session où le trousseau ne répond pas (SSH, conteneur) : la clé reste liée à
/// l'ancienne adresse et n'est jamais envoyée à la nouvelle.
#[test]
fn a_legacy_key_is_not_sent_to_a_new_address_retargeted_from_an_unreachable_keyring()
-> Result<(), Box<dyn Error>> {
    let Fixture { store, secrets, .. } = &fixture()?;
    set_profile(store, openai(OLD))?;
    secrets.set(SLOT, "sk-old")?;
    assert!(!store.bindings_path().exists(), "clé sans liaison : antérieure au registre");
    secrets.fail_on(SLOT);
    set_profile(store, openai(NEW))?;
    // Retour à une session où le trousseau répond.
    secrets.heal(SLOT);
    assert_eq!(resolve(store, "openai-main"), Err(bound_elsewhere(OLD, NEW)));
    assert_eq!(secrets.secret(SLOT).as_deref(), Some("sk-old"));
    Ok(())
}

/// Un profil sans clé réorienté sans trousseau garde une liaison inoffensive : elle
/// ne bloque rien et se lève dès que le trousseau répond qu'il n'a pas de clé.
#[test]
fn a_binding_made_without_a_keyring_lifts_itself_when_it_answers() -> Result<(), Box<dyn Error>> {
    let Fixture { store, secrets, .. } = &fixture()?;
    set_profile(store, openai(OLD))?;
    secrets.fail_on(SLOT);
    set_profile(store, openai(NEW))?;
    secrets.heal(SLOT);
    let cleanup = set_profile(store, openai(NEW))?;
    assert!(cleanup.is_empty(), "{cleanup:?}");
    let report = store.ledger_report()?;
    assert!(report.pending.is_empty() && report.orphans.is_empty(), "{report:?}");
    Ok(())
}

/// Le registre des liaisons n'existe qu'avec une clé, et il est privé.
#[cfg(unix)]
#[test]
fn the_binding_ledger_exists_only_with_a_key_and_is_private() -> Result<(), Box<dyn Error>> {
    use std::os::unix::fs::PermissionsExt;
    let Fixture { store, .. } = &fixture()?;
    let ledger = store.path().with_file_name("credential-bindings.toml");
    set_profile(store, openai(OLD))?;
    assert!(!ledger.exists(), "aucun registre sans clé");
    store.store_profile_credential("openai-main", "sk-old")?;
    assert!(ledger.exists());
    assert_eq!(std::fs::metadata(&ledger)?.permissions().mode() & 0o777, 0o600);
    Ok(())
}

/// Le diagnostic du trousseau n'affiche pas le texte système anglais.
#[test]
fn the_keyring_diagnosis_is_localized() {
    let text = nemo_fs::localize_os_errors(&format!(
        "Failed to connect: {}",
        std::io::Error::from_raw_os_error(2)
    ));
    assert!(!text.contains("os error"), "{text}");
}
