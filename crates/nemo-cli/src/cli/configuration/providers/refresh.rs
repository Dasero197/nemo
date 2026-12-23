//! `nemo config providers refresh` : relit la liste des modèles, teste les modèles
//! configurés, puis propose les mises à jour. Jamais automatique ; une valeur
//! choisie à la main n'est jamais remplacée.
use super::models::{
    capability_label, cost_sentence, discovery_error, outcome_label, outcome_status, plural,
};
use super::*;

use nemo_ai::{
    DiscoveryError, DiscoverySupport, DiscoveryTarget, FieldUpdate, ModelListing, ModelStatus,
    ModelSuggestion, ProbeCost, ProbeReport, ProfileRefresh, ProviderDiscovery, RefreshApplyError,
    RefreshField, RetiredProfile, SuggestionReason, ValueSource, apply_refresh,
    plan_profile_refresh, suggest_models,
};

use crate::cli::hints::{self, KindTarget, ModelLimit, ProfileSource, ProviderTarget, Quota};

/// Profils d'un même compte : listés une seule fois.
struct Account {
    label: String,
    target: DiscoveryTarget,
    profiles: Vec<ProviderProfile>,
    listing: Option<ModelListing>,
    listing_error: Option<String>,
    /// La liste a échoué parce que le compte est hors d'atteinte (transport, clé
    /// refusée, redirection) : des tests y échoueraient de la même façon.
    listing_blocked: bool,
    probes: Vec<ProbeReport>,
}

/// Bilan présenté puis appliqué.
#[derive(Serialize)]
struct AccountReport {
    label: String,
    kind: ProviderKind,
    base_url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    listing_error: Option<String>,
    /// La liste est incomplète : un modèle absent n'est pas conclu disparu.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    listing_truncated: bool,
    /// Pourquoi la liste est incomplète.
    #[serde(skip_serializing_if = "Option::is_none")]
    listing_truncation: Option<nemo_ai::TruncationReason>,
    /// Un test a été redirigé : où corriger l'adresse.
    #[serde(skip)]
    redirect_note: Option<String>,
    /// Le fournisseur ne liste aucun modèle : rien n'est conclu disparu non plus.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    listing_empty: bool,
    profiles: Vec<ProfileRefresh>,
    suggestions: Vec<ModelSuggestion>,
    #[serde(skip)]
    connection: Option<String>,
    /// Ce qu'il faut pour rejouer la cible sans connexion : `--allow-insecure-http`
    /// et la variable de la clé, reprises du premier profil du compte.
    #[serde(skip)]
    allow_insecure_http: bool,
    #[serde(skip)]
    api_key_env: Option<String>,
}

pub(crate) struct RefreshOptions {
    pub(crate) connection: Option<String>,
    pub(crate) kind: Option<String>,
    pub(crate) profiles: Vec<String>,
    pub(crate) no_probe: bool,
    pub(crate) remove_missing: bool,
}

