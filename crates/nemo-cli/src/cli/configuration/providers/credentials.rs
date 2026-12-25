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
    let profile = registry.require(&id)?;
    refuse_for_connection_profile(profile, "enregistre")?;
    if no_interactive {
        bail!(
            "la saisie masquée de la clé est impossible avec --no-interactive ; fournis-la par la variable d'environnement du profil ou relance sans cette option"
        );
    }
    if !prompt_and_store_provider_credential(store, registry, profile)? {
        return Ok(());
    }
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
    let profile = registry.require(&id)?;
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
            nemo_ai::CredentialSource::None if !profile.kind.requires_api_credential() => {
                crate::nemo_println!("Source effective : aucune clé requise pour ce type")
            }
            nemo_ai::CredentialSource::None => {
                crate::nemo_println!("Source effective : aucun identifiant disponible")
            }
        }
        if let Some(error) = inspection.keyring_error.as_deref() {
            crate::nemo_println!("Diagnostic du trousseau : {error}");
        }
        if inspection.keyring_failure.is_some_and(nemo_ai::SecretStoreFailure::is_unreachable)
            && !inspection.is_available()
            && profile.kind.requires_api_credential()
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
        format!(
            "Avertissement : clé {} non retirée du trousseau ({}) ; saisie pour {}, Nemo ne l'enverra plus ; retire-la avec `{}`.",
            slot_label(&key.slot),
            key.reason,
            key.base_url,
            super::doctor::remove_command(&key.slot)
        )
    });
    let left = cleanup.left.iter().map(|key| {
        let entered = key
            .base_url
            .as_deref()
            .map_or_else(String::new, |url| format!(", saisie pour {url},"));
        format!(
            "La clé {}{entered} reste dans le trousseau ; retire-la avec `{}` si elle ne sert plus.",
            slot_label(&key.slot),
            super::doctor::remove_command(&key.slot)
        )
    });
    removed.chain(kept).chain(left).collect()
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
pub(crate) fn suggested_variable(
    declared: Option<&str>,
    kind: ProviderKind,
    owner: &str,
) -> String {
    declared
        .map(str::to_owned)
        .or_else(|| default_credential_env(kind).map(str::to_owned))
        .unwrap_or_else(|| format!("NEMO_{}_API_KEY", owner.to_ascii_uppercase().replace('-', "_")))
}

