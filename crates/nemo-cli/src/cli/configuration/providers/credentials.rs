//! Identifiants des fournisseurs : enregistrement, diagnostic et suppression dans le trousseau.
use super::*;

use crate::cli::hints::{self, ConnectionAddress, ConnectionSpec, KindTarget, NemoCommand};
use crate::cli::shell::{ShellKind, set_variable_line};

/// Enregistre l'identifiant d'un profil dans le trousseau, par saisie masquée.
pub(crate) fn set_provider_credential(
    store: &AiConfigStore,
    registry: &ProviderRegistry,
    json: bool,
    no_interactive: bool,
    id: String,
) -> Result<()> {
    let Some(profile) = registry.get(&id) else {
        bail!("profil fournisseur `{id}` introuvable ; ajoute-le avec `nemo config providers add`");
    };
    refuse_for_connection_profile(profile, "enregistre")?;
    if no_interactive {
        bail!(
            "la saisie masquée de la clé est impossible avec --no-interactive ; fournis-la par la variable d'environnement du profil ou relance sans cette option"
        );
    }
    prompt_and_store_provider_credential(store, registry, profile)?;
    emit(
        json,
        &serde_json::json!({"status":"credential_saved", "profile":id, "storage":"system_keyring"}),
    )?;
    Ok(())
}

/// Diagnostique la source effective de l'identifiant d'un profil.
pub(crate) fn show_provider_credential_status(
    store: &AiConfigStore,
    registry: &ProviderRegistry,
    json: bool,
    id: String,
) -> Result<()> {
    let profile =
        registry.get(&id).with_context(|| format!("profil fournisseur `{id}` introuvable"))?;
    let inspection = store.credential_resolver().inspect_profile(profile);
    if json {
        emit(true, &inspection)?;
    } else {
        crate::nemo_println!("Profil : {id}");
        if let Some(connection) = inspection.connection.as_deref() {
            crate::nemo_println!("Connexion : {connection} (clé partagée)");
        }
        match inspection.keyring {
            nemo_ai::CredentialKeyringStatus::Present => {
                crate::nemo_println!("Trousseau : entrée trouvée et relue")
            }
            nemo_ai::CredentialKeyringStatus::Missing => {
                crate::nemo_println!("Trousseau : backend accessible, aucune entrée pour ce profil")
            }
            nemo_ai::CredentialKeyringStatus::Unavailable => {
                crate::nemo_println!("Trousseau : indisponible")
            }
            nemo_ai::CredentialKeyringStatus::BoundElsewhere => crate::nemo_println!(
                "Trousseau : clé saisie pour {}, pas pour {} ; elle n'est pas lue",
                inspection.bound_url.as_deref().unwrap_or("une autre adresse"),
                profile.effective_base_url()
            ),
        }
        match inspection.source {
            nemo_ai::CredentialSource::SystemKeyring => {
                crate::nemo_println!("Source effective : trousseau système")
            }
            nemo_ai::CredentialSource::Environment => crate::nemo_println!(
                "Source effective : variable d'environnement {}",
                inspection.environment_variable.as_deref().unwrap_or("(non précisée)")
            ),
            nemo_ai::CredentialSource::None => {
                crate::nemo_println!("Source effective : aucun identifiant disponible")
            }
        }
        if let Some(error) = inspection.keyring_error.as_deref() {
            crate::nemo_println!("Diagnostic du trousseau : {error}");
        }
        if inspection.keyring_failure.is_some_and(nemo_ai::SecretStoreFailure::is_unreachable)
            && !inspection.is_available()
        {
            crate::nemo_println!("Conseil : {}", environment_key_advice(registry, profile));
        }
        if inspection.keyring == nemo_ai::CredentialKeyringStatus::BoundElsewhere {
            crate::nemo_println!(
                "Conseil : {}",
                bound_elsewhere_advice(profile_key_commands(profile))
            );
        }
        crate::nemo_println!("Valeur du secret : jamais affichée");
    }
    Ok(())
}