pub(crate) fn refresh_providers(
    registry: &mut ProviderRegistry,
    store: &AiConfigStore,
    json: bool,
    no_interactive: bool,
    yes: bool,
    options: RefreshOptions,
) -> Result<()> {
    let remote_was_served = crate::cli::configuration::remote_is_served();
    let selected = select_profiles(registry, &options)?;
    if selected.is_empty() {
        bail!("aucun profil à rafraîchir ; ajoute-en avec `nemo config providers add`");
    }
    let retry = crate::cli::hints::provider_refresh_selection(
        options.connection.as_deref(),
        options.kind.as_deref(),
        &options.profiles,
        options.no_probe,
    )
    .to_string();
    let mut unreachable: Vec<(String, String)> = Vec::new();
    let mut accounts: Vec<Account> = Vec::new();
    let resolver = store.credential_resolver();
    for profile in selected {
        let target = match DiscoveryTarget::from_profile(&profile, &resolver) {
            Ok(target) => target,
            Err(error) => {
                unreachable.push((
                    profile.id.clone(),
                    discovery_error(error, KeyOwner::Profile(registry, &profile)).to_string(),
                ));
                continue;
            }
        };
        match accounts.iter_mut().find(|account| account.target.same_account(&target)) {
            Some(account) => account.profiles.push(profile),
            None => accounts.push(Account {
                label: String::new(),
                target,
                profiles: vec![profile],
                listing: None,
                listing_error: None,
                listing_blocked: false,
                probes: Vec::new(),
            }),
        }
    }
    for account in &mut accounts {
        account.label = account_label(&account.profiles, account.target.kind());
        if !json {
            crate::nemo_eprintln!("Liste des modèles — {}…", account.label);
        }
        // Les profils d'un compte partagent adresse et clé : le premier dit où
        // les corriger.
        let owner = account
            .profiles
            .first()
            .map_or(KeyOwner::Given, |profile| KeyOwner::Profile(registry, profile));
        let listed = ProviderDiscovery::new(account.target.clone())
            .map_err(|error| (false, anyhow::Error::from(error)))
            .and_then(|discovery| {
                discovery
                    .list_models()
                    .map_err(|error| (listing_blocks_probes(&error), discovery_error(error, owner)))
            });
        match listed {
            Ok(listing) => account.listing = Some(listing),
            Err((blocked, error)) => {
                account.listing_blocked = blocked;
                account.listing_error = Some(error.to_string());
            }
        }
    }

    let mut notes: Vec<String> = Vec::new();
    let accepted =
        !options.no_probe && confirm_probes(&accounts, json, no_interactive, yes, &mut notes)?;
    let probes_run = probes_were_sent(accepted, &accounts);
    if probes_run {
        run_probes(&mut accounts, json)?;
    }

    let reports: Vec<AccountReport> =
        accounts.iter().map(|account| account_report(registry, account)).collect();
    let outcome_kind = RefreshReach::of(&reports, &unreachable);
    let updates: usize = reports
        .iter()
        .flat_map(|report| &report.profiles)
        .map(|profile| profile.updates.len())
        .sum();
    let candidates: Vec<RemovalCandidate> = reports
        .iter()
        .flat_map(|report| &report.profiles)
        .filter(|profile| profile.missing)
        .map(|refresh| RemovalCandidate::new(registry, refresh))
        .collect();
    if !json {
        emit_presentation(
            false,
            &refresh_presentation(&reports, &unreachable, probes_run, outcome_kind),
        )?;
    }

    let apply_updates = updates > 0
        && decide(
            yes,
            json,
            no_interactive,
            &format!("Appliquer {updates} mise{} à jour ?", plural(updates)),
        )?;
    let mut terminal = |question: &str| prompt_yes_no_or_cancel(question);
    let ask: Option<&mut YesNo<'_>> =
        if can_ask(json, no_interactive) { Some(&mut terminal) } else { None };
    let removals = decide_removals(&candidates, options.remove_missing, ask, &mut notes)?;
    if updates > 0 && !apply_updates {
        notes
            .push("Mises à jour non appliquées : relance avec --yes pour les accepter.".to_owned());
    }

    let refreshed_at = Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    // Les réponses du réseau et de l'utilisateur sont acquises : les changements
    // s'appliquent en une transaction, sur le registre relu à jour. Chaque profil
    // doit être encore celui qui a été lu ; sinon il est laissé tel quel.
    let seen: Vec<&ProviderProfile> =
        accounts.iter().flat_map(|account| &account.profiles).collect();
    let seen = |id: &str| seen.iter().copied().find(|profile| profile.id == id);
    let mut outcome = RefreshOutcome::default();
    if apply_updates || !removals.is_empty() {
        outcome = update_provider_registry(store, registry, |registry| {
            let mut outcome = RefreshOutcome::default();
            if apply_updates {
                for refresh in reports.iter().flat_map(|report| &report.profiles) {
                    if refresh.updates.is_empty() || removals.contains(&refresh.profile) {
                        continue;
                    }
                    let Some(seen) = seen(&refresh.profile) else { continue };
                    outcome.record(
                        &refresh.profile,
                        apply_profile_updates(registry, seen, &refresh.updates, &refreshed_at),
                    );
                }
            }
            for id in &removals {
                let Some(seen) = seen(id) else { continue };
                match registry.get(id) {
                    None => outcome.skipped.push(skipped_gone(id)),
                    Some(now) if now != seen => {
                        outcome.skipped.push(skipped_changed(id, "profil modifié"));
                    }
                    Some(_) => match registry.retire_profile(id) {
                        Ok(profile) => outcome.retired.push(profile),
                        Err(error) => outcome.failures.push((id.clone(), error.to_string())),
                    },
                }
            }
            Ok(outcome)
        })?;
    }
    let RefreshOutcome { applied, retired, failures, skipped } = outcome;

    if json {
        emit(
            true,
            &serde_json::json!({
                "status": outcome_kind.status(),
                "probes_run": probes_run,
                "accounts": reports,
                "unreachable": unreachable.iter().map(|(profile, error)| serde_json::json!({"profile": profile, "error": error})).collect::<Vec<_>>(),
                "applied_updates": applied,
                "retired": retired,
                "failures": failures.iter().map(|(profile, error)| serde_json::json!({"profile": profile, "error": error})).collect::<Vec<_>>(),
                "skipped": skipped,
                "notes": notes,
            }),
        )?;
    } else {
        emit_presentation(
            false,
            &outcome_presentation(&applied, &retired, &failures, &skipped, &notes),
        )?;
    }
    if !retired.is_empty()
        && let Some(note) = crate::cli::configuration::remote_unresolved_note(remote_was_served)
    {
        crate::nemo_eprintln!("{note}");
    }
    if outcome_kind == RefreshReach::Nothing {
        let reasons = if json {
            "raisons dans les champs `unreachable` et `listing_error` du JSON"
        } else {
            "raisons ci-dessus"
        };
        bail!(
            "aucun profil n'a pu être interrogé ({reasons}) ; corrige la cause puis relance `{retry}`"
        );
    }
    Ok(())
}

/// Ce que le rafraîchissement a pu lire chez les fournisseurs.
#[derive(Clone, Copy, PartialEq, Eq)]
enum RefreshReach {
    /// Tous les profils ont été interrogés et leur liste lue.
    Complete,
    /// Une partie des profils n'a pas pu être lue.
    Partial,
    /// Aucune liste n'a pu être lue.
    Nothing,
}

impl RefreshReach {
    fn of(reports: &[AccountReport], unreachable: &[(String, String)]) -> Self {
        let read = reports.iter().filter(|report| report.listing_error.is_none()).count();
        match (read, read < reports.len() || !unreachable.is_empty()) {
            (0, _) => Self::Nothing,
            (_, true) => Self::Partial,
            (_, false) => Self::Complete,
        }
    }

    const fn status(self) -> &'static str {
        match self {
            Self::Complete => "ok",
            Self::Partial | Self::Nothing => "incomplete",
        }
    }
}

/// Profil dont le modèle a disparu, et ce qui le prouve.
struct RemovalCandidate {
    profile: String,
    model: String,
    evidence: Option<RemovalEvidence>,
    /// Défauts et chaînes de secours qu'un retrait lui ferait quitter.
    roles: Option<String>,
}

/// Ce qui confirme une disparition ; sans preuve, le modèle manque seulement à
/// la liste.
#[derive(Clone, Copy)]
enum RemovalEvidence {
    /// La liste du fournisseur déclare le modèle retiré.
    Listing,
    /// Un test d'une capacité déclarée ne trouve plus le modèle.
    Probe,
}

impl RemovalCandidate {
    fn new(registry: &ProviderRegistry, refresh: &ProfileRefresh) -> Self {
        let evidence = match (refresh.missing_confirmed, refresh.status) {
            (false, _) => None,
            (true, ModelStatus::Retired) => Some(RemovalEvidence::Listing),
            (true, _) => Some(RemovalEvidence::Probe),
        };
        // Retrait simulé : il dit exactement ce que le profil quitterait.
        let roles = registry.clone().retire_profile(&refresh.profile).ok().and_then(|retired| {
            let mut roles = Vec::new();
            if !retired.cleared_defaults.is_empty() {
                let capabilities: Vec<&str> =
                    retired.cleared_defaults.iter().map(|capability| capability.as_str()).collect();
                roles.push(format!("le profil par défaut de {}", capabilities.join(", ")));
            }
            if !retired.pruned_fallbacks.is_empty() {
                roles.push(format!(
                    "dans la chaîne de secours de {}",
                    retired.pruned_fallbacks.join(", ")
                ));
            }
            (!roles.is_empty()).then(|| roles.join(" et "))
        });
        Self { profile: refresh.profile.clone(), model: refresh.model.clone(), evidence, roles }
    }