fn variable_advice(variable: &str, declare: Option<NemoCommand>) -> String {
    let set = set_variable_line(variable, ShellKind::for_hints());
    match declare {
        Some(command) => format!(
            "garde la clé dans la variable d'environnement {variable}, à déclarer avec `{command}` puis à définir dans ton shell (`{set}`)"
        ),
        None => format!(
            "garde la clé dans la variable d'environnement {variable}, déjà déclarée, à définir dans ton shell (`{set}`)"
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
    // Rattaché, un profil ne lit pas son entrée propre : la retirer est sans
    // effet sur la clé de la connexion, et c'est le seul moyen de la nettoyer. Le profil
    // peut avoir disparu en laissant sa clé (c'est le cas à nettoyer) : on ne l'exige donc
    // pas, mais un trousseau injoignable ne doit pas cacher qu'un nom est simplement faux.
    let removed = match store.delete_profile_credential(&id) {
        Ok(removed) => removed,
        Err(error) => {
            // Un profil retiré dont la clé reste liée a bien un trousseau à
            // joindre : on rend l'erreur du trousseau, pas « introuvable ».
            let slot = format!("provider:{id}");
            let left_behind = store
                .ledger_report()
                .is_ok_and(|ledger| ledger.orphans.iter().any(|orphan| orphan.slot == slot));
            if !left_behind {
                registry.require(&id)?;
            }
            return Err(error.into());
        }
    };
    emit(
        json,
        &serde_json::json!({
            "status": if removed { "credential_removed" } else { "credential_not_found" },
            "profile": id,
        }),
    )?;
    Ok(())
}

/// Retire du trousseau toutes les clés de Nemo : celles du registre, celles que
/// les liaisons gardent sans propriétaire et, si le trousseau sait les
/// énumérer, celles d'anciennes versions. Un aperçu les nomme d'abord ; rien
/// n'est retiré sans accord, `--yes` hors terminal.
pub(crate) fn remove_all_provider_credentials(
    store: &AiConfigStore,
    interaction: KeyInteraction,
    dry_run: bool,
    list_only: bool,
) -> Result<()> {
    let inventory = store.key_inventory()?;
    let targets: Vec<&nemo_ai::StoredKey> =
        inventory.keys.iter().filter(|key| key.state != nemo_ai::StoredKeyState::Absent).collect();
    // Sans service de secrets joignable (SSH, `sudo`, cron, bus absent), Nemo ne
    // voit pas les clés qu'une session de bureau a pu y ranger : un retrait
    // réel échoue plutôt que de laisser croire qu'il n'y en a plus.
    let unavailable = !targets.is_empty()
        && targets.iter().all(|key| {
            matches!(
                key.state,
                nemo_ai::StoredKeyState::Unreadable {
                    failure: nemo_ai::SecretStoreFailure::Unavailable,
                    ..
                }
            )
        });
    if dry_run || targets.is_empty() || unavailable {
        let status = if unavailable {
            "keyring_unavailable"
        } else if targets.is_empty() {
            "nothing_to_remove"
        } else {
            "preview"
        };
        emit_key_removal(interaction.json, status, &inventory, &[], &[], !list_only)?;
        if unavailable && !dry_run {
            bail!(
                "aucun service de secrets ne répond : les {} clé(s) que les profils et les connexions nomment n'ont pas pu être vérifiées ni retirées. Relance depuis une session où le trousseau répond ; pour désinstaller en les laissant dans le trousseau, passe --keep-credentials au désinstalleur",
                targets.len()
            );
        }
        return Ok(());
    }
    if !interaction.yes {
        if !crate::cli::interactions::can_ask(interaction.json, interaction.no_interactive) {
            bail!(
                "confirmation requise : {} clé(s) seraient retirées du trousseau ; relance avec --yes, ou avec --dry-run pour les voir sans rien retirer",
                targets.len()
            );
        }
        emit_key_removal(false, "preview", &inventory, &[], &[], true)?;
        let question = format!(
            "Retirer {} clé{} du trousseau ? Les profils concernés devront recevoir une nouvelle clé.",
            targets.len(),
            super::models::plural(targets.len())
        );
        if !crate::cli::interactions::prompt_yes_no(&question)? {
            bail!("aucune clé retirée");
        }
    }
    let mut removed = Vec::new();
    let mut failed = Vec::new();
    for key in targets {
        match store.delete_credential_slot(&key.slot) {
            Ok(_) => removed.push(key.slot.clone()),
            Err(error) => failed.push((key.slot.clone(), error.to_string())),
        }
    }
    emit_key_removal(
        interaction.json,
        "credentials_removed",
        &inventory,
        &removed,
        &failed,
        false,
    )?;
    if !failed.is_empty() {
        let failures =
            failed.iter().map(|(slot, reason)| format!("`{slot}` ({reason})")).collect::<Vec<_>>();
        bail!("{} clé(s) non retirée(s) du trousseau : {}", failures.len(), failures.join(", "));
    }
    Ok(())
}

fn emit_key_removal(
    json: bool,
    status: &str,
    inventory: &nemo_ai::KeyInventory,
    removed: &[String],
    failed: &[(String, String)],
    with_next_step: bool,
) -> Result<()> {
    if json {
        let failed = failed
            .iter()
            .map(|(slot, reason)| serde_json::json!({"slot": slot, "reason": reason}))
            .collect::<Vec<_>>();
        return emit(
            true,
            &serde_json::json!({
                "status": status,
                "keys": inventory.keys,
                "searched": inventory.searched,
                "search_error": inventory.search_error,
                "removed": removed,
                "failed": failed,
            }),
        );
    }
    emit_presentation(false, &key_removal_model(status, inventory, removed, failed, with_next_step))
}

/// Rendu texte de l'état des clés. `with_next_step` ajoute, à l'aperçu, la commande qui
/// retire les clés : les désinstalleurs la suppriment, Nemo n'existant plus après eux.
fn key_removal_model(
    status: &str,
    inventory: &nemo_ai::KeyInventory,
    removed: &[String],
    failed: &[(String, String)],
    with_next_step: bool,
) -> nemo_core::PresentationModel {
    let title = match status {
        "credentials_removed" => format!("{} clé(s) retirée(s) du trousseau", removed.len()),
        "nothing_to_remove" => "Aucune clé de Nemo dans le trousseau".to_owned(),
        "keyring_unavailable" => {
            "Trousseau système injoignable : les clés éventuelles n'ont pas pu être vérifiées"
                .to_owned()
        }
        _ => "Clés de Nemo dans le trousseau".to_owned(),
    };
    let mut model = nemo_core::PresentationModel::with_title(title);
    if status == "keyring_unavailable" {
        model.add_paragraph(
            "Aucun service de secrets ne répond : rien n'est retiré, et des clés enregistrées depuis une session de bureau peuvent subsister. Relance la commande depuis une session où le trousseau répond ; les désinstalleurs acceptent `--keep-credentials` pour continuer sans toucher aux clés.",
        );
        return model;
    }
    if status != "credentials_removed" {
        let mut table = nemo_core::PresentationTable::new(["Entrée", "Sert à", "État"])
            .with_status_columns([2]);
        for key in &inventory.keys {
            table.add_row([key.slot.clone(), key_use_label(key), key_state_label(&key.state)]);
        }
        if !inventory.keys.is_empty() {
            model.add_table(table);
        }
    }
    for (slot, reason) in failed {
        model.add_paragraph(format!("ERREUR `{slot}` non retirée : {reason}"));
    }
    if !inventory.searched {
        model.add_paragraph(match inventory.search_error.as_deref() {
            Some(error) => format!(
                "Le trousseau n'a pas pu être parcouru ({error}) : seules les clés connues de Nemo sont listées."
            ),
            None => "Ce trousseau ne se parcourt pas : seules les clés connues de Nemo sont listées.".to_owned(),
        });
    }
    if status == "preview" && with_next_step {
        model.add_paragraph(format!(
            "`{}` les retire ; les entrées absentes ne sont pas touchées.",
            hints::remove_all_credentials()
        ));
    }
    model
}

fn key_use_label(key: &nemo_ai::StoredKey) -> String {
    let owner = nemo_ai::KeySlotOwner::of_slot(&key.slot);
    match (key.origin, owner) {
        (nemo_ai::StoredKeyOrigin::InUse, Some(nemo_ai::KeySlotOwner::Connection(id))) => {
            if key.used_by.is_empty() {
                format!("connexion `{id}`, sans profil")
            } else {
                format!("connexion `{id}` : {}", key.used_by.join(", "))
            }
        }
        (nemo_ai::StoredKeyOrigin::InUse, _) => {
            format!("profil `{}`", key.used_by.join(", "))
        }
        (nemo_ai::StoredKeyOrigin::Unused, Some(nemo_ai::KeySlotOwner::Profile(id))) => {
            format!("profil `{id}`, rattaché : clé propre inutilisée")
        }
        (nemo_ai::StoredKeyOrigin::Orphan, Some(nemo_ai::KeySlotOwner::Connection(_))) => {
            "connexion supprimée".to_owned()
        }
        (nemo_ai::StoredKeyOrigin::Orphan, _) => "profil supprimé".to_owned(),
        _ => "inconnue du registre (ancienne version)".to_owned(),
    }
}

fn key_state_label(state: &nemo_ai::StoredKeyState) -> String {
    match state {
        nemo_ai::StoredKeyState::Present => "OK présente".to_owned(),
        nemo_ai::StoredKeyState::Absent => "absente".to_owned(),
        nemo_ai::StoredKeyState::Unreadable { reason, .. } => {
            format!("ERREUR illisible : {reason}")
        }
    }
}

/// Garde la clé propre d'un profil pour son adresse actuelle, après confirmation.
pub(crate) fn rebind_provider_credential(
    store: &AiConfigStore,
    registry: &ProviderRegistry,
    interaction: KeyInteraction,
    id: String,
) -> Result<()> {
    let profile = registry.require(&id)?;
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

    fn cloud_named(id: &str) -> ProviderProfile {
        ProviderProfile::new(id.to_owned(), ProviderKind::OpenAi, "model".to_owned())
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
            left: vec![
                nemo_ai::LeftKey {
                    slot: "provider:old".to_owned(),
                    base_url: Some(OLD.to_owned()),
                },
                nemo_ai::LeftKey { slot: "provider:legacy".to_owned(), base_url: None },
            ],
        };
        let lines = credential_cleanup_lines(&cleanup);
        assert_eq!(
            lines[2],
            format!(
                "La clé du profil `old`, saisie pour {OLD}, reste dans le trousseau ; retire-la avec `nemo config providers remove-credential old` si elle ne sert plus."
            )
        );
        assert_eq!(
            lines[3],
            "La clé du profil `legacy` reste dans le trousseau ; retire-la avec `nemo config providers remove-credential legacy` si elle ne sert plus."
        );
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

    /// Toutes les clés de Nemo, orphelines comprises, partent avec --yes ; sans
    /// lui et sans terminal, rien n'est retiré ; un échec n'arrête pas les autres.
    #[test]
    fn removing_every_key_needs_yes_and_reports_each_failure() -> anyhow::Result<()> {
        let directory = tempfile::tempdir()?;
        let store = provider_config_store_in(directory.path());
        let secrets = test_secret_store(directory.path());
        let mut registry = ProviderRegistry::default();
        update_provider_registry(&store, &mut registry, |registry| {
            for id in ["a", "b", "gone"] {
                registry.upsert(cloud_named(id))?;
            }
            Ok(())
        })?;
        for id in ["a", "b", "gone"] {
            store.store_profile_credential(id, "sk-test")?;
        }
        update_provider_registry(&store, &mut registry, |registry| {
            registry.remove("gone")?;
            Ok(())
        })?;
        nemo_ai::SecretStore::set(secrets.as_ref(), "connection:ancient", "old")?;
        let scripted = KeyInteraction { json: true, no_interactive: true, yes: false };

        remove_all_provider_credentials(&store, scripted, true, false)?;
        let error = remove_all_provider_credentials(&store, scripted, false, false)
            .err()
            .context("--yes aurait dû être exigé")?;
        assert!(error.to_string().contains("relance avec --yes"), "{error}");
        assert_eq!(secrets.accounts().len(), 4, "rien n'est retiré sans accord");

        secrets.fail_on_with("provider:b", nemo_ai::SecretStoreFailure::Locked);
        let confirmed = KeyInteraction { yes: true, ..scripted };
        let error = remove_all_provider_credentials(&store, confirmed, false, false)
            .err()
            .context("l'échec sur `provider:b` doit faire échouer la commande")?;
        assert!(error.to_string().contains("`provider:b`"), "{error}");
        secrets.heal("provider:b");
        assert_eq!(secrets.accounts(), ["provider:b"], "les autres sont retirées");
        Ok(())
    }

    /// La note de `connections attach` renvoie vers `remove-credential <profil>` :
    /// rattaché, le profil retire sa clé propre sans toucher à celle de la connexion.
    #[test]
    fn an_attached_profile_can_drop_its_own_unused_key() -> anyhow::Result<()> {
        let directory = tempfile::tempdir()?;
        let store = provider_config_store_in(directory.path());
        let secrets = test_secret_store(directory.path());
        let mut registry = ProviderRegistry::default();
        update_provider_registry(&store, &mut registry, |registry| {
            registry.upsert_connection(nemo_ai::ProviderConnection::new(
                "g".to_owned(),
                ProviderKind::OpenAi,
            ))?;
            registry.upsert(cloud_named("p1"))?;
            registry.attach_connection("p1", "g")?;
            Ok(())
        })?;
        nemo_ai::SecretStore::set(secrets.as_ref(), "provider:p1", "own")?;
        nemo_ai::SecretStore::set(secrets.as_ref(), "connection:g", "shared")?;
        remove_provider_credential(&store, &registry, true, "p1".to_owned())?;
        assert_eq!(secrets.accounts(), ["connection:g"]);
        Ok(())
    }

    /// Un nom de profil faux est dit tel quel, même quand le trousseau ne répond pas ; un profil
    /// disparu qui a laissé sa clé reste nettoyable.
    #[test]
    fn removing_a_credential_of_an_unknown_profile_names_the_listing_command() -> anyhow::Result<()>
    {
        let directory = tempfile::tempdir()?;
        let store = provider_config_store_in(directory.path());
        let secrets = test_secret_store(directory.path());
        let registry = ProviderRegistry::default();
        secrets.fail_on("provider:zz");
        let error = remove_provider_credential(&store, &registry, true, "zz".to_owned())
            .err()
            .context("un profil inconnu doit être refusé")?;
        let text = crate::cli::support::error_text(&error);
        assert!(text.contains("profil fournisseur `zz` introuvable"), "{text}");
        assert!(text.contains("`nemo config providers list`"), "{text}");
        secrets.heal("provider:zz");
        nemo_ai::SecretStore::set(secrets.as_ref(), "provider:zz", "left")?;
        remove_provider_credential(&store, &registry, true, "zz".to_owned())?;
        assert!(secrets.accounts().is_empty());
        Ok(())
    }

    /// L'aperçu des désinstalleurs liste les clés sans renvoyer vers une commande Nemo
    /// qui n'existera plus ; l'aperçu d'un utilisateur la donne.
    #[test]
    fn key_preview_names_the_removal_command_only_when_asked() -> anyhow::Result<()> {
        let inventory = nemo_ai::KeyInventory {
            keys: vec![nemo_ai::StoredKey {
                slot: "provider:a".to_owned(),
                origin: nemo_ai::StoredKeyOrigin::InUse,
                used_by: vec!["a".to_owned()],
                state: nemo_ai::StoredKeyState::Present,
            }],
            searched: true,
            search_error: None,
        };
        let with =
            serde_json::to_string(&key_removal_model("preview", &inventory, &[], &[], true))?;
        let without =
            serde_json::to_string(&key_removal_model("preview", &inventory, &[], &[], false))?;
        assert!(with.contains("remove-all-credentials --yes"), "{with}");
        assert!(without.contains("provider:a"), "{without}");
        assert!(!without.contains("remove-all-credentials"), "{without}");
        Ok(())
    }

    /// Sans service de secrets, le retrait réel échoue (les clés d'une session de
    /// bureau y restent peut-être) ; l'aperçu, lui, réussit.
    #[test]
    fn without_a_secret_service_removal_fails_but_preview_succeeds() -> anyhow::Result<()> {
        let directory = tempfile::tempdir()?;
        let store = provider_config_store_in(directory.path());
        let secrets = test_secret_store(directory.path());
        let mut registry = ProviderRegistry::default();
        update_provider_registry(&store, &mut registry, |registry| {
            registry.upsert(cloud_named("a"))?;
            Ok(())
        })?;
        secrets.fail_on("provider:a");
        let scripted = KeyInteraction { json: true, no_interactive: true, yes: false };
        remove_all_provider_credentials(&store, scripted, true, false)?;
        let Err(error) = remove_all_provider_credentials(&store, scripted, false, false) else {
            anyhow::bail!("un retrait sans trousseau doit échouer");
        };
        assert!(error.to_string().contains("--keep-credentials"), "{error}");
        Ok(())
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
