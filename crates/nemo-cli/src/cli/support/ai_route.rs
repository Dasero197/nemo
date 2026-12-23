//! Choix du fournisseur IA côté CLI : sélection du profil, contrôle du modèle et aides
//! de configuration des identifiants manquants.
use super::*;

/// Résout les profils réellement autorisés pour une opération IA.
///
/// En mode primaire uniquement, cette fonction ne consulte même pas le registre
/// des profils secondaires : un fallback absent, invalide ou de qualité inférieure
/// ne peut donc pas être initialisé accidentellement.
/// Choix du fournisseur d'une fonctionnalité IA côté CLI.
pub(crate) struct AiRouteChoice<'a> {
    /// Capacité que déclare la fonctionnalité ; son défaut s'applique sans `--provider`.
    pub capability: AiCapability,
    /// `--provider` de la commande.
    pub explicit_provider: Option<&'a str>,
    /// `--model` de la commande : doit correspondre au modèle du profil.
    pub explicit_model: Option<&'a str>,
    pub every_route: AiRouteOverrides,
    pub no_fallback: bool,
}

/// Demande à `nemo-ai` la route d'une fonctionnalité.
///
/// Ordre de sélection : `--provider` (qui doit déclarer la capacité), sinon le
/// profil par défaut de la capacité, sinon le seul profil compatible. Il n'existe
/// pas de défaut par fonctionnalité. La CLI ne construit aucun adaptateur.
pub(crate) fn resolve_ai_route(
    store: &AiConfigStore,
    choice: &AiRouteChoice<'_>,
) -> Result<AiStructuredRoute> {
    let engine = AiEngine::load(store).context("chargement du moteur IA")?;
    let route = engine
        .structured_route(ai_route_request(choice))
        .context("impossible de préparer le fournisseur IA")?;
    ensure_route_model(choice, &route.profile)?;
    Ok(route)
}

fn ai_route_request(choice: &AiRouteChoice<'_>) -> AiRouteRequest {
    let selection = match choice.explicit_provider {
        Some(id) => AiProfileSelection::Named(id.to_owned()),
        None => AiProfileSelection::Default,
    };
    AiRouteRequest {
        capability: choice.capability,
        selection,
        adjustment: AiProfileAdjustment::default(),
        every_route: choice.every_route,
        use_fallbacks: !choice.no_fallback,
    }
}

/// Le modèle et ses capacités forment une seule identité de profil : un autre
/// modèle exige un profil dédié avec ses propres capacités.
fn ensure_route_model(choice: &AiRouteChoice<'_>, profile: &ProviderProfile) -> Result<()> {
    if let Some(model) = choice.explicit_model
        && model != profile.model
    {
        bail!(
            "le modèle `{model}` diffère du modèle `{}` enregistré dans le profil `{}` ; crée ou mets à jour un profil provider dédié avec ses propres capacités et ratios, puis sélectionne-le avec `--provider`",
            profile.model,
            profile.id,
        );
    }
    Ok(())
}

/// Profils sans identifiant mentionnés par une erreur, pour proposer la
/// commande de configuration adaptée. `nemo-ai` reste neutre vis-à-vis de
/// l'interface : seule la CLI connaît ses propres commandes.
pub(crate) fn missing_credential_profiles(error: &anyhow::Error) -> Vec<String> {
    fn from_llm(error: &nemo_ai::LlmError) -> Vec<String> {
        match error {
            nemo_ai::LlmError::MissingCredential { profile_id } => vec![profile_id.clone()],
            nemo_ai::LlmError::ProviderFallbackExhausted {
                missing_credential_profiles, ..
            } => missing_credential_profiles.clone(),
            _ => Vec::new(),
        }
    }
    let mut profiles = Vec::new();
    for cause in error.chain() {
        let found = if let Some(error) = cause.downcast_ref::<nemo_ai::LlmError>() {
            from_llm(error)
        } else if let Some(nemo_app::AppError::Llm(error)) =
            cause.downcast_ref::<nemo_app::AppError>()
        {
            from_llm(error)
        } else if let Some(nemo_ai::AiError::Provider(error)) =
            cause.downcast_ref::<nemo_ai::AiError>()
        {
            from_llm(error)
        } else if let Some(nemo_ai::ProviderConfigError::MissingProviderCredential(profile_id)) =
            cause.downcast_ref::<nemo_ai::ProviderConfigError>()
        {
            vec![profile_id.clone()]
        } else {
            Vec::new()
        };
        for profile_id in found {
            if !profiles.contains(&profile_id) {
                profiles.push(profile_id);
            }
        }
    }
    profiles
}