    fn question(&self) -> String {
        let (profile, model) = (&self.profile, &self.model);
        let finding = match self.evidence {
            Some(RemovalEvidence::Listing) => {
                format!("Le fournisseur déclare retiré le modèle `{model}` du profil `{profile}`.")
            }
            Some(RemovalEvidence::Probe) => format!(
                "Le modèle `{model}` du profil `{profile}` a disparu : absent de la liste, et un test ne le trouve plus."
            ),
            None => format!(
                "Le modèle `{model}` du profil `{profile}` n'apparaît plus dans la liste, mais aucun test ne confirme sa disparition (il peut être caché à cette clé ou renommé) ; vérifie avec `{}`.",
                hints::provider_model_search(profile, model)
            ),
        };
        let roles =
            self.roles.as_ref().map(|roles| format!(" Il est {roles}.")).unwrap_or_default();
        let question = if self.evidence.is_some() {
            format!("Retirer le profil `{profile}` ?")
        } else {
            format!("Retirer quand même `{profile}` ?")
        };
        format!("{finding}{roles} {question}")
    }
}

/// Question fermée posée à l'utilisateur : le terminal, ou un script en test.
type YesNo<'a> = dyn FnMut(&str) -> Result<bool> + 'a;

/// Profils à retirer. `--remove-missing` retire sans question ceux dont la
/// disparition est confirmée ; tout autre retrait demande l'accord de
/// l'utilisateur, profil par profil, et sans terminal le profil est gardé.
fn decide_removals(
    candidates: &[RemovalCandidate],
    remove_missing: bool,
    mut ask: Option<&mut YesNo<'_>>,
    notes: &mut Vec<String>,
) -> Result<Vec<String>> {
    let mut removals = Vec::new();
    let mut kept_confirmed: Vec<&str> = Vec::new();
    for candidate in candidates {
        let confirmed = candidate.evidence.is_some();
        if remove_missing && confirmed {
            removals.push(candidate.profile.clone());
            continue;
        }
        match ask.as_mut() {
            Some(ask) => {
                if ask(&candidate.question())? {
                    removals.push(candidate.profile.clone());
                }
            }
            None if confirmed => kept_confirmed.push(&candidate.profile),
            None => notes.push(format!(
                "`{}` conservé : disparition non confirmée ; pour le retirer : `{}`.",
                candidate.profile,
                hints::provider_remove(&candidate.profile)
            )),
        }
    }
    if !kept_confirmed.is_empty() {
        let count = kept_confirmed.len();
        notes.push(format!(
            "Profil{} au modèle disparu conservé{} ({}) : relance avec --remove-missing pour {} retirer.",
            plural(count),
            plural(count),
            kept_confirmed.join(", "),
            if count > 1 { "les" } else { "le" }
        ));
    }
    Ok(removals)
}

/// Ce que la transaction finale a fait de chaque intention.
#[derive(Default)]
struct RefreshOutcome {
    applied: Vec<String>,
    retired: Vec<RetiredProfile>,
    failures: Vec<(String, String)>,
    /// Profils changés ou retirés par une autre commande pendant le
    /// rafraîchissement : rien n'a été écrit pour eux.
    skipped: Vec<SkippedProfile>,
}

impl RefreshOutcome {
    fn record(&mut self, id: &str, result: Result<(), IntentError>) {
        match result {
            Ok(()) => self.applied.push(id.to_owned()),
            Err(IntentError::Stale(skipped)) => self.skipped.push(skipped),
            Err(IntentError::Failed(error)) => self.failures.push((id.to_owned(), error)),
        }
    }
}

/// Profil laissé tel quel parce qu'il a changé depuis sa lecture.
#[derive(Serialize)]
struct SkippedProfile {
    profile: String,
    message: String,
}

enum IntentError {
    Stale(SkippedProfile),
    Failed(String),
}

fn skipped_changed(id: &str, detail: &str) -> SkippedProfile {
    SkippedProfile {
        profile: id.to_owned(),
        message: format!(
            "`{id}` modifié par une autre commande pendant le rafraîchissement ({detail}) : rien n'a changé pour ce profil ; relance `{}`.",
            hints::provider_refresh_profile(id)
        ),
    }
}

fn skipped_gone(id: &str) -> SkippedProfile {
    SkippedProfile {
        profile: id.to_owned(),
        message: format!(
            "`{id}` retiré par une autre commande pendant le rafraîchissement : rien n'a changé pour ce profil."
        ),
    }
}

/// Une erreur de transport, de clé ou de redirection vaut pour tout le compte : un
/// test coûterait une requête (ou un délai) pour le même échec.
fn listing_blocks_probes(error: &DiscoveryError) -> bool {
    matches!(
        error,
        DiscoveryError::Transport(_)
            | DiscoveryError::Timeout
            | DiscoveryError::Unauthorized(_)
            | DiscoveryError::Redirect { .. }
    )
}

