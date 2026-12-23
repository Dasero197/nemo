//! Découverte des modèles : `nemo config providers models` et `nemo config providers test`.
//!
//! Les deux commandes s'appuient sur la stratégie de découverte de `nemo-ai` propre
//! à chaque type de fournisseur ; elles n'enregistrent rien.
use super::*;

use crate::cli::hints::NemoCommand;
use nemo_ai::{
    DiscoveredModel, DiscoveryError, DiscoverySupport, DiscoveryTarget, Evidence, ModelListing,
    ObservedRateLimits, ProbeCost, ProbeOutcome, ProbeReport, ProviderDiscovery, QuotaWindow,
    RateLimitReporting, StoredCredentialResolver, Support,
};

use crate::cli::hints::{self, KindTarget, ProfileSource, ProviderTarget, Quota};

/// Fournisseur résolu : cible de découverte et origine affichée.
pub(crate) struct ResolvedTarget {
    pub(crate) target: DiscoveryTarget,
    /// « connexion google », « profil gemini-flash » ou le type seul.
    pub(crate) label: String,
    /// Profil d'origine, pour proposer de reporter ce qui a été observé.
    pub(crate) profile: Option<ProviderProfile>,
    /// Connexion d'origine, quand la cible en vient.
    pub(crate) connection: Option<String>,
}

impl ResolvedTarget {
    /// Ce qui tient l'adresse et la clé de la cible.
    fn owner<'a>(&'a self, registry: &'a ProviderRegistry) -> KeyOwner<'a> {
        if let Some(profile) = &self.profile {
            return KeyOwner::Profile(registry, profile);
        }
        self.connection
            .as_deref()
            .and_then(|id| registry.connection(id))
            .map_or(KeyOwner::Given, KeyOwner::Connection)
    }

    fn json(&self) -> serde_json::Value {
        serde_json::json!({
            "kind": self.target.kind(),
            "base_url": self.target.base_url(),
            "owner": self.target.owner(),
            "label": self.label,
            "profile": self.profile.as_ref().map(|profile| profile.id.clone()),
            "connection": self.connection,
        })
    }
}

/// Résout la cible : une connexion, un profil, ou un type sans rien enregistrer.
pub(crate) fn resolve_discovery_target(
    resolver: &StoredCredentialResolver,
    registry: &ProviderRegistry,
    args: &ProviderTargetArgs,
    profile_id: Option<&str>,
    json: bool,
    no_interactive: bool,
) -> Result<ResolvedTarget> {
    if let Some(id) = profile_id.or(args.profile.as_deref()) {
        let profile = registry
            .get(id)
            .with_context(|| format!("profil fournisseur `{id}` introuvable"))?
            .clone();
        let target = DiscoveryTarget::from_profile(&profile, resolver)
            .map_err(|error| discovery_error(error, KeyOwner::Profile(registry, &profile)))?;
        return Ok(ResolvedTarget {
            target,
            label: format!("profil {} ({})", profile.id, profile.kind.as_str()),
            connection: profile.connection.clone(),
            profile: Some(profile),
        });
    }
    if let Some(id) = args.connection.as_deref() {
        let connection = registry.connection(id).with_context(|| connection_not_found(id))?;
        let target = DiscoveryTarget::from_connection(resolver, connection)
            .map_err(|error| discovery_error(error, KeyOwner::Connection(connection)))?;
        return Ok(ResolvedTarget {
            target,
            label: format!("connexion {} ({})", connection.id, connection.kind.as_str()),
            profile: None,
            connection: Some(connection.id.clone()),
        });
    }
    let Some(kind) = args.kind.as_deref() else {
        bail!(
            "précise le fournisseur : un profil, --connection <id> ou --kind <type> \
             (voir `nemo config providers connections list`)"
        );
    };
    let kind = crate::cli::commands::values::parse_provider_kind(kind)?;
    let base_url = args.base_url.clone();
    let target = match args.api_key_env.as_deref() {
        Some(variable) => {
            DiscoveryTarget::from_environment(kind, base_url, args.allow_insecure_http, variable)
        }
        None => {
            let credential = if kind.requires_api_credential() && can_ask(json, no_interactive) {
                let Some(credential) = prompt_masked_credential(
                    &mut crate::cli::prompter::Terminal,
                    || "relance avec `--api-key-env <VARIABLE>` pour lire la clé dans une variable d'environnement".to_owned(),
                )?
                else {
                    // Le conseil de relance vient d'être affiché : le message ne le répète pas.
                    bail!("la découverte des modèles ne peut pas continuer sans clé");
                };
                Some(credential)
            } else {
                None
            };
            DiscoveryTarget::with_credential(kind, base_url, args.allow_insecure_http, credential)
        }
    }
    .map_err(|error| discovery_error(error, KeyOwner::Given))?;
    Ok(ResolvedTarget { target, label: kind.as_str().to_owned(), profile: None, connection: None })
}