/// Ajoute à un refus d'HTTP en clair la façon de l'autoriser avec la commande
/// qui échoue : `nemo-ai` ne nomme aucune option, parce que seule la commande
/// sait laquelle elle accepte. Une autre erreur passe sans changement.
pub(crate) fn explain_insecure_http(
    error: anyhow::Error,
    fix: impl FnOnce() -> String,
) -> anyhow::Error {
    let refused = error.chain().any(|cause| {
        matches!(cause.downcast_ref(), Some(nemo_ai::ProviderConfigError::InsecureHttp))
    });
    if refused { anyhow::anyhow!("{} ; {}", error_text(&error), fix()) } else { error }
}

/// Pour `providers add`, `connections add`, `providers models` et `providers test`, qui acceptent l'option.
pub(crate) fn insecure_http_flag_fix() -> String {
    "pour autoriser HTTP sur un serveur de confiance, ajoute `--allow-insecure-http` à cette commande (trafic non chiffré)".to_owned()
}

/// Pour `setup`, qui n'a pas cette option : l'autorisation se donne à la
/// connexion, que le profil reprend ensuite.
pub(crate) fn insecure_http_setup_fix() -> String {
    let connection = crate::cli::hints::connection_add(crate::cli::hints::ConnectionSpec {
        id: "ma-connexion",
        kind: "openai-compatible",
        address: crate::cli::hints::ConnectionAddress::Placeholder,
        allow_insecure_http: true,
        api_key_env: None,
    });
    let profile = crate::cli::hints::provider_add(
        Some("mon-profil"),
        crate::cli::hints::ProfileSource::Connection("ma-connexion"),
        None,
        false,
    );
    let guided = crate::cli::hints::setup_section("ai");
    format!(
        "`nemo setup` n'a pas d'option pour autoriser HTTP ; pour un serveur de confiance, enregistre-le avec `{connection}` puis crée le profil avec `{profile}`, ou laisse `{guided}` te poser la question pour un serveur du réseau local (trafic non chiffré)"
    )
}

/// Lignes d'aide affichées après une erreur d'identifiant manquant.
pub(crate) fn missing_credential_hint(error: &anyhow::Error) -> Option<String> {
    let profiles = missing_credential_profiles(error);
    if profiles.is_empty() {
        return None;
    }
    let known = crate::cli::provider_config_store().ok().and_then(|store| {
        let registry = crate::cli::load_provider_registry(&store).ok()?;
        Some((registry, store.credential_resolver()))
    });
    Some(credential_hint(
        &profiles,
        known.as_ref().map(|(registry, resolver)| (registry, resolver)),
    ))
}