/// Quand le trousseau ne sert pas, la clé d'un profil se garde dans une variable
/// d'environnement : celle qu'il déclare, sinon celle de sa connexion.
pub(crate) fn environment_key_advice(
    registry: &ProviderRegistry,
    profile: &ProviderProfile,
) -> String {
    if let Some(connection) = profile.connection.as_deref().and_then(|id| registry.connection(id)) {
        return connection_environment_key_advice(connection);
    }
    let variable = suggested_variable(profile.credential_env.as_deref(), profile.kind, &profile.id);
    let declare = profile.credential_env.is_none().then(|| {
        hints::provider_add(
            Some(&profile.id),
            hints::ProfileSource::Kind(KindTarget {
                kind: profile.kind.as_str(),
                base_url: profile.base_url.as_deref(),
                allow_insecure_http: profile.allow_insecure_http,
                api_key_env: Some(&variable),
            }),
            Some(&profile.model),
            false,
        )
    });
    variable_advice(&variable, declare)
}

/// [`environment_key_advice`] pour une connexion partagée.
pub(crate) fn connection_environment_key_advice(connection: &ProviderConnection) -> String {
    let variable =
        suggested_variable(connection.credential_env.as_deref(), connection.kind, &connection.id);
    let declare = connection.credential_env.is_none().then(|| {
        hints::connection_add(ConnectionSpec {
            id: &connection.id,
            kind: connection.kind.as_str(),
            address: connection
                .base_url
                .as_deref()
                .map_or(ConnectionAddress::Default, ConnectionAddress::Url),
            allow_insecure_http: connection.allow_insecure_http,
            api_key_env: Some(&variable),
        })
    });
    variable_advice(&variable, declare)
}

/// Suite à donner à une clé que le trousseau n'a pas prise : réessayer ne sert que
/// s'il répond ; hors d'atteinte, la clé passe par une variable d'environnement.
pub(crate) fn after_store_failure(
    error: &nemo_ai::ProviderConfigError,
    retry: NemoCommand,
    environment_advice: impl FnOnce() -> String,
) -> String {
    if error.credential_store_failure().is_some_and(nemo_ai::SecretStoreFailure::is_unreachable) {
        environment_advice()
    } else {
        format!("réessaie avec `{retry}`")
    }
}

/// Erreur d'une clé de connexion que le trousseau n'a pas prise.
pub(crate) fn connection_store_failure(
    error: &nemo_ai::ProviderConfigError,
    connection: &ProviderConnection,
) -> anyhow::Error {
    let next = after_store_failure(error, hints::connection_set_credential(&connection.id), || {
        connection_environment_key_advice(connection)
    });
    anyhow::anyhow!(
        "impossible d'enregistrer la clé de la connexion `{}` : {error} ; {next}",
        connection.id
    )
}

/// Commandes de la clé que lit un profil : enregistrer, puis garder pour
/// l'adresse actuelle ; celles de sa connexion s'il en a une.
pub(crate) fn profile_key_commands(profile: &ProviderProfile) -> (NemoCommand, NemoCommand) {
    match profile.connection.as_deref() {
        Some(connection) => connection_key_commands(connection),
        None => (
            hints::profile_set_credential(&profile.id),
            hints::profile_rebind_credential(&profile.id),
        ),
    }
}

pub(crate) fn connection_key_commands(connection: &str) -> (NemoCommand, NemoCommand) {
    (hints::connection_set_credential(connection), hints::connection_rebind_credential(connection))
}

/// Une clé saisie pour une autre adresse : en saisir une pour l'adresse actuelle,
/// ou, si l'ancienne y vaut aussi, la garder en connaissance de cause.
pub(crate) fn bound_elsewhere_advice((set, rebind): (NemoCommand, NemoCommand)) -> String {
    format!(
        "`{set}` enregistre la clé de l'adresse actuelle ; si l'ancienne clé y vaut aussi, `{rebind}` la garde"
    )
}

/// Annonce, sur la sortie d'erreur, ce qu'une modification du registre a fait
/// des clés devenues sans objet.
pub(crate) fn report_credential_cleanup(cleanup: &nemo_ai::CredentialCleanup) {
    for line in credential_cleanup_lines(cleanup) {
        crate::nemo_eprintln!("{line}");
    }
}