/// D'où vient la clé d'une découverte : l'aide d'une erreur en dépend.
#[derive(Clone, Copy)]
pub(crate) enum KeyOwner<'a> {
    /// Clé passée par --api-key-env ou saisie, ou service sans clé.
    Given,
    Profile(&'a ProviderRegistry, &'a ProviderProfile),
    Connection(&'a ProviderConnection),
}

impl KeyOwner<'_> {
    /// Commande qui enregistre la clé ; un profil rattaché lit celle de sa connexion.
    fn set_credential(self) -> Option<NemoCommand> {
        match self {
            Self::Given => None,
            Self::Profile(_, profile) => Some(match profile.connection.as_deref() {
                Some(connection) => hints::connection_set_credential(connection),
                None => hints::profile_set_credential(&profile.id),
            }),
            Self::Connection(connection) => Some(hints::connection_set_credential(&connection.id)),
        }
    }

    /// Commandes de la clé : l'enregistrer, ou garder l'ancienne pour l'adresse actuelle.
    fn key_commands(self) -> Option<(NemoCommand, NemoCommand)> {
        match self {
            Self::Given => None,
            Self::Profile(_, profile) => Some(profile_key_commands(profile)),
            Self::Connection(connection) => Some(connection_key_commands(&connection.id)),
        }
    }

    /// Où corriger une adresse : la connexion d'un profil rattaché, le profil,
    /// ou l'option passée.
    pub(crate) fn address_fix(self) -> String {
        let connection_fix = |id: &str, kind: ProviderKind| {
            format!(
                "corrige l'adresse de la connexion : `{}`",
                hints::connection_add(hints::ConnectionSpec {
                    id,
                    kind: kind.as_str(),
                    address: hints::ConnectionAddress::Placeholder,
                    allow_insecure_http: false,
                    api_key_env: None,
                })
            )
        };
        match self {
            Self::Given => "corrige --base-url".to_owned(),
            Self::Profile(_, profile) => match profile.connection.as_deref() {
                Some(connection) => connection_fix(connection, profile.kind),
                None => format!(
                    "corrige l'adresse du profil : `{}`",
                    hints::provider_readdress(&profile.id, profile.kind.as_str(), &profile.model)
                ),
            },
            Self::Connection(connection) => connection_fix(&connection.id, connection.kind),
        }
    }

    /// Comment autoriser HTTP : l'option passée, ou la connexion qui porte l'adresse.
    fn insecure_http_fix(self) -> Option<String> {
        let connection_fix = |id: &str, kind: ProviderKind| {
            format!(
                " ; pour autoriser HTTP sur un serveur de confiance (trafic non chiffré) : `{}`",
                hints::connection_add(hints::ConnectionSpec {
                    id,
                    kind: kind.as_str(),
                    address: hints::ConnectionAddress::Placeholder,
                    allow_insecure_http: true,
                    api_key_env: None,
                })
            )
        };
        match self {
            Self::Given => Some(format!(" ; {}", crate::cli::insecure_http_flag_fix())),
            Self::Profile(_, profile) => Some(match profile.connection.as_deref() {
                Some(id) => connection_fix(id, profile.kind),
                None => format!(
                    " ; pour autoriser HTTP sur un serveur de confiance (trafic non chiffré) : `{}`",
                    hints::provider_allow_insecure_http(
                        &profile.id,
                        profile.kind.as_str(),
                        &profile.model
                    )
                ),
            }),
            Self::Connection(connection) => Some(connection_fix(&connection.id, connection.kind)),
        }
    }

    /// Variable d'environnement qui remplace un trousseau injoignable.
    fn environment_advice(self) -> Option<String> {
        match self {
            Self::Given => None,
            Self::Profile(registry, profile) => Some(environment_key_advice(registry, profile)),
            Self::Connection(connection) => Some(connection_environment_key_advice(connection)),
        }
    }
}

/// Message d'erreur avec la commande qui corrige le problème, sans jamais citer la clé.
pub(crate) fn discovery_error(error: DiscoveryError, owner: KeyOwner<'_>) -> anyhow::Error {
    let hint = match &error {
        DiscoveryError::MissingCredential(_) => match owner.set_credential() {
            Some(command) => format!(" ; enregistre la clé avec `{command}`"),
            None => " ; passe --api-key-env <VARIABLE>, ou lance la commande dans un terminal pour saisir la clé".to_owned(),
        },
        DiscoveryError::CredentialStore(store) if store.failure().is_unreachable() => {
            owner.environment_advice().map(|advice| format!(" ; {advice}")).unwrap_or_default()
        }
        DiscoveryError::CredentialBoundElsewhere { .. } => owner
            .key_commands()
            .map(|commands| format!(" ; {}", bound_elsewhere_advice(commands)))
            .unwrap_or_default(),
        DiscoveryError::Unauthorized(_) => {
            " ; vérifie que la clé est valide et active sur la page du fournisseur".to_owned()
        }
        DiscoveryError::Http { status: 404, .. } => {
            " ; vérifie l'adresse du fournisseur : elle ne sert pas la liste des modèles".to_owned()
        }
        DiscoveryError::Transport(_) => {
            " ; vérifie l'adresse et que le service est lancé et joignable".to_owned()
        }
        DiscoveryError::Timeout => {
            " ; réessaie, ou vérifie que le service n'est pas surchargé".to_owned()
        }
        DiscoveryError::Redirect { .. } => format!(" ; {}", owner.address_fix()),
        DiscoveryError::InvalidVariableName => {
            " ; passe à --api-key-env le nom de la variable, par exemple --api-key-env GEMINI_API_KEY"
                .to_owned()
        }
        DiscoveryError::MissingVariable(_) => {
            " ; exporte-la avant de lancer la commande, ou omets --api-key-env pour saisir la clé dans un terminal".to_owned()
        }
        DiscoveryError::InsecureHttp => owner.insecure_http_fix().unwrap_or_default(),
        _ => String::new(),
    };
    anyhow::anyhow!("{error}{hint}")
}

