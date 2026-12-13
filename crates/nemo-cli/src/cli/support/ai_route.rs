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
    /// `--provider` de la commande.
    pub explicit_provider: Option<&'a str>,
    /// `--model` de la commande : doit correspondre au modèle du profil.
    pub explicit_model: Option<&'a str>,
    /// Préférence propre à la fonctionnalité (par exemple `digest.provider`).
    pub preference: Option<&'a str>,
    pub every_route: AiRouteOverrides,
    pub no_fallback: bool,
}

/// Demande à `nemo-ai` la route `text_generation` d'une fonctionnalité.
///
/// Ordre de sélection : `--provider`, préférence de la fonctionnalité, puis
/// provider par défaut de la capacité. La CLI ne construit aucun adaptateur.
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
    let selection = match choice.explicit_provider.or(choice.preference) {
        Some(id) => AiProfileSelection::Named(id.to_owned()),
        None => AiProfileSelection::Default,
    };
    AiRouteRequest {
        capability: AiCapability::TextGeneration,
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

/// Ligne d'aide affichée après une erreur d'identifiant manquant.
pub(crate) fn missing_credential_hint(error: &anyhow::Error) -> Option<String> {
    let profiles = missing_credential_profiles(error);
    (!profiles.is_empty())
        .then(|| {
            profiles
                .iter()
                .map(|profile_id| format!("nemo config providers set-credential {profile_id}"))
                .collect::<Vec<_>>()
                .join(" ; ")
        })
        .map(|commands| format!("aide : configure l'identifiant manquant avec `{commands}`"))
}

#[cfg(test)]
mod tests {
    use super::{
        AiRouteChoice, ai_route_request, ensure_route_model, missing_credential_hint,
        missing_credential_profiles,
    };
    use crate::cli::{
        AiCapability, AiProfileSelection, AiRouteOverrides, ProviderKind, ProviderProfile,
    };

    fn choice<'a>(
        explicit_provider: Option<&'a str>,
        preference: Option<&'a str>,
        explicit_model: Option<&'a str>,
    ) -> AiRouteChoice<'a> {
        AiRouteChoice {
            explicit_provider,
            explicit_model,
            preference,
            every_route: AiRouteOverrides { temperature: Some(0.5), timeout_seconds: None },
            no_fallback: true,
        }
    }

    #[test]
    fn ai_route_selection_prefers_explicit_then_feature_preference_then_capability_default() {
        let explicit = ai_route_request(&choice(Some("cli"), Some("digest-pref"), None));
        assert!(matches!(explicit.selection, AiProfileSelection::Named(ref id) if id == "cli"));
        assert!(!explicit.use_fallbacks);
        assert_eq!(explicit.every_route.temperature, Some(0.5));
        assert_eq!(explicit.capability, AiCapability::TextGeneration);

        let preferred = ai_route_request(&choice(None, Some("digest-pref"), None));
        assert!(
            matches!(preferred.selection, AiProfileSelection::Named(ref id) if id == "digest-pref")
        );
        let default = ai_route_request(&choice(None, None, None));
        assert!(matches!(default.selection, AiProfileSelection::Default));
    }

    #[test]
    fn missing_credentials_are_turned_into_set_credential_hints() {
        let direct = anyhow::Error::new(nemo_ai::LlmError::MissingCredential {
            profile_id: "cloud".to_owned(),
        })
        .context("génération des questions");
        assert_eq!(
            missing_credential_hint(&direct).as_deref(),
            Some(
                "aide : configure l'identifiant manquant avec `nemo config providers set-credential cloud`"
            )
        );
        let exhausted = anyhow::Error::new(nemo_app::AppError::Llm(
            nemo_ai::LlmError::ProviderFallbackExhausted {
                summary: "cloud (profil indisponible localement)".to_owned(),
                missing_credential_profiles: vec!["cloud".to_owned(), "backup".to_owned()],
            },
        ));
        assert_eq!(missing_credential_profiles(&exhausted), ["cloud", "backup"]);
        let unrelated = anyhow::anyhow!("autre erreur");
        assert!(missing_credential_hint(&unrelated).is_none());
    }

    #[test]
    fn ai_route_rejects_a_model_that_differs_from_the_profile() {
        let profile =
            ProviderProfile::new("primary".to_owned(), ProviderKind::OpenAi, "model-a".to_owned());
        assert!(ensure_route_model(&choice(None, None, Some("model-a")), &profile).is_ok());
        assert!(ensure_route_model(&choice(None, None, None), &profile).is_ok());
        assert!(ensure_route_model(&choice(None, None, Some("model-b")), &profile).is_err());
    }
}