fn select_profiles(
    registry: &ProviderRegistry,
    options: &RefreshOptions,
) -> Result<Vec<ProviderProfile>> {
    if let Some(connection) = &options.connection {
        if registry.connection(connection).is_none() {
            bail!(connection_not_found(connection));
        }
        return Ok(registry.profiles_using(connection).into_iter().cloned().collect());
    }
    if let Some(kind) = &options.kind {
        let kind = crate::cli::commands::values::parse_provider_kind(kind)?;
        return Ok(registry
            .providers
            .iter()
            .filter(|profile| profile.kind == kind)
            .cloned()
            .collect());
    }
    if !options.profiles.is_empty() {
        let mut ids: Vec<&String> = Vec::new();
        for id in &options.profiles {
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
        return ids
            .into_iter()
            .map(|id| {
                registry
                    .get(id)
                    .cloned()
                    .with_context(|| format!("profil fournisseur `{id}` introuvable"))
            })
            .collect();
    }
    Ok(registry.providers.clone())
}

fn account_label(profiles: &[ProviderProfile], kind: ProviderKind) -> String {
    let ids: Vec<&str> = profiles.iter().map(|profile| profile.id.as_str()).collect();
    match profiles.first().and_then(|profile| profile.connection.as_deref()) {
        Some(connection) => format!("connexion {connection} ({})", kind.as_str()),
        None if ids.len() == 1 => format!("profil {} ({})", ids[0], kind.as_str()),
        None => format!("{} — {}", kind.as_str(), ids.join(", ")),
    }
}

/// Tests prévus pour un compte : un par modèle et par capacité (decision partage
/// le test de text_generation).
fn planned_probes(account: &Account) -> Vec<(String, AiCapability)> {
    if account.listing_blocked {
        return Vec::new();
    }
    let support = DiscoverySupport::for_kind(account.target.kind());
    let mut planned: Vec<(String, AiCapability)> = Vec::new();
    for profile in &account.profiles {
        for capability in &profile.capabilities {
            let probe = if *capability == AiCapability::Decision {
                AiCapability::TextGeneration
            } else {
                *capability
            };
            let entry = (profile.model.clone(), probe);
            if support.can_probe(probe) && !planned.contains(&entry) {
                planned.push(entry);
            }
        }
    }
    planned
}

/// Vrai seulement si au moins un test part : des tests acceptés mais tous bloqués
/// (listes refusées, aucun profil résolu) n'envoient rien.
fn probes_were_sent(accepted: bool, accounts: &[Account]) -> bool {
    accepted && accounts.iter().any(|account| !planned_probes(account).is_empty())
}

fn confirm_probes(
    accounts: &[Account],
    json: bool,
    no_interactive: bool,
    yes: bool,
    notes: &mut Vec<String>,
) -> Result<bool> {
    let costly: Vec<String> = accounts
        .iter()
        .filter_map(|account| {
            let support = DiscoverySupport::for_kind(account.target.kind());
            let requests = planned_probes(account).len();
            (requests > 0 && support.probe_cost != ProbeCost::LocalCompute).then(|| {
                format!("{} : {}", account.label, cost_sentence(support.probe_cost, requests))
            })
        })
        .collect();
    if costly.is_empty() || yes {
        return Ok(true);
    }
    if !can_ask(json, no_interactive) {
        notes.push(
            "Tests non lancés : ils coûtent des requêtes. Relance avec --yes pour accepter leur coût, ou --no-probe pour t'en passer."
                .to_owned(),
        );
        return Ok(false);
    }
    let mut announcement = PresentationModel::with_title("Tests des modèles configurés");
    announcement.add_list(PresentationList::bullet(costly));
    announcement.add_paragraph(
        "Sans test, Nemo relit seulement la liste des modèles (gratuit) : les quotas ne sont pas lus et un modèle absent n'est pas confirmé.",
    );
    emit_presentation(false, &announcement)?;
    let accepted = prompt_yes_no_or_cancel("Lancer ces tests ?")?;
    if !accepted {
        notes.push("Tests non lancés à ta demande.".to_owned());
    }
    Ok(accepted)
}

fn run_probes(accounts: &mut [Account], json: bool) -> Result<()> {
    for account in accounts {
        let planned = planned_probes(account);
        if planned.is_empty() {
            continue;
        }
        let discovery =
            ProviderDiscovery::new(account.target.clone()).map_err(anyhow::Error::from)?;
        for (model, capability) in planned {
            if !json {
                crate::nemo_eprintln!("Test de {model} ({})…", capability_label(capability));
            }
            let report = discovery.probe(&model, capability);
            if capability == AiCapability::TextGeneration {
                account
                    .probes
                    .push(ProbeReport { capability: AiCapability::Decision, ..report.clone() });
            }
            account.probes.push(report);
        }
    }
    Ok(())
}

fn account_report(registry: &ProviderRegistry, account: &Account) -> AccountReport {
    let mut profiles: Vec<ProfileRefresh> = account
        .profiles
        .iter()
        .map(|profile| {
            let mut refresh =
                plan_profile_refresh(profile, account.listing.as_ref(), &account.probes);
            // Un profil ne déclare que certaines capacités : seuls leurs tests le concernent.
            refresh.probes.retain(|report| profile.supports(report.capability));
            refresh
        })
        .collect();
    profiles.sort_by(|left, right| left.profile.cmp(&right.profile));
    let suggestions = account.listing.as_ref().map_or_else(Vec::new, |listing| {
        let refreshed: Vec<&ProviderProfile> = account.profiles.iter().collect();
        let others: Vec<&str> = registry
            .providers
            .iter()
            .filter(|profile| {
                profile.kind == account.target.kind()
                    && profile.effective_base_url() == account.target.base_url()
            })
            .map(|profile| profile.model.as_str())
            .collect();
        suggest_models(listing, &refreshed, &others)
    });
    AccountReport {
        label: account.label.clone(),
        kind: account.target.kind(),
        base_url: account.target.base_url().to_owned(),
        listing_error: account.listing_error.clone(),
        listing_truncated: account.listing.as_ref().is_some_and(|listing| listing.truncated),
        listing_truncation: account.listing.as_ref().and_then(|listing| listing.truncation),
        redirect_note: account.profiles.first().and_then(|profile| {
            account.probes.iter().find_map(|probe| {
                super::models::redirect_note(&probe.outcome, KeyOwner::Profile(registry, profile))
            })
        }),
        listing_empty: account.listing.as_ref().is_some_and(|listing| listing.models.is_empty()),
        profiles,
        suggestions,
        connection: account.profiles.first().and_then(|profile| profile.connection.clone()),
        allow_insecure_http: account.target.allow_insecure_http(),
        api_key_env: account.profiles.first().and_then(|profile| profile.credential_env.clone()),
    }
}

fn decide(yes: bool, json: bool, no_interactive: bool, question: &str) -> Result<bool> {
    if yes {
        return Ok(true);
    }
    if !can_ask(json, no_interactive) {
        return Ok(false);
    }
    prompt_yes_no_or_cancel(question)
}

/// Applique au profil relu les mises à jour préparées sur `seen`, s'il n'a pas
/// changé entre-temps.
fn apply_profile_updates(
    registry: &mut ProviderRegistry,
    seen: &ProviderProfile,
    updates: &[FieldUpdate],
    refreshed_at: &str,
) -> Result<(), IntentError> {
    let Some(mut profile) = registry.get(&seen.id).cloned() else {
        return Err(IntentError::Stale(skipped_gone(&seen.id)));
    };
    match apply_refresh(&mut profile, seen, updates, refreshed_at) {
        Ok(()) => {}
        Err(RefreshApplyError::Changed(detail)) => {
            return Err(IntentError::Stale(skipped_changed(&seen.id, detail)));
        }
        Err(RefreshApplyError::Invalid(error)) => {
            return Err(IntentError::Failed(error.to_string()));
        }
    }
    registry
        .upsert(profile)
        .map_err(|error| IntentError::Failed(crate::cli::support::typed_error_text(&error)))?;
    Ok(())
}

/// Liste vide : aucun modèle n'est conclu disparu, et la piste dépend du type
/// (un serveur local n'a ni clé ni droits).
fn empty_listing_note(kind: ProviderKind) -> String {
    let hint = super::models::empty_listing_hint(kind);
    let rights = if matches!(kind, ProviderKind::Ollama | ProviderKind::LlamaCpp) {
        ""
    } else {
        " Vérifie les droits de la clé."
    };
    format!("{hint} Aucun modèle n'est déclaré disparu.{rights}")
}

fn refresh_presentation(
    reports: &[AccountReport],
    unreachable: &[(String, String)],
    probes_run: bool,
    reach: RefreshReach,
) -> PresentationModel {
    let updates: usize = reports
        .iter()
        .flat_map(|report| &report.profiles)
        .map(|profile| profile.updates.len())
        .sum();
    let badge = if reach == RefreshReach::Nothing {
        PresentationBadge::error("aucun profil interrogé")
    } else if reach == RefreshReach::Partial {
        PresentationBadge::warning("lecture incomplète")
    } else if updates == 0 {
        let profiles = || reports.iter().flat_map(|report| &report.profiles);
        if profiles().any(|profile| profile.missing) {
            PresentationBadge::warning("modèle disparu")
        } else if profiles().any(has_failed_probe) {
            PresentationBadge::warning("tests en échec")
        } else if profiles().any(|profile| row_status(profile) == "Attention") {
            PresentationBadge::warning("modèle à surveiller")
        } else {
            PresentationBadge::success("à jour")
        }
    } else {
        PresentationBadge::info(format!(
            "{updates} mise{} à jour proposée{}",
            plural(updates),
            plural(updates)
        ))
    };
    let mut presentation =
        PresentationModel::with_title("Rafraîchissement des fournisseurs").with_badge(badge);
    if !probes_run {
        presentation.add_paragraph("Liste relue sans test : aucun quota lu, aucun coût.");
    }
    for report in reports {
        presentation.add_heading(report.label.clone());
        if let Some(error) = &report.listing_error {
            presentation.add_paragraph(format!("Liste indisponible : {error}"));
        }
        if let Some(reason) = report.listing_truncation {
            presentation.add_paragraph(format!(
                "Liste incomplète ({reason}) : aucun modèle n'est déclaré disparu."
            ));
        } else if report.listing_empty {
            presentation.add_paragraph(empty_listing_note(report.kind));
        }
        presentation.add_table(profiles_table(report));
        if let Some(note) = &report.redirect_note {
            presentation.add_paragraph(note.clone());
        }
        add_updates(&mut presentation, report);
        add_manual_values(&mut presentation, report);
        add_suggestions(&mut presentation, report);
    }
    if !unreachable.is_empty() {
        presentation.add_heading("Profils non interrogés");
        let mut table = PresentationTable::new(["Profil", "Raison"]);
        for (profile, error) in unreachable {
            table.add_row([profile.clone(), error.clone()]);
        }
        presentation.add_table(table);
    }
    presentation
}

fn has_failed_probe(profile: &ProfileRefresh) -> bool {
    profile.probes.iter().any(|probe| outcome_status(&probe.outcome) == "Échec")
}

/// Statut d'une ligne du tableau, repris par le badge du rapport.
fn row_status(profile: &ProfileRefresh) -> &'static str {
    match profile.status {
        _ if profile.missing => "Échec",
        ModelStatus::Missing | ModelStatus::Retired => "Attention",
        _ if has_failed_probe(profile) => "Échec",
        ModelStatus::Deprecated => "Attention",
        ModelStatus::Listed => "OK",
        ModelStatus::Unknown => "—",
    }
}