/// Ce qu'il faut corriger quand un test a été redirigé.
pub(crate) fn redirect_note(outcome: &ProbeOutcome, owner: KeyOwner<'_>) -> Option<String> {
    matches!(outcome, ProbeOutcome::Redirected { .. })
        .then(|| format!("Adresse à corriger : {}.", owner.address_fix()))
}

pub(crate) fn list_provider_models(
    resolver: &StoredCredentialResolver,
    registry: &ProviderRegistry,
    json: bool,
    no_interactive: bool,
    target: &ProviderTargetArgs,
    capability: Option<String>,
    search: Option<String>,
) -> Result<()> {
    let capability = capability.as_deref().map(parse_capability).transpose()?;
    let resolved =
        resolve_discovery_target(resolver, registry, target, None, json, no_interactive)?;
    let discovery = ProviderDiscovery::new(resolved.target.clone()).map_err(anyhow::Error::from)?;
    let listing = discovery
        .list_models()
        .map_err(|error| discovery_error(error, resolved.owner(registry)))?;
    let total = listing.models.len();
    let needle = search.as_deref().map(str::to_lowercase);
    let models: Vec<&DiscoveredModel> = listing
        .models
        .iter()
        .filter(|model| {
            capability.is_none_or(|capability| model.evidence(capability) != Evidence::Denied)
        })
        .filter(|model| {
            needle.as_deref().is_none_or(|needle| model.id.to_lowercase().contains(needle))
        })
        .collect();
    let support = discovery.support();
    if json {
        return emit(
            true,
            &serde_json::json!({
                "status": "ok",
                "target": resolved.json(),
                "support": support,
                "total": total,
                "truncated": listing.truncated,
                "truncation": listing.truncation,
                "ignored": listing.ignored,
                "details_skipped": listing.details_skipped,
                "details_budget_reached": listing.details_budget_reached,
                "models": models,
            }),
        );
    }
    let badge = format!("{} modèle{}", models.len(), plural(models.len()));
    let mut presentation = PresentationModel::with_title(format!("Modèles — {}", resolved.label))
        .with_badge(PresentationBadge::info(badge));
    presentation.add_key_values(support_key_values(&resolved, &support, total, models.len()));
    if models.is_empty() {
        presentation.add_paragraph(if total == 0 {
            empty_listing_hint(resolved.target.kind())
        } else {
            "Aucun modèle ne correspond aux filtres demandés.".to_owned()
        });
        add_listing_notes(&mut presentation, &listing);
        return emit_presentation(false, &presentation);
    }
    presentation.add_table(models_table(registry, &resolved, &listing, &models));
    presentation.add_paragraph(
        "oui : annoncé par le fournisseur · non : exclu · ? : non publié, à vérifier par un test.",
    );
    if models.iter().any(|model| model.context_is_maximum) {
        presentation.add_paragraph(
            "≤ : fenêtre maximale du modèle. Le serveur réserve la mémoire de la fenêtre déclarée dans le profil : choisis-la avec `nemo config providers set-model-limits`.",
        );
    }
    add_listing_notes(&mut presentation, &listing);
    let example = models.first().map_or("<modèle>", |model| model.id.as_str());
    let mut next_steps = vec![
        format!("Tester un modèle : `{}`", test_command(&resolved, example)),
        format!(
            "Créer un profil : `{}`",
            hints::provider_add(
                None,
                resolved.connection.as_deref().map_or_else(
                    || ProfileSource::Kind(kind_target(&resolved.target)),
                    ProfileSource::Connection
                ),
                None,
                false
            )
        ),
    ];
    if models.len() > 30 {
        next_steps
            .push("Réduire la liste : `--capability <capacité>` ou `--search <texte>`".to_owned());
    }
    presentation.add_list(PresentationList::bullet(next_steps));
    emit_presentation(false, &presentation)
}

