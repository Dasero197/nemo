//! Conseil de reprise après l'échec d'une génération IA : la cause vient du
//! type de l'erreur, jamais d'un fragment de son texte, et le conseil nomme la
//! commande qui corrige puis celle qui reprend.
use nemo_ai::{LlmError, LlmFailureKind};

use crate::cli::hints::{self, ModelLimit};

/// Le premier échec fournisseur reconnu dans la chaîne d'erreurs.
fn provider_failure(error: &anyhow::Error) -> Option<(Option<String>, LlmFailureKind)> {
    error.chain().find_map(|cause| {
        let llm = cause
            .downcast_ref::<LlmError>()
            .or_else(|| match cause.downcast_ref::<nemo_app::AppError>() {
                Some(nemo_app::AppError::Llm(error)) => Some(error),
                _ => None,
            })
            .or_else(|| match cause.downcast_ref::<nemo_ai::AiError>() {
                Some(nemo_ai::AiError::Provider(error)) => Some(error),
                _ => None,
            })?;
        let (profile, kind) = llm.failure_kind();
        Some((profile.map(str::to_owned), kind))
    })
}

fn duration_text(milliseconds: u64) -> String {
    let seconds = milliseconds.div_ceil(1_000);
    if seconds >= 60 {
        format!("{} min {:02} s", seconds / 60, seconds % 60)
    } else {
        format!("{seconds} s")
    }
}

/// Nom lisible d'une limite locale.
fn quota_label(quota: &str) -> &'static str {
    match quota {
        "rpm" => "requêtes par minute",
        "tpm" => "jetons par minute",
        "requests_per_day" => "requêtes par jour",
        "tokens_per_day" => "jetons par jour",
        "concurrency" => "requêtes simultanées",
        _ => "limite locale",
    }
}

/// Commande qui a échoué : ce qu'elle permet de régler et de reprendre change
/// le conseil.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FailureContext {
    /// `nemo digest run` : `digest.timeout_seconds` et `--detail-level` s'appliquent.
    DigestRun,
    /// `nemo digest resume` : `digest.timeout_seconds` s'applique, pas `--detail-level`.
    DigestResume,
    /// `nemo compact run` : route sans réglage `digest.*`, étapes validées reprises.
    Compaction,
    /// Questions et suggestions de topics : les lots Map déjà validés sont repris ;
    /// `--recompute` repart de zéro.
    Restart,
}

impl FailureContext {
    const fn is_digest(self) -> bool {
        matches!(self, Self::DigestRun | Self::DigestResume)
    }

    fn resume_note(self, resume: &str) -> String {
        match self {
            Self::Restart => format!(
                "Relance `{resume}` : les lots déjà validés sont repris ; `--recompute` repart de zéro."
            ),
            _ => format!("Relance `{resume}` : les étapes déjà validées sont reprises."),
        }
    }

    /// Comment allonger le délai du profil, là où la commande l'honore.
    fn timeout_fix(self, profile: &str) -> String {
        if self.is_digest() {
            "`nemo config defaults set digest.timeout_seconds N`".to_owned()
        } else {
            format!("`{}`", hints::provider_set_timeout(profile))
        }
    }
}