pub(crate) fn credential_cleanup_lines(cleanup: &nemo_ai::CredentialCleanup) -> Vec<String> {
    let removed = cleanup.removed.iter().map(|key| {
        format!(
            "Clé {} retirée du trousseau : elle avait été saisie pour {}.",
            slot_label(&key.slot),
            key.base_url
        )
    });
    let kept = cleanup.kept.iter().map(|key| {
        let remove = match nemo_ai::KeySlotOwner::of_slot(&key.slot) {
            Some(nemo_ai::KeySlotOwner::Connection(id)) => hints::connection_remove_credential(&id),
            Some(nemo_ai::KeySlotOwner::Profile(id)) => hints::profile_remove_credential(&id),
            None => hints::profile_remove_credential(&key.slot),
        };
        format!(
            "Avertissement : clé {} non retirée du trousseau ({}) ; saisie pour {}, Nemo ne l'enverra plus ; retire-la avec `{remove}`.",
            slot_label(&key.slot),
            key.reason,
            key.base_url
        )
    });
    removed.chain(kept).collect()
}

/// « du profil `x` » ou « de la connexion `y` ».
pub(crate) fn slot_label(slot: &str) -> String {
    match nemo_ai::KeySlotOwner::of_slot(slot) {
        Some(nemo_ai::KeySlotOwner::Profile(id)) => format!("du profil `{id}`"),
        Some(nemo_ai::KeySlotOwner::Connection(id)) => format!("de la connexion `{id}`"),
        None => format!("`{slot}`"),
    }
}

/// La variable déclarée, sinon le nom usuel du service, sinon un nom tiré de l'identifiant.
fn suggested_variable(declared: Option<&str>, kind: ProviderKind, owner: &str) -> String {
    declared
        .map(str::to_owned)
        .or_else(|| default_credential_env(kind).map(str::to_owned))
        .unwrap_or_else(|| format!("NEMO_{}_API_KEY", owner.to_ascii_uppercase().replace('-', "_")))
}

fn variable_advice(variable: &str, declare: Option<NemoCommand>) -> String {
    let set = set_variable_line(variable, ShellKind::for_hints());
    match declare {
        Some(command) => format!(
            "garde plutôt la clé dans la variable d'environnement {variable}, à déclarer avec `{command}` puis à définir dans ton shell (`{set}`)"
        ),
        None => format!(
            "garde plutôt la clé dans la variable d'environnement {variable}, déjà déclarée, à définir dans ton shell (`{set}`)"
        ),
    }
}

/// Retire l'identifiant d'un profil du trousseau.
pub(crate) fn remove_provider_credential(
    store: &AiConfigStore,
    registry: &ProviderRegistry,
    json: bool,
    id: String,
) -> Result<()> {
    if let Some(profile) = registry.get(&id) {
        refuse_for_connection_profile(profile, "retire")?;
    }
    let removed = store.delete_profile_credential(&id)?;
    emit(
        json,
        &serde_json::json!({
            "status": if removed { "credential_removed" } else { "credential_not_found" },
            "profile": id,
        }),
    )?;
    Ok(())
}

/// Retire du trousseau les identifiants de tous les profils et de toutes les connexions.
pub(crate) fn remove_all_provider_credentials(
    store: &AiConfigStore,
    registry: &ProviderRegistry,
    json: bool,
) -> Result<()> {
    let mut removed = 0_usize;
    let mut removed_connections = Vec::new();
    let mut failed = Vec::new();
    for profile in &registry.providers {
        match store.delete_profile_credential(&profile.id) {
            Ok(true) => removed += 1,
            Ok(false) => {}
            Err(_) => failed.push(profile.id.clone()),
        }
    }
    for connection in &registry.connections {
        match store.delete_connection_credential(&connection.id) {
            Ok(true) => removed_connections.push(connection.id.clone()),
            Ok(false) => {}
            Err(_) => failed.push(format!("connexion {}", connection.id)),
        }
    }
    if !failed.is_empty() {
        bail!("impossible de supprimer les identifiants du trousseau pour : {}", failed.join(", "));
    }
    emit(
        json,
        &serde_json::json!({
            "status": "credentials_removed",
            "profiles_checked": registry.providers.len(),
            "credentials_removed": removed,
            "connections_checked": registry.connections.len(),
            "connection_credentials_removed": removed_connections,
        }),
    )?;
    Ok(())
}