fn support_key_values(
    resolved: &ResolvedTarget,
    support: &DiscoverySupport,
    total: usize,
    shown: usize,
) -> KeyValueGroup {
    let mut group = KeyValueGroup::new();
    group.add("Type", resolved.target.kind().as_str());
    group.add("Adresse", resolved.target.base_url());
    group.add(
        "Modèles",
        if shown == total { total.to_string() } else { format!("{shown} affichés sur {total}") },
    );
    group.add("Limites publiées", support_label(support.states_limits));
    group.add("Capacités publiées", support_label(support.states_capabilities));
    group.add("Quotas", rate_limit_reporting_label(support.rate_limits));
    if let Some(page) = &support.rate_limits_page {
        group.add("Page des quotas", page.clone());
    }
    group
}

fn support_label(support: Support) -> &'static str {
    match support {
        Support::Always => "oui",
        Support::Sometimes => "selon le service ou la version",
        Support::Never => "non (identifiants seulement)",
    }
}

fn rate_limit_reporting_label(reporting: RateLimitReporting) -> &'static str {
    match reporting {
        RateLimitReporting::HeadersPerMinute => "annoncés à chaque réponse : un test les lit",
        RateLimitReporting::HeadersUnqualified => {
            "parfois annoncés, fenêtre propre au service : à confirmer sur sa page"
        }
        RateLimitReporting::QuotaErrors => "non publiés : consulte la page des quotas du compte",
        RateLimitReporting::NotApplicable => "aucun (serveur local)",
    }
}

/// Ce que la liste ne montre pas : une suite non lue, des entrées écartées.
fn add_listing_notes(presentation: &mut PresentationModel, listing: &ModelListing) {
    if let Some(reason) = listing.truncation {
        presentation.add_paragraph(format!(
            "Liste incomplète ({reason}) : certains modèles n'y figurent peut-être pas."
        ));
    }
    if listing.ignored > 0 {
        presentation.add_paragraph(format!(
            "{} entrée{} ignorée{} (identifiant invalide).",
            listing.ignored,
            plural(listing.ignored),
            plural(listing.ignored)
        ));
    }
    let skipped = listing.details_skipped;
    if skipped > 0 {
        let models = format!("{skipped} modèle{}", plural(skipped));
        presentation.add_paragraph(if listing.details_budget_reached {
            format!(
                "Détails non lus pour {models} (délai de {} s atteint) : ils restent listés, fenêtre et capacités à vérifier ; relance `models` pour les compléter.",
                nemo_config::defaults().ai.discovery.local_details_budget_seconds
            )
        } else {
            format!(
                "Détails non lus pour {models} (Nemo en lit 500 au plus) : ils restent listés, fenêtre et capacités à vérifier."
            )
        });
    }
}

pub(super) fn empty_listing_hint(kind: ProviderKind) -> String {
    match kind {
        ProviderKind::Ollama => {
            "Aucun modèle installé : télécharge-en un avec `ollama pull <modèle>`.".to_owned()
        }
        ProviderKind::LlamaCpp => {
            "Aucun modèle servi : lance llama-server avec un modèle GGUF.".to_owned()
        }
        _ => "Le fournisseur ne liste aucun modèle pour cette clé.".to_owned(),
    }
}

fn models_table(
    registry: &ProviderRegistry,
    resolved: &ResolvedTarget,
    listing: &ModelListing,
    models: &[&DiscoveredModel],
) -> PresentationTable {
    let mut table = PresentationTable::new([
        "Modèle",
        "Contexte",
        "Sortie max",
        "Texte JSON",
        "Embeddings",
        "Transcription",
        "Notes",
        "Profils",
    ]);
    for model in models {
        let profiles: Vec<&str> = registry
            .providers
            .iter()
            .filter(|profile| {
                profile.kind == listing.kind
                    && profile.model == model.id
                    && profile.effective_base_url() == resolved.target.base_url()
            })
            .map(|profile| profile.id.as_str())
            .collect();
        table.add_row([
            model.id.clone(),
            listed_window(model),
            if model.evidence(AiCapability::TextGeneration) == Evidence::Denied {
                "—".to_owned()
            } else {
                model.output_tokens.map_or_else(|| "?".to_owned(), |tokens| tokens.to_string())
            },
            evidence_label(model.evidence(AiCapability::TextGeneration)).to_owned(),
            evidence_label(model.evidence(AiCapability::Embeddings)).to_owned(),
            evidence_label(model.evidence(AiCapability::Transcription)).to_owned(),
            model_notes(model),
            if profiles.is_empty() { "—".to_owned() } else { profiles.join(", ") },
        ]);
    }
    table
}

fn evidence_label(evidence: Evidence) -> &'static str {
    match evidence {
        Evidence::Stated => "oui",
        Evidence::Denied => "non",
        Evidence::Unknown => "?",
    }
}

/// Fenêtre publiée ; « ≤ » marque un maximum que le serveur ne sert pas d'office
/// (Ollama réserve la fenêtre que le profil demande).
pub(crate) fn listed_window(model: &DiscoveredModel) -> String {
    match model.context_tokens {
        None => "?".to_owned(),
        Some(tokens) if model.context_is_maximum => format!("≤ {tokens}"),
        Some(tokens) => tokens.to_string(),
    }
}

