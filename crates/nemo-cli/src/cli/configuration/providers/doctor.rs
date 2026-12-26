//! Contrôles `doctor` des fournisseurs IA : lecture seule, sans appel réseau ni quota.
use super::*;

use nemo_ai::{
    CredentialKeyringStatus, CredentialSource, DiscoverySupport, ProviderCredentialInspection,
};
use nemo_app::{CheckStatus, DoctorCheck};

use crate::cli::hints::{self, ModelLimit, Quota};

/// Ordre de la taxonomie des capacités, pour un rapport stable.
const CAPABILITIES: [AiCapability; 4] = [
    AiCapability::TextGeneration,
    AiCapability::Decision,
    AiCapability::Transcription,
    AiCapability::Embeddings,
];

/// Contrôles des fournisseurs IA déclarés. Rien n'est envoyé : un modèle se vérifie
/// avec `nemo config providers test`, qui annonce son coût avant tout envoi.
pub(crate) fn provider_doctor_checks() -> Vec<DoctorCheck> {
    let loaded =
        provider_config_store().and_then(|store| Ok((load_provider_registry(&store)?, store)));
    match loaded {
        Ok((registry, store)) => {
            let resolver = store.credential_resolver();
            let mut checks = diagnose_providers(
                &registry,
                |profile| resolver.inspect_profile(profile),
                |connection| resolver.inspect_connection(connection),
            );
            match store.ledger_report() {
                Ok(report) => {
                    let keyring_unavailable = pending_keys_unreachable(&store, &report);
                    checks.extend(ledger_check(&report, &registry, keyring_unavailable));
                }
                Err(error) => checks.push(check(
                    "ai_credential_bindings",
                    CheckStatus::Warning,
                    format!("registre des liaisons de clés illisible : {error}"),
                )),
            }
            checks
        }
        Err(error) => vec![check(
            "ai_providers",
            CheckStatus::Warning,
            format!(
                "configuration des fournisseurs IA illisible : {} ; les commandes IA échoueront tant qu'elle ne sera pas corrigée",
                crate::cli::support::error_text(&error)
            ),
        )],
    }
}

/// Diagnostique un registre ; les inspections de clés sont injectées pour les tests.
pub(super) fn diagnose_providers(
    registry: &ProviderRegistry,
    profile_credential: impl Fn(&ProviderProfile) -> ProviderCredentialInspection,
    connection_credential: impl Fn(&ProviderConnection) -> ProviderCredentialInspection,
) -> Vec<DoctorCheck> {
    if registry.providers.is_empty() {
        return vec![check(
            "ai_providers",
            CheckStatus::NotConfigured,
            "aucun fournisseur IA : le digest, les notions et les questions IA en demandent un ; `nemo setup --section ai` en configure un pas à pas".to_owned(),
        )];
    }
    let mut checks = vec![defaults_check(registry)];
    for connection in &registry.connections {
        let users: Vec<&str> = registry
            .profiles_using(&connection.id)
            .iter()
            .map(|profile| profile.id.as_str())
            .collect();
        if !users.is_empty() {
            checks.push(connection_check(connection, &users, &connection_credential(connection)));
        }
    }
    for profile in &registry.providers {
        // La clé d'un profil rattaché est celle de sa connexion, diagnostiquée plus haut.
        let credential = profile.connection.is_none().then(|| profile_credential(profile));
        checks.push(profile_check(registry, profile, credential.as_ref()));
    }
    checks
}

/// Aucun service de secrets ne répond pour les retraits en attente : `remove-credential` et
/// `rebind-credential` échoueraient de la même façon, les proposer n'aiderait pas. Le trousseau
/// n'est interrogé que s'il y a un retrait en attente ; une réponse illisible compte comme
/// « il répond » pour ne rien cacher.
fn pending_keys_unreachable(store: &AiConfigStore, report: &nemo_ai::LedgerReport) -> bool {
    if report.pending.is_empty() {
        return false;
    }
    let Ok(inventory) = store.key_inventory() else { return false };
    report.pending.iter().all(|pending| {
        inventory.keys.iter().any(|key| {
            key.slot == pending.slot
                && matches!(
                    key.state,
                    nemo_ai::StoredKeyState::Unreadable {
                        failure: nemo_ai::SecretStoreFailure::Unavailable,
                        ..
                    }
                )
        })
    })
}