/// Garde la clé propre d'un profil pour son adresse actuelle, après confirmation.
pub(crate) fn rebind_provider_credential(
    store: &AiConfigStore,
    registry: &ProviderRegistry,
    interaction: KeyInteraction,
    id: String,
) -> Result<()> {
    let profile =
        registry.get(&id).with_context(|| format!("profil fournisseur `{id}` introuvable"))?;
    refuse_for_connection_profile(profile, "lie")?;
    let rebinding = store.profile_rebinding(&id)?;
    let inspection = store.credential_resolver().inspect_profile(profile);
    rebind_credential(store, interaction, &rebinding, &inspection, profile_key_commands(profile).0)
}

/// Mode d'échange d'une commande de clé.
#[derive(Debug, Clone, Copy)]
pub(crate) struct KeyInteraction {
    pub(crate) json: bool,
    pub(crate) no_interactive: bool,
    pub(crate) yes: bool,
}

/// Lie la clé de `rebinding.slot` à sa cible actuelle. Une clé saisie pour une
/// autre adresse ne part vers la nouvelle qu'avec l'accord explicite de
/// l'utilisateur (`--yes` hors session interactive).
pub(crate) fn rebind_credential(
    store: &AiConfigStore,
    interaction: KeyInteraction,
    rebinding: &nemo_ai::Rebinding,
    inspection: &nemo_ai::ProviderCredentialInspection,
    set: NemoCommand,
) -> Result<()> {
    let owner = slot_label(&rebinding.slot);
    let target = &rebinding.target.base_url;
    let status = match inspection.keyring {
        nemo_ai::CredentialKeyringStatus::Missing => {
            bail!("aucune clé {owner} dans le trousseau ; enregistre-la avec `{set}`")
        }
        nemo_ai::CredentialKeyringStatus::Unavailable => bail!(
            "la clé {owner} n'a pas été liée : {}",
            inspection.keyring_error.as_deref().unwrap_or("trousseau illisible")
        ),
        nemo_ai::CredentialKeyringStatus::Present
            if rebinding.previous.as_ref() == Some(&rebinding.target) =>
        {
            "already_bound"
        }
        // Clé antérieure aux liaisons : elle sert déjà cette adresse.
        nemo_ai::CredentialKeyringStatus::Present => {
            store.rebind(rebinding)?;
            "bound"
        }
        nemo_ai::CredentialKeyringStatus::BoundElsewhere => {
            let previous = rebinding
                .previous
                .as_ref()
                .map_or("une autre adresse", |previous| previous.base_url.as_str());
            if !interaction.yes {
                if !crate::cli::interactions::can_ask(interaction.json, interaction.no_interactive)
                {
                    bail!(
                        "confirmation requise : la clé {owner} a été saisie pour {previous} ; relance avec --yes pour l'envoyer désormais à {target}"
                    );
                }
                let question = format!(
                    "La clé {owner} a été saisie pour {previous}. L'envoyer désormais à {target} ?"
                );
                if !crate::cli::interactions::prompt_yes_no(&question)? {
                    bail!(
                        "clé {owner} laissée liée à {previous} ; `{set}` en enregistre une pour {target}"
                    );
                }
            }
            store.rebind(rebinding)?;
            "rebound"
        }
    };
    emit(
        interaction.json,
        &serde_json::json!({
            "status": status,
            "slot": rebinding.slot,
            "previous_base_url": rebinding.previous.as_ref().map(|previous| &previous.base_url),
            "base_url": target,
        }),
    )
}