pub(crate) fn model_notes(model: &DiscoveredModel) -> String {
    let mut notes = Vec::new();
    if model.is_retired() {
        notes.push("retiré".to_owned());
    } else if model.is_deprecated() {
        notes.push("arrêt annoncé".to_owned());
    }
    if model.free == Some(true) {
        notes.push("gratuit".to_owned());
    }
    if model.thinking == Some(true) {
        notes.push("réflexion".to_owned());
    }
    if model.input_modalities.iter().any(|modality| modality == "image") {
        notes.push("images".to_owned());
    }
    if model.input_modalities.iter().any(|modality| modality == "audio") {
        notes.push("audio".to_owned());
    }
    if model.structured_output == Some(true) {
        notes.push("JSON natif".to_owned());
    }
    if notes.is_empty() { "—".to_owned() } else { notes.join(", ") }
}

fn test_command(resolved: &ResolvedTarget, model: &str) -> hints::NemoCommand {
    let target = match (&resolved.profile, &resolved.connection) {
        (Some(profile), _) => ProviderTarget::Profile(&profile.id),
        (None, Some(connection)) => ProviderTarget::Connection(connection),
        (None, None) => ProviderTarget::Kind(kind_target(&resolved.target)),
    };
    hints::provider_test(target, model)
}

/// Le type et l'adresse d'une cible passée par `--kind` ; la variable de la clé,
/// absente de la cible, reste à la main du lecteur.
fn kind_target(target: &DiscoveryTarget) -> KindTarget<'_> {
    let kind = target.kind();
    KindTarget {
        kind: kind.as_str(),
        base_url: (target.base_url() != kind.default_base_url()).then_some(target.base_url()),
        allow_insecure_http: target.allow_insecure_http(),
        api_key_env: None,
    }
}

