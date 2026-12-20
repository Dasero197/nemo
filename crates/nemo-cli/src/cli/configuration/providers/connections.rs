//! Connexions partagées : une adresse et une clé communes à plusieurs profils.
use super::*;

use nemo_ai::{
    CredentialKeyringStatus, CredentialSource, ProviderConnection, ProviderCredentialInspection,
};

use crate::cli::hints;

pub(crate) fn run_provider_connections(
    registry: &mut ProviderRegistry,
    store: &AiConfigStore,
    json: bool,
    no_interactive: bool,
    command: ProviderConnectionCommand,
) -> Result<()> {
    match command {
        ProviderConnectionCommand::List => list_connections(registry, json),
        ProviderConnectionCommand::Add { id, kind, base_url, allow_insecure_http, api_key_env } => {
            let kind = crate::cli::commands::values::parse_provider_kind(&kind)?;
            let mut connection = ProviderConnection::new(id, kind);
            connection.base_url = base_url;
            connection.allow_insecure_http = allow_insecure_http;
            connection.credential_env = api_key_env;
            let saved = save_connection(registry, store, connection.clone())?;
            let retargeted = saved.retargeted;
            let inspection = nemo_ai::inspect_connection_credential(&connection);
            let next_step = (connection.kind.requires_api_credential()
                && !inspection.is_available())
            .then(|| hints::connection_set_credential(&connection.id).to_string());
            if json {
                return emit(
                    true,
                    &serde_json::json!({
                        "status": "connection_saved",
                        "connection": connection,
                        "retargeted_profiles": retargeted,
                        "credential_removed": saved.credential_removed,
                        "keyring_error": saved.keyring_error,
                        "credential": inspection,
                        "next_step": next_step,
                    }),
                );
            }
            let mut model = nemo_core::PresentationModel::with_title(format!(
                "Connexion {} enregistrée",
                connection.id
            ))
            .with_badge(nemo_core::PresentationBadge::success("OK"));
            model.add_key_values(connection_key_values(&connection, &inspection, &retargeted));
            if saved.credential_removed {
                model.add_paragraph(
                    "Le type ou l'adresse a changé : la clé enregistrée a été retirée du trousseau, pour qu'elle ne parte jamais vers une autre cible que la sienne.",
                );
            }
            if let Some(command) = next_step {
                model
                    .add_paragraph(format!("Étape suivante : enregistre sa clé avec `{command}`."));
            }
            emit_presentation(false, &model)
        }
        ProviderConnectionCommand::Remove { id } => {
            registry.remove_connection(&id).map_err(anyhow::Error::from)?;
            save_provider_registry(store, registry)?;
            // La connexion est déjà retirée du registre : un trousseau indisponible
            // ne doit pas faire croire à un échec, seulement être signalé.
            let (credential_removed, keyring_error) =
                match nemo_ai::delete_connection_credential(&id) {
                    Ok(removed) => (removed, None),
                    Err(error) => (false, Some(error.to_string())),
                };
            emit(
                json,
                &serde_json::json!({
                    "status": "connection_removed",
                    "connection": id,
                    "credential_removed": credential_removed,
                    "keyring_error": keyring_error,
                }),
            )
        }
        ProviderConnectionCommand::SetCredential { id, from_profile } => {
            let connection =
                registry.connection(&id).with_context(|| connection_not_found(&id))?.clone();
            let source = match from_profile {
                Some(profile_id) => {
                    let profile = registry.get(&profile_id).with_context(|| {
                        format!("profil fournisseur `{profile_id}` introuvable")
                    })?;
                    if profile.kind != connection.kind {
                        bail!(
                            "le profil `{profile_id}` ({}) ne peut pas fournir la clé d'une connexion {}",
                            profile.kind.as_str(),
                            connection.kind.as_str()
                        );
                    }
                    // Une clé ne sert qu'à l'adresse pour laquelle elle a été saisie.
                    if profile.effective_base_url() != connection.effective_base_url() {
                        bail!(
                            "le profil `{profile_id}` vise {} et la connexion `{id}` vise {} : sa clé ne peut pas servir à une autre adresse",
                            profile.effective_base_url(),
                            connection.effective_base_url()
                        );
                    }
                    if !nemo_ai::copy_provider_credential_to_connection(&profile_id, &id)? {
                        bail!(
                            "le profil `{profile_id}` n'a aucune clé propre dans le trousseau ; saisis la clé avec `{}`",
                            hints::connection_set_credential(&id)
                        );
                    }
                    serde_json::json!({"copied_from_profile": profile_id})
                }
                None => {
                    if no_interactive {
                        bail!(
                            "la saisie masquée de la clé est impossible avec --no-interactive ; utilise --from-profile ou la variable d'environnement de la connexion"
                        );
                    }
                    let credential = prompt_masked_credential(&mut crate::cli::prompter::Terminal)?;
                    nemo_ai::store_connection_credential(&id, &credential)?;
                    serde_json::json!({"entered": true})
                }
            };
            emit(
                json,
                &serde_json::json!({
                    "status": "credential_saved",
                    "connection": id,
                    "storage": "system_keyring",
                    "source": source,
                    "profiles": profile_ids(registry, &id),
                }),
            )
        }
        ProviderConnectionCommand::RemoveCredential { id } => {
            if registry.connection(&id).is_none() {
                bail!(connection_not_found(&id));
            }
            let removed = nemo_ai::delete_connection_credential(&id)?;
            emit(
                json,
                &serde_json::json!({
                    "status": if removed { "credential_removed" } else { "credential_not_found" },
                    "connection": id,
                }),
            )
        }
        ProviderConnectionCommand::Attach { id, profiles } => {
            if registry.connection(&id).is_none() {
                bail!(connection_not_found(&id));
            }
            for profile_id in &profiles {
                registry.attach_connection(profile_id, &id).map_err(anyhow::Error::from)?;
            }
            save_provider_registry(store, registry)?;
            emit(
                json,
                &serde_json::json!({
                    "status": "profiles_attached",
                    "connection": id,
                    "profiles": profiles,
                    "note": "les clés propres de ces profils restent dans le trousseau sans être utilisées ; `nemo config providers remove-credential <profil>` les retire",
                }),
            )
        }
        ProviderConnectionCommand::Detach { profiles } => {
            let mut detached = Vec::with_capacity(profiles.len());
            for profile_id in &profiles {
                let previous =
                    registry.detach_connection(profile_id).map_err(anyhow::Error::from)?;
                detached.push((profile_id.clone(), previous));
            }
            save_provider_registry(store, registry)?;
            // Un profil détaché lit sa propre entrée : il reçoit la clé de sa connexion
            // pour continuer à fonctionner, sauf s'il en possède déjà une, qu'il garde.
            let mut results = Vec::with_capacity(detached.len());
            for (profile_id, previous) in detached {
                let (credential, keyring_error) =
                    match nemo_ai::provider_has_own_credential(&profile_id) {
                        Ok(true) => ("own_kept", None),
                        Ok(false) => match nemo_ai::copy_connection_credential_to_provider(
                            &previous,
                            &profile_id,
                        ) {
                            Ok(true) => ("copied_from_connection", None),
                            Ok(false) => ("none", None),
                            Err(error) => ("none", Some(error.to_string())),
                        },
                        Err(error) => ("unknown", Some(error.to_string())),
                    };
                let note = match credential {
                    "own_kept" => Some(format!(
                        "`{profile_id}` reprend sa propre clé, peut-être différente de celle de `{previous}` ; `{}` la remplace",
                        hints::profile_set_credential(&profile_id)
                    )),
                    "none" => Some(format!(
                        "`{profile_id}` n'a plus de clé ; `{}` l'enregistre",
                        hints::profile_set_credential(&profile_id)
                    )),
                    _ => None,
                };
                results.push(serde_json::json!({
                    "profile": profile_id,
                    "previous_connection": previous,
                    "credential": credential,
                    "keyring_error": keyring_error,
                    "note": note,
                }));
            }
            emit(json, &serde_json::json!({"status": "profiles_detached", "profiles": results}))
        }
    }
}