/// Un profil rattaché lit la clé de sa connexion : la modifier par le profil
/// laisserait croire qu'elle a changé pour tous les profils de la connexion.
fn refuse_for_connection_profile(profile: &ProviderProfile, action: &str) -> Result<()> {
    if let Some(connection) = profile.connection.as_deref() {
        let command = match action {
            "retire" => hints::connection_remove_credential(connection),
            "lie" => hints::connection_rebind_credential(connection),
            _ => hints::connection_set_credential(connection),
        };
        bail!(
            "le profil `{}` utilise la clé de la connexion `{connection}` : {action}-la avec `{command}`, ou détache le profil avec `{}`",
            profile.id,
            hints::connection_detach(&profile.id)
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const OLD: &str = "https://ancienne.example/v1";
    const NEW: &str = "https://nouvelle.example/v1";

    fn cloud(url: &str) -> ProviderProfile {
        let mut profile =
            ProviderProfile::new("cloud".to_owned(), ProviderKind::OpenAi, "model".to_owned());
        profile.base_url = Some(url.to_owned());
        profile
    }

    #[test]
    fn the_cleanup_names_each_key_its_address_and_how_to_remove_it() {
        let cleanup = nemo_ai::CredentialCleanup {
            removed: vec![nemo_ai::RemovedKey {
                slot: "provider:cloud".to_owned(),
                base_url: OLD.to_owned(),
            }],
            kept: vec![nemo_ai::KeptKey {
                slot: "connection:google".to_owned(),
                base_url: OLD.to_owned(),
                failure: nemo_ai::SecretStoreFailure::Locked,
                reason: "trousseau verrouillé".to_owned(),
            }],
        };
        let lines = credential_cleanup_lines(&cleanup);
        assert_eq!(
            lines[0],
            format!(
                "Clé du profil `cloud` retirée du trousseau : elle avait été saisie pour {OLD}."
            )
        );
        assert!(lines[1].starts_with("Avertissement : clé de la connexion `google` non retirée du trousseau (trousseau verrouillé)"), "{}", lines[1]);
        assert!(lines[1].contains("Nemo ne l'enverra plus"), "{}", lines[1]);
        assert!(
            lines[1].ends_with("`nemo config providers connections remove-credential google`."),
            "{}",
            lines[1]
        );
    }

    /// Une clé saisie pour l'ancienne adresse ne part vers la nouvelle qu'avec
    /// l'accord explicite de l'utilisateur.
    #[test]
    fn rebinding_a_key_needs_an_explicit_yes() -> anyhow::Result<()> {
        let directory = tempfile::tempdir()?;
        let store = provider_config_store_in(directory.path());
        let mut registry = ProviderRegistry::default();
        update_provider_registry(&store, &mut registry, |registry| {
            registry.upsert(cloud(OLD)).map_err(anyhow::Error::from)
        })?;
        store.store_profile_credential("cloud", "sk-old")?;
        let secrets = crate::cli::test_secret_store(directory.path());
        secrets.fail_on_with("provider:cloud", nemo_ai::SecretStoreFailure::Locked);
        update_provider_registry(&store, &mut registry, |registry| {
            registry.upsert(cloud(NEW)).map_err(anyhow::Error::from)
        })?;
        secrets.heal("provider:cloud");

        let refused = KeyInteraction { json: true, no_interactive: true, yes: false };
        let Err(error) = rebind_provider_credential(&store, &registry, refused, "cloud".to_owned())
        else {
            anyhow::bail!("la nouvelle liaison aurait dû demander une confirmation");
        };
        assert!(error.to_string().starts_with("confirmation requise"), "{error}");
        assert_eq!(
            store.credential_resolver().inspect_profile(&cloud(NEW)).keyring,
            nemo_ai::CredentialKeyringStatus::BoundElsewhere
        );

        let confirmed = KeyInteraction { json: true, no_interactive: true, yes: true };
        rebind_provider_credential(&store, &registry, confirmed, "cloud".to_owned())?;
        use nemo_ai::CredentialResolver as _;
        assert_eq!(store.credential_resolver().resolve(&cloud(NEW))?.as_deref(), Some("sk-old"));
        Ok(())
    }

    #[test]
    fn rebinding_without_a_key_points_to_set_credential() -> anyhow::Result<()> {
        let directory = tempfile::tempdir()?;
        let store = provider_config_store_in(directory.path());
        let mut registry = ProviderRegistry::default();
        update_provider_registry(&store, &mut registry, |registry| {
            registry.upsert(cloud(OLD)).map_err(anyhow::Error::from)
        })?;
        let interaction = KeyInteraction { json: true, no_interactive: true, yes: true };
        let Err(error) =
            rebind_provider_credential(&store, &registry, interaction, "cloud".to_owned())
        else {
            anyhow::bail!("rien à lier : la commande aurait dû échouer");
        };
        assert!(error.to_string().contains("set-credential cloud"), "{error}");
        Ok(())
    }
}