/// Un test prévu : un modèle et les capacités couvertes par une seule requête.
struct PlannedProbe {
    model: String,
    /// Capacité envoyée au fournisseur.
    probe: AiCapability,
    /// Capacités rapportées par ce test (`decision` partage le test de génération).
    reported: Vec<AiCapability>,
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn test_provider_models(
    resolver: &StoredCredentialResolver,
    registry: &ProviderRegistry,
    json: bool,
    no_interactive: bool,
    id: Option<String>,
    target: &ProviderTargetArgs,
    models: Vec<String>,
    capabilities: Vec<String>,
    yes: bool,
) -> Result<()> {
    let resolved =
        resolve_discovery_target(resolver, registry, target, id.as_deref(), json, no_interactive)?;
    let models = if models.is_empty() {
        match &resolved.profile {
            Some(profile) => vec![profile.model.clone()],
            None => bail!(
                "précise le modèle à tester avec --model (voir `nemo config providers models`)"
            ),
        }
    } else {
        models
    };
    let mut requested: Vec<AiCapability> = capabilities
        .iter()
        .map(|capability| parse_capability(capability))
        .collect::<Result<_>>()?;
    if requested.is_empty() {
        requested = resolved.profile.as_ref().map_or_else(
            || vec![AiCapability::TextGeneration],
            |profile| profile.capabilities.clone(),
        );
    }
    let plan = plan_probes(&models, &requested);
    let discovery = ProviderDiscovery::new(resolved.target.clone()).map_err(anyhow::Error::from)?;
    let support = discovery.support();
    let requests = plan.iter().filter(|probe| support.can_probe(probe.probe)).count();
    let cost = cost_sentence(support.probe_cost, requests);
    if requests > 0 && support.probe_cost != ProbeCost::LocalCompute && !yes {
        if !can_ask(json, no_interactive) {
            bail!("{cost} Confirmation requise : relance avec --yes pour accepter ce coût.");
        }
        let mut announcement = PresentationModel::with_title(format!("Test — {}", resolved.label));
        announcement.add_paragraph(cost.clone());
        emit_presentation(false, &announcement)?;
        if !prompt_yes_no("Lancer le test ?")? {
            crate::nemo_println!("Test annulé : aucune requête envoyée.");
            return Ok(());
        }
    } else if !json && requests > 0 {
        crate::nemo_eprintln!("{cost}");
    }
    let mut reports = Vec::new();
    for probe in &plan {
        if !json && support.can_probe(probe.probe) {
            crate::nemo_eprintln!("Test de {} ({})…", probe.model, capability_label(probe.probe));
        }
        let report = discovery.probe(&probe.model, probe.probe);
        for capability in &probe.reported {
            reports.push(ProbeReport { capability: *capability, ..report.clone() });
        }
    }
    if json {
        return emit(
            true,
            &serde_json::json!({
                "status": "ok",
                "target": resolved.json(),
                "cost": { "kind": support.probe_cost, "requests": requests },
                "reports": reports,
            }),
        );
    }
    let mut presentation = probe_presentation(&resolved, &support, &reports);
    if let Some(note) =
        reports.iter().find_map(|report| redirect_note(&report.outcome, resolved.owner(registry)))
    {
        presentation.add_paragraph(note);
    }
    emit_presentation(false, &presentation)
}

fn plan_probes(models: &[String], capabilities: &[AiCapability]) -> Vec<PlannedProbe> {
    let mut plan: Vec<PlannedProbe> = Vec::new();
    for model in models {
        for capability in capabilities {
            let probe = if *capability == AiCapability::Decision {
                AiCapability::TextGeneration
            } else {
                *capability
            };
            match plan.iter_mut().find(|planned| planned.model == *model && planned.probe == probe)
            {
                Some(planned) if !planned.reported.contains(capability) => {
                    planned.reported.push(*capability);
                }
                Some(_) => {}
                None => plan.push(PlannedProbe {
                    model: model.clone(),
                    probe,
                    reported: vec![*capability],
                }),
            }
        }
    }
    plan
}

pub(crate) fn cost_sentence(cost: ProbeCost, requests: usize) -> String {
    let count = format!("{requests} requête{}", plural(requests));
    match cost {
        ProbeCost::DailyQuota => format!(
            "Ce test envoie {count}, décomptée{} du quota journalier de chaque modèle testé.",
            plural(requests)
        ),
        ProbeCost::Billed => format!(
            "Ce test envoie {count} facturée{} au tarif du modèle : quelques dizaines de jetons{}, jusqu'à {} jetons de sortie pour un modèle qui raisonne.",
            plural(requests),
            if requests > 1 { " chacune" } else { "" },
            nemo_ai::PROBE_MAX_OUTPUT_TOKENS
        ),
        ProbeCost::ServiceDependent => format!(
            "Ce test envoie {count} : gratuite{0}, décomptée{0} d'un quota ou facturée{0} selon le service.",
            plural(requests)
        ),
        ProbeCost::LocalCompute => format!(
            "Ce test envoie {count} au serveur local, sans coût ; le premier appel charge le modèle en mémoire."
        ),
    }
}

fn probe_presentation(
    resolved: &ResolvedTarget,
    support: &DiscoverySupport,
    reports: &[ProbeReport],
) -> PresentationModel {
    let available = reports.iter().filter(|report| report.outcome.is_available()).count();
    let badge = if available == reports.len() {
        PresentationBadge::success(format!("{available}/{} OK", reports.len()))
    } else if available == 0 {
        PresentationBadge::error(format!("{available}/{} OK", reports.len()))
    } else {
        PresentationBadge::warning(format!("{available}/{} OK", reports.len()))
    };
    let mut presentation =
        PresentationModel::with_title(format!("Test — {}", resolved.label)).with_badge(badge);
    let mut table = PresentationTable::new(["Modèle", "Capacité", "Statut", "Résultat", "Durée"])
        .with_status_columns([2]);
    for report in reports {
        table.add_row([
            report.model.clone(),
            capability_label(report.capability).to_owned(),
            outcome_status(&report.outcome).to_owned(),
            outcome_label(resolved.target.kind(), &report.outcome),
            format!(
                "{} s",
                crate::cli::handlers::format_decimal(report.elapsed_ms as f64 / 1_000.0)
            ),
        ]);
    }
    presentation.add_table(table);

    let mut observed: Vec<(&str, &ObservedRateLimits)> = Vec::new();
    for report in reports {
        if !report.rate_limits.is_empty()
            && !observed.iter().any(|(model, _)| *model == report.model)
        {
            observed.push((&report.model, &report.rate_limits));
        }
    }
    if !observed.is_empty() {
        presentation.add_heading("Quotas annoncés par le fournisseur");
        let mut limits = PresentationTable::new(["Modèle", "Limite", "Valeur"]);
        for (model, rate_limits) in &observed {
            for (label, value) in rate_limit_rows(rate_limits) {
                limits.add_row([(*model).to_owned(), label.to_owned(), value]);
            }
        }
        presentation.add_table(limits);
        if let Some(profile) = &resolved.profile {
            presentation.add_paragraph(format!(
                "Pour que Nemo respecte ces limites : `{}`.",
                hints::provider_set_runtime(&profile.id, &Quota::ALL.map(|quota| (quota, None)))
            ));
        }
    }
    match support.rate_limits {
        RateLimitReporting::QuotaErrors | RateLimitReporting::HeadersUnqualified => {
            let page = support.rate_limits_page.as_deref().map_or_else(
                || "la page des quotas du service".to_owned(),
                |page| format!("<{page}>"),
            );
            presentation.add_paragraph(format!(
                "Ce fournisseur ne publie pas tous ses quotas dans ses réponses : relève-les sur {page}, \
                 puis reporte-les avec `nemo config providers set-runtime`."
            ));
        }
        RateLimitReporting::HeadersPerMinute | RateLimitReporting::NotApplicable => {}
    }
    presentation
}

fn rate_limit_rows(limits: &ObservedRateLimits) -> Vec<(&'static str, String)> {
    let free = if limits.free_tier == Some(true) { " (offre gratuite)" } else { "" };
    [
        ("Requêtes par minute", limits.requests_per_minute),
        ("Tokens par minute", limits.tokens_per_minute),
        ("Tokens d'entrée par minute", limits.input_tokens_per_minute),
        ("Tokens de sortie par minute", limits.output_tokens_per_minute),
        ("Requêtes par jour", limits.requests_per_day),
        ("Tokens par jour", limits.tokens_per_day),
        ("Requêtes (fenêtre du service)", limits.unqualified_requests_limit),
        ("Tokens (fenêtre du service)", limits.unqualified_tokens_limit),
    ]
    .into_iter()
    .filter_map(|(label, value)| value.map(|value| (label, format!("{value}{free}"))))
    .collect()
}

pub(crate) fn outcome_status(outcome: &ProbeOutcome) -> &'static str {
    match outcome {
        ProbeOutcome::Available { .. } => "OK",
        ProbeOutcome::QuotaExhausted { .. } | ProbeOutcome::Unavailable { .. } => "Attention",
        ProbeOutcome::Unsupported => "—",
        ProbeOutcome::InvalidOutput
        | ProbeOutcome::NotInPlan
        | ProbeOutcome::Unauthorized { .. }
        | ProbeOutcome::NotFound
        | ProbeOutcome::RouteOrModelNotFound { .. }
        | ProbeOutcome::Redirected { .. }
        | ProbeOutcome::Rejected { .. } => "Échec",
    }
}