fn profiles_table(report: &AccountReport) -> PresentationTable {
    let mut table = PresentationTable::new(["Profil", "Modèle", "Statut", "Liste", "Tests"])
        .with_status_columns([2]);
    for profile in &report.profiles {
        let status = row_status(profile);
        let listing = match profile.status {
            ModelStatus::Listed => "listé",
            ModelStatus::Deprecated => "arrêt annoncé",
            ModelStatus::Retired => "retiré par le fournisseur",
            ModelStatus::Missing if profile.missing && !profile.missing_confirmed => {
                "absent de la liste, aucun test ne le confirme"
            }
            ModelStatus::Missing => "absent de la liste",
            ModelStatus::Unknown if report.listing_truncated => "liste incomplète",
            ModelStatus::Unknown if report.listing_empty => "liste vide",
            ModelStatus::Unknown => "liste indisponible",
        };
        let tests = if profile.probes.is_empty() {
            "—".to_owned()
        } else {
            profile
                .probes
                .iter()
                .map(|probe| {
                    format!(
                        "{} : {}",
                        capability_label(probe.capability),
                        outcome_label(report.kind, &probe.outcome)
                    )
                })
                .collect::<Vec<_>>()
                .join(" ; ")
        };
        table.add_row([
            profile.profile.clone(),
            profile.model.clone(),
            status.to_owned(),
            listing.to_owned(),
            tests,
        ]);
    }
    table
}

