//! Connexions partagées : une adresse et une clé communes à plusieurs profils.
use super::*;

use nemo_ai::{
    CredentialKeyringStatus, CredentialSource, ProviderConnection, ProviderCredentialInspection,
};

use crate::cli::hints;

/// Ce qu'il reste à faire pour qu'une connexion enregistrée ait sa clé.
enum ConnectionNextStep {
    /// Saisir la clé dans le trousseau : la commande qui la demande.
    SetCredential(String),
    /// Le trousseau ne peut pas la recevoir, ou la connexion nomme déjà sa variable.
    Environment(String),
}

impl ConnectionNextStep {
    fn sentence(&self) -> String {
        match self {
            Self::SetCredential(command) => format!("enregistre sa clé avec `{command}`"),
            Self::Environment(advice) => advice.clone(),
        }
    }
}

fn connection_next_step(
    connection: &ProviderConnection,
    inspection: &nemo_ai::ProviderCredentialInspection,
) -> Option<ConnectionNextStep> {
    if !connection.kind.requires_api_credential() || inspection.is_available() {
        return None;
    }
    let unreachable =
        inspection.keyring_failure.is_some_and(nemo_ai::SecretStoreFailure::is_unreachable);
    Some(if unreachable || connection.credential_env.is_some() {
        ConnectionNextStep::Environment(connection_environment_key_advice(connection))
    } else {
        ConnectionNextStep::SetCredential(
            hints::connection_set_credential(&connection.id).to_string(),
        )
    })
}