/// Texte à afficher après l'échec d'une génération ; `resume` est la commande
/// qui la relance, `route_profile` le profil de la route choisie et
/// `connection_of` la connexion d'un profil, dont dépend la clé à enregistrer.
/// `None` si l'erreur n'est pas une défaillance fournisseur connue.
pub(crate) fn ai_failure_advice(
    error: &anyhow::Error,
    context: FailureContext,
    route_profile: &str,
    resume: &str,
    connection_of: &dyn Fn(&str) -> Option<String>,
) -> Option<String> {
    let (profile, kind) = provider_failure(error)?;
    let profile = profile.as_deref().unwrap_or(route_profile);
    let resume_note = context.resume_note(resume);
    let limits =
        |limit: ModelLimit| hints::provider_set_model_limits(profile, &[(limit, None)]).to_string();
    let test = hints::provider_test_profile(profile);
    Some(match kind {
        LlmFailureKind::CoolingDown { retry_after_ms } => format!(
            "Le profil `{profile}` est en attente de quota pour encore {}. Attends, ou lève l'attente avec `{}`. {resume_note}",
            duration_text(retry_after_ms),
            hints::ai_cooldowns_clear(profile),
        ),
        LlmFailureKind::QuotaWait { quota, retry_after_ms } => {
            let raise = match quota {
                "rpm" => Some(hints::Quota::RequestsPerMinute),
                "tpm" => Some(hints::Quota::TokensPerMinute),
                "requests_per_day" => Some(hints::Quota::RequestsPerDay),
                "concurrency" => Some(hints::Quota::Concurrency),
                _ => None,
            }
            .map_or_else(
                || {
                    if quota == "tokens_per_day" {
                        " ou relève `max_tokens_per_day` dans la table `runtime` du profil de ai/providers.toml"
                            .to_owned()
                    } else {
                        String::new()
                    }
                },
                |limit| {
                    format!(
                        " ou relève cette limite avec `{}`",
                        hints::provider_set_runtime(profile, &[(limit, None)])
                    )
                },
            );
            match retry_after_ms {
                Some(wait) => format!(
                    "La limite locale du profil `{profile}` ({}) impose d'attendre encore {}, au-delà du maximum accepté. Attends{raise}. {resume_note}",
                    quota_label(quota),
                    duration_text(wait)
                ),
                None => format!(
                    "La limite locale du profil `{profile}` ({}) est atteinte et la durée d'attente est inconnue : les appels en cours doivent finir. Attends{raise}. {resume_note}",
                    quota_label(quota)
                ),
            }
        }
        LlmFailureKind::RateLimited { retry_after_ms } => {
            let wait = retry_after_ms.map_or_else(String::new, |wait| {
                format!(" Le fournisseur demande d'attendre {}.", duration_text(wait))
            });
            format!(
                "Le quota ou le débit du profil `{profile}` est atteint.{wait} Vérifie le compte chez le fournisseur ; `nemo ai cooldowns` liste les attentes en cours. {resume_note}"
            )
        }
        LlmFailureKind::Unavailable => {
            let kept = if context.is_digest() {
                " La préparation et le dernier paquet sont conservés."
            } else {
                ""
            };
            format!(
                "Le fournisseur du profil `{profile}` est temporairement indisponible.{kept} Attends quelques instants. {resume_note}"
            )
        }
        LlmFailureKind::Timeout => {
            let shrink = if context == FailureContext::DigestRun {
                ", ou réduis la taille des unités avec `--detail-level concise`"
            } else {
                ""
            };
            format!(
                "Le profil `{profile}` n'a pas répondu dans le délai. Allonge-le avec {}{shrink}. {resume_note}",
                context.timeout_fix(profile)
            )
        }
        LlmFailureKind::RequestRejected { context_too_large } => {
            let lead = if context_too_large {
                format!("La requête envoyée au profil `{profile}` dépasse la fenêtre du modèle.")
            } else {
                format!(
                    "La requête envoyée au profil `{profile}` a été refusée (HTTP 400). Si le fournisseur la juge trop grande pour la fenêtre du modèle,"
                )
            };
            let declare = if context_too_large { "Déclare" } else { "déclare" };
            format!(
                "{lead} {declare} la fenêtre réelle avec `{}`. {resume_note}",
                limits(ModelLimit::ContextTokens)
            )
        }
        LlmFailureKind::OutputTruncated => {
            let shorter = if context == FailureContext::DigestRun {
                ", ou demande un résultat plus court avec `--detail-level concise`"
            } else {
                ""
            };
            format!(
                "La réponse du profil `{profile}` a été coupée par sa limite de sortie. Relève-la avec `{}`{shorter}. {resume_note}",
                limits(ModelLimit::OutputTokens)
            )
        }
        LlmFailureKind::CredentialRejected => {
            let connection = connection_of(profile);
            format!(
                "Le fournisseur du profil `{profile}` a refusé la clé (HTTP 401 ou 403). Enregistre une clé valide avec `{}`, puis vérifie-la avec `{test}`. {resume_note}",
                hints::credential_command(profile, connection.as_deref())
            )
        }
        LlmFailureKind::ModelNotFound => format!(
            "Le fournisseur du profil `{profile}` ne trouve pas le modèle ou l'adresse demandés (HTTP 404). Liste les modèles disponibles avec `{}`, puis corrige le profil avec `{}`. {resume_note}",
            hints::provider_models(hints::ProviderTarget::Profile(profile), None),
            hints::provider_add(Some(profile), hints::ProfileSource::AnyKind, None, false),
        ),
        LlmFailureKind::Blocked => format!(
            "Le fournisseur du profil `{profile}` a bloqué la réponse (filtre de sécurité ou refus du modèle). Reformule la source ou essaie un autre modèle : `{}` liste ceux du profil. {resume_note}",
            hints::provider_models(hints::ProviderTarget::Profile(profile), None),
        ),
        LlmFailureKind::InvalidResponse => format!(
            "Le profil `{profile}` a renvoyé une réponse que Nemo ne sait pas lire. Vérifie son type, son adresse et son modèle avec `{test}`. {resume_note}"
        ),
        LlmFailureKind::Transport => format!(
            "Nemo n'a pas pu joindre le fournisseur du profil `{profile}`. Vérifie la connexion et l'adresse avec `{test}`. {resume_note}"
        ),
        LlmFailureKind::Other => return None,
    })
}