/// Clés que le registre des liaisons garde sans propriétaire, ou qui attendent
/// d'être retirées : lu sans interroger le trousseau. Quand `keyring_unavailable`, aucun
/// service de secrets ne répond : les retraits en attente ne demandent rien à l'utilisateur
/// (ils se lèvent à la prochaine modification faite depuis une session où le trousseau
/// répond), et ne sont donc pas un avertissement.
fn ledger_check(
    report: &nemo_ai::LedgerReport,
    registry: &ProviderRegistry,
    keyring_unavailable: bool,
) -> Option<DoctorCheck> {
    if report.orphans.is_empty() && report.pending.is_empty() {
        return None;
    }
    let mut details = Vec::new();
    if !report.orphans.is_empty() {
        let keys = report
            .orphans
            .iter()
            .map(|key| format!("`{}` (`{}`)", key.slot, remove_command(&key.slot)))
            .collect::<Vec<_>>();
        details.push(format!(
            "clés peut-être restées dans le trousseau sans profil ni connexion : {} ; chacune se retire avec la commande indiquée",
            keys.join(", ")
        ));
    }
    if !report.pending.is_empty() && keyring_unavailable {
        let slots = report
            .pending
            .iter()
            .map(|key| format!("`{}` (saisie pour {})", key.slot, key.base_url))
            .collect::<Vec<_>>();
        details.push(format!(
            "clés liées à une ancienne adresse, sans service de secrets joignable ici : {} ; Nemo ne les envoie plus, et la liaison se lèvera d'elle-même à la prochaine modification des profils faite depuis une session où le trousseau répond",
            slots.join(", ")
        ));
    } else if !report.pending.is_empty() {
        let keys = report
            .pending
            .iter()
            .map(|key| {
                let owner_exists = match nemo_ai::KeySlotOwner::of_slot(&key.slot) {
                    Some(nemo_ai::KeySlotOwner::Profile(id)) => registry.get(&id).is_some(),
                    Some(nemo_ai::KeySlotOwner::Connection(id)) => {
                        registry.connection(&id).is_some()
                    }
                    None => false,
                };
                if owner_exists {
                    format!(
                        "`{}` (saisie pour {}) : retire-la avec `{}`, ou garde-la pour l'adresse actuelle avec `{}`",
                        key.slot,
                        key.base_url,
                        remove_command(&key.slot),
                        rebind_command(&key.slot)
                    )
                } else {
                    format!(
                        "`{}` (saisie pour {}) : son propriétaire n'existe plus, retire-la avec `{}`",
                        key.slot,
                        key.base_url,
                        remove_command(&key.slot)
                    )
                }
            })
            .collect::<Vec<_>>();
        details.push(format!(
            "clés liées à une ancienne adresse, que le trousseau n'a pas encore laissé retirer ; Nemo ne les envoie plus : {}",
            keys.join(", ")
        ));
    }
    let status = if report.orphans.is_empty() && keyring_unavailable {
        CheckStatus::Ok
    } else {
        CheckStatus::Warning
    };
    Some(check("ai_credential_bindings", status, details.join(" ; ")))
}

/// Commande qui retire la clé de `slot`, profil ou connexion.
pub(crate) fn remove_command(slot: &str) -> hints::NemoCommand {
    match nemo_ai::KeySlotOwner::of_slot(slot) {
        Some(nemo_ai::KeySlotOwner::Connection(id)) => hints::connection_remove_credential(&id),
        Some(nemo_ai::KeySlotOwner::Profile(id)) => hints::profile_remove_credential(&id),
        None => hints::profile_remove_credential(slot),
    }
}

/// Commande qui garde la clé de `slot` pour l'adresse actuelle de son propriétaire.
fn rebind_command(slot: &str) -> hints::NemoCommand {
    match nemo_ai::KeySlotOwner::of_slot(slot) {
        Some(nemo_ai::KeySlotOwner::Connection(id)) => hints::connection_rebind_credential(&id),
        Some(nemo_ai::KeySlotOwner::Profile(id)) => hints::profile_rebind_credential(&id),
        None => hints::profile_rebind_credential(slot),
    }
}

/// Profil retenu pour chaque capacité déclarée, tel que les commandes IA le choisiront.
fn defaults_check(registry: &ProviderRegistry) -> DoctorCheck {
    let mut routes = Vec::new();
    let mut problems = Vec::new();
    for capability in CAPABILITIES {
        if !registry.providers.iter().any(|profile| profile.supports(capability)) {
            if capability == AiCapability::TextGeneration {
                problems.push(
                    "aucun profil ne génère de texte : digest, notions et questions IA sont indisponibles ; `nemo config providers set-capabilities <id> --capability text_generation` l'ajoute à un profil (la liste est remplacée : répète chaque `--capability` qu'il déclare déjà)".to_owned(),
                );
            }
            continue;
        }
        match registry.resolve_for(capability, None) {
            Ok(resolved) => routes.push(format!("{capability} → {}", resolved.profile.id)),
            Err(error) => problems.push(error.to_string()),
        }
    }
    let routes = if routes.is_empty() {
        String::new()
    } else {
        format!("profils utilisés : {}", routes.join(", "))
    };
    if problems.is_empty() {
        return check(
            "ai_defaults",
            CheckStatus::Ok,
            format!(
                "{routes} ; doctor n'envoie rien : `nemo config providers test <id>` vérifie un modèle, coût annoncé avant l'envoi"
            ),
        );
    }
    let mut detail = problems.join(" ; ");
    if !routes.is_empty() {
        detail = format!("{detail} ; {routes}");
    }
    check("ai_defaults", CheckStatus::Warning, detail)
}