pub(crate) fn outcome_label(kind: ProviderKind, outcome: &ProbeOutcome) -> String {
    match outcome {
        ProbeOutcome::Available { embedding_dimensions: Some(dimensions) } => {
            format!("disponible (vecteurs de {dimensions} dimensions)")
        }
        ProbeOutcome::Available { embedding_dimensions: None } => "disponible".to_owned(),
        ProbeOutcome::InvalidOutput => {
            "répond, mais pas dans le format attendu par Nemo".to_owned()
        }
        ProbeOutcome::QuotaExhausted { limit, window, retry_after_seconds } => {
            let mut label = "accessible, quota épuisé pour le moment".to_owned();
            if let Some(limit) = limit {
                let window = match window {
                    Some(QuotaWindow::Day) => " par jour",
                    Some(QuotaWindow::Minute) => " par minute",
                    None => "",
                };
                label.push_str(&format!(" (limite {limit}{window})"));
            }
            if let Some(seconds) = retry_after_seconds {
                label.push_str(&format!(" ; réessayer dans {seconds} s"));
            }
            label
        }
        ProbeOutcome::NotInPlan => {
            "hors de l'offre du compte (quota nul ou crédit épuisé)".to_owned()
        }
        ProbeOutcome::Unauthorized { http_status: 0 } => "clé absente".to_owned(),
        ProbeOutcome::Unauthorized { http_status } => {
            format!("clé refusée (HTTP {http_status})")
        }
        ProbeOutcome::NotFound => match kind {
            ProviderKind::Ollama => {
                "modèle absent de ce serveur (installe-le avec `ollama pull <modèle>`)".to_owned()
            }
            ProviderKind::LlamaCpp => "modèle absent de ce serveur".to_owned(),
            ProviderKind::Anthropic
            | ProviderKind::Gemini
            | ProviderKind::OpenAi
            | ProviderKind::OpenAiCompatible => "modèle introuvable avec cette clé".to_owned(),
        },
        ProbeOutcome::RouteOrModelNotFound { route } => {
            format!("introuvable : ce service ne sert pas `{route}`, ou ne connaît pas ce modèle")
        }
        ProbeOutcome::Redirected { http_status, location } => {
            nemo_ai::redirect_message(*http_status, location.as_deref())
        }
        ProbeOutcome::Rejected { http_status, code } => {
            let mut label = if *http_status == 0 {
                "requête refusée par Nemo".to_owned()
            } else {
                format!("requête refusée (HTTP {http_status})")
            };
            if let Some(code) = code {
                label.push_str(&format!(", code {code}"));
            }
            label
        }
        ProbeOutcome::Unavailable { detail, .. } => format!("indisponible : {detail}"),
        ProbeOutcome::Unsupported => "non testable avec ce protocole".to_owned(),
    }
}

pub(super) fn capability_label(capability: AiCapability) -> &'static str {
    match capability {
        AiCapability::TextGeneration => "texte (JSON)",
        AiCapability::Decision => "décision (JSON)",
        AiCapability::Transcription => "transcription",
        AiCapability::Embeddings => "embeddings",
    }
}