/// Vrai quand l'erreur est un résultat que Nemo refuse parce qu'il ne respecte pas le contrat
/// (citation inexacte, JSON non conforme, référence inconnue...), et non une défaillance du
/// fournisseur. Un digest vide est exclu : il a son propre message, qui nomme déjà l'abandon.
fn is_refused_result(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| {
        if let Some(app) = cause.downcast_ref::<nemo_app::AppError>()
            && app.application_failure().code == "digest_empty"
        {
            return false;
        }
        let llm = cause
            .downcast_ref::<LlmError>()
            .or_else(|| match cause.downcast_ref::<nemo_app::AppError>() {
                Some(nemo_app::AppError::Llm(error)) => Some(error),
                _ => None,
            })
            .or_else(|| match cause.downcast_ref::<nemo_ai::AiError>() {
                Some(nemo_ai::AiError::Provider(error)) => Some(error),
                _ => None,
            });
        match llm {
            Some(error) => {
                matches!(error, LlmError::InvalidResult(_))
                    || (matches!(error, LlmError::InvalidResponse(_))
                        && error.failure_kind().1 == LlmFailureKind::Other)
            }
            None => matches!(
                cause.downcast_ref::<nemo_ai::AiError>(),
                Some(nemo_ai::AiError::InvalidResult(_))
            ),
        }
    })
}

/// Conseil après un résultat refusé par le contrat : la cause précise est dans l'erreur
/// affichée ensuite, ce conseil dit ce que Nemo a conservé, quoi relancer et quoi changer si
/// le refus se répète. `None` si l'erreur n'est pas un résultat refusé.
pub(crate) fn refused_result_advice(
    error: &anyhow::Error,
    context: FailureContext,
    route_profile: &str,
    resume: &str,
) -> Option<String> {
    if !is_refused_result(error) {
        return None;
    }
    let models = hints::provider_models(hints::ProviderTarget::Profile(route_profile), None);
    Some(format!(
        "Le modèle du profil `{route_profile}` a renvoyé un résultat que Nemo refuse : rien d'invalide n'est conservé. {} Si le refus se répète, essaie un autre modèle : `{models}` liste ceux du profil.",
        context.resume_note(resume)
    ))
}

/// Vrai quand l'erreur vient d'une opération IA annulée par l'utilisateur
/// (Ctrl+C) : ce n'est pas une défaillance du fournisseur.
pub(crate) fn is_ai_cancelled(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| {
        matches!(cause.downcast_ref::<LlmError>(), Some(LlmError::Cancelled))
            || matches!(
                cause.downcast_ref::<nemo_app::AppError>(),
                Some(nemo_app::AppError::Llm(LlmError::Cancelled))
            )
            || matches!(cause.downcast_ref::<nemo_ai::AiError>(), Some(nemo_ai::AiError::Cancelled))
    })
}

/// Erreur rendue par une commande dont l'opération IA a été annulée par Ctrl+C,
/// après son conseil de reprise : une interruption (code 130, aucun message
/// d'erreur). Sans elle, la sortie dépendait de la course entre le fil principal
/// (code 2 et « erreur : appel annulé ») et l'arrêt propre (code 130).
pub(crate) fn interruption_after_cancellation(error: &anyhow::Error) -> anyhow::Error {
    anyhow::Error::from(nemo_shutdown::Interrupted).context(crate::cli::support::error_text(error))
}

