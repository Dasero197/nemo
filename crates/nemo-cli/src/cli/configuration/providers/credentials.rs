//! Identifiants des fournisseurs : enregistrement, diagnostic et suppression dans le trousseau.
use super::*;

use crate::cli::hints;

/// Enregistre l'identifiant d'un profil dans le trousseau, par saisie masquée.
pub(crate) fn set_provider_credential(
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
    prompt_and_store_provider_credential(&id)?;
    emit(
        json,
        &serde_json::json!({"status":"credential_saved", "profile":id, "storage":"system_keyring"}),
    )?;
    Ok(())
}

/// Diagnostique la source effective de l'identifiant d'un profil.
pub(crate) fn show_provider_credential_status(
    registry: &ProviderRegistry,
    json: bool,
    id: String,
) -> Result<()> {
    let profile =
        registry.get(&id).with_context(|| format!("profil fournisseur `{id}` introuvable"))?;
    let inspection = inspect_provider_credential(profile);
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
            crate::nemo_println!("Diagnostic Secret Service : {error}");
        }
        crate::nemo_println!("Valeur du secret : jamais affichée");
    }
    Ok(())
}

/// Retire l'identifiant d'un profil du trousseau.
pub(crate) fn remove_provider_credential(
    registry: &ProviderRegistry,
    json: bool,
    id: String,
) -> Result<()> {
    if let Some(profile) = registry.get(&id) {
        refuse_for_connection_profile(profile, "retire")?;
    }
    let removed = delete_provider_credential(&id)?;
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
    registry: &ProviderRegistry,
    json: bool,
) -> Result<()> {
    let mut removed = 0_usize;
    let mut removed_connections = Vec::new();
    let mut failed = Vec::new();
    for profile in &registry.providers {
        match delete_provider_credential(&profile.id) {
            Ok(true) => removed += 1,
            Ok(false) => {}
            Err(_) => failed.push(profile.id.clone()),
        }
    }
    for connection in &registry.connections {
        match nemo_ai::delete_connection_credential(&connection.id) {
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

/// Un profil rattaché lit la clé de sa connexion : la modifier par le profil
/// laisserait croire qu'elle a changé pour tous les profils de la connexion.
fn refuse_for_connection_profile(profile: &ProviderProfile, action: &str) -> Result<()> {
    if let Some(connection) = profile.connection.as_deref() {
        let command = if action == "retire" {
            hints::connection_remove_credential(connection)
        } else {
            hints::connection_set_credential(connection)
        };
        bail!(
            "le profil `{}` utilise la clé de la connexion `{connection}` : {action}-la avec `{command}`, ou détache le profil avec `{}`",
            profile.id,
            hints::connection_detach(&profile.id)
        );
    }
    Ok(())
}