/// Clé d'une connexion utilisée par au moins un profil.
fn connection_check(
    connection: &ProviderConnection,
    users: &[&str],
    inspection: &ProviderCredentialInspection,
) -> DoctorCheck {
    let name = format!("ai_connection_{}", connection.id);
    let summary = format!("{} ; profils : {}", connection.kind.as_str(), users.join(", "));
    if (expects_credential(connection.kind, inspection) || is_bound_elsewhere(inspection))
        && !inspection.is_available()
    {
        let remedy = if inspection.keyring == CredentialKeyringStatus::BoundElsewhere {
            super::credentials::bound_elsewhere_advice(super::credentials::connection_key_commands(
                &connection.id,
            ))
        } else if keyring_unreachable(inspection) {
            super::credentials::connection_environment_key_advice(connection)
        } else {
            format!(
                "`{}` l'enregistre dans le trousseau",
                hints::connection_set_credential(&connection.id)
            )
        };
        return check(
            &name,
            CheckStatus::Warning,
            format!("{summary} ; {} ; {remedy}", missing_credential(inspection)),
        );
    }
    if inspection.keyring == CredentialKeyringStatus::BoundElsewhere && inspection.is_available() {
        // La variable sert, mais la clé du trousseau attend une décision.
        return check(
            &name,
            CheckStatus::Warning,
            format!(
                "{summary} ; {} ; {}",
                missing_credential(inspection),
                super::credentials::bound_elsewhere_advice(
                    super::credentials::connection_key_commands(&connection.id)
                )
            ),
        );
    }
    check(
        &name,
        CheckStatus::Ok,
        format!("{summary} ; clé : {}", credential_source(connection.kind, inspection)),
    )
}