/// Texte affiché après l'interruption d'un Digest ; `resume` est la commande de
/// reprise quand le run est connu.
fn cancelled_digest_text(resume: Option<&str>) -> String {
    match resume {
        Some(resume) => format!(
            "Digest interrompu : les étapes déjà validées sont conservées. Reprends avec `{resume}`."
        ),
        None => "Digest interrompu : les étapes déjà validées sont conservées. Retrouve le run avec `nemo digest runs list`, puis reprends-le avec `nemo digest resume <run>`."
            .to_owned(),
    }
}

/// Texte affiché après l'interruption d'une compaction ; `resume` est la
/// commande qui reprend la même opération.
fn cancelled_compaction_text(resume: &str) -> String {
    format!(
        "Compaction interrompue : les étapes déjà validées sont conservées. Reprends avec `{resume}`."
    )
}

/// Affiche sur stderr comment reprendre une compaction interrompue par l'utilisateur.
pub(crate) fn emit_cancelled_compaction_advice(json: bool, resume: &str) -> anyhow::Result<()> {
    if json {
        return Ok(());
    }
    crate::cli::output::emit_notice_to_stderr(
        false,
        crate::cli::output::PresentationEventClass::Warning,
        &cancelled_compaction_text(resume),
        "Compaction interrompue",
        nemo_core::BadgeTone::Warning,
    )
}

/// Texte affiché après l'interruption d'une génération sans reprise propre
/// (questions, thèmes) : la commande à relancer.
fn cancelled_generation_text(subject: &str, resume: &str) -> String {
    format!("{subject} interrompue par l'utilisateur. Relance `{resume}` pour la reprendre.")
}

/// Affiche sur stderr comment relancer une génération interrompue par l'utilisateur.
pub(crate) fn emit_cancelled_generation_advice(
    json: bool,
    subject: &str,
    resume: &str,
) -> anyhow::Result<()> {
    if json {
        return Ok(());
    }
    crate::cli::output::emit_notice_to_stderr(
        false,
        crate::cli::output::PresentationEventClass::Warning,
        &cancelled_generation_text(subject, resume),
        "Génération interrompue",
        nemo_core::BadgeTone::Warning,
    )
}

/// Affiche sur stderr comment reprendre un Digest interrompu par l'utilisateur.
pub(crate) fn emit_cancelled_digest_advice(json: bool, resume: Option<&str>) -> anyhow::Result<()> {
    if json {
        return Ok(());
    }
    crate::cli::output::emit_notice_to_stderr(
        false,
        crate::cli::output::PresentationEventClass::Warning,
        &cancelled_digest_text(resume),
        "Digest interrompu",
        nemo_core::BadgeTone::Warning,
    )
}