/// Ce qu'a changé l'enregistrement d'une connexion.
pub(crate) struct SavedConnection {
    /// Profils dont l'adresse a suivi.
    pub(crate) retargeted: Vec<String>,
    /// La clé enregistrée a été retirée : le type ou l'adresse a changé.
    pub(crate) credential_removed: bool,
    /// La cible a changé, mais le trousseau n'a pas pu retirer l'ancienne clé.
    pub(crate) keyring_error: Option<String>,
}

/// Le type ou l'adresse d'une connexion existante change : sa clé enregistrée,
/// saisie pour l'ancienne cible, ne doit plus servir.
pub(crate) fn connection_target_changed(
    registry: &ProviderRegistry,
    connection: &ProviderConnection,
) -> bool {
    registry.connection(&connection.id).is_some_and(|existing| {
        existing.kind != connection.kind
            || existing.effective_base_url() != connection.effective_base_url()
    })
}

/// Ajoute ou met à jour une connexion et enregistre le registre. Quand sa cible
/// change, la clé enregistrée est retirée, comme pour un profil : elle a été
/// saisie pour l'ancienne adresse. Un trousseau indisponible est signalé, sans
/// bloquer une machine qui n'en a pas.
pub(crate) fn save_connection(
    registry: &mut ProviderRegistry,
    store: &AiConfigStore,
    connection: ProviderConnection,
) -> Result<SavedConnection> {
    let target_changed = connection_target_changed(registry, &connection);
    let id = connection.id.clone();
    let retargeted = registry.upsert_connection(connection).map_err(anyhow::Error::from)?;
    save_provider_registry(store, registry)?;
    let (credential_removed, keyring_error) = if target_changed {
        match nemo_ai::delete_connection_credential(&id) {
            Ok(removed) => (removed, None),
            Err(error) => (false, Some(error.to_string())),
        }
    } else {
        (false, None)
    };
    if let Some(error) = &keyring_error {
        crate::nemo_eprintln!(
            "Avertissement : la cible de la connexion `{id}` a changé, mais son ancienne clé n'a pas pu être retirée du trousseau ({error}) ; retire-la avec `{}`.",
            hints::connection_remove_credential(&id)
        );
    }
    Ok(SavedConnection { retargeted, credential_removed, keyring_error })
}