/// Ce qu'il manque à un profil pour servir, puis ce qui l'aiderait à bien servir.
fn profile_check(
    registry: &ProviderRegistry,
    profile: &ProviderProfile,
    credential: Option<&ProviderCredentialInspection>,
) -> DoctorCheck {
    let id = &profile.id;
    let mut problems = Vec::new();
    if let Some(inspection) = credential
        && (expects_credential(profile.kind, inspection) || is_bound_elsewhere(inspection))
        && !inspection.is_available()
    {
        let remedy = if inspection.keyring == CredentialKeyringStatus::BoundElsewhere {
            super::credentials::bound_elsewhere_advice(super::credentials::profile_key_commands(
                profile,
            ))
        } else if keyring_unreachable(inspection) {
            super::credentials::environment_key_advice(registry, profile)
        } else {
            format!("`{}` l'enregistre dans le trousseau", hints::profile_set_credential(id))
        };
        problems.push(format!("{} ; {remedy}", missing_credential(inspection)));
    }
    if let Some(inspection) = credential
        && inspection.keyring == CredentialKeyringStatus::BoundElsewhere
        && inspection.is_available()
    {
        // La variable sert, mais la clé du trousseau attend une décision.
        problems.push(format!(
            "{} ; {}",
            missing_credential(inspection),
            super::credentials::bound_elsewhere_advice(super::credentials::profile_key_commands(
                profile
            ))
        ));
    }
    if profile.capabilities.iter().any(|capability| capability.uses_generation_budgets()) {
        let missing: Vec<&str> = [
            (profile.max_context_tokens.is_none(), "fenêtre de contexte"),
            (profile.max_supported_output_tokens.is_none(), "sortie maximale"),
        ]
        .into_iter()
        .filter_map(|(missing, label)| missing.then_some(label))
        .collect();
        if !missing.is_empty() {
            problems.push(format!(
                "{} {} : le moteur IA refuse ce profil ; {}",
                missing.join(" et "),
                if missing.len() > 1 { "inconnues" } else { "inconnue" },
                limits_hint(profile.kind, id)
            ));
        } else if let Err(error) = profile.token_budgets() {
            problems.push(error.to_string());
        }
    }
    // Ollama réserve la mémoire de toute la fenêtre demandée (`num_ctx`).
    let window = profile.max_context_tokens.filter(|_| profile.kind == ProviderKind::Ollama);
    if let Some(window) = window
        && super::limits::needs_window_confirmation(profile.kind, window)
        && !profile.large_context_is_confirmed()
    {
        problems.push(format!(
            "Ollama réservera la mémoire de {} jetons au chargement : si le modèle ne se charge plus ou ralentit, réduis la fenêtre avec `{}` ; pour la garder, confirme-la avec `{}`",
            format_provider_tokens(Some(u64::from(window)), "?"),
            hints::provider_set_context_limit(id, super::limits::largest_ollama_preset(), false),
            hints::provider_set_context_limit(id, window, true)
        ));
    }

    let mut summary = format!("{} / {}", profile.kind.as_str(), profile.model);
    if let Some(connection) = &profile.connection {
        summary.push_str(&format!(" via la connexion {connection}"));
    }
    let name = format!("ai_profile_{id}");
    if !problems.is_empty() {
        return check(&name, CheckStatus::Warning, format!("{summary} ; {}", problems.join(" ; ")));
    }

    let mut parts = vec![summary];
    if let Some(window) = window {
        parts.push(format!(
            "num_ctx envoyé : {} (fenêtre du profil{})",
            format_provider_tokens(Some(u64::from(window)), "?"),
            if profile.large_context_is_confirmed() { ", confirmée" } else { "" }
        ));
    }
    if let Some(inspection) = credential {
        parts.push(format!("clé : {}", credential_source(profile.kind, inspection)));
    }
    let defaults = registry.default_capabilities_of(id);
    if !defaults.is_empty() {
        let defaults: Vec<&str> = defaults.iter().map(|capability| capability.as_str()).collect();
        parts.push(format!("défaut pour {}", defaults.join(", ")));
    }
    // Les quotas du compte ne sont jamais devinés : sans eux, Nemo ne peut pas
    // espacer ses requêtes et le fournisseur refuse les rafales.
    let runtime = &profile.runtime;
    let quotas_missing = runtime.max_requests_per_minute.is_none()
        && runtime.max_tokens_per_minute.is_none()
        && runtime.max_requests_per_day.is_none();
    if quotas_missing && let Some(page) = DiscoverySupport::for_kind(profile.kind).rate_limits_page
    {
        parts.push(format!(
            "quotas non renseignés : lis-les sur {page}, puis `{}`",
            hints::provider_set_runtime(id, &Quota::ALL.map(|quota| (quota, None)))
        ));
        return check(&name, CheckStatus::NotConfigured, parts.join(" ; "));
    }
    check(&name, CheckStatus::Ok, parts.join(" ; "))
}

/// Comment compléter la fenêtre et la sortie maximale d'un profil, selon ce que
/// son fournisseur publie.
fn limits_hint(kind: ProviderKind, id: &str) -> String {
    let by_hand = format!(
        "`{}`",
        hints::provider_set_model_limits(id, &ModelLimit::ALL.map(|limit| (limit, None)))
    );
    let refresh = hints::provider_refresh(id);
    match kind {
        // La liste d'Ollama donne la fenêtre d'entraînement, un maximum : la fenêtre
        // utilisée se choisit selon la mémoire de la machine.
        ProviderKind::Ollama => format!(
            "{by_hand} avec la même valeur N pour les deux (un serveur local génère jusqu'à remplir sa fenêtre) ; Ollama réserve la mémoire de toute la fenêtre : {}, `{}` montre le maximum du modèle",
            super::limits::ollama_presets_sentence(),
            hints::provider_models(hints::ProviderTarget::Profile(id), None)
        ),
        ProviderKind::LlamaCpp => format!(
            "`{refresh}` lit la fenêtre servie par llama-server (option -c) ; sinon {by_hand} avec la valeur de -c pour les deux"
        ),
        ProviderKind::OpenAi => format!(
            "OpenAI ne publie pas ces limites : lis-les sur la fiche du modèle, puis {by_hand}"
        ),
        ProviderKind::Gemini | ProviderKind::Anthropic | ProviderKind::OpenAiCompatible => {
            format!("`{refresh}` complète ce que le fournisseur publie, sinon {by_hand}")
        }
    }
}

/// Une clé est attendue quand le type de fournisseur l'exige, ou quand le profil
/// déclare une variable d'environnement pour un service où elle est facultative.
fn expects_credential(kind: ProviderKind, inspection: &ProviderCredentialInspection) -> bool {
    kind.requires_api_credential() || inspection.environment_variable.is_some()
}