/// Affiche sur stderr le conseil de reprise d'une génération qui a échoué.
pub(crate) fn emit_ai_failure_advice(
    json: bool,
    error: &anyhow::Error,
    context: FailureContext,
    route_profile: &str,
    resume: &str,
) -> anyhow::Result<()> {
    if json {
        return Ok(());
    }
    let connection_of = |profile: &str| {
        let store = crate::cli::provider_config_store().ok()?;
        let registry = crate::cli::load_provider_registry(&store).ok()?;
        registry.get(profile)?.connection.clone()
    };
    let (advice, title) = if let Some(advice) =
        ai_failure_advice(error, context, route_profile, resume, &connection_of)
    {
        (advice, "Génération interrompue par le fournisseur")
    } else if let Some(advice) = refused_result_advice(error, context, route_profile, resume) {
        (advice, "Résultat du modèle refusé")
    } else {
        return Ok(());
    };
    crate::cli::output::emit_notice_to_stderr(
        false,
        crate::cli::output::PresentationEventClass::Warning,
        &advice,
        title,
        nemo_core::BadgeTone::Warning,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn wrap(error: LlmError) -> anyhow::Error {
        anyhow::Error::new(nemo_app::AppError::Llm(error)).context("génération")
    }

    #[test]
    fn a_long_cooldown_names_the_profile_and_how_to_lift_it() {
        let error = wrap(LlmError::ProviderFallbackExhausted {
            summary: "fake (attente de quota trop longue)".to_owned(),
            missing_credential_profiles: Vec::new(),
            failures: vec![nemo_ai::ProfileFailure {
                profile_id: "fake".to_owned(),
                kind: LlmFailureKind::CoolingDown { retry_after_ms: 3_600_000 },
            }],
        });
        let advice = ai_failure_advice(
            &error,
            FailureContext::DigestRun,
            "route",
            "nemo digest run",
            &|_| None,
        )
        .unwrap_or_default();
        assert!(advice.contains("`fake`"), "{advice}");
        assert!(advice.contains("60 min 00 s"), "{advice}");
        assert!(advice.contains("nemo ai cooldowns clear fake"), "{advice}");
        assert!(advice.contains("`nemo digest run`"), "{advice}");
        assert!(!advice.contains("Gemini"), "{advice}");
    }

    #[test]
    fn a_local_quota_wait_does_not_suggest_clearing_cooldowns() {
        for (quota, wait, option) in [
            ("rpm", 30_000, Some("--rpm")),
            ("requests_per_day", 3_600_000, Some("--rpd")),
            ("concurrency", 1, Some("--concurrency")),
            ("tokens_per_day", 60_000, None),
        ] {
            let error = wrap(LlmError::ProviderQuotaWaitExceeded {
                profile_id: "fake".to_owned(),
                quota,
                retry_after_ms: wait,
            });
            let advice = ai_failure_advice(
                &error,
                FailureContext::DigestRun,
                "route",
                "nemo digest run",
                &|_| None,
            )
            .unwrap_or_default();
            assert!(!advice.contains("cooldowns clear"), "{quota}: {advice}");
            assert!(advice.contains("`fake`"), "{quota}: {advice}");
            assert_eq!(option.is_some_and(|option| advice.contains(option)), option.is_some());
            assert_eq!(
                advice.contains("max_tokens_per_day"),
                quota == "tokens_per_day",
                "{advice}"
            );
            if quota == "concurrency" {
                assert!(advice.contains("durée d'attente est inconnue"), "{advice}");
                assert!(!advice.contains("impose d'attendre"), "{advice}");
            }
        }
    }

    #[test]
    fn a_compaction_timeout_does_not_offer_detail_level() {
        let error = wrap(LlmError::Timeout);
        let advice =
            ai_failure_advice(&error, FailureContext::Compaction, "p", "nemo compact run", &|_| {
                None
            })
            .unwrap_or_default();
        assert!(!advice.contains("--detail-level"), "{advice}");
    }

    #[test]
    fn a_rate_limit_is_not_attributed_to_a_provider_brand() {
        let error = wrap(LlmError::ProviderHttpStatus {
            status: 429,
            retry_after: Some(Duration::from_secs(30)),
            message: "quota".to_owned(),
        });
        let advice = ai_failure_advice(
            &error,
            FailureContext::DigestRun,
            "local",
            "nemo digest run",
            &|_| None,
        )
        .unwrap_or_default();
        assert!(advice.contains("`local`") && advice.contains("30 s"), "{advice}");
        assert!(!advice.contains("Gemini"), "{advice}");
    }

    #[test]
    fn digits_in_a_message_do_not_select_the_advice() {
        let error = anyhow::anyhow!("échec 429 dans la séance 5039");
        assert!(
            ai_failure_advice(&error, FailureContext::DigestRun, "p", "nemo digest run", &|_| None)
                .is_none()
        );
    }

    #[test]
    fn each_cause_names_its_fix() {
        let cases = [
            (
                LlmError::ProviderHttpStatus {
                    status: 400,
                    retry_after: None,
                    message:
                        "requête fournisseur invalide (code fournisseur : context_length_exceeded)"
                            .to_owned(),
                },
                "set-model-limits p --max-context-tokens N",
            ),
            (
                LlmError::ProviderHttpStatus {
                    status: 400,
                    retry_after: None,
                    message: "requête fournisseur invalide".to_owned(),
                },
                "(HTTP 400). Si le fournisseur la juge trop grande pour la fenêtre du modèle, déclare la fenêtre réelle avec `nemo config providers set-model-limits p --max-context-tokens N`",
            ),
            (LlmError::Timeout, "digest.timeout_seconds"),
            (
                LlmError::InvalidResponse(
                    "réponse tronquée par le fournisseur (finish reason `length`)".to_owned(),
                ),
                "--max-output-capacity-tokens N",
            ),
            (
                LlmError::ProviderHttpStatus {
                    status: 503,
                    retry_after: None,
                    message: "indisponible".to_owned(),
                },
                "temporairement indisponible",
            ),
        ];
        for (error, expected) in cases {
            let advice = ai_failure_advice(
                &wrap(error),
                FailureContext::DigestRun,
                "p",
                "nemo compact run --mode m s",
                &|_| None,
            )
            .unwrap_or_default();
            assert!(advice.contains(expected), "{advice}");
            assert!(advice.contains("nemo compact run --mode m s"), "{advice}");
        }
    }

    fn advice(error: LlmError, context: FailureContext, resume: &str) -> String {
        ai_failure_advice(&wrap(error), context, "p", resume, &|profile| {
            (profile == "p").then(|| "google".to_owned())
        })
        .unwrap_or_default()
    }

    #[test]
    fn compaction_never_suggests_digest_only_settings() {
        let truncated = LlmError::InvalidResponse(
            "réponse tronquée par le fournisseur (finish reason `length`)".to_owned(),
        );
        for error in [LlmError::Timeout, truncated] {
            let advice = advice(error, FailureContext::Compaction, "nemo compact run --mode m s");
            assert!(!advice.contains("--detail-level"), "{advice}");
            assert!(!advice.contains("digest.timeout_seconds"), "{advice}");
        }
        let timeout = advice(LlmError::Timeout, FailureContext::Compaction, "nemo compact run");
        assert!(timeout.contains("nemo config providers add p --kind <type>"), "{timeout}");
        assert!(timeout.contains("--timeout-seconds N"), "{timeout}");
    }

    #[test]
    fn a_resumed_digest_keeps_the_digest_timeout_but_not_the_detail_level() {
        let advice =
            advice(LlmError::Timeout, FailureContext::DigestResume, "nemo digest resume r");
        assert!(advice.contains("digest.timeout_seconds"), "{advice}");
        assert!(!advice.contains("--detail-level"), "{advice}");
        assert!(advice.contains("`nemo digest resume r`"), "{advice}");
    }

    #[test]
    fn a_restartable_generation_says_validated_batches_are_resumed() {
        let advice = advice(
            LlmError::ProviderHttpStatus { status: 503, retry_after: None, message: String::new() },
            FailureContext::Restart,
            "nemo questions generate --run r",
        );
        assert!(advice.contains("lots déjà validés sont repris"), "{advice}");
        assert!(advice.contains("--recompute"), "{advice}");
        assert!(!advice.contains("dernier paquet"), "{advice}");
    }

    #[test]
    fn a_cancelled_operation_is_not_a_provider_failure_and_names_the_resume_command() {
        let cancelled = wrap(LlmError::Cancelled);
        assert!(is_ai_cancelled(&cancelled));
        assert!(is_ai_cancelled(&anyhow::Error::new(nemo_ai::AiError::Cancelled)));
        assert!(!is_ai_cancelled(&wrap(LlmError::Timeout)));
        // Après le conseil, l'erreur rendue est une interruption : code 130, sans message.
        let interrupted = interruption_after_cancellation(&cancelled);
        assert_eq!(
            crate::cli::interruption_exit_code(&interrupted),
            Some(std::process::ExitCode::from(130))
        );
        let text = cancelled_digest_text(Some("nemo digest resume 01a2"));
        assert!(text.contains("`nemo digest resume 01a2`"), "{text}");
        assert!(!text.contains("fournisseur"), "{text}");
        assert!(cancelled_digest_text(None).contains("nemo digest runs list"));
        let compaction =
            cancelled_compaction_text("nemo compact run --mode nettoyage --recompute s1");
        assert!(compaction.contains("`nemo compact run --mode nettoyage --recompute s1`"));
        assert!(!compaction.contains("fournisseur"), "{compaction}");
    }

    #[test]
    fn a_refused_result_names_what_to_relaunch() {
        let refused = [
            wrap(LlmError::InvalidResult("l'extrait de preuve de `i1` n'est pas exact".to_owned())),
            wrap(LlmError::InvalidResponse("JSON des questions non conforme : x".to_owned())),
            anyhow::Error::new(nemo_ai::AiError::InvalidResult("citation inexacte".to_owned())),
        ];
        for error in &refused {
            let advice =
                refused_result_advice(error, FailureContext::DigestRun, "p", "nemo digest run")
                    .unwrap_or_default();
            assert!(advice.contains("`nemo digest run`"), "{advice}");
            assert!(advice.contains("nemo config providers models --profile p"), "{advice}");
        }
        let resume = refused_result_advice(
            &refused[0],
            FailureContext::DigestResume,
            "p",
            "nemo digest resume 01a2",
        )
        .unwrap_or_default();
        assert!(resume.contains("`nemo digest resume 01a2`"), "{resume}");
        // Une défaillance du fournisseur, un digest vide ou une erreur étrangère n'en font pas partie.
        let timeout = wrap(LlmError::Timeout);
        let empty = anyhow::Error::new(nemo_app::AppError::Llm(LlmError::InvalidResult(
            "le modèle n'a extrait aucun élément pédagogique des sources ; vérifie-les avec `nemo doc list`, précise au besoin `--instructions`, puis relance avec `nemo digest run <séance> --abandon` (reprendre le run rejouerait le même résultat vide)".to_owned(),
        )));
        for error in [&timeout, &empty, &anyhow::anyhow!("autre")] {
            assert!(
                refused_result_advice(error, FailureContext::DigestRun, "p", "nemo digest run")
                    .is_none()
            );
        }
    }

    #[test]
    fn a_rejected_key_a_missing_model_and_a_bad_reply_name_their_command() {
        let http = |status| LlmError::ProviderHttpStatus {
            status,
            retry_after: None,
            message: String::new(),
        };
        let key = advice(http(401), FailureContext::DigestRun, "nemo digest run");
        assert!(key.contains("nemo config providers connections set-credential google"), "{key}");
        assert!(key.contains("nemo config providers test p"), "{key}");
        let model = advice(http(404), FailureContext::DigestRun, "nemo digest run");
        assert!(model.contains("nemo config providers models --profile p"), "{model}");
        let blocked = advice(
            LlmError::InvalidResponse("réponse bloquée par le fournisseur (SAFETY)".to_owned()),
            FailureContext::DigestRun,
            "nemo digest run",
        );
        assert!(blocked.contains("bloqué la réponse"), "{blocked}");
        let unreadable = advice(
            LlmError::InvalidResponse(
                "réponse illisible du fournisseur : réponse HTTP non JSON".to_owned(),
            ),
            FailureContext::DigestRun,
            "nemo digest run",
        );
        assert!(unreadable.contains("nemo config providers test p"), "{unreadable}");
        let invalid_content = advice(
            LlmError::InvalidResponse("JSON des questions non conforme : champ absent".to_owned()),
            FailureContext::DigestRun,
            "nemo digest run",
        );
        // Ce n'est pas une défaillance du fournisseur : pas de conseil de profil, mais le conseil
        // d'un résultat refusé (voir `a_refused_result_names_what_to_relaunch`).
        assert!(invalid_content.is_empty(), "{invalid_content}");
        let transport = advice(
            LlmError::Transport("coupé".to_owned()),
            FailureContext::DigestRun,
            "nemo digest run",
        );
        assert!(transport.contains("nemo config providers test p"), "{transport}");
    }

    /// Chaque commande qui lance une génération IA affiche le conseil de reprise
    /// de sa propre commande. `digest run`, `digest resume` et `topics suggest` sont
    /// exercées de bout en bout (e2e) ; `questions generate` et `compact run`
    /// demandent un digest validé ou un document réel : leur branchement est lu ici,
    /// pour qu'un appel retiré ou un mauvais contexte fasse échouer un test.
    #[test]
    fn every_generation_command_wires_its_own_failure_advice() {
        let sites = [
            (
                include_str!("../dispatch/digest.rs"),
                "FailureContext::DigestRun",
                "\"nemo digest run\"",
            ),
            (include_str!("../dispatch/digest.rs"), "FailureContext::DigestResume", "&resume,"),
            (
                include_str!("../dispatch/questions.rs"),
                "FailureContext::Restart",
                "hints::questions_generate(&args.run)",
            ),
            (
                include_str!("../dispatch/topics.rs"),
                "FailureContext::Restart",
                "hints::topics_suggest(&session_reference)",
            ),
            (
                include_str!("../dispatch/compaction.rs"),
                "FailureContext::Compaction",
                "&resume.to_string()",
            ),
        ];
        for (source, context, resume) in sites {
            let wired = source.match_indices("emit_ai_failure_advice(").any(|(start, _)| {
                let call = &source[start..source.len().min(start + 400)];
                let call = call.split_once(")?;").map_or(call, |(call, _)| call);
                call.contains(context) && call.contains(resume)
            });
            assert!(wired, "aucun appel de emit_ai_failure_advice avec {context} et {resume}");
        }
    }
}
