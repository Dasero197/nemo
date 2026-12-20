//! `nemo config providers refresh` : relit la liste des modèles, teste les modèles
//! configurés, puis propose les mises à jour. Jamais automatique ; une valeur
//! choisie à la main n'est jamais remplacée.
use super::models::{
    capability_label, cost_sentence, discovery_error, outcome_label, outcome_status, plural,
};
use super::*;

use nemo_ai::{
    DiscoverySupport, DiscoveryTarget, FieldUpdate, ModelListing, ModelStatus, ModelSuggestion,
    ProbeCost, ProbeReport, ProfileRefresh, ProviderDiscovery, RefreshField, RetiredProfile,
    SuggestionReason, ValueSource, apply_refresh, plan_profile_refresh, suggest_models,
};

use crate::cli::hints::{self, KindTarget, ModelLimit, ProfileSource, ProviderTarget, Quota};

/// Profils d'un même compte : listés une seule fois.
struct Account {
    label: String,
    target: DiscoveryTarget,
    profiles: Vec<ProviderProfile>,
    listing: Option<ModelListing>,
    listing_error: Option<String>,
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
    /// La clé ne voit aucun modèle : rien n'est conclu disparu non plus.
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
    let selected = select_profiles(registry, &options)?;
    if selected.is_empty() {
        bail!("aucun profil à rafraîchir ; ajoute-en avec `nemo config providers add`");
    }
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
        let listed =
            ProviderDiscovery::new(account.target.clone()).map_err(anyhow::Error::from).and_then(
                |discovery| discovery.list_models().map_err(|error| discovery_error(error, owner)),
            );
        match listed {
            Ok(listing) => account.listing = Some(listing),
            Err(error) => account.listing_error = Some(error.to_string()),
        }
    }

    let mut notes: Vec<String> = Vec::new();
    let probes_run =
        !options.no_probe && confirm_probes(&accounts, json, no_interactive, yes, &mut notes)?;
    if probes_run {
        run_probes(&mut accounts, json)?;
    }

    let reports: Vec<AccountReport> =
        accounts.iter().map(|account| account_report(registry, account)).collect();
    let updates: usize = reports
        .iter()
        .flat_map(|report| &report.profiles)
        .map(|profile| profile.updates.len())
        .sum();
    let missing: Vec<String> = reports
        .iter()
        .flat_map(|report| &report.profiles)
        .filter(|profile| profile.missing)
        .map(|profile| profile.profile.clone())
        .collect();
    // Absents de la liste sans qu'un test le confirme : un nom différent suffit parfois.
    let unconfirmed: Vec<&str> = reports
        .iter()
        .flat_map(|report| &report.profiles)
        .filter(|profile| profile.missing && !profile.missing_confirmed)
        .map(|profile| profile.profile.as_str())
        .collect();
    let unconfirmed_note = if unconfirmed.is_empty() {
        String::new()
    } else {
        format!(
            " Aucun test ne confirme la disparition pour {} : vérifie le nom du modèle avec `nemo config providers models`.",
            unconfirmed.join(", ")
        )
    };
    if !json {
        emit_presentation(false, &refresh_presentation(&reports, &unreachable, probes_run))?;
    }

    let apply_updates = updates > 0
        && decide(
            yes,
            json,
            no_interactive,
            &format!("Appliquer {updates} mise{} à jour ?", plural(updates)),
        )?;
    let remove = !missing.is_empty()
        && (options.remove_missing
            || (can_ask(json, no_interactive)
                && prompt_yes_no(&format!(
                    "Retirer {} profil{} dont le modèle a disparu ({}) ?{unconfirmed_note} Leurs défauts et leurs places dans les chaînes de secours seront retirés.",
                    missing.len(),
                    plural(missing.len()),
                    missing.join(", ")
                ))?));
    if updates > 0 && !apply_updates {
        notes
            .push("Mises à jour non appliquées : relance avec --yes pour les accepter.".to_owned());
    }
    if !missing.is_empty() && !remove {
        notes.push(format!(
            "Profil{} au modèle disparu conservé{} : relance avec --remove-missing pour {} retirer.",
            plural(missing.len()),
            plural(missing.len()),
            if missing.len() > 1 { "les" } else { "le" }
        ));
    }

    let refreshed_at = Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    // Les réponses du réseau et de l'utilisateur sont acquises : les changements
    // s'appliquent en une transaction, sur le registre relu à jour.
    let (applied, failures, retired) = if apply_updates || remove {
        update_provider_registry(store, registry, |registry| {
            let mut applied: Vec<String> = Vec::new();
            let mut failures: Vec<(String, String)> = Vec::new();
            if apply_updates {
                for refresh in reports.iter().flat_map(|report| &report.profiles) {
                    if refresh.updates.is_empty() || (remove && refresh.missing) {
                        continue;
                    }
                    match apply_profile_updates(
                        registry,
                        &refresh.profile,
                        &refresh.updates,
                        &refreshed_at,
                    ) {
                        Ok(()) => applied.push(refresh.profile.clone()),
                        Err(error) => {
                            failures.push((refresh.profile.clone(), format!("{error:#}")));
                        }
                    }
                }
            }
            let mut retired: Vec<RetiredProfile> = Vec::new();
            if remove {
                for id in &missing {
                    match registry.retire_profile(id) {
                        Ok(profile) => retired.push(profile),
                        Err(error) => failures.push((id.clone(), error.to_string())),
                    }
                }
            }
            Ok((applied, failures, retired))
        })?
    } else {
        (Vec::new(), Vec::new(), Vec::new())
    };

    if json {
        return emit(
            true,
            &serde_json::json!({
                "status": "ok",
                "probes_run": probes_run,
                "accounts": reports,
                "unreachable": unreachable.iter().map(|(profile, error)| serde_json::json!({"profile": profile, "error": error})).collect::<Vec<_>>(),
                "applied_updates": applied,
                "retired": retired,
                "failures": failures.iter().map(|(profile, error)| serde_json::json!({"profile": profile, "error": error})).collect::<Vec<_>>(),
                "notes": notes,
            }),
        );
    }
    emit_presentation(false, &outcome_presentation(&applied, &retired, &failures, &notes))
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
        return options
            .profiles
            .iter()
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
    let accepted = prompt_yes_no("Lancer ces tests ?")?;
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
    prompt_yes_no(question)
}