/// Une clé a été saisie pour une autre adresse : elle n'est pas lue, même si le
/// type de fournisseur n'en exige pas, et les requêtes partent alors sans
/// autorisation.
fn is_bound_elsewhere(inspection: &ProviderCredentialInspection) -> bool {
    inspection.keyring == CredentialKeyringStatus::BoundElsewhere
}

/// Le trousseau ne sert pas du tout : y enregistrer la clé échouerait aussi.
fn keyring_unreachable(inspection: &ProviderCredentialInspection) -> bool {
    inspection.keyring_failure.is_some_and(nemo_ai::SecretStoreFailure::is_unreachable)
}

/// Pourquoi aucune clé n'est lisible, sans jamais lire ni afficher sa valeur.
fn missing_credential(inspection: &ProviderCredentialInspection) -> String {
    let keyring = match (inspection.keyring, inspection.keyring_error.as_deref()) {
        (CredentialKeyringStatus::Unavailable, Some(error)) => error.to_owned(),
        (CredentialKeyringStatus::Unavailable, None) => "trousseau système indisponible".to_owned(),
        (CredentialKeyringStatus::BoundElsewhere, _) => {
            bound_elsewhere_keyring(inspection.bound_url.as_deref())
        }
        _ => "aucune clé dans le trousseau".to_owned(),
    };
    match inspection.environment_variable.as_deref() {
        Some(_) if inspection.is_available() => keyring,
        Some(variable) => format!("{keyring}, et la variable {variable} est absente ou vide"),
        None => keyring,
    }
}

/// Une clé du trousseau saisie pour une autre adresse ; l'adresse n'est
/// nommée que quand elle est connue.
fn bound_elsewhere_keyring(bound_url: Option<&str>) -> String {
    match bound_url {
        Some(url) => format!(
            "la clé du trousseau a été saisie pour {url}, une autre adresse : Nemo ne l'envoie pas"
        ),
        None => "la clé du trousseau a été saisie pour une autre adresse : Nemo ne l'envoie pas"
            .to_owned(),
    }
}

fn credential_source(kind: ProviderKind, inspection: &ProviderCredentialInspection) -> String {
    match inspection.source {
        CredentialSource::SystemKeyring => "trousseau système".to_owned(),
        CredentialSource::Environment => format!(
            "variable {}",
            inspection.environment_variable.as_deref().unwrap_or("d'environnement")
        ),
        CredentialSource::None if kind.requires_api_credential() => "aucune".to_owned(),
        CredentialSource::None => "non requise".to_owned(),
    }
}