pub(super) fn plural(count: usize) -> &'static str {
    if count > 1 { "s" } else { "" }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_listing_timeout_is_not_an_unreachable_provider() {
        let message = discovery_error(DiscoveryError::Timeout, KeyOwner::Given).to_string();
        assert!(message.contains("n'a pas répondu dans le délai"), "{message}");
        assert!(message.contains("n'est pas surchargé"), "{message}");
        assert!(!message.contains("injoignable"), "{message}");
    }

    use nemo_ai::{
        DiscoveryError, DiscoveryTarget, ProviderConnection, ProviderKind, ProviderProfile,
        ProviderRegistry,
    };

    use super::{KeyOwner, cost_sentence, discovery_error};

    #[test]
    fn the_billed_cost_says_each_only_for_several_requests() {
        let one = cost_sentence(nemo_ai::ProbeCost::Billed, 1);
        assert!(one.contains("1 requête facturée"), "{one}");
        assert!(!one.contains("chacune"), "{one}");
        let several = cost_sentence(nemo_ai::ProbeCost::Billed, 3);
        assert!(
            several.contains("3 requêtes facturées") && several.contains("chacune"),
            "{several}"
        );
    }

    /// Une redirection se corrige là où l'adresse est tenue : la connexion d'un
    /// profil rattaché, le profil lui-même, ou l'option passée.
    #[test]
    fn a_redirect_names_the_address_to_fix_for_its_owner() -> Result<(), Box<dyn std::error::Error>>
    {
        let mut registry = ProviderRegistry::default();
        let mut router =
            ProviderConnection::new("router".to_owned(), ProviderKind::OpenAiCompatible);
        router.base_url = Some("https://router.example/v1".to_owned());
        registry.upsert_connection(router)?;
        let mut attached = ProviderProfile::new(
            "attached".to_owned(),
            ProviderKind::OpenAiCompatible,
            "m".to_owned(),
        );
        attached.base_url = Some("https://router.example/v1".to_owned());
        registry.upsert(attached)?;
        registry.attach_connection("attached", "router")?;
        let mut alone = ProviderProfile::new(
            "alone".to_owned(),
            ProviderKind::OpenAiCompatible,
            "m2".to_owned(),
        );
        alone.base_url = Some("https://alone.example/v1".to_owned());
        registry.upsert(alone)?;
        let redirect = || DiscoveryError::Redirect {
            status: 301,
            location: Some("https://elsewhere.example/v1".to_owned()),
        };
        let message = |owner: KeyOwner<'_>| discovery_error(redirect(), owner).to_string();
        let attached = registry.get("attached").ok_or("profil rattaché")?;
        let alone = registry.get("alone").ok_or("profil seul")?;
        let connection = registry.connection("router").ok_or("connexion")?;

        let through_profile = message(KeyOwner::Profile(&registry, attached));
        assert!(
            through_profile.contains("connections add router --kind openai-compatible --base-url"),
            "{through_profile}"
        );
        assert_eq!(through_profile, message(KeyOwner::Connection(connection)));
        let own = message(KeyOwner::Profile(&registry, alone));
        assert!(
            own.contains("providers add alone --kind openai-compatible --model m2 --base-url"),
            "{own}"
        );
        let given = message(KeyOwner::Given);
        assert!(given.ends_with("corrige --base-url"), "{given}");
        for text in [&through_profile, &own, &given] {
            assert!(
                text.starts_with(
                    "redirection refusée (HTTP 301 vers https://elsewhere.example/v1)"
                )
            );
        }
        Ok(())
    }

    #[test]
    fn insecure_http_refusal_names_the_fix_of_the_command() -> Result<(), Box<dyn std::error::Error>>
    {
        let refused = || {
            DiscoveryTarget::with_credential(
                ProviderKind::OpenAiCompatible,
                Some("http://llm.home.arpa/v1".to_owned()),
                false,
                None,
            )
            .map(|_| ())
        };
        let given = discovery_error(refused().err().ok_or("refus attendu")?, KeyOwner::Given);
        let given = format!("{given:#}");
        assert!(given.contains("--allow-insecure-http"), "{given}");
        let connection = ProviderConnection::new("lan".to_owned(), ProviderKind::OpenAiCompatible);
        let stored = discovery_error(
            refused().err().ok_or("refus attendu")?,
            KeyOwner::Connection(&connection),
        )
        .to_string();
        assert!(
            stored.contains("connections add lan --kind openai-compatible --base-url")
                && stored.contains("--allow-insecure-http"),
            "{stored}"
        );
        let mut registry = ProviderRegistry::default();
        registry.upsert(ProviderProfile::new(
            "alone".to_owned(),
            ProviderKind::OpenAiCompatible,
            "m2".to_owned(),
        ))?;
        let alone = registry.get("alone").ok_or("profil seul")?;
        let own = discovery_error(
            refused().err().ok_or("refus attendu")?,
            KeyOwner::Profile(&registry, alone),
        )
        .to_string();
        assert!(
            own.contains("providers add alone --kind openai-compatible --model m2 --base-url")
                && own.contains("--allow-insecure-http"),
            "{own}"
        );
        Ok(())
    }
}