fn apply_profile_updates(
    registry: &mut ProviderRegistry,
    id: &str,
    updates: &[FieldUpdate],
    refreshed_at: &str,
) -> Result<()> {
    let mut profile =
        registry.get(id).cloned().with_context(|| format!("profil `{id}` disparu"))?;
    apply_refresh(&mut profile, updates, refreshed_at)?;
    registry.upsert(profile)?;
    Ok(())
}

fn refresh_presentation(
    reports: &[AccountReport],
    unreachable: &[(String, String)],
    probes_run: bool,
) -> PresentationModel {
    let updates: usize = reports
        .iter()
        .flat_map(|report| &report.profiles)
        .map(|profile| profile.updates.len())
        .sum();
    let badge = if updates == 0 {
        PresentationBadge::success("à jour")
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
            presentation.add_paragraph(
                "La clé ne voit aucun modèle : aucun modèle n'est déclaré disparu. Vérifie les droits de la clé.",
            );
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

fn profiles_table(report: &AccountReport) -> PresentationTable {
    let mut table = PresentationTable::new(["Profil", "Modèle", "Statut", "Liste", "Tests"])
        .with_status_columns([2]);
    for profile in &report.profiles {
        let failed_probe =
            profile.probes.iter().any(|probe| outcome_status(&probe.outcome) == "Échec");
        let status = match profile.status {
            _ if profile.missing => "Échec",
            ModelStatus::Missing | ModelStatus::Retired => "Attention",
            _ if failed_probe => "Échec",
            ModelStatus::Deprecated => "Attention",
            ModelStatus::Listed => "OK",
            ModelStatus::Unknown => "—",
        };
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
    notes: &[String],
) -> PresentationModel {
    let badge = if !failures.is_empty() {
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
            format!("Profil retiré : {}", profile.id),
            if detail.is_empty() { "—".to_owned() } else { detail.join(" ; ") },
        );
    }
    for (profile, error) in failures {
        group.add(format!("Échec : {profile}"), error.clone());
    }
    if !group.pairs.is_empty() {
        presentation.add_key_values(group);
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
        RefreshField::MaxTokensPerMinute => "tokens par minute",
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