fn check(name: &str, status: CheckStatus, detail: String) -> DoctorCheck {
    DoctorCheck { name: name.to_owned(), status, detail }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pending_removal_without_a_reachable_keyring_is_not_a_warning_and_names_no_keyring_command()
    -> TestResult {
        let report = nemo_ai::LedgerReport {
            orphans: Vec::new(),
            pending: vec![nemo_ai::RemovedKey {
                slot: "provider:p9".to_owned(),
                base_url: "http://a.example".to_owned(),
            }],
        };
        let mut registry = ProviderRegistry::default();
        registry.upsert(ready("p9", ProviderKind::OpenAiCompatible))?;
        let check = ledger_check(&report, &registry, true).ok_or("contrôle attendu")?;
        assert_eq!(check.status, CheckStatus::Ok);
        assert!(!check.detail.contains("remove-credential"), "{}", check.detail);
        assert!(!check.detail.contains("rebind-credential"), "{}", check.detail);
        assert!(check.detail.contains("session où le trousseau répond"), "{}", check.detail);
        Ok(())
    }

    #[test]
    fn the_ledger_names_leftover_keys_and_pending_removals_with_their_command() -> TestResult {
        assert!(
            ledger_check(&nemo_ai::LedgerReport::default(), &ProviderRegistry::default(), false)
                .is_none()
        );
        let report = nemo_ai::LedgerReport {
            orphans: vec![nemo_ai::LeftKey {
                slot: "connection:old".to_owned(),
                base_url: Some("https://a.example".to_owned()),
            }],
            pending: vec![
                nemo_ai::RemovedKey {
                    slot: "provider:cloud".to_owned(),
                    base_url: "https://b.example".to_owned(),
                },
                nemo_ai::RemovedKey {
                    slot: "provider:gone".to_owned(),
                    base_url: "https://c.example".to_owned(),
                },
            ],
        };
        let mut registry = ProviderRegistry::default();
        registry.upsert(ready("cloud", ProviderKind::OpenAiCompatible))?;
        let check = ledger_check(&report, &registry, false).ok_or("contrôle attendu")?;
        assert_eq!(check.status, CheckStatus::Warning);
        assert!(
            check.detail.contains(
                "`connection:old` (`nemo config providers connections remove-credential old`)"
            ),
            "{}",
            check.detail
        );
        assert!(
            check.detail.contains(
                "`provider:cloud` (saisie pour https://b.example) : retire-la avec `nemo config providers remove-credential cloud`, ou garde-la pour l'adresse actuelle avec `nemo config providers rebind-credential cloud`"
            ),
            "{}",
            check.detail
        );
        assert!(
            check.detail.contains(
                "`provider:gone` (saisie pour https://c.example) : son propriétaire n'existe plus, retire-la avec `nemo config providers remove-credential gone`"
            ),
            "{}",
            check.detail
        );
        assert!(!check.detail.contains("rebind-credential gone"), "{}", check.detail);
        Ok(())
    }

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn inspection(source: CredentialSource) -> ProviderCredentialInspection {
        ProviderCredentialInspection {
            connection: None,
            source,
            keyring: if source == CredentialSource::SystemKeyring {
                CredentialKeyringStatus::Present
            } else {
                CredentialKeyringStatus::Missing
            },
            environment_variable: None,
            keyring_error: None,
            keyring_failure: None,
            bound_url: None,
        }
    }

    fn ready(id: &str, kind: ProviderKind) -> ProviderProfile {
        let mut profile = ProviderProfile::new(id.to_owned(), kind, "model".to_owned());
        profile.max_context_tokens = Some(32_768);
        profile.max_supported_output_tokens = Some(8_192);
        profile
    }

    fn find<'a>(checks: &'a [DoctorCheck], name: &str) -> Result<&'a DoctorCheck, String> {
        checks.iter().find(|check| check.name == name).ok_or_else(|| format!("{name} absent"))
    }

    #[test]
    fn a_key_bound_elsewhere_names_the_address_only_once() {
        assert_eq!(
            bound_elsewhere_keyring(Some("https://a.example/v1")),
            "la clé du trousseau a été saisie pour https://a.example/v1, une autre adresse : Nemo ne l'envoie pas"
        );
        let unknown = bound_elsewhere_keyring(None);
        assert_eq!(
            unknown,
            "la clé du trousseau a été saisie pour une autre adresse : Nemo ne l'envoie pas"
        );
        assert_eq!(unknown.matches("une autre adresse").count(), 1);
    }

    #[test]
    fn the_ollama_window_is_shown_and_a_large_one_waits_for_confirmation() -> TestResult {
        let diagnose = |window: u32,
                        confirmed: Option<u32>|
         -> Result<DoctorCheck, Box<dyn std::error::Error>> {
            let mut registry = ProviderRegistry::default();
            let mut local = ready("local", ProviderKind::Ollama);
            local.max_context_tokens = Some(window);
            local.large_context_confirmed = confirmed;
            registry.upsert(local)?;
            let checks = diagnose_providers(
                &registry,
                |_| inspection(CredentialSource::None),
                |_| inspection(CredentialSource::None),
            );
            Ok(find(&checks, "ai_profile_local")?.clone())
        };

        let usual = diagnose(8_192, None)?;
        assert_eq!(usual.status, CheckStatus::Ok, "{}", usual.detail);
        assert!(
            usual.detail.contains("num_ctx envoyé : 8 192 (fenêtre du profil)"),
            "{}",
            usual.detail
        );

        let large = diagnose(131_072, None)?;
        assert_eq!(large.status, CheckStatus::Warning);
        assert!(
            large.detail.contains("réservera la mémoire de 131 072 jetons"),
            "{}",
            large.detail
        );
        assert!(
            large.detail.contains("`nemo config providers set-context-limit local --tokens 32768`"),
            "{}",
            large.detail
        );
        assert!(
            large
                .detail
                .contains("`nemo config providers set-context-limit local --tokens 131072 --yes`"),
            "{}",
            large.detail
        );

        let confirmed = diagnose(131_072, Some(131_072))?;
        assert_eq!(confirmed.status, CheckStatus::Ok, "{}", confirmed.detail);
        assert!(confirmed.detail.contains("131 072 (fenêtre du profil, confirmée)"));

        // Une confirmation donnée pour une autre fenêtre ne vaut pas.
        assert_eq!(diagnose(65_536, Some(131_072))?.status, CheckStatus::Warning);
        Ok(())
    }

    #[test]
    fn an_empty_registry_points_to_the_guided_setup() {
        let checks = diagnose_providers(
            &ProviderRegistry::default(),
            |_| inspection(CredentialSource::None),
            |_| inspection(CredentialSource::None),
        );
        assert_eq!(checks.len(), 1);
        assert_eq!(checks[0].status, CheckStatus::NotConfigured);
        assert!(checks[0].detail.contains("nemo setup --section ai"));
    }

    #[test]
    fn a_ready_local_profile_is_ok_and_names_its_defaults() -> TestResult {
        let mut registry = ProviderRegistry::default();
        registry.upsert(ready("local", ProviderKind::Ollama))?;
        registry.set_default_for(AiCapability::TextGeneration, "local")?;
        let checks = diagnose_providers(
            &registry,
            |_| inspection(CredentialSource::None),
            |_| inspection(CredentialSource::None),
        );
        let profile = find(&checks, "ai_profile_local")?;
        assert_eq!(profile.status, CheckStatus::Ok, "{}", profile.detail);
        assert!(profile.detail.contains("clé : non requise"));
        assert!(profile.detail.contains("défaut pour text_generation"));
        let defaults = find(&checks, "ai_defaults")?;
        assert_eq!(defaults.status, CheckStatus::Ok);
        assert!(defaults.detail.contains("text_generation → local"));
        assert!(defaults.detail.contains("nemo config providers test"));
        Ok(())
    }

    #[test]
    fn a_missing_key_and_unknown_limits_are_warnings_with_their_command() -> TestResult {
        let mut registry = ProviderRegistry::default();
        let mut profile = ProviderProfile::new(
            "gemini-main".to_owned(),
            ProviderKind::Gemini,
            "gemini-model".to_owned(),
        );
        profile.credential_env = Some("GEMINI_API_KEY".to_owned());
        registry.upsert(profile)?;
        let checks = diagnose_providers(
            &registry,
            |profile| ProviderCredentialInspection {
                environment_variable: profile.credential_env.clone(),
                ..inspection(CredentialSource::None)
            },
            |_| inspection(CredentialSource::None),
        );
        let profile = find(&checks, "ai_profile_gemini-main")?;
        assert_eq!(profile.status, CheckStatus::Warning);
        assert!(profile.detail.contains("GEMINI_API_KEY est absente ou vide"));
        assert!(profile.detail.contains("set-credential gemini-main"));
        assert!(profile.detail.contains("fenêtre de contexte et sortie maximale inconnues"));
        assert!(profile.detail.contains("refresh --profile gemini-main --no-probe"));
        Ok(())
    }

    #[test]
    fn a_connection_key_is_checked_once_for_all_its_profiles() -> TestResult {
        let mut registry = ProviderRegistry::default();
        registry.upsert_connection(ProviderConnection {
            id: "google".to_owned(),
            kind: ProviderKind::Gemini,
            base_url: None,
            allow_insecure_http: false,
            credential_env: None,
        })?;
        for id in ["flash", "pro"] {
            registry.upsert(ready(id, ProviderKind::Gemini))?;
            registry.attach_connection(id, "google")?;
        }
        let checks = diagnose_providers(
            &registry,
            |_| inspection(CredentialSource::None),
            |_| inspection(CredentialSource::None),
        );
        let connection = find(&checks, "ai_connection_google")?;
        assert_eq!(connection.status, CheckStatus::Warning);
        assert!(connection.detail.contains("connections set-credential google"));
        assert!(connection.detail.contains("flash, pro"));
        let flash = find(&checks, "ai_profile_flash")?;
        assert!(!flash.detail.contains("set-credential"), "la clé est celle de la connexion");
        // Deux profils de texte sans défaut : les commandes IA demanderont lequel utiliser.
        let defaults = find(&checks, "ai_defaults")?;
        assert_eq!(defaults.status, CheckStatus::Warning);
        assert!(defaults.detail.contains("defaults set text_generation"));
        Ok(())
    }

    #[test]
    fn a_key_bound_elsewhere_is_reported_even_where_no_key_is_required() -> TestResult {
        let mut registry = ProviderRegistry::default();
        registry.upsert(ready("local", ProviderKind::OpenAiCompatible))?;
        let bound = |_: &ProviderProfile| ProviderCredentialInspection {
            keyring: CredentialKeyringStatus::BoundElsewhere,
            bound_url: Some("http://127.0.0.1:9101/v1".to_owned()),
            ..inspection(CredentialSource::None)
        };
        let checks = diagnose_providers(&registry, bound, |_| inspection(CredentialSource::None));
        let profile = find(&checks, "ai_profile_local")?;
        assert_eq!(profile.status, CheckStatus::Warning);
        assert!(profile.detail.contains("rebind-credential local"), "{}", profile.detail);
        Ok(())
    }

    #[test]
    fn a_connection_variable_hides_no_key_bound_to_another_address() -> TestResult {
        let mut registry = ProviderRegistry::default();
        registry.upsert_connection(ProviderConnection {
            id: "google".to_owned(),
            kind: ProviderKind::Gemini,
            base_url: None,
            allow_insecure_http: false,
            credential_env: Some("GEMINI_API_KEY".to_owned()),
        })?;
        registry.upsert(ready("flash", ProviderKind::Gemini))?;
        registry.attach_connection("flash", "google")?;
        let checks = diagnose_providers(
            &registry,
            |_| inspection(CredentialSource::None),
            |connection| ProviderCredentialInspection {
                source: CredentialSource::Environment,
                keyring: CredentialKeyringStatus::BoundElsewhere,
                environment_variable: connection.credential_env.clone(),
                ..inspection(CredentialSource::None)
            },
        );
        let connection = find(&checks, "ai_connection_google")?;
        assert_eq!(connection.status, CheckStatus::Warning, "{}", connection.detail);
        assert!(
            connection.detail.contains("connections rebind-credential google"),
            "{}",
            connection.detail
        );
        Ok(())
    }

    #[test]
    fn a_declared_variable_left_empty_is_reported_even_when_the_key_is_optional() -> TestResult {
        let mut registry = ProviderRegistry::default();
        let mut profile = ready("service", ProviderKind::OpenAiCompatible);
        profile.base_url = Some("https://llm.example.test/v1".to_owned());
        profile.credential_env = Some("SERVICE_API_KEY".to_owned());
        registry.upsert(profile)?;
        let mut local = ready("local", ProviderKind::OpenAiCompatible);
        local.base_url = Some("http://127.0.0.1:8080/v1".to_owned());
        registry.upsert(local)?;
        let checks = diagnose_providers(
            &registry,
            |profile| ProviderCredentialInspection {
                environment_variable: profile.credential_env.clone(),
                ..inspection(CredentialSource::None)
            },
            |_| inspection(CredentialSource::None),
        );
        let service = find(&checks, "ai_profile_service")?;
        assert_eq!(service.status, CheckStatus::Warning, "{}", service.detail);
        assert!(service.detail.contains("SERVICE_API_KEY est absente ou vide"));
        let local = find(&checks, "ai_profile_local")?;
        assert!(local.detail.contains("clé : non requise"), "{}", local.detail);
        Ok(())
    }

    #[test]
    fn missing_limits_point_to_what_each_provider_publishes() -> TestResult {
        let mut registry = ProviderRegistry::default();
        for (id, kind) in [
            ("ollama", ProviderKind::Ollama),
            ("openai", ProviderKind::OpenAi),
            ("gemini", ProviderKind::Gemini),
        ] {
            registry.upsert(ProviderProfile::new(id.to_owned(), kind, "model".to_owned()))?;
        }
        let checks = diagnose_providers(
            &registry,
            |_| inspection(CredentialSource::SystemKeyring),
            |_| inspection(CredentialSource::None),
        );
        let ollama = find(&checks, "ai_profile_ollama")?;
        assert!(!ollama.detail.contains("refresh"), "{}", ollama.detail);
        assert!(ollama.detail.contains("même valeur N"));
        let openai = find(&checks, "ai_profile_openai")?;
        assert!(!openai.detail.contains("refresh"), "{}", openai.detail);
        assert!(openai.detail.contains("set-model-limits openai"));
        let gemini = find(&checks, "ai_profile_gemini")?;
        assert!(gemini.detail.contains("refresh --profile gemini --no-probe"));
        Ok(())
    }

    #[test]
    fn quotas_left_empty_are_reported_with_the_provider_page() -> TestResult {
        let mut registry = ProviderRegistry::default();
        registry.upsert(ready("claude", ProviderKind::Anthropic))?;
        let checks = diagnose_providers(
            &registry,
            |_| inspection(CredentialSource::SystemKeyring),
            |_| inspection(CredentialSource::None),
        );
        let profile = find(&checks, "ai_profile_claude")?;
        let page = DiscoverySupport::for_kind(ProviderKind::Anthropic).rate_limits_page;
        match page {
            Some(page) => {
                assert_eq!(profile.status, CheckStatus::NotConfigured, "{}", profile.detail);
                assert!(profile.detail.contains(&page));
                assert!(profile.detail.contains("set-runtime claude --rpm N"));
            }
            None => assert_eq!(profile.status, CheckStatus::Ok),
        }
        assert!(profile.detail.contains("clé : trousseau système"));
        Ok(())
    }
}