fn add_updates(presentation: &mut PresentationModel, report: &AccountReport) {
    let rows: Vec<(&str, &FieldUpdate)> = report
        .profiles
        .iter()
        .flat_map(|profile| {
            profile.updates.iter().map(move |update| (profile.profile.as_str(), update))
        })
        .collect();
    if rows.is_empty() {
        return;
    }
    let mut table = PresentationTable::new(["Profil", "Réglage", "Actuel", "Proposé", "Source"]);
    for (profile, update) in rows {
        table.add_row([
            profile.to_owned(),
            field_label(update.field).to_owned(),
            update.current.map_or_else(|| "—".to_owned(), |value| value.to_string()),
            update.proposed.to_string(),
            source_label(update.source).to_owned(),
        ]);
    }
    presentation.add_paragraph(
        "Mises à jour proposées (réglages vides ou écrits par un rafraîchissement) :",
    );
    presentation.add_table(table);
}

fn add_manual_values(presentation: &mut PresentationModel, report: &AccountReport) {
    let mut table =
        PresentationTable::new(["Profil", "Réglage", "Ta valeur", "Fournisseur", "Pour l'adopter"]);
    let mut any = false;
    for profile in &report.profiles {
        for value in &profile.manual {
            any = true;
            table.add_row([
                profile.profile.clone(),
                field_label(value.field).to_owned(),
                value.current.to_string(),
                value.published.to_string(),
                format!("`{}`", adopt_command(&profile.profile, value.field, value.published)),
            ]);
        }
    }
    if any {
        presentation.add_paragraph("Valeurs choisies à la main, conservées :");
        presentation.add_table(table);
    }
}

fn add_suggestions(presentation: &mut PresentationModel, report: &AccountReport) {
    if report.suggestions.is_empty() {
        return;
    }
    let mut table =
        PresentationTable::new(["Modèle", "Pour", "Pourquoi", "Contexte", "Sortie max"]);
    // Un même modèle proposé pour plusieurs profils n'occupe qu'une ligne.
    let mut models: Vec<&ModelSuggestion> = Vec::new();
    for suggestion in &report.suggestions {
        if !models.iter().any(|known| known.model == suggestion.model) {
            models.push(suggestion);
        }
    }
    for model in models {
        let same: Vec<&ModelSuggestion> =
            report.suggestions.iter().filter(|other| other.model == model.model).collect();
        let mut reasons: Vec<String> = Vec::new();
        for reason in same.iter().flat_map(|suggestion| suggestion.reasons.iter().map(reason_label))
        {
            if !reasons.contains(&reason) {
                reasons.push(reason);
            }
        }
        table.add_row([
            model.model.clone(),
            same.iter()
                .map(|suggestion| suggestion.replaces.as_str())
                .collect::<Vec<_>>()
                .join(", "),
            reasons.join(", "),
            model.context_tokens.map_or_else(|| "?".to_owned(), |tokens| tokens.to_string()),
            model.output_tokens.map_or_else(|| "?".to_owned(), |tokens| tokens.to_string()),
        ]);
    }
    presentation.add_paragraph("Modèles à envisager, d'après ce que publie le fournisseur :");
    presentation.add_table(table);
    let example = &report.suggestions[0].model;
    let (target, source) = match report.connection.as_deref() {
        Some(connection) => {
            (ProviderTarget::Connection(connection), ProfileSource::Connection(connection))
        }
        None => {
            let target = KindTarget {
                kind: report.kind.as_str(),
                base_url: (report.base_url != report.kind.default_base_url())
                    .then_some(report.base_url.as_str()),
                allow_insecure_http: report.allow_insecure_http,
                api_key_env: report.api_key_env.as_deref(),
            };
            (ProviderTarget::Kind(target), ProfileSource::Kind(target))
        }
    };
    presentation.add_list(PresentationList::bullet([
        format!("L'essayer : `{}`", hints::provider_test(target, example)),
        format!("L'adopter : `{}`", hints::provider_add(None, source, Some(example), false)),
    ]));
}