pub(crate) fn run_provider_connections(
    registry: &mut ProviderRegistry,
    store: &AiConfigStore,
    interaction: KeyInteraction,
    command: ProviderConnectionCommand,
) -> Result<()> {
    let KeyInteraction { json, no_interactive, .. } = interaction;
    let resolver = store.credential_resolver();
    match command {
        ProviderConnectionCommand::List => list_connections(registry, &resolver, json),
        ProviderConnectionCommand::Add {
            id,
            kind,
            base_url,
            allow_insecure_http,
            https_only,
            api_key_env,
            no_api_key_env,
        } => {
            let request = ConnectionRequest {
                id,
                kind: crate::cli::commands::values::parse_provider_kind(&kind)?,
                base_url,
                transport: TransportOptions {
                    api_key_env,
                    no_api_key_env,
                    allow_insecure_http,
                    https_only,
                },
            };
            if registry
                .connection(&request.id)
                .is_some_and(|existing| existing.kind != request.kind)
            {
                refuse_connection_in_use(registry, &request.id, "son type ne peut pas changer")?;
            }
            let plan = plan_connection(registry, &request);
            confirm_connection_retarget(registry, &resolver, interaction, &plan)?;
            let saved = save_connection_plan(registry, store, &request, &plan)?;
            let connection = plan.connection;
            let retargeted = saved.retargeted;
            let inspection = resolver.inspect_connection(&connection);
            let next_step = connection_next_step(&connection, &inspection);
            let next_command = match &next_step {
                Some(ConnectionNextStep::SetCredential(command)) => Some(command.clone()),
                _ => None,
            };
            if json {
                return emit(
                    true,
                    &serde_json::json!({
                        "status": "connection_saved",
                        "connection": connection,
                        "retargeted_profiles": retargeted,
                        "target_changes": saved.target_changes,
                        "dropped_target_settings": (!plan.dropped.is_empty()).then_some(&plan.dropped),
                        "credential_removed": !saved.cleanup.removed.is_empty(),
                        "keyring_error": saved.cleanup.kept.first().map(|kept| &kept.reason),
                        "credential_cleanup": saved.cleanup,
                        "credential": inspection,
                        "next_step": next_command,
                        "next_step_advice": next_step.as_ref().map(ConnectionNextStep::sentence),
                    }),
                );
            }
            let mut model = nemo_core::PresentationModel::with_title(format!(
                "Connexion {} enregistrée",
                connection.id
            ))
            .with_badge(nemo_core::PresentationBadge::success("OK"));
            model.add_key_values(connection_key_values(&connection, &inspection, &retargeted));
            if let Some(step) = next_step {
                model.add_paragraph(format!("Étape suivante : {}.", step.sentence()));
            }
            emit_presentation(false, &model)
        }
        ProviderConnectionCommand::Remove { id } => {
            let ((), mut cleanup) =
                update_provider_registry_reporting(store, registry, |registry| {
                    refuse_connection_in_use(registry, &id, "elle ne peut pas être retirée")?;
                    registry.remove_connection(&id).map_err(anyhow::Error::from)
                })?;
            // Sa clé est retirée juste après : elle n'est pas « restée ».
            let slot = format!("connection:{id}");
            cleanup.left.retain(|key| key.slot != slot);
            report_credential_cleanup(&cleanup);
            // La connexion est déjà retirée du registre : un trousseau indisponible
            // ne doit pas faire croire à un échec, seulement être signalé.
            let (credential_removed, keyring_error) = match store.delete_connection_credential(&id)
            {
                Ok(removed) => (removed, None),
                Err(error) => (false, Some(error.to_string())),
            };
            let next_step = keyring_error
                .as_ref()
                .map(|_| crate::cli::hints::connection_remove_credential(&id).to_string());
            if let (Some(error), Some(command)) = (keyring_error.as_deref(), next_step.as_deref()) {
                crate::nemo_eprintln!(
                    "Avertissement : la clé de la connexion `{id}` n'a pas été retirée du trousseau ({error}) ; `{command}` la retire."
                );
            }
            emit(
                json,
                &serde_json::json!({
                    "status": "connection_removed",
                    "connection": id,
                    "credential_removed": credential_removed,
                    "keyring_error": keyring_error,
                    "next_step": next_step,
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
                    if !store
                        .copy_profile_credential_to_connection(&profile_id, &id)
                        .map_err(|error| connection_store_failure(&error, &connection))?
                    {
                        bail!(
                            "aucune clé du profil `{profile_id}` dans le trousseau ; saisis la clé avec `{}`",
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
                    // Un trousseau hors d'atteinte est signalé avant la saisie, qui serait perdue.
                    let inspection = resolver.inspect_connection(&connection);
                    if let (Some(failure), Some(error)) =
                        (inspection.keyring_failure, inspection.keyring_error.as_deref())
                        && failure.is_unreachable()
                    {
                        bail!(
                            "le trousseau ne peut pas recevoir la clé de la connexion `{id}` : {error} ; {}",
                            connection_environment_key_advice(&connection)
                        );
                    }
                    let Some(credential) =
                        prompt_masked_credential(&mut crate::cli::prompter::Terminal, || {
                            connection_environment_key_advice(&connection)
                        })?
                    else {
                        return Ok(());
                    };
                    store
                        .store_connection_credential(&id, &credential)
                        .map_err(|error| connection_store_failure(&error, &connection))?;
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
            // Une connexion retirée peut avoir laissé sa clé : elle se retire aussi.
            let removed = store.delete_connection_credential(&id)?;
            emit(
                json,
                &serde_json::json!({
                    "status": if removed { "credential_removed" } else { "credential_not_found" },
                    "connection": id,
                }),
            )
        }
        ProviderConnectionCommand::RebindCredential { id } => {
            let connection = registry.connection(&id).with_context(|| connection_not_found(&id))?;
            let rebinding = store.connection_rebinding(&id)?;
            let inspection = resolver.inspect_connection(connection);
            rebind_credential(
                store,
                interaction,
                &rebinding,
                &inspection,
                hints::connection_set_credential(&id),
            )
        }
        ProviderConnectionCommand::Attach { id, profiles } => {
            let (target_changes, dropped) = update_provider_registry(
                store,
                registry,
                |registry| {
                    if registry.connection(&id).is_none() {
                        bail!(connection_not_found(&id));
                    }
                    let mut changes = Vec::new();
                    let mut dropped = Vec::new();
                    for profile_id in &profiles {
                        if registry.get(profile_id).is_none() {
                            bail!(
                                "profil fournisseur `{profile_id}` introuvable ; liste les profils avec `nemo config providers list`"
                            );
                        }
                        let before = registry.get(profile_id).map(Transport::of_profile);
                        changes.extend(
                            registry
                                .attach_connection(profile_id, &id)
                                .map_err(anyhow::Error::from)?,
                        );
                        if let (Some(before), Some(profile)) = (before, registry.get(profile_id)) {
                            dropped.extend(attach_dropped_lines(
                                profile_id,
                                &id,
                                &before,
                                &Transport::of_profile(profile),
                            ));
                        }
                    }
                    Ok((changes, dropped))
                },
            )?;
            report_target_changes(&target_changes);
            for line in &dropped {
                crate::nemo_eprintln!("{line}");
            }
            emit(
                json,
                &serde_json::json!({
                    "status": "profiles_attached",
                    "connection": id,
                    "profiles": profiles,
                    "target_changes": target_changes,
                    "dropped_transport": dropped,
                    "note": "les clés propres de ces profils restent dans le trousseau sans être utilisées ; `nemo config providers remove-credential <profil>` les retire, même quand le profil est rattaché",
                }),
            )
        }
        ProviderConnectionCommand::Detach { profiles, key } => {
            detach_profiles(registry, store, interaction, &profiles, key)
        }
    }
}

/// Détache des profils. La clé que chacun lira ensuite est choisie, puis
/// préparée, avant l'écriture du registre : encore rattaché, un profil ne lit
/// pas son entrée propre, et une interruption ne change rien à ce qu'il envoie.
fn detach_profiles(
    registry: &mut ProviderRegistry,
    store: &AiConfigStore,
    interaction: KeyInteraction,
    profiles: &[String],
    key: Option<crate::cli::commands::configuration::DetachKeyChoice>,
) -> Result<()> {
    let choice = key.map(|key| match key {
        crate::cli::commands::configuration::DetachKeyChoice::Own => nemo_ai::DetachKey::Own,
        crate::cli::commands::configuration::DetachKeyChoice::Connection => {
            nemo_ai::DetachKey::Connection
        }
    });
    // Un profil nommé deux fois ne se détache qu'une fois : le second passage
    // échouerait après avoir déjà écrit dans le trousseau.
    let mut seen = std::collections::HashSet::new();
    let profiles: Vec<String> =
        profiles.iter().filter(|profile| seen.insert(profile.as_str())).cloned().collect();
    let profiles = profiles.as_slice();
    // 1. Un choix par profil, avant toute écriture.
    let mut plans = Vec::with_capacity(profiles.len());
    for profile_id in profiles {
        let connection = registry
            .get(profile_id)
            .with_context(|| format!("profil fournisseur `{profile_id}` introuvable"))?
            .connection
            .clone()
            .with_context(|| {
                format!("le profil `{profile_id}` n'est rattaché à aucune connexion")
            })?;
        let preview = store
            .detached_credential_preview(profile_id, choice)
            .map_err(|error| detach_key_failure(profile_id, &error))?;
        let choice = match preview {
            nemo_ai::DetachedCredential::Ambiguous => {
                Some(ask_detach_key(profile_id, &connection, interaction)?)
            }
            _ => choice,
        };
        plans.push((profile_id.clone(), connection, choice));
    }
    // 2. Les clés, profils encore rattachés.
    let mut outcomes = Vec::with_capacity(plans.len());
    for (profile_id, connection, choice) in plans {
        let outcome = store
            .prepare_detached_credential(&profile_id, choice)
            .map_err(|error| detach_key_failure(&profile_id, &error))?;
        outcomes.push((profile_id, connection, outcome));
    }
    // 3. Le registre, en une transaction.
    update_provider_registry(store, registry, |registry| {
        for (profile_id, _, _) in &outcomes {
            registry.detach_connection(profile_id).map_err(anyhow::Error::from)?;
        }
        Ok(())
    })?;
    let results = outcomes
        .iter()
        .map(|(profile_id, connection, outcome)| {
            let mut entry = serde_json::to_value(outcome)?;
            if let Some(fields) = entry.as_object_mut() {
                fields.insert("profile".to_owned(), profile_id.clone().into());
                fields.insert("previous_connection".to_owned(), connection.clone().into());
                fields.insert(
                    "note".to_owned(),
                    detached_note(profile_id, connection, outcome).into(),
                );
            }
            Ok(entry)
        })
        .collect::<Result<Vec<_>>>()?;
    emit(interaction.json, &serde_json::json!({"status": "profiles_detached", "profiles": results}))
}

fn detach_key_failure(profile_id: &str, error: &nemo_ai::ProviderConfigError) -> anyhow::Error {
    anyhow::anyhow!(
        "la clé de `{profile_id}` n'a pas pu être préparée : {error} ; aucun profil n'a été détaché"
    )
}

/// Deux clés valent pour l'adresse du profil et diffèrent : l'utilisateur
/// choisit, ou nomme la sienne avec `--key`.
fn ask_detach_key(
    profile_id: &str,
    connection: &str,
    interaction: KeyInteraction,
) -> Result<nemo_ai::DetachKey> {
    if !crate::cli::interactions::can_ask(interaction.json, interaction.no_interactive) {
        bail!(
            "deux clés possibles pour `{profile_id}` : la sienne et celle de la connexion `{connection}`, différentes ; précise --key own ou --key connection"
        );
    }
    let labels = ["Sa clé propre".to_owned(), format!("La clé de la connexion `{connection}`")];
    let question = format!(
        "`{profile_id}` a sa propre clé, différente de celle de la connexion `{connection}`. Laquelle garder ?"
    );
    Ok(match crate::cli::interactions::prompt_function_key_choice(&question, &labels)? {
        0 => nemo_ai::DetachKey::Own,
        _ => nemo_ai::DetachKey::Connection,
    })
}

fn detached_note(
    profile_id: &str,
    connection: &str,
    outcome: &nemo_ai::DetachedCredential,
) -> Option<String> {
    let former = |key: &nemo_ai::FormerOwnKey| match key {
        nemo_ai::FormerOwnKey::BoundTo(url) => format!("saisie pour {url}"),
        nemo_ai::FormerOwnKey::UnknownAddress => "d'adresse inconnue".to_owned(),
    };
    let set = hints::profile_set_credential(profile_id);
    match outcome {
        nemo_ai::DetachedCredential::OwnKept
        | nemo_ai::DetachedCredential::Ambiguous
        | nemo_ai::DetachedCredential::CopiedFromConnection { replaced: None } => None,
        nemo_ai::DetachedCredential::CopiedFromConnection { replaced: Some(key) } => Some(format!(
            "`{profile_id}` reçoit la clé de `{connection}` ; son ancienne clé propre, {}, est remplacée",
            former(key)
        )),
        nemo_ai::DetachedCredential::None { removed: Some(key) } => Some(format!(
            "`{profile_id}` n'a plus de clé : `{connection}` n'en a pas, et son ancienne clé propre, {}, est retirée ; `{set}` l'enregistre",
            former(key)
        )),
        nemo_ai::DetachedCredential::None { removed: None } => {
            Some(format!("`{profile_id}` n'a plus de clé ; `{set}` l'enregistre"))
        }
        nemo_ai::DetachedCredential::KeyringUnavailable => Some(format!(
            "trousseau système indisponible : aucune clé recopiée pour `{profile_id}` ; `{set}` l'enregistrera quand il répondra"
        )),
    }
}

/// Ce qu'a changé l'enregistrement d'une connexion.
pub(crate) struct SavedConnection {
    /// Profils rattachés, qui ont repris la cible de la connexion.
    pub(crate) retargeted: Vec<String>,
    /// Profils dont l'adresse a changé, avec les valeurs remises à zéro.
    pub(crate) target_changes: Vec<nemo_ai::TargetChangeReport>,
    /// Clés retirées, ou gardées par un trousseau qui refuse : saisies pour
    /// l'ancienne cible, elles ne servent plus.
    pub(crate) cleanup: nemo_ai::CredentialCleanup,
}

fn saved_connection(
    change: nemo_ai::ConnectionChange,
    cleanup: nemo_ai::CredentialCleanup,
) -> SavedConnection {
    report_credential_cleanup(&cleanup);
    report_target_changes(&change.retargeted);
    SavedConnection { retargeted: change.attached, target_changes: change.retargeted, cleanup }
}

/// Ce que demande `connections add` : les options omises gardent les valeurs de
/// la connexion existante.
#[derive(Debug, Clone)]
pub(crate) struct ConnectionRequest {
    pub(crate) id: String,
    pub(crate) kind: ProviderKind,
    pub(crate) base_url: Option<String>,
    pub(crate) transport: TransportOptions,
}

/// Connexion que `connections add` écrira sur un registre donné.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ConnectionPlan {
    pub(crate) connection: ProviderConnection,
    /// Adresse actuelle de la connexion, quand la commande la change.
    pub(crate) previous: Option<nemo_ai::KeyTarget>,
    /// Profils rattachés qui suivront la nouvelle adresse.
    pub(crate) followers: Vec<String>,
    /// Variable de clé et autorisation HTTP de l'ancienne adresse, non reprises.
    pub(crate) dropped: Transport,
}

/// Part de la connexion existante de même type ; une option omise garde sa
/// valeur, sauf la variable de clé et l'autorisation HTTP, qui ne suivent
/// jamais vers une autre adresse.
pub(crate) fn plan_connection(
    registry: &ProviderRegistry,
    request: &ConnectionRequest,
) -> ConnectionPlan {
    let current = registry.connection(&request.id);
    let same_kind = current.filter(|current| current.kind == request.kind);
    let mut connection = same_kind
        .cloned()
        .unwrap_or_else(|| ProviderConnection::new(request.id.clone(), request.kind));
    if let Some(base_url) = &request.base_url {
        connection.base_url = Some(base_url.clone());
    }
    let target = nemo_ai::KeyTarget::of_connection(&connection);
    let before = current.map(|current| {
        (
            nemo_ai::KeyTarget::of_connection(current),
            Transport {
                credential_env: current.credential_env.clone(),
                allow_insecure_http: current.allow_insecure_http,
            },
        )
    });
    let (resolved, dropped) =
        request.transport.resolve(before.as_ref().map(|(target, kept)| (target, kept)), &target);
    connection.credential_env = resolved.credential_env;
    connection.allow_insecure_http = resolved.allow_insecure_http;
    let previous = before.map(|(previous, _)| previous).filter(|previous| *previous != target);
    // Un changement de type est refusé par le registre tant qu'un profil utilise
    // la connexion : seuls les profils d'une connexion de même type la suivent.
    let followers = if previous.is_some() && same_kind.is_some() {
        profile_ids(registry, &request.id)
    } else {
        Vec::new()
    };
    ConnectionPlan { connection, previous, followers, dropped }
}

/// Une connexion qui change d'adresse emmène ses profils : ils perdent les
/// valeurs de l'ancienne cible et la clé saisie pour elle. Cela ne se fait
/// qu'avec l'accord de l'utilisateur, ou `--yes` hors session interactive.
fn confirm_connection_retarget(
    registry: &ProviderRegistry,
    resolver: &nemo_ai::StoredCredentialResolver,
    interaction: KeyInteraction,
    plan: &ConnectionPlan,
) -> Result<()> {
    let Some(question) = connection_retarget_question(registry, resolver, plan) else {
        return Ok(());
    };
    if interaction.yes {
        return Ok(());
    }
    if !crate::cli::interactions::can_ask(interaction.json, interaction.no_interactive) {
        let (id, target) = (&plan.connection.id, plan.connection.effective_base_url());
        let previous = plan.previous.as_ref().map_or("", |previous| previous.base_url.as_str());
        bail!(
            "confirmation requise : la connexion `{id}` passe de {previous} à {target} et {} ; relance avec --yes pour confirmer",
            follower_label(&plan.followers)
        );
    }
    if !crate::cli::interactions::prompt_yes_no(&question)? {
        bail!("connexion `{}` inchangée", plan.connection.id);
    }
    Ok(())
}

/// Question à poser avant qu'une connexion change d'adresse en emmenant ses
/// profils ; `None` quand aucun profil ne suit.
pub(crate) fn connection_retarget_question(
    registry: &ProviderRegistry,
    resolver: &nemo_ai::StoredCredentialResolver,
    plan: &ConnectionPlan,
) -> Option<String> {
    let previous = plan.previous.as_ref().filter(|_| !plan.followers.is_empty())?;
    let id = &plan.connection.id;
    let key = registry.connection(id).is_some_and(|current| {
        resolver.inspect_connection(current).keyring == CredentialKeyringStatus::Present
    });
    Some(retarget_question(
        id,
        &previous.base_url,
        plan.connection.effective_base_url(),
        &follower_label(&plan.followers),
        key,
    ))
}

fn follower_label(followers: &[String]) -> String {
    let names = followers.iter().map(|id| format!("`{id}`")).collect::<Vec<_>>().join(", ");
    match followers {
        [_] => format!("le profil {names} la suit"),
        _ => format!("les profils {names} la suivent"),
    }
}

fn retarget_question(id: &str, previous: &str, target: &str, followers: &str, key: bool) -> String {
    let key = if key {
        format!(" ; sa clé, saisie pour {previous}, sera retirée du trousseau")
    } else {
        String::new()
    };
    format!(
        "La connexion `{id}` passe de {previous} à {target} et {followers} : limites et capacités de l'ancienne cible seront à revérifier{key}. Continuer ?"
    )
}

/// Enregistre `plan` si le registre relu sous verrou donne encore le même : une
/// autre commande ne peut pas changer ce que l'utilisateur a confirmé.
fn save_connection_plan(
    registry: &mut ProviderRegistry,
    store: &AiConfigStore,
    request: &ConnectionRequest,
    plan: &ConnectionPlan,
) -> Result<SavedConnection> {
    let (change, cleanup) = update_provider_registry_reporting(store, registry, |registry| {
        if plan_connection(registry, request) != *plan {
            bail!(
                "la connexion `{}` a changé pendant la commande ; relance-la pour voir ce qu'elle modifierait",
                request.id
            );
        }
        registry.upsert_connection(plan.connection.clone()).map_err(anyhow::Error::from)
    })
    .map_err(|error| {
        crate::cli::explain_insecure_http(error, crate::cli::insecure_http_flag_fix)
    })?;
    report_dropped_transport(
        &format!("La connexion `{}`", plan.connection.id),
        plan.connection.effective_base_url(),
        &plan.dropped,
    );
    Ok(saved_connection(change, cleanup))
}

fn list_connections(
    registry: &ProviderRegistry,
    resolver: &nemo_ai::StoredCredentialResolver,
    json: bool,
) -> Result<()> {
    if json {
        let connections = registry
            .connections
            .iter()
            .map(|connection| {
                serde_json::json!({
                    "connection": connection,
                    "credential": resolver.inspect_connection(connection),
                    "profiles": profile_ids(registry, &connection.id),
                })
            })
            .collect::<Vec<_>>();
        return emit(true, &serde_json::json!({"connections": connections}));
    }
    let mut model = nemo_core::PresentationModel::with_title("Connexions fournisseurs");
    match connections_table(registry, resolver) {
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
    resolver: &nemo_ai::StoredCredentialResolver,
) -> Option<nemo_core::PresentationTable> {
    if registry.connections.is_empty() {
        return None;
    }
    let mut table =
        nemo_core::PresentationTable::new(["Connexion", "Type", "Adresse", "Clé", "Profils"])
            .with_status_columns([3]);
    for connection in &registry.connections {
        let inspection = resolver.inspect_connection(connection);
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
        (CredentialSource::None, CredentialKeyringStatus::BoundElsewhere) => {
            "ERREUR clé saisie pour une autre adresse".to_owned()
        }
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

/// Refuse l'opération sur une connexion encore utilisée et nomme la commande
/// qui détache ses profils.
fn refuse_connection_in_use(
    registry: &ProviderRegistry,
    id: &str,
    consequence: &str,
) -> Result<()> {
    let users = profile_ids(registry, id);
    if users.is_empty() {
        return Ok(());
    }
    bail!(
        "la connexion `{id}` est utilisée par {} : {consequence} ; détache d'abord ces profils avec `{}`",
        users.join(", "),
        hints::connection_detach_all(&users)
    );
}

fn profile_ids(registry: &ProviderRegistry, connection_id: &str) -> Vec<String> {
    registry.profiles_using(connection_id).iter().map(|profile| profile.id.clone()).collect()
}

pub(crate) fn connection_not_found(id: &str) -> String {
    format!("connexion `{id}` introuvable ; crée-la avec `nemo config providers connections add`")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inspection(
        failure: Option<nemo_ai::SecretStoreFailure>,
    ) -> nemo_ai::ProviderCredentialInspection {
        nemo_ai::ProviderCredentialInspection {
            connection: None,
            source: nemo_ai::CredentialSource::None,
            keyring: nemo_ai::CredentialKeyringStatus::Missing,
            environment_variable: None,
            keyring_error: failure.map(|_| "trousseau indisponible".to_owned()),
            keyring_failure: failure,
            bound_url: None,
        }
    }

    #[test]
    fn the_next_step_is_the_declared_variable_when_the_keyring_cannot_hold_the_key() {
        let mut connection = ProviderConnection::new("c1".to_owned(), ProviderKind::OpenAi);
        connection.credential_env = Some("CKEY".to_owned());
        let bare = ProviderConnection::new("c2".to_owned(), ProviderKind::OpenAi);
        let reachable = connection_next_step(&bare, &inspection(None));
        assert!(reachable.is_some_and(|step| step.sentence().contains("set-credential c2")));
        let unreachable = connection_next_step(
            &connection,
            &inspection(Some(nemo_ai::SecretStoreFailure::Unavailable)),
        );
        let unreachable = unreachable.map(|step| step.sentence()).unwrap_or_default();
        assert!(unreachable.contains("CKEY"), "{unreachable}");
        assert!(!unreachable.contains("set-credential"), "{unreachable}");
    }

    #[test]
    fn a_key_bound_elsewhere_is_an_error_even_on_a_keyless_kind() {
        let mut bound = inspection(None);
        bound.keyring = nemo_ai::CredentialKeyringStatus::BoundElsewhere;
        let label = credential_label(ProviderKind::OpenAiCompatible, &bound);
        assert_eq!(label, "ERREUR clé saisie pour une autre adresse");
        let none = credential_label(ProviderKind::OpenAiCompatible, &inspection(None));
        assert_eq!(none, "aucune (non requise)");
    }

    fn request(base_url: Option<&str>) -> ConnectionRequest {
        ConnectionRequest {
            id: "relay".to_owned(),
            kind: ProviderKind::OpenAiCompatible,
            base_url: base_url.map(str::to_owned),
            transport: TransportOptions::default(),
        }
    }

    fn registry_with_followers() -> Result<ProviderRegistry> {
        let mut registry = ProviderRegistry::default();
        let mut connection =
            ProviderConnection::new("relay".to_owned(), ProviderKind::OpenAiCompatible);
        connection.base_url = Some("https://a.example/v1".to_owned());
        connection.credential_env = Some("RELAY_KEY".to_owned());
        registry.upsert_connection(connection)?;
        for id in ["p1", "p2"] {
            registry.upsert(ProviderProfile::new(
                id.to_owned(),
                ProviderKind::OpenAiCompatible,
                "m".to_owned(),
            ))?;
            registry.attach_connection(id, "relay")?;
        }
        Ok(registry)
    }

    #[test]
    fn an_unchanged_address_keeps_every_omitted_field_and_moves_nobody() -> Result<()> {
        let registry = registry_with_followers()?;
        let plan = plan_connection(&registry, &request(None));
        assert_eq!(plan.connection.base_url.as_deref(), Some("https://a.example/v1"));
        assert_eq!(plan.connection.credential_env.as_deref(), Some("RELAY_KEY"));
        assert_eq!(plan.previous, None);
        assert!(plan.followers.is_empty());
        assert!(plan.dropped.is_empty());
        Ok(())
    }

    #[test]
    fn a_new_address_names_the_profiles_that_follow_and_what_stays_behind() -> Result<()> {
        let registry = registry_with_followers()?;
        let plan = plan_connection(&registry, &request(Some("https://b.example/v1")));
        assert_eq!(
            plan.previous.as_ref().map(|previous| previous.base_url.as_str()),
            Some("https://a.example/v1")
        );
        assert_eq!(plan.followers, ["p1", "p2"]);
        assert_eq!(plan.connection.credential_env, None);
        assert_eq!(plan.dropped.credential_env.as_deref(), Some("RELAY_KEY"));
        Ok(())
    }

    #[test]
    fn a_new_kind_starts_from_scratch_and_leaves_the_refusal_to_the_registry() -> Result<()> {
        let registry = registry_with_followers()?;
        let plan = plan_connection(
            &registry,
            &ConnectionRequest { kind: ProviderKind::Ollama, ..request(None) },
        );
        assert_eq!(plan.connection.base_url, None);
        assert!(plan.followers.is_empty());
        assert!(plan.previous.is_some());
        Ok(())
    }

    #[test]
    fn the_retarget_question_names_followers_and_the_key_only_when_there_is_one() {
        assert_eq!(follower_label(&["p1".to_owned()]), "le profil `p1` la suit");
        let followers = follower_label(&["p1".to_owned(), "p2".to_owned()]);
        assert_eq!(followers, "les profils `p1`, `p2` la suivent");
        assert_eq!(
            retarget_question(
                "relay",
                "https://a.example/v1",
                "https://b.example/v1",
                &followers,
                true
            ),
            "La connexion `relay` passe de https://a.example/v1 à https://b.example/v1 et les profils `p1`, `p2` la suivent : limites et capacités de l'ancienne cible seront à revérifier ; sa clé, saisie pour https://a.example/v1, sera retirée du trousseau. Continuer ?"
        );
        assert!(
            !retarget_question("relay", "a", "b", &followers, false).contains("trousseau"),
            "sans clé, rien à annoncer"
        );
    }

    /// Deux clés valables et différentes : hors terminal, rien n'est détaché
    /// sans `--key` ; avec lui, le profil garde la clé nommée.
    #[test]
    fn detaching_with_two_valid_keys_needs_an_explicit_choice() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let store = provider_config_store_in(directory.path());
        let mut registry = ProviderRegistry::default();
        update_provider_registry(&store, &mut registry, |registry| {
            registry.upsert_connection(ProviderConnection::new(
                "google".to_owned(),
                ProviderKind::Gemini,
            ))?;
            registry.upsert(ProviderProfile::new(
                "flash".to_owned(),
                ProviderKind::Gemini,
                "m".to_owned(),
            ))?;
            Ok(())
        })?;
        store.store_profile_credential("flash", "own-key")?;
        update_provider_registry(&store, &mut registry, |registry| {
            registry.attach_connection("flash", "google")?;
            Ok(())
        })?;
        store.store_connection_credential("google", "shared-key")?;
        let scripted = KeyInteraction { json: true, no_interactive: true, yes: false };
        let profiles = ["flash".to_owned()];

        let error = detach_profiles(&mut registry, &store, scripted, &profiles, None)
            .err()
            .context("deux clés : --key aurait dû être exigé")?;
        assert!(error.to_string().contains("précise --key own ou --key connection"), "{error}");
        let attached = load_provider_registry(&store)?;
        assert_eq!(attached.get("flash").and_then(|p| p.connection.as_deref()), Some("google"));

        detach_profiles(
            &mut registry,
            &store,
            scripted,
            &profiles,
            Some(crate::cli::commands::configuration::DetachKeyChoice::Own),
        )?;
        let detached = load_provider_registry(&store)?;
        let profile = detached.get("flash").context("profil gardé")?;
        assert_eq!(profile.connection, None);
        assert_eq!(
            nemo_ai::CredentialResolver::resolve(&store.credential_resolver(), profile)?.as_deref(),
            Some("own-key")
        );
        Ok(())
    }

    #[test]
    fn a_plan_confirmed_on_a_stale_registry_is_not_applied() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let store = provider_config_store_in(directory.path());
        let mut registry = registry_with_followers()?;
        update_provider_registry(&store, &mut registry, |fresh| {
            *fresh = registry_with_followers()?;
            Ok(())
        })?;
        let request = request(Some("https://b.example/v1"));
        let plan = plan_connection(&registry, &request);
        // Un autre profil se rattache entre l'aperçu et l'écriture.
        let mut snapshot = registry.clone();
        update_provider_registry(&store, &mut snapshot, |fresh| {
            fresh.upsert(ProviderProfile::new(
                "p3".to_owned(),
                ProviderKind::OpenAiCompatible,
                "m".to_owned(),
            ))?;
            fresh.attach_connection("p3", "relay")?;
            Ok(())
        })?;
        let error = save_connection_plan(&mut registry, &store, &request, &plan)
            .err()
            .context("le plan périmé aurait dû être refusé")?;
        assert!(error.to_string().contains("a changé pendant la commande"), "{error}");
        Ok(())
    }
}