fn list_connections(registry: &ProviderRegistry, json: bool) -> Result<()> {
    if json {
        let connections = registry
            .connections
            .iter()
            .map(|connection| {
                serde_json::json!({
                    "connection": connection,
                    "credential": nemo_ai::inspect_connection_credential(connection),
                    "profiles": profile_ids(registry, &connection.id),
                })
            })
            .collect::<Vec<_>>();
        return emit(true, &serde_json::json!({"connections": connections}));
    }
    let mut model = nemo_core::PresentationModel::with_title("Connexions fournisseurs");
    match connections_table(registry) {
        Some(table) => {
            model.add_table(table);
        }
        None => {
            model.add_paragraph(
                "Aucune connexion. Une connexion partage une adresse et une clé entre plusieurs profils : `nemo config providers connections add <id> --kind <type>`.",
            );
        }
    }
    emit_presentation(false, &model)
}

/// Tableau des connexions, ou `None` quand le registre n'en a aucune.
pub(crate) fn connections_table(
    registry: &ProviderRegistry,
) -> Option<nemo_core::PresentationTable> {
    if registry.connections.is_empty() {
        return None;
    }
    let mut table =
        nemo_core::PresentationTable::new(["Connexion", "Type", "Adresse", "Clé", "Profils"])
            .with_status_columns([3]);
    for connection in &registry.connections {
        let inspection = nemo_ai::inspect_connection_credential(connection);
        let profiles = profile_ids(registry, &connection.id);
        table.add_row([
            connection.id.clone(),
            connection.kind.as_str().to_owned(),
            connection.effective_base_url().to_owned(),
            credential_label(connection.kind, &inspection),
            if profiles.is_empty() { "—".to_owned() } else { profiles.join(", ") },
        ]);
    }
    Some(table)
}

/// Libellé court de la source de clé, sans jamais afficher la valeur.
pub(crate) fn credential_label(
    kind: ProviderKind,
    inspection: &ProviderCredentialInspection,
) -> String {
    match (inspection.source, inspection.keyring) {
        (CredentialSource::SystemKeyring, _) => "OK trousseau".to_owned(),
        (CredentialSource::Environment, _) => format!(
            "OK {}",
            inspection.environment_variable.as_deref().unwrap_or("variable d'environnement")
        ),
        (CredentialSource::None, _) if !kind.requires_api_credential() => {
            "aucune (non requise)".to_owned()
        }
        (CredentialSource::None, CredentialKeyringStatus::Unavailable) => {
            "ERREUR trousseau indisponible".to_owned()
        }
        (CredentialSource::None, _) => "MANQUANTE".to_owned(),
    }
}

fn connection_key_values(
    connection: &ProviderConnection,
    inspection: &ProviderCredentialInspection,
    retargeted: &[String],
) -> nemo_core::KeyValueGroup {
    let mut group = nemo_core::KeyValueGroup::new();
    group.add("Type", connection.kind.as_str());
    group.add("Adresse", connection.effective_base_url());
    group.add("Clé", credential_label(connection.kind, inspection));
    if !retargeted.is_empty() {
        group.add("Profils mis à jour", retargeted.join(", "));
    }
    group
}

fn profile_ids(registry: &ProviderRegistry, connection_id: &str) -> Vec<String> {
    registry.profiles_using(connection_id).iter().map(|profile| profile.id.clone()).collect()
}

pub(crate) fn connection_not_found(id: &str) -> String {
    format!("connexion `{id}` introuvable ; crée-la avec `nemo config providers connections add`")
}