fn outcome_presentation(
    applied: &[String],
    retired: &[RetiredProfile],
    failures: &[(String, String)],
    skipped: &[SkippedProfile],
    notes: &[String],
) -> PresentationModel {
    let badge = if !failures.is_empty() || !skipped.is_empty() {
        PresentationBadge::warning("partiel")
    } else if applied.is_empty() && retired.is_empty() {
        PresentationBadge::muted("rien de changé")
    } else {
        PresentationBadge::success("OK")
    };
    let mut presentation = PresentationModel::with_title("Résultat").with_badge(badge);
    let mut group = KeyValueGroup::new();
    if !applied.is_empty() {
        group.add("Profils mis à jour", applied.join(", "));
    }
    for profile in retired {
        let mut detail = Vec::new();
        if !profile.cleared_defaults.is_empty() {
            detail.push(format!(
                "défaut retiré : {}",
                profile
                    .cleared_defaults
                    .iter()
                    .map(|capability| capability.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        if !profile.pruned_fallbacks.is_empty() {
            detail.push(format!("retiré des secours de {}", profile.pruned_fallbacks.join(", ")));
        }
        group.add(
            "Profil retiré",
            if detail.is_empty() {
                profile.id.clone()
            } else {
                format!("{} ({})", profile.id, detail.join(" ; "))
            },
        );
    }
    for (profile, error) in failures {
        group.add("Échec", format!("{profile} : {error}"));
    }
    if !group.pairs.is_empty() {
        presentation.add_key_values(group);
    }
    for skipped in skipped {
        presentation.add_paragraph(skipped.message.clone());
    }
    for note in notes {
        presentation.add_paragraph(note.clone());
    }
    if retired.iter().any(|profile| !profile.cleared_defaults.is_empty()) {
        presentation.add_paragraph(
            "Choisis un nouveau défaut avec `nemo config providers defaults set <capacité> <profil>`.",
        );
    }
    presentation
}

fn field_label(field: RefreshField) -> &'static str {
    match field {
        RefreshField::MaxContextTokens => "fenêtre de contexte",
        RefreshField::MaxSupportedOutputTokens => "sortie max",
        RefreshField::MaxRequestsPerMinute => "requêtes par minute",
        RefreshField::MaxTokensPerMinute => "jetons par minute",
        RefreshField::MaxRequestsPerDay => "requêtes par jour",
    }
}

fn source_label(source: ValueSource) -> &'static str {
    match source {
        ValueSource::Listing => "liste des modèles",
        ValueSource::ResponseHeaders => "en-têtes d'une réponse",
        ValueSource::QuotaRefusal => "quota cité par un refus",
    }
}

fn adopt_command(profile: &str, field: RefreshField, value: u64) -> hints::NemoCommand {
    let limit = |limit| hints::provider_set_model_limits(profile, &[(limit, Some(value))]);
    let quota = |quota| hints::provider_set_runtime(profile, &[(quota, Some(value))]);
    match field {
        RefreshField::MaxContextTokens => limit(ModelLimit::ContextTokens),
        RefreshField::MaxSupportedOutputTokens => limit(ModelLimit::OutputTokens),
        RefreshField::MaxRequestsPerMinute => quota(Quota::RequestsPerMinute),
        RefreshField::MaxTokensPerMinute => quota(Quota::TokensPerMinute),
        RefreshField::MaxRequestsPerDay => quota(Quota::RequestsPerDay),
    }
}

fn reason_label(reason: &SuggestionReason) -> String {
    match reason {
        SuggestionReason::CurrentMissing => "le modèle actuel a disparu".to_owned(),
        SuggestionReason::CurrentRetired => "le modèle actuel est retiré".to_owned(),
        SuggestionReason::CurrentDeprecated => "arrêt annoncé du modèle actuel".to_owned(),
        SuggestionReason::LargerContext { current, candidate } => {
            format!("fenêtre {candidate} au lieu de {current}")
        }
        SuggestionReason::LargerOutput { current, candidate } => {
            format!("sortie {candidate} au lieu de {current}")
        }
        SuggestionReason::Newer => "publié plus récemment".to_owned(),
        SuggestionReason::Free => "gratuit".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn account_for(profile: ProviderProfile, blocked: bool) -> Result<Account> {
        let target = DiscoveryTarget::with_credential(
            ProviderKind::OpenAiCompatible,
            Some("http://127.0.0.1:9/v1".to_owned()),
            false,
            Some("sk-test".to_owned()),
        )?;
        Ok(Account {
            label: "test".to_owned(),
            target,
            profiles: vec![profile],
            listing: None,
            listing_error: blocked.then(|| "injoignable".to_owned()),
            listing_blocked: blocked,
            probes: Vec::new(),
        })
    }

    #[test]
    fn an_account_whose_listing_is_out_of_reach_gets_no_probe() -> Result<()> {
        let profile =
            ProviderProfile::new("p".to_owned(), ProviderKind::OpenAiCompatible, "m1".to_owned());
        assert!(!planned_probes(&account_for(profile.clone(), false)?).is_empty());
        assert!(planned_probes(&account_for(profile, true)?).is_empty());
        assert!(listing_blocks_probes(&DiscoveryError::Transport("x".to_owned())));
        assert!(listing_blocks_probes(&DiscoveryError::Timeout));
        assert!(listing_blocks_probes(&DiscoveryError::Unauthorized(401)));
        assert!(listing_blocks_probes(&DiscoveryError::Unauthorized(400)));
        assert!(!listing_blocks_probes(&DiscoveryError::Http {
            status: 404,
            message: String::new()
        }));
        Ok(())
    }

    #[test]
    fn accepted_probes_that_are_all_blocked_are_not_reported_as_run() -> Result<()> {
        let profile =
            ProviderProfile::new("p".to_owned(), ProviderKind::OpenAiCompatible, "m1".to_owned());
        let open = account_for(profile.clone(), false)?;
        let blocked = account_for(profile.clone(), true)?;
        assert!(probes_were_sent(true, &[account_for(profile, true)?, open]));
        assert!(!probes_were_sent(true, &[blocked]));
        assert!(!probes_were_sent(true, &[]));
        assert!(!probes_were_sent(
            false,
            &[account_for(
                ProviderProfile::new(
                    "q".to_owned(),
                    ProviderKind::OpenAiCompatible,
                    "m1".to_owned()
                ),
                false
            )?]
        ));
        Ok(())
    }

    #[test]
    fn the_outcome_block_keeps_one_colon_per_line() {
        let retired = RetiredProfile {
            id: "gp2".to_owned(),
            cleared_defaults: Vec::new(),
            pruned_fallbacks: Vec::new(),
        };
        let failures = vec![("gp3".to_owned(), "refusé".to_owned())];
        let model = outcome_presentation(&[], &[retired], &failures, &[], &[]);
        let pairs: Vec<(String, String)> = model
            .sections
            .iter()
            .filter_map(|section| match section {
                nemo_core::presentation::PresentationSection::KeyValues(group) => Some(group),
                _ => None,
            })
            .flat_map(|group| group.pairs.iter().map(|p| (p.key.clone(), p.value.clone())))
            .collect();
        assert_eq!(
            pairs,
            [
                ("Profil retiré".to_owned(), "gp2".to_owned()),
                ("Échec".to_owned(), "gp3 : refusé".to_owned()),
            ]
        );
    }

    #[test]
    fn a_repeated_profile_is_selected_once() -> Result<()> {
        let mut registry = ProviderRegistry::default();
        for id in ["p1", "p2"] {
            registry.providers.push(ProviderProfile::new(
                id.to_owned(),
                ProviderKind::Ollama,
                "m".to_owned(),
            ));
        }
        let options = RefreshOptions {
            connection: None,
            kind: None,
            profiles: ["p2", "p1", "p2"].map(str::to_owned).to_vec(),
            no_probe: true,
            remove_missing: false,
        };
        let selected = select_profiles(&registry, &options)?;
        let ids: Vec<&str> = selected.iter().map(|profile| profile.id.as_str()).collect();
        assert_eq!(ids, ["p2", "p1"]);
        Ok(())
    }

    fn candidate(profile: &str, evidence: Option<RemovalEvidence>) -> RemovalCandidate {
        RemovalCandidate {
            profile: profile.to_owned(),
            model: format!("{profile}-model"),
            evidence,
            roles: None,
        }
    }

    fn candidates() -> Vec<RemovalCandidate> {
        vec![
            candidate("retired", Some(RemovalEvidence::Listing)),
            candidate("gone", Some(RemovalEvidence::Probe)),
            candidate("hidden", None),
        ]
    }

    #[test]
    fn an_empty_local_listing_never_blames_a_key() {
        let ollama = empty_listing_note(ProviderKind::Ollama);
        assert!(ollama.contains("ollama pull"), "{ollama}");
        assert!(!ollama.contains("clé"), "{ollama}");
        assert!(!empty_listing_note(ProviderKind::LlamaCpp).contains("clé"));
        let cloud = empty_listing_note(ProviderKind::Gemini);
        assert!(cloud.contains("pour cette clé"), "{cloud}");
        assert!(cloud.ends_with("Vérifie les droits de la clé."), "{cloud}");
    }

    #[test]
    fn remove_missing_removes_only_confirmed_disappearances_without_a_terminal() -> Result<()> {
        let mut notes = Vec::new();
        let removals = decide_removals(&candidates(), true, None, &mut notes)?;
        assert_eq!(removals, ["retired", "gone"]);
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert!(notes[0].contains("`hidden` conservé : disparition non confirmée"), "{notes:?}");
        assert!(notes[0].contains("`nemo config providers remove hidden`"), "{notes:?}");
        Ok(())
    }

    #[test]
    fn without_remove_missing_nothing_is_removed_and_each_kept_profile_is_named() -> Result<()> {
        let mut notes = Vec::new();
        let removals = decide_removals(&candidates(), false, None, &mut notes)?;
        assert!(removals.is_empty());
        assert!(
            notes
                .iter()
                .any(|note| note.contains("(retired, gone) : relance avec --remove-missing"))
        );
        assert!(notes.iter().any(|note| note.contains("`hidden` conservé")));
        Ok(())
    }

    #[test]
    fn a_terminal_gets_one_question_per_profile() -> Result<()> {
        let mut asked: Vec<String> = Vec::new();
        let mut answers = [true, false, true].into_iter();
        let mut script = |question: &str| {
            asked.push(question.to_owned());
            Ok(answers.next().unwrap_or(false))
        };
        let mut notes = Vec::new();
        let removals = decide_removals(&candidates(), false, Some(&mut script), &mut notes)?;
        assert_eq!(removals, ["retired", "hidden"]);
        assert!(notes.is_empty(), "un refus est une réponse : {notes:?}");
        assert_eq!(asked.len(), 3);
        assert!(asked[0].starts_with("Le fournisseur déclare retiré le modèle `retired-model`"));
        assert!(asked[0].ends_with("Retirer le profil `retired` ?"), "{}", asked[0]);
        assert!(asked[1].contains("un test ne le trouve plus"), "{}", asked[1]);
        assert!(asked[2].contains("aucun test ne confirme sa disparition"), "{}", asked[2]);
        assert!(
            asked[2]
                .contains("`nemo config providers models --profile hidden --search hidden-model`"),
            "{}",
            asked[2]
        );
        assert!(asked[2].ends_with("Retirer quand même `hidden` ?"), "{}", asked[2]);

        // Avec --remove-missing, seule la disparition non confirmée est demandée.
        let mut asked = 0;
        let mut refuse = |_: &str| {
            asked += 1;
            Ok(false)
        };
        let removals = decide_removals(&candidates(), true, Some(&mut refuse), &mut notes)?;
        assert_eq!(removals, ["retired", "gone"]);
        assert_eq!(asked, 1);
        Ok(())
    }

    #[test]
    fn the_question_names_the_defaults_and_chains_the_profile_would_leave() -> Result<()> {
        let mut registry = ProviderRegistry::default();
        registry.upsert(ProviderProfile::new(
            "old".to_owned(),
            ProviderKind::Gemini,
            "old-model".to_owned(),
        ))?;
        let mut main =
            ProviderProfile::new("main".to_owned(), ProviderKind::Gemini, "flash".to_owned());
        main.fallback_profiles = vec!["old".to_owned()];
        registry.upsert(main)?;
        registry.default_providers.insert(AiCapability::TextGeneration, "old".to_owned());
        let refresh = ProfileRefresh {
            profile: "old".to_owned(),
            model: "old-model".to_owned(),
            status: ModelStatus::Missing,
            probes: Vec::new(),
            updates: Vec::new(),
            manual: Vec::new(),
            missing: true,
            missing_confirmed: true,
        };
        let question = RemovalCandidate::new(&registry, &refresh).question();
        assert!(
            question.contains(
                "Il est le profil par défaut de text_generation et dans la chaîne de secours de main. Retirer le profil `old` ?"
            ),
            "{question}"
        );
        assert!(registry.get("old").is_some(), "la question ne retire rien");
        Ok(())
    }

    #[test]
    fn the_badge_is_not_green_when_a_model_is_gone_or_its_test_failed() {
        let row = |missing: bool| ProfileRefresh {
            profile: "p".to_owned(),
            model: "m".to_owned(),
            status: if missing { ModelStatus::Missing } else { ModelStatus::Listed },
            probes: Vec::new(),
            updates: Vec::new(),
            manual: Vec::new(),
            missing,
            missing_confirmed: missing,
        };
        let report = |profile: ProfileRefresh| AccountReport {
            label: "a".to_owned(),
            kind: ProviderKind::OpenAiCompatible,
            base_url: "http://127.0.0.1:9/v1".to_owned(),
            listing_error: None,
            listing_truncated: false,
            listing_truncation: None,
            redirect_note: None,
            listing_empty: false,
            profiles: vec![profile],
            suggestions: Vec::new(),
            connection: None,
            allow_insecure_http: false,
            api_key_env: None,
        };
        let badge = |profile| {
            refresh_presentation(&[report(profile)], &[], true, RefreshReach::Complete)
                .badge
                .map(|badge| badge.label)
        };
        assert_eq!(badge(row(false)).as_deref(), Some("à jour"));
        assert_eq!(badge(row(true)).as_deref(), Some("modèle disparu"));

        let mut failed = row(false);
        failed.probes.push(ProbeReport {
            model: "m".to_owned(),
            capability: AiCapability::TextGeneration,
            outcome: nemo_ai::ProbeOutcome::NotFound,
            rate_limits: Default::default(),
            elapsed_ms: 0,
        });
        assert_eq!(badge(failed).as_deref(), Some("tests en échec"));
        for status in [ModelStatus::Retired, ModelStatus::Deprecated] {
            let mut watched = row(false);
            watched.status = status;
            assert_eq!(badge(watched).as_deref(), Some("modèle à surveiller"));
        }
    }
}