/// Une clé absente s'enregistre ; un trousseau injoignable refuserait aussi
/// l'enregistrement : la variable d'environnement le remplace alors. Une clé
/// saisie pour une autre adresse se remplace, ou se garde en connaissance de cause.
fn credential_hint(
    profiles: &[String],
    known: Option<(&nemo_ai::ProviderRegistry, &nemo_ai::StoredCredentialResolver)>,
) -> String {
    let mut commands = Vec::with_capacity(profiles.len());
    let mut keyring_causes: Vec<String> = Vec::new();
    let mut variables = Vec::new();
    let mut elsewhere = Vec::new();
    for profile_id in profiles {
        let registry = known.map(|(registry, _)| registry);
        let profile = registry.and_then(|registry| registry.get(profile_id));
        if let (Some((registry, resolver)), Some(profile)) = (known, profile) {
            let inspection = resolver.inspect_profile(profile);
            if inspection.keyring == nemo_ai::CredentialKeyringStatus::BoundElsewhere {
                elsewhere.push(format!(
                    "aide : la clé de `{profile_id}` a été saisie pour {}, pas pour {} ; {}",
                    inspection.bound_url.as_deref().unwrap_or("une autre adresse"),
                    profile.effective_base_url(),
                    crate::cli::bound_elsewhere_advice(crate::cli::profile_key_commands(profile))
                ));
                continue;
            }
            if let (Some(failure), Some(error)) =
                (inspection.keyring_failure, inspection.keyring_error)
            {
                if !keyring_causes.contains(&error) {
                    keyring_causes.push(error);
                }
                // Doublons, entrée corrompue… : enregistrer la clé n'y change rien et
                // le message du trousseau nomme déjà l'action ; la variable d'environnement
                // n'est proposée que si le trousseau est injoignable.
                if failure.is_unreachable() {
                    variables.push(format!(
                        "aide : pour `{profile_id}`, {}",
                        crate::cli::environment_key_advice(registry, profile)
                    ));
                }
                continue;
            }
        }
        // Un profil rattaché lit la clé de sa connexion : c'est elle qu'il faut enregistrer.
        let connection = profile.and_then(|profile| profile.connection.as_deref());
        let command = crate::cli::hints::credential_command(profile_id, connection).to_string();
        if !commands.contains(&command) {
            commands.push(command);
        }
    }
    let mut lines = Vec::new();
    if !commands.is_empty() {
        lines.push(format!(
            "aide : configure l'identifiant manquant avec `{}`",
            commands.join(" ; ")
        ));
    }
    for error in keyring_causes {
        lines.push(format!("aide : {error}"));
    }
    lines.append(&mut variables);
    lines.append(&mut elsewhere);
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::{
        AiRouteChoice, ai_route_request, credential_hint, ensure_route_model,
        missing_credential_hint, missing_credential_profiles,
    };
    use super::{explain_insecure_http, insecure_http_flag_fix, insecure_http_setup_fix};
    use crate::cli::{
        AiCapability, AiProfileSelection, AiRouteOverrides, ProviderKind, ProviderProfile,
    };

    fn choice<'a>(
        explicit_provider: Option<&'a str>,
        explicit_model: Option<&'a str>,
    ) -> AiRouteChoice<'a> {
        AiRouteChoice {
            capability: AiCapability::TextGeneration,
            explicit_provider,
            explicit_model,
            every_route: AiRouteOverrides { temperature: Some(0.5), timeout_seconds: None },
            no_fallback: true,
        }
    }

    #[test]
    fn ai_route_selection_prefers_explicit_then_capability_default() {
        let explicit = ai_route_request(&choice(Some("cli"), None));
        assert!(matches!(explicit.selection, AiProfileSelection::Named(ref id) if id == "cli"));
        assert!(!explicit.use_fallbacks);
        assert_eq!(explicit.every_route.temperature, Some(0.5));
        assert_eq!(explicit.capability, AiCapability::TextGeneration);

        let default = ai_route_request(&choice(None, None));
        assert!(matches!(default.selection, AiProfileSelection::Default));
    }

    #[test]
    fn missing_credentials_are_turned_into_set_credential_hints() {
        let direct = anyhow::Error::new(nemo_ai::LlmError::MissingCredential {
            profile_id: "cloud".to_owned(),
        })
        .context("génération des questions");
        assert_eq!(missing_credential_profiles(&direct), ["cloud"],);
        assert_eq!(
            credential_hint(&["cloud".to_owned()], None),
            "aide : configure l'identifiant manquant avec `nemo config providers set-credential cloud`"
        );
        let exhausted = anyhow::Error::new(nemo_app::AppError::Llm(
            nemo_ai::LlmError::ProviderFallbackExhausted {
                summary: "cloud (profil indisponible localement)".to_owned(),
                missing_credential_profiles: vec!["cloud".to_owned(), "backup".to_owned()],
                failures: Vec::new(),
            },
        ));
        assert_eq!(missing_credential_profiles(&exhausted), ["cloud", "backup"]);
        let unrelated = anyhow::anyhow!("autre erreur");
        assert!(missing_credential_hint(&unrelated).is_none());
    }

    /// Trousseau injoignable : enregistrer la clé échouerait, l'aide nomme la
    /// variable ; un profil dont seule la clé manque garde `set-credential`.
    #[test]
    fn an_unreachable_keyring_turns_the_hint_into_a_variable() -> anyhow::Result<()> {
        let mut registry = nemo_ai::ProviderRegistry::default();
        for (id, kind) in [("cloud", ProviderKind::Anthropic), ("backup", ProviderKind::OpenAi)] {
            let mut profile = ProviderProfile::new(id.to_owned(), kind, "model".to_owned());
            profile.max_context_tokens = Some(8_192);
            profile.max_supported_output_tokens = Some(1_024);
            registry.upsert(profile)?;
        }
        let directory = tempfile::tempdir()?;
        let secrets = std::sync::Arc::new(nemo_ai::MemorySecretStore::default());
        secrets.fail_on("provider:cloud");
        let resolver = nemo_ai::AiConfigStore::new(directory.path().join("providers.toml"))
            .with_secret_store(secrets)
            .credential_resolver();
        let hint = credential_hint(
            &["cloud".to_owned(), "backup".to_owned()],
            Some((&registry, &resolver)),
        );
        let lines: Vec<&str> = hint.lines().collect();
        assert_eq!(lines.len(), 3, "{hint}");
        assert!(lines[0].ends_with("`nemo config providers set-credential backup`"), "{hint}");
        assert!(lines[1].contains("coffre de test en panne"), "{hint}");
        assert!(lines[2].starts_with("aide : pour `cloud`, "), "{hint}");
        assert!(lines[2].contains("--api-key-env ANTHROPIC_API_KEY"), "{hint}");
        Ok(())
    }

    /// Un trousseau en doublon n'est pas un identifiant absent : l'aide donne la
    /// cause du trousseau, sans proposer d'enregistrer la clé ni une variable.
    #[test]
    fn an_ambiguous_keyring_names_its_cause_instead_of_a_missing_credential() -> anyhow::Result<()>
    {
        let mut registry = nemo_ai::ProviderRegistry::default();
        let mut profile =
            ProviderProfile::new("cloud".to_owned(), ProviderKind::Anthropic, "model".to_owned());
        profile.max_context_tokens = Some(8_192);
        profile.max_supported_output_tokens = Some(1_024);
        registry.upsert(profile)?;
        let directory = tempfile::tempdir()?;
        let secrets = std::sync::Arc::new(nemo_ai::MemorySecretStore::default());
        secrets.fail_on_with("provider:cloud", nemo_ai::SecretStoreFailure::Ambiguous);
        let resolver = nemo_ai::AiConfigStore::new(directory.path().join("providers.toml"))
            .with_secret_store(secrets)
            .credential_resolver();
        let hint = credential_hint(&["cloud".to_owned()], Some((&registry, &resolver)));
        assert_eq!(hint.lines().count(), 1, "{hint}");
        assert!(hint.contains("provider:cloud"), "{hint}");
        assert!(!hint.contains("set-credential"), "{hint}");
        assert!(!hint.contains("--api-key-env"), "{hint}");
        Ok(())
    }

    #[test]
    fn ai_route_rejects_a_model_that_differs_from_the_profile() {
        let profile =
            ProviderProfile::new("primary".to_owned(), ProviderKind::OpenAi, "model-a".to_owned());
        assert!(ensure_route_model(&choice(None, Some("model-a")), &profile).is_ok());
        assert!(ensure_route_model(&choice(None, None), &profile).is_ok());
        assert!(ensure_route_model(&choice(None, Some("model-b")), &profile).is_err());
    }

    #[test]
    fn a_refused_http_address_names_what_the_failing_command_accepts() {
        let refused = || {
            anyhow::Error::from(nemo_ai::ProviderConfigError::InsecureHttp)
                .context("impossible d'ajouter le profil fournisseur")
        };
        let flag = explain_insecure_http(refused(), insecure_http_flag_fix);
        assert!(format!("{flag:#}").contains("ajoute `--allow-insecure-http` à cette commande"));
        let setup = format!("{:#}", explain_insecure_http(refused(), insecure_http_setup_fix));
        assert!(setup.contains("`nemo setup` n'a pas d'option"), "{setup}");
        assert!(setup.contains("nemo config providers connections add ma-connexion"), "{setup}");
        assert!(setup.contains("--allow-insecure-http`"), "{setup}");
        assert!(setup.contains("`nemo setup --section ai`"), "{setup}");
        // Une autre erreur n'est pas commentée.
        let other = explain_insecure_http(anyhow::anyhow!("disque plein"), insecure_http_flag_fix);
        assert_eq!(format!("{other:#}"), "disque plein");
    }
}
