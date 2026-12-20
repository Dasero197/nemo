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
    let loaded = provider_config_store()
        .and_then(|store| Ok((load_provider_registry(&store)?, store.credential_resolver())));
    match loaded {
        Ok((registry, resolver)) => diagnose_providers(
            &registry,
            |profile| resolver.inspect_profile(profile),
            |connection| resolver.inspect_connection(connection),
        ),
        Err(error) => vec![check(
            "ai_providers",
            CheckStatus::Warning,
            format!(
                "configuration des fournisseurs IA illisible : {error:#} ; les commandes IA échoueront tant qu'elle ne sera pas corrigée"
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
    if expects_credential(connection.kind, inspection) && !inspection.is_available() {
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
        && expects_credential(profile.kind, inspection)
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

    let mut summary = format!("{} / {}", profile.kind.as_str(), profile.model);
    if let Some(connection) = &profile.connection {
        summary.push_str(&format!(" via la connexion {connection}"));
    }
    let name = format!("ai_profile_{id}");
    if !problems.is_empty() {
        return check(&name, CheckStatus::Warning, format!("{summary} ; {}", problems.join(" ; ")));
    }

    let mut parts = vec![summary];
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
            "{by_hand} avec la même valeur N pour les deux (un serveur local génère jusqu'à remplir sa fenêtre) ; Ollama réserve la mémoire de toute la fenêtre : 8192 ou 32768 conviennent à la plupart des machines, `{}` montre le maximum du modèle",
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

/// Le trousseau ne sert pas du tout : y enregistrer la clé échouerait aussi.
fn keyring_unreachable(inspection: &ProviderCredentialInspection) -> bool {
    inspection.keyring_failure.is_some_and(nemo_ai::SecretStoreFailure::is_unreachable)
}

/// Pourquoi aucune clé n'est lisible, sans jamais lire ni afficher sa valeur.
fn missing_credential(inspection: &ProviderCredentialInspection) -> String {
    let keyring = match (inspection.keyring, inspection.keyring_error.as_deref()) {
        (CredentialKeyringStatus::Unavailable, Some(error)) => error.to_owned(),
        (CredentialKeyringStatus::Unavailable, None) => "trousseau système indisponible".to_owned(),
        (CredentialKeyringStatus::BoundElsewhere, _) => format!(
            "la clé du trousseau a été saisie pour {}, une autre adresse : Nemo ne l'envoie pas",
            inspection.bound_url.as_deref().unwrap_or("une autre adresse")
        ),
        _ => "aucune clé dans le trousseau".to_owned(),
    };
    match inspection.environment_variable.as_deref() {
        Some(_) if inspection.is_available() => keyring,
        Some(variable) => format!("{keyring}, et la variable {variable} est absente ou vide"),
        None => keyring,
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
