//! Section IA du setup guidé : accès, connexion et clé, liste des modèles du
//! compte, test facultatif au coût annoncé, puis profil par défaut.
//!
//! Chaque étape est celle d'une commande existante : `connections add`,
//! `connections set-credential`, `models`, `test`, `add` et `refresh`. Nemo ne
//! tient aucun classement des modèles : la liste suit ce que le fournisseur
//! publie, et le choix revient à l'utilisateur.
use super::*;
use crate::cli::prompter::{Prompter, Question, Refusal, Terminal, ask};
use crate::cli::shell::{ShellKind, set_variable_line};

use crate::cli::hints::{
    self, ConnectionAddress, ConnectionSpec, ModelLimit, ProfileSource, ProviderTarget, Quota,
};
use nemo_ai::{
    CredentialKeyringStatus, CredentialSource, DiscoveredModel, DiscoveryError, DiscoverySupport,
    DiscoveryTarget, Evidence, ModelListing, ProbeCost, ProbeReport, ProviderDiscovery,
    apply_refresh, plan_profile_refresh,
};

enum Access {
    Key,
    Local,
    FreeGemini,
    Nothing,
}

const KEY_KINDS: [ProviderKind; 4] = [
    ProviderKind::Gemini,
    ProviderKind::Anthropic,
    ProviderKind::OpenAi,
    ProviderKind::OpenAiCompatible,
];
const LOCAL_KINDS: [ProviderKind; 2] = [ProviderKind::Ollama, ProviderKind::LlamaCpp];

/// Identifiant proposé pour la connexion d'un type.
fn default_connection_id(kind: ProviderKind) -> &'static str {
    match kind {
        ProviderKind::Gemini => "google",
        ProviderKind::Anthropic => "anthropic",
        ProviderKind::OpenAi => "openai",
        ProviderKind::OpenAiCompatible => "compatible",
        ProviderKind::Ollama => "ollama",
        ProviderKind::LlamaCpp => "llama-cpp",
    }
}

/// L'identifiant de connexion du type, ou le premier libre (`openai-2`…) quand
/// une connexion d'un autre type porte déjà ce nom : elle n'est jamais remplacée.
fn free_connection_id(registry: &ProviderRegistry, kind: ProviderKind) -> String {
    let base = default_connection_id(kind);
    let usable = |id: &str| registry.connection(id).is_none_or(|existing| existing.kind == kind);
    if usable(base) {
        return base.to_owned();
    }
    (2..)
        .map(|index| format!("{base}-{index}"))
        .find(|id| usable(id))
        .unwrap_or_else(|| base.to_owned())
}

pub(super) fn ai_section(session: &mut SetupSession, badge: &str) -> Result<()> {
    let store = provider_config_store_in(&session.config_directory);
    let mut registry = load_provider_registry(&store)?;
    let mut page = section_page(SetupSectionArg::Ai, badge);
    page.add_paragraph(
        "L'IA est facultative. Elle rédige les digests de séance et sert aux autres fonctions marquées IA, en envoyant le texte de tes sources au fournisseur choisi ; le reste fonctionne sans, hors la transcription à distance, qui lui envoie l'audio.",
    );
    page.add_paragraph(
        "Une clé d'API vient d'un service en ligne : Google (Gemini), Anthropic (Claude), OpenAI ou un service compatible. Un modèle local tourne sur ton ordinateur avec Ollama ou llama.cpp. Sans clé, Google en donne une gratuite.",
    );
    if !registry.providers.is_empty() {
        page.add_heading("Déjà configuré, conservé");
        let mut table = PresentationTable::new(["Profil", "Type", "Modèle", "Défaut pour"]);
        for profile in &registry.providers {
            let defaults: Vec<&str> = registry
                .default_capabilities_of(&profile.id)
                .iter()
                .map(|capability| capability.as_str())
                .collect();
            table.add_row([
                profile.id.clone(),
                profile.kind.as_str().to_owned(),
                profile.model.clone(),
                if defaults.is_empty() { "—".to_owned() } else { defaults.join(", ") },
            ]);
        }
        page.add_table(table);
    }
    emit_presentation(false, &page)?;

    let keep_label = if registry.providers.is_empty() {
        "Pas d'IA pour l'instant"
    } else {
        "Garder la configuration actuelle"
    };
    let choices: [(&str, Access); 4] = [
        ("J'ai une clé d'API", Access::Key),
        ("J'ai un modèle local", Access::Local),
        ("Je n'ai pas de clé : en créer une gratuite", Access::FreeGemini),
        (keep_label, Access::Nothing),
    ];
    let labels: Vec<String> = choices.iter().map(|(label, _)| (*label).to_owned()).collect();
    let kind = match &choices[prompt_function_key_choice("As-tu accès à une IA ?", &labels)?].1 {
        Access::Key => choose_kind(&KEY_KINDS)?,
        Access::Local => choose_kind(&LOCAL_KINDS)?,
        Access::FreeGemini => {
            show_free_gemini_path()?;
            ProviderKind::Gemini
        }
        Access::Nothing => {
            session.note(
                "IA",
                if registry.providers.is_empty() { "aucune" } else { "configuration conservée" },
            );
            return Ok(());
        }
    };
    configure_provider(&mut Terminal, session, &store, &mut registry, kind)
}

fn choose_kind(kinds: &[ProviderKind]) -> Result<ProviderKind> {
    let labels: Vec<String> = kinds.iter().map(|kind| kind.label().to_owned()).collect();
    let selected = prompt_function_key_choice("Fournisseur", &labels)?;
    kinds.get(selected).copied().context("fournisseur sélectionné indisponible")
}

/// Étapes pour créer une clé Gemini gratuite dans Google AI Studio.
fn show_free_gemini_path() -> Result<()> {
    let support = DiscoverySupport::for_kind(ProviderKind::Gemini);
    let keys_page = support.api_keys_page.as_deref().unwrap_or("Google AI Studio");
    let mut model = PresentationModel::with_title("Obtenir une clé Gemini gratuite")
        .with_badge(PresentationBadge::info("Google AI Studio"));
    model.add_list(PresentationList::numbered([
        format!("Ouvre {keys_page} et connecte-toi avec ton compte Google."),
        "Accepte les conditions de Google AI Studio si elles s'affichent.".to_owned(),
        "Crée une clé avec « Create API key » ; si un projet est demandé, laisse Google le créer."
            .to_owned(),
        "Copie la clé : tu vas la coller ici, sans qu'elle s'affiche.".to_owned(),
    ]));
    if let Some(page) = support.rate_limits_page.as_deref() {
        model.add_paragraph(format!(
            "Le niveau gratuit limite les requêtes par minute et par jour ; tes limites exactes sont sur {page}."
        ));
    }
    model.add_paragraph(
        "Lis les conditions du niveau gratuit : Google y précise l'usage qu'il peut faire des contenus envoyés.",
    );
    emit_presentation(false, &model)?;
    prompt_line("Appuie sur Entrée quand ta clé est copiée > ")?;
    Ok(())
}

fn configure_provider(
    ui: &mut dyn Prompter,
    session: &mut SetupSession,
    store: &AiConfigStore,
    registry: &mut ProviderRegistry,
    kind: ProviderKind,
) -> Result<()> {
    let support = DiscoverySupport::for_kind(kind);
    let mut notes = Vec::new();
    let resolver = store.credential_resolver();
    // Rien n'est écrit avant la fin : questions, liste et test travaillent sur ce
    // qui sera enregistré, puis une seule transaction l'écrit sur le registre relu.

    // 1. La connexion : une adresse et une clé, partagées par les profils du compte.
    let connection_id = free_connection_id(registry, kind);
    let connection_id = connection_id.as_str();
    let current = registry.connection(connection_id).filter(|existing| existing.kind == kind);
    let mut request = ConnectionRequest {
        id: connection_id.to_owned(),
        kind,
        base_url: None,
        transport: TransportOptions::default(),
    };
    if matches!(
        kind,
        ProviderKind::OpenAiCompatible | ProviderKind::Ollama | ProviderKind::LlamaCpp
    ) {
        let current_url = current.and_then(|current| current.base_url.clone());
        let question = match (kind, current_url.as_deref()) {
            (ProviderKind::OpenAiCompatible, None) => {
                Question::required("Adresse du service, par exemple https://openrouter.ai/api/v1")
            }
            (_, current) => Question::with_default(
                "Adresse du serveur",
                current.unwrap_or_else(|| kind.default_base_url()),
            ),
        };
        // Une adresse déjà enregistrée avec la permission de HTTP la garde.
        let trusted = current
            .filter(|current| current.allow_insecure_http)
            .and_then(|current| current.base_url.as_deref());
        let (address, allow_http) = ask_address(ui, question, connection_id, kind, trusted)?;
        // L'adresse par défaut reste implicite, sauf pour quitter une adresse choisie.
        let default = address == kind.default_base_url().trim_end_matches('/');
        request.base_url = (!default || current_url.is_some()).then_some(address);
        request.transport.allow_insecure_http = allow_http;
    }
    let draft = plan_connection(registry, &request);
    // Une adresse qui change emmène les profils de la connexion : l'utilisateur
    // le confirme avant toute autre question.
    if let Some(question) = connection_retarget_question(registry, &resolver, &draft)
        && !ui.yes_no(&question)?
    {
        session.note("IA", "configuration conservée");
        return Ok(());
    }
    // La clé lue est celle de la connexion prévue : une clé saisie pour une autre
    // adresse ne compte pas.
    let inspection = resolver.inspect_connection(&draft.connection);
    // Un service compatible OpenAI peut exiger une clé ou non : il faut le demander.
    let needs_key = kind.requires_api_credential()
        || (kind == ProviderKind::OpenAiCompatible
            && (inspection.is_available()
                || ui.yes_no("Ce service demande-t-il une clé d'API ?")?));
    let mut entered_key = if needs_key {
        choose_credential(ui, &mut request, &draft.connection, &inspection, &support, &mut notes)?
    } else {
        None
    };
    // 2. Les modèles que le compte voit. Une clé saisie que le service refuse se
    // ressaisit ici, avant tout le reste.
    let (plan, mut connection, planned, listing) = loop {
        let plan = plan_connection(registry, &request);
        let connection = plan.connection.clone();
        // Le registre tel qu'il sera après l'enregistrement de la connexion : ses
        // profils suivent sa nouvelle adresse.
        let mut planned = registry.clone();
        planned.upsert_connection(connection.clone()).map_err(anyhow::Error::from)?;
        if key_missing(&resolver, &connection, needs_key, entered_key.as_deref()) {
            let mut note = PresentationModel::new();
            note.add_paragraph(
                "Sans clé, Nemo ne lit pas la liste des modèles et ne teste pas le modèle : saisis son nom, la clé se règle après.",
            );
            emit_presentation(false, &note)?;
            break (plan, connection, planned, None);
        }
        match list_models(ui, &resolver, &connection, entered_key.as_deref(), kind)? {
            ModelsStep::Listed(listing) => break (plan, connection, planned, listing),
            ModelsStep::RetypeKey => {
                let suggested =
                    suggested_variable(connection.credential_env.as_deref(), kind, &connection.id);
                entered_key = enter_key(ui, &mut request, Some(&suggested))?;
            }
        }
    };
    let key = entered_key.as_deref();
    let testable = !key_missing(&resolver, &connection, needs_key, key);
    let (model, probes) = choose_and_test_model(
        ui,
        &resolver,
        &connection,
        key,
        listing.as_ref(),
        &support,
        testable,
    )?;

    // 3. Le profil, rempli de ce que la liste publie, valeurs notées comme découvertes.
    let seen = planned
        .providers
        .iter()
        .find(|profile| {
            profile.connection.as_deref() == Some(connection.id.as_str()) && profile.model == model
        })
        .cloned();
    let mut profile = match &seen {
        Some(profile) => profile.clone(),
        None => {
            let mut profile = ProviderProfile::new(free_profile_id(&planned, kind), kind, model);
            connection.apply_to(&mut profile);
            profile
        }
    };
    let refresh = plan_profile_refresh(&profile, listing.as_ref(), &probes);
    let read = profile.clone();
    apply_refresh(&mut profile, &read, &refresh.updates, &Utc::now().to_rfc3339())
        .map_err(anyhow::Error::from)?;
    let chosen_limits = complete_model_limits(ui, &mut profile, listing.as_ref())?;
    profile.validate().context("profil fournisseur invalide ; rien n'a été enregistré")?;
    let asked = planned.default_for(AiCapability::TextGeneration).is_some();
    let make_default = !asked
        || ui.yes_no(&format!(
            "Utiliser `{}` par défaut pour la génération de texte ?",
            profile.id
        ))?;

    // 4. Une seule écriture, si la connexion et le profil sont encore ceux qui
    // ont été lus : sinon rien n'est enregistré.
    let intent = SetupIntent { request, plan, seen, profile, make_default, asked };
    let (change, profile) = save_ai_setup(store, registry, &intent)?;
    let SetupIntent { plan, .. } = intent;
    report_target_changes(&change.retargeted);
    report_dropped_transport(
        &format!("La connexion `{}`", connection.id),
        connection.effective_base_url(),
        &plan.dropped,
    );
    let mut key_in_keyring = false;
    if let Some(key) = entered_key {
        (connection, key_in_keyring) =
            store_entered_key(ui, store, registry, &connection, &key, &profile.id, &mut notes)?;
    }
    if profile.max_context_tokens.is_none() || profile.max_supported_output_tokens.is_none() {
        notes.push(format!(
            "Sans fenêtre de contexte ni sortie maximale, le moteur IA refuse ce profil : relève-les dans la documentation du modèle, puis `{}`.",
            hints::provider_set_model_limits(&profile.id, &ModelLimit::ALL.map(|limit| (limit, None)))
        ));
    }
    let commands = replay_commands(&ReplayPlan {
        connection: &connection,
        key_in_keyring,
        profile: &profile,
        make_default,
        chosen_limits: &chosen_limits,
        refreshed: !refresh.updates.is_empty(),
        tested: !probes.is_empty(),
        listed: listing.is_some(),
    });
    let quotas = hints::provider_set_runtime(&profile.id, &Quota::ALL.map(|quota| (quota, None)));

    // 5. Les quotas du compte : jamais devinés.
    match (support.rate_limits_page.as_deref(), kind) {
        (_, ProviderKind::Ollama | ProviderKind::LlamaCpp) => {}
        (Some(page), _) => notes.push(format!(
            "Tes limites (requêtes par minute, jetons par minute, requêtes par jour) sont sur {page}. Reporte-les pour que Nemo espace ses requêtes : `{quotas}`."
        )),
        (None, _) => notes.push(format!(
            "Si ton service publie des limites de requêtes, reporte-les : `{quotas}`."
        )),
    }

    let mut rows: Vec<(&str, String)> = vec![
        ("Connexion", format!("{} ({})", connection.id, kind.as_str())),
        ("Profil", profile.id.clone()),
        ("Modèle", profile.model.clone()),
        (
            "Contexte / sortie",
            format_provider_token_pair(
                profile.max_context_tokens,
                profile.max_supported_output_tokens,
            ),
        ),
        ("Par défaut", if make_default { "oui" } else { "non" }.to_owned()),
    ];
    // Un service dont l'utilisateur a dit qu'il demande une clé ne passe pas pour
    // réglé tant que la clé manque.
    let mut key_present = true;
    if needs_key {
        let summary = credential_summary(&resolver, &connection);
        key_present = summary != KEY_ABSENT;
        rows.push(("Clé", summary));
    }
    session.note("IA", format!("{} · {}", profile.id, profile.model));
    emit_section_outcome(SetupSectionArg::Ai, key_present, &rows, &commands, &notes)
}

/// Texte d'une erreur de validation, sans l'en-tête « configuration fournisseur
/// invalide ».
pub(crate) fn validation_message(error: &nemo_ai::ProviderConfigError) -> String {
    match error {
        nemo_ai::ProviderConfigError::Invalid(message) => message.clone(),
        other => other.to_string(),
    }
}

/// Demande l'adresse du serveur jusqu'à ce qu'elle serve. Une adresse mal formée,
/// ou en HTTP vers un serveur public, est expliquée puis redemandée ; HTTP vers
/// une machine du réseau local se confirme. Retourne l'adresse sans `/` final et
/// `true` si l'utilisateur autorise HTTP pour ce serveur. `trusted` est l'adresse
/// déjà enregistrée avec cette autorisation : elle n'est pas redemandée.
fn ask_address(
    ui: &mut dyn Prompter,
    question: Question<'_>,
    connection_id: &str,
    kind: ProviderKind,
    trusted: Option<&str>,
) -> Result<(String, bool)> {
    use nemo_ai::BaseUrlSecurity;
    loop {
        let (address, security, already_trusted) = ask(ui, question, |line| {
            let address = line.trim().trim_end_matches('/').to_owned();
            if let Some((scheme, _)) = address.split_once("://")
                && !scheme.eq_ignore_ascii_case("http")
                && !scheme.eq_ignore_ascii_case("https")
            {
                return Err(Refusal::invalid("l'adresse doit commencer par https://"));
            }
            nemo_ai::validate_base_url(&address, true)
                .map_err(|error| Refusal::invalid(validation_message(&error)))?;
            let security = nemo_ai::base_url_security(&address);
            let already_trusted = matches!(
                security,
                BaseUrlSecurity::PrivateNetworkHttp | BaseUrlSecurity::PublicHttp
            ) && trusted
                .is_some_and(|trusted| trusted.trim_end_matches('/') == address);
            if security == BaseUrlSecurity::PublicHttp && !already_trusted {
                let force = hints::connection_add(ConnectionSpec {
                    id: connection_id,
                    kind: kind.as_str(),
                    address: ConnectionAddress::Url(&address),
                    allow_insecure_http: true,
                    api_key_env: None,
                });
                return Err(Refusal::invalid(format!(
                    "un serveur public doit utiliser https ; pour forcer HTTP malgré tout : `{force}`"
                )));
            }
            Ok((address, security, already_trusted))
        })?;
        if already_trusted {
            return Ok((address, true));
        }
        if security != BaseUrlSecurity::PrivateNetworkHttp {
            return Ok((address, false));
        }
        if ui.yes_no(
                "Ce serveur n'utilise pas HTTPS : ta clé et tes textes circuleront en clair sur ton réseau. Autoriser HTTP pour ce serveur de confiance ?",
            )?
        {
            return Ok((address, true));
        }
    }
}

/// Ce que les questions du setup ont décidé, à écrire en une fois.
struct SetupIntent {
    request: ConnectionRequest,
    /// Connexion prévue, calculée sur le registre lu au début.
    plan: ConnectionPlan,
    /// Profil existant repris, tel qu'il était lu ; `None` pour un nouveau profil.
    seen: Option<ProviderProfile>,
    profile: ProviderProfile,
    make_default: bool,
    /// La question du défaut a été posée : la réponse vaut pour chaque capacité.
    asked: bool,
}

/// Écrit la connexion, le profil et ses défauts en une transaction, sur le
/// registre relu. Si une autre commande a changé la connexion ou le profil
/// entre-temps, rien n'est écrit ; un nom de profil pris entre-temps en donne un
/// autre.
fn save_ai_setup(
    store: &AiConfigStore,
    registry: &mut ProviderRegistry,
    intent: &SetupIntent,
) -> Result<(nemo_ai::ConnectionChange, ProviderProfile)> {
    let changed = || {
        anyhow::anyhow!(
            "la configuration IA a changé pendant le setup (une autre commande Nemo l'a modifiée) : rien n'a été enregistré ; relance `{}`",
            hints::setup_section("ai")
        )
    };
    let connection = &intent.plan.connection;
    update_provider_registry(store, registry, |registry| {
        if plan_connection(registry, &intent.request) != intent.plan {
            return Err(changed());
        }
        let change = registry.upsert_connection(connection.clone()).map_err(anyhow::Error::from)?;
        let mut profile = intent.profile.clone();
        match &intent.seen {
            Some(seen) if registry.get(&seen.id) != Some(seen) => return Err(changed()),
            Some(_) => {}
            None => {
                let duplicate = registry.providers.iter().any(|existing| {
                    existing.connection.as_deref() == Some(connection.id.as_str())
                        && existing.model == profile.model
                });
                if duplicate {
                    return Err(changed());
                }
                // Un profil créé entre-temps sous ce nom garde le sien.
                if registry.get(&profile.id).is_some() {
                    profile.id = free_profile_id(registry, profile.kind);
                }
            }
        }
        registry.upsert(profile.clone()).map_err(anyhow::Error::from)?;
        if intent.make_default {
            for capability in profile.capabilities.clone() {
                // Sans question posée, un défaut déjà choisi pour une capacité reste en place.
                if intent.asked || registry.default_for(capability).is_none() {
                    registry
                        .set_default_for(capability, &profile.id)
                        .context("impossible de choisir le profil par défaut")?;
                }
            }
        }
        Ok((change, profile))
    })
}

/// Met la première lettre en capitale : un conseil écrit pour suivre « : » ou
/// « ; » commence en minuscule.
fn capitalize_first(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map_or_else(String::new, |first| first.to_uppercase().chain(chars).collect())
}

/// Où lire la clé : celle déjà enregistrée, une variable d'environnement, ou une
/// saisie masquée rangée dans le trousseau à la fin du setup. Retourne la clé
/// saisie, jamais affichée. Un trousseau hors d'atteinte n'est pas proposé : la
/// saisie serait perdue.
fn choose_credential(
    ui: &mut dyn Prompter,
    request: &mut ConnectionRequest,
    connection: &ProviderConnection,
    inspection: &nemo_ai::ProviderCredentialInspection,
    support: &DiscoverySupport,
    notes: &mut Vec<String>,
) -> Result<Option<String>> {
    // La variable que la connexion lirait, ou celle que le conseil suggère : un
    // service compatible n'a pas de nom usuel, mais sa variable se propose quand
    // elle porte une valeur.
    let variable =
        suggested_variable(connection.credential_env.as_deref(), connection.kind, &connection.id);
    let variable = Some(variable);
    let stored = inspection.keyring == CredentialKeyringStatus::Present;
    let unreachable =
        inspection.keyring_failure.is_some_and(nemo_ai::SecretStoreFailure::is_unreachable);
    let choices =
        credential_choices(inspection, variable.as_deref(), unreachable, credential_env_available);
    let mut hint = PresentationModel::new();
    if unreachable {
        hint.add_paragraph(format!(
            "Le trousseau du système est hors d'atteinte : la clé ne peut pas y être rangée. {}",
            capitalize_first(&connection_environment_key_advice(connection))
        ));
        if let Some(cause) = inspection.keyring_error.as_deref() {
            tracing::debug!(cause, "trousseau hors d'atteinte pendant le setup guidé");
        }
    }
    if !stored && let Some(page) = support.api_keys_page.as_deref() {
        hint.add_paragraph(format!("Ta clé se crée et se retrouve sur {page}."));
    }
    if !hint.sections.is_empty() {
        emit_presentation(false, &hint)?;
    }
    let action = match choices.as_slice() {
        // Ni trousseau ni variable qui porte une valeur : sans nom de variable, la
        // connexion resterait sans clé.
        [] => {
            let name = ask_environment_variable(ui, variable.as_deref())?;
            notes.push(environment_variable_note(&name));
            request.transport.api_key_env = Some(name);
            return Ok(None);
        }
        [(_, only)] => only.clone(),
        _ => {
            let labels: Vec<String> = choices.iter().map(|(label, _)| label.clone()).collect();
            choices[ui.choice("Clé d'API", &labels)?].1.clone()
        }
    };
    match action {
        KeyChoice::Variable(name) => {
            request.transport.api_key_env = Some(name);
            Ok(None)
        }
        KeyChoice::Enter => enter_key(ui, request, variable.as_deref()),
        KeyChoice::Stored => Ok(None),
    }
}

/// Les réponses possibles à « Clé d'API », chacune selon ce que la clé est
/// vraiment : une clé du trousseau, ou celle d'une variable d'environnement.
/// `variable` est la variable que la connexion lirait si elle en lisait une.
fn credential_choices(
    inspection: &nemo_ai::ProviderCredentialInspection,
    variable: Option<&str>,
    unreachable: bool,
    environment_has_value: impl Fn(&str) -> bool,
) -> Vec<(String, KeyChoice)> {
    let mut choices = Vec::new();
    if inspection.keyring == CredentialKeyringStatus::Present {
        choices.push(("Garder la clé déjà enregistrée (trousseau)".to_owned(), KeyChoice::Stored));
    }
    let in_use = match (inspection.source, inspection.environment_variable.as_deref()) {
        (CredentialSource::Environment, Some(name)) => Some(name),
        _ => None,
    };
    if let Some(name) = in_use {
        choices.push((
            format!("Garder la clé de la variable {name}"),
            KeyChoice::Variable(name.to_owned()),
        ));
    } else if let Some(name) = variable.filter(|name| environment_has_value(name)) {
        choices
            .push((format!("Utiliser la variable {name}"), KeyChoice::Variable(name.to_owned())));
    }
    if !unreachable {
        choices.push(("Saisir la clé (gardée dans le trousseau)".to_owned(), KeyChoice::Enter));
    }
    choices
}

/// Réponse à « Clé d'API ».
#[derive(Clone, Debug, PartialEq, Eq)]
enum KeyChoice {
    Stored,
    /// Lire la clé dans cette variable d'environnement.
    Variable(String),
    Enter,
}

/// Saisit la clé deux fois. Deux saisies différentes ne perdent rien : on peut
/// ressaisir, ou confier la clé à une variable d'environnement (`None` : aucune
/// clé n'est à ranger).
fn enter_key(
    ui: &mut dyn Prompter,
    request: &mut ConnectionRequest,
    suggested: Option<&str>,
) -> Result<Option<String>> {
    loop {
        match read_masked_credential(ui)? {
            MaskedKey::Confirmed(key) => return Ok(Some(key)),
            refused => {
                ui.notice(refused.refusal().unwrap_or_default())?;
                let options = [
                    "Ressaisir la clé".to_owned(),
                    "Lire la clé dans une variable d'environnement".to_owned(),
                ];
                if ui.choice("Que faire ?", &options)? == 1 {
                    let name = ask_environment_variable(ui, suggested)?;
                    ui.notice(&environment_variable_note(&name))?;
                    request.transport.api_key_env = Some(name);
                    return Ok(None);
                }
            }
        }
    }
}

/// Demande le nom de la variable d'environnement qui contient la clé.
fn ask_environment_variable(ui: &mut dyn Prompter, suggested: Option<&str>) -> Result<String> {
    let question = match suggested {
        Some(name) => Question::with_default("Nom de la variable d'environnement", name),
        None => Question::required("Nom de la variable d'environnement"),
    };
    ask(ui, question, |line| {
        if nemo_ai::is_valid_environment_name(line) {
            Ok(line.to_owned())
        } else {
            Err(Refusal::invalid(
                "un nom de variable s'écrit en majuscules, chiffres et _, sans commencer par un chiffre (par exemple GEMINI_API_KEY)",
            ))
        }
    })
}

/// Le trousseau a refusé la clé alors que la connexion est déjà enregistrée :
/// demande la variable d'environnement qui la portera et la déclare sur la
/// connexion, dans une seconde écriture du registre.
fn read_key_from_variable(
    ui: &mut dyn Prompter,
    store: &AiConfigStore,
    registry: &mut ProviderRegistry,
    connection: &ProviderConnection,
    refusal: &nemo_ai::ProviderConfigError,
) -> Result<ProviderConnection> {
    ui.notice(&format!(
        "Le trousseau du système refuse la clé ({refusal}). Nemo peut la lire dans une variable d'environnement : laquelle ?"
    ))?;
    let suggested = connection
        .credential_env
        .clone()
        .or_else(|| default_credential_env(connection.kind).map(str::to_owned));
    let name = ask_environment_variable(ui, suggested.as_deref())?;
    update_provider_registry(store, registry, |registry| {
        let mut updated = registry
            .connection(&connection.id)
            .filter(|current| *current == connection)
            .cloned()
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "la connexion `{}` a changé pendant le setup : relance `{}`",
                    connection.id,
                    hints::setup_section("ai")
                )
            })?;
        updated.credential_env = Some(name.clone());
        registry.upsert_connection(updated.clone()).map_err(anyhow::Error::from)?;
        Ok(updated)
    })
}

/// Range la clé saisie dans le trousseau, une fois la connexion et le profil
/// enregistrés. Si le trousseau la refuse, la clé passe par une variable
/// d'environnement et la note dit comment la définir. Retourne la connexion
/// telle qu'elle est enregistrée, et `true` si la clé est dans le trousseau.
fn store_entered_key(
    ui: &mut dyn Prompter,
    store: &AiConfigStore,
    registry: &mut ProviderRegistry,
    connection: &ProviderConnection,
    key: &str,
    profile_id: &str,
    notes: &mut Vec<String>,
) -> Result<(ProviderConnection, bool)> {
    match store.store_connection_credential(&connection.id, key) {
        Ok(()) => Ok((connection.clone(), true)),
        // Le trousseau refuse la clé : la connexion et le profil sont déjà
        // enregistrés, la clé passera par une variable d'environnement.
        Err(error) if error.credential_store_failure().is_some() => {
            let updated = read_key_from_variable(ui, store, registry, connection, &error)
                .map_err(|failure| {
                    anyhow::anyhow!(
                        "{} ; la connexion `{}` et le profil `{profile_id}` sont enregistrés, sans clé : `{}` ou `{}` termine le réglage",
                        crate::cli::support::error_text(&failure),
                        connection.id,
                        hints::connection_set_credential(&connection.id),
                        hints::setup_section("ai")
                    )
                })?;
            if let Some(variable) = updated.credential_env.as_deref() {
                notes.push(environment_variable_note(variable));
            }
            Ok((updated, false))
        }
        Err(error) => Err(anyhow::anyhow!(
            "{} ; la connexion `{}` et le profil `{profile_id}` sont enregistrés",
            crate::cli::support::error_text(&connection_store_failure(&error, connection)),
            connection.id
        )),
    }
}

/// Ce qui a été enregistré, dont les commandes publiques refont le même registre.
struct ReplayPlan<'a> {
    /// La connexion telle qu'enregistrée (adresse, HTTP permis, variable de clé).
    connection: &'a ProviderConnection,
    /// La clé saisie est dans le trousseau : `set-credential` la remet.
    key_in_keyring: bool,
    /// Le profil enregistré.
    profile: &'a ProviderProfile,
    make_default: bool,
    /// Les limites que l'utilisateur a choisies ; celles de la liste reviennent par `refresh`.
    chosen_limits: &'a [ModelLimit],
    /// Le rafraîchissement a rempli des valeurs du profil.
    refreshed: bool,
    /// Le modèle a été testé pendant le setup.
    tested: bool,
    /// La liste des modèles a été lue.
    listed: bool,
}

/// Les commandes à rejouer, dans l'ordre où elles refont le registre depuis un
/// registre vide : la connexion, sa clé, le profil, ses limites, le
/// rafraîchissement, puis le test. `models` ne change rien : il vient en dernier.
fn replay_commands(plan: &ReplayPlan<'_>) -> Vec<String> {
    let ReplayPlan { connection, profile, .. } = *plan;
    let mut commands = vec![connection_command(connection)];
    if plan.key_in_keyring {
        commands.push(hints::connection_set_credential(&connection.id).to_string());
    }
    commands.push(
        hints::provider_add(
            Some(&profile.id),
            ProfileSource::Connection(&connection.id),
            Some(&profile.model),
            plan.make_default,
        )
        .to_string(),
    );
    // Une grande fenêtre Ollama se confirme : seul `set-context-limit --yes` la
    // note confirmée dans le profil, `set-model-limits` ne la confirme pas.
    let confirmed_window = profile.large_context_confirmed.filter(|_| {
        profile.large_context_confirmed == profile.max_context_tokens
            && plan.chosen_limits.contains(&ModelLimit::ContextTokens)
    });
    if let Some(window) = confirmed_window {
        commands.push(hints::provider_set_context_limit(&profile.id, window, true).to_string());
    }
    let limits: Vec<(ModelLimit, Option<u64>)> = plan
        .chosen_limits
        .iter()
        .filter(|limit| !(confirmed_window.is_some() && **limit == ModelLimit::ContextTokens))
        .map(|limit| {
            let value = match limit {
                ModelLimit::ContextTokens => profile.max_context_tokens,
                ModelLimit::OutputTokens => profile.max_supported_output_tokens,
            };
            (*limit, value.map(u64::from))
        })
        .collect();
    if !limits.is_empty() {
        commands.push(hints::provider_set_model_limits(&profile.id, &limits).to_string());
    }
    if plan.refreshed {
        commands.push(hints::provider_refresh(&profile.id).to_string());
    }
    if plan.tested {
        commands.push(
            hints::provider_test(ProviderTarget::Connection(&connection.id), &profile.model)
                .to_string(),
        );
    }
    if plan.listed {
        commands.push(
            hints::provider_models(
                ProviderTarget::Connection(&connection.id),
                Some(AiCapability::TextGeneration.as_str()),
            )
            .to_string(),
        );
    }
    commands
}

/// Ce qu'il reste à faire pour que la variable porte la clé.
fn environment_variable_note(variable: &str) -> String {
    let set = set_variable_line(variable, ShellKind::for_hints());
    if credential_env_available(variable) {
        format!("Nemo lit la clé dans la variable {variable}, déjà définie dans ce shell.")
    } else {
        format!(
            "Nemo lira la clé dans la variable {variable}, qui n'est pas encore définie : mets ta clé dedans avec `{set}`."
        )
    }
}

/// Cible de découverte de la connexion prévue : la clé saisie, pas encore
/// rangée, sinon celle que la connexion lit.
fn planned_target(
    resolver: &nemo_ai::StoredCredentialResolver,
    connection: &ProviderConnection,
    key: Option<&str>,
) -> Result<DiscoveryTarget, DiscoveryError> {
    match key {
        Some(key) => DiscoveryTarget::with_credential(
            connection.kind,
            connection.base_url.clone(),
            connection.allow_insecure_http,
            Some(key.to_owned()),
        ),
        None => DiscoveryTarget::from_connection(resolver, connection),
    }
}

fn credential_summary(
    resolver: &nemo_ai::StoredCredentialResolver,
    connection: &ProviderConnection,
) -> String {
    let inspection = resolver.inspect_connection(connection);
    if inspection.is_available() {
        match connection.credential_env.as_deref() {
            Some(variable) if credential_env_available(variable) => {
                format!("variable {variable} (valeur jamais affichée)")
            }
            _ => "trousseau du système (valeur jamais affichée)".to_owned(),
        }
    } else {
        KEY_ABSENT.to_owned()
    }
}

/// Ce que dit la ligne « Clé » quand aucune clé ne se lit.
const KEY_ABSENT: &str = "absente";

/// `connections add` qui recrée la connexion telle qu'enregistrée, autorisation
/// de HTTP comprise.
fn connection_command(connection: &ProviderConnection) -> String {
    hints::connection_add(ConnectionSpec {
        id: &connection.id,
        kind: connection.kind.as_str(),
        address: connection
            .base_url
            .as_deref()
            .map_or(ConnectionAddress::Default, ConnectionAddress::Url),
        allow_insecure_http: connection.allow_insecure_http,
        api_key_env: connection.credential_env.as_deref(),
    })
    .to_string()
}

/// Issue de la lecture de la liste des modèles.
enum ModelsStep {
    /// La liste, ou `None` : le modèle se saisit à la main.
    Listed(Option<ModelListing>),
    /// La clé saisie est refusée : l'utilisateur veut la ressaisir.
    RetypeKey,
}

/// Liste les modèles de la connexion ; en cas d'échec, propose de réessayer, de
/// ressaisir la clé saisie, ou de saisir le modèle à la main. Une clé absente ou
/// refusée ne change pas en réessayant : « Réessayer » n'est alors pas proposé.
fn list_models(
    ui: &mut dyn Prompter,
    resolver: &nemo_ai::StoredCredentialResolver,
    connection: &ProviderConnection,
    key: Option<&str>,
    kind: ProviderKind,
) -> Result<ModelsStep> {
    let mut notice = PresentationModel::new();
    notice.add_paragraph(
        "Nemo lit la liste des modèles que ton compte voit : gratuit, rien n'est généré.",
    );
    emit_presentation(false, &notice)?;
    loop {
        let listed = planned_target(resolver, connection, key)
            .and_then(ProviderDiscovery::new)
            .and_then(|discovery| discovery.list_models());
        match listed {
            Ok(listing) => {
                if let Some(reason) = listing.truncation {
                    let mut note = PresentationModel::new();
                    note.add_paragraph(format!(
                        "Liste incomplète ({reason}) : si ton modèle n'y figure pas, choisis « Saisir un autre modèle »."
                    ));
                    emit_presentation(false, &note)?;
                }
                return Ok(ModelsStep::Listed(Some(listing)));
            }
            Err(error) => {
                let credential_problem = is_credential_problem(&error);
                let error = discovery_error(error, KeyOwner::Connection(connection));
                let mut failure = PresentationModel::with_title("Liste des modèles indisponible")
                    .with_badge(PresentationBadge::warning("Attention"));
                failure.add_paragraph(crate::cli::support::error_text(&error));
                if matches!(kind, ProviderKind::Ollama | ProviderKind::LlamaCpp) {
                    failure.add_paragraph(
                        "Vérifie que le serveur est lancé (`ollama serve`, ou llama-server), puis réessaie.",
                    );
                }
                emit_presentation(false, &failure)?;
                let options = recovery_options(credential_problem, key.is_some());
                let labels: Vec<String> = options.iter().map(|(label, _)| label.clone()).collect();
                match options[ui.choice("Que faire ?", &labels)?].1 {
                    Recovery::Retry => {}
                    Recovery::RetypeKey => return Ok(ModelsStep::RetypeKey),
                    Recovery::Manual => return Ok(ModelsStep::Listed(None)),
                }
            }
        }
    }
}

/// Ce que l'utilisateur peut faire quand la liste des modèles n'a pas pu être lue.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Recovery {
    Retry,
    RetypeKey,
    Manual,
}

/// Les suites proposées. Relire ne change pas une clé absente ou refusée : seul
/// ressaisir la clé (si elle a été saisie ici) ou saisir le modèle à la main aide.
fn recovery_options(credential_problem: bool, key_typed: bool) -> Vec<(String, Recovery)> {
    let mut options = Vec::new();
    if !credential_problem {
        options.push(("Réessayer".to_owned(), Recovery::Retry));
    }
    if credential_problem && key_typed {
        options.push(("Ressaisir la clé".to_owned(), Recovery::RetypeKey));
    }
    options.push(("Saisir le nom du modèle à la main".to_owned(), Recovery::Manual));
    options
}

/// Un service qui demande une clé n'en a aucune à lui envoyer : Nemo ne lit alors
/// ni la liste des modèles ni ne teste le modèle sans clé.
fn key_missing(
    resolver: &nemo_ai::StoredCredentialResolver,
    connection: &ProviderConnection,
    needs_key: bool,
    typed: Option<&str>,
) -> bool {
    needs_key && typed.is_none() && !resolver.inspect_connection(connection).is_available()
}

/// L'échec vient de la clé (absente, refusée, illisible) : la relire ne la change pas.
fn is_credential_problem(error: &DiscoveryError) -> bool {
    matches!(
        error,
        DiscoveryError::MissingCredential(_)
            | DiscoveryError::MissingVariable(_)
            | DiscoveryError::CredentialStore(_)
            | DiscoveryError::CredentialBoundElsewhere { .. }
            | DiscoveryError::Unauthorized(_)
    )
}

/// Complète la fenêtre et la sortie maximale que la liste n'a pas données ; rend
/// les limites qui ont reçu une valeur ici. Un serveur Ollama réserve la mémoire de
/// la fenêtre demandée : elle se choisit. Un serveur local génère jusqu'à remplir sa
/// fenêtre : sa sortie maximale est la fenêtre elle-même. Ailleurs, les valeurs
/// viennent de la documentation du modèle, et rien n'est supposé.
fn complete_model_limits(
    ui: &mut dyn Prompter,
    profile: &mut ProviderProfile,
    listing: Option<&ModelListing>,
) -> Result<Vec<ModelLimit>> {
    let missing_context = profile.max_context_tokens.is_none();
    let missing_output = profile.max_supported_output_tokens.is_none();
    if !missing_context && !missing_output {
        return Ok(Vec::new());
    }
    let maximum = listing
        .and_then(|listing| listing.get(&profile.model))
        .and_then(|model| model.context_tokens);
    match profile.kind {
        ProviderKind::Ollama | ProviderKind::LlamaCpp => {
            if missing_context {
                profile.max_context_tokens = match profile.kind {
                    ProviderKind::Ollama => {
                        let window =
                            choose_ollama_window(ui, &profile.id, &profile.model, maximum)?;
                        // Une grande fenêtre vient d'être confirmée par sa question.
                        profile.large_context_confirmed =
                            needs_window_confirmation(ProviderKind::Ollama, window)
                                .then_some(window);
                        Some(window)
                    }
                    // Une fenêtre que le serveur ne publie pas peut rester inconnue.
                    _ => prompt_served_window(ui, maximum)?,
                };
            }
            if profile.max_supported_output_tokens.is_none() {
                profile.max_supported_output_tokens = profile.max_context_tokens;
            }
        }
        _ => {
            let mut intro = PresentationModel::new();
            intro.add_paragraph(format!(
                "Le fournisseur ne publie pas toutes les limites de {} : relève-les dans la documentation du modèle (Entrée pour passer ; `nemo doctor` te les rappellera).",
                profile.model
            ));
            emit_presentation(false, &intro)?;
            if missing_context {
                profile.max_context_tokens =
                    ask_tokens(ui, "Fenêtre de contexte, en jetons", None)?;
            }
            if missing_output {
                profile.max_supported_output_tokens =
                    ask_output_tokens(ui, profile.max_context_tokens)?;
            }
        }
    }
    // Des valeurs choisies ici n'appartiennent pas au rafraîchissement.
    let mut chosen = Vec::new();
    if missing_context && profile.max_context_tokens.is_some() {
        nemo_ai::RefreshField::MaxContextTokens.forget(profile);
        chosen.push(ModelLimit::ContextTokens);
    }
    if missing_output && profile.max_supported_output_tokens.is_some() {
        nemo_ai::RefreshField::MaxSupportedOutputTokens.forget(profile);
        chosen.push(ModelLimit::OutputTokens);
    }
    Ok(chosen)
}

/// Fenêtre d'un modèle Ollama : Nemo la lui demande à chaque appel (`num_ctx`), et
/// Ollama en réserve toute la mémoire. Les tailles proposées viennent de
/// `ai.ollama.context_window_presets` et ne dépassent jamais le maximum publié par
/// le modèle ; une fenêtre plus grande que ces tailles se confirme.
fn choose_ollama_window(
    ui: &mut dyn Prompter,
    id: &str,
    model: &str,
    maximum: Option<u32>,
) -> Result<u32> {
    let mut page = PresentationModel::with_title(format!("Fenêtre de contexte de {model}"))
        .with_badge(PresentationBadge::info("Mémoire"));
    page.add_paragraph(
        "Ollama réserve la mémoire de toute la fenêtre demandée, avant même de lire le texte. Une grande fenêtre envoie plus de texte à la fois, mais demande plus de RAM (ou de mémoire vidéo).",
    );
    if let Some(maximum) = maximum {
        page.add_paragraph(format!(
            "Ce modèle accepte jusqu'à {} jetons.",
            format_provider_tokens(Some(u64::from(maximum)), "?")
        ));
    }
    emit_presentation(false, &page)?;
    let presets = ollama_window_presets();
    let mut sizes: Vec<u32> =
        presets.iter().copied().filter(|size| maximum.is_none_or(|max| *size < max)).collect();
    sizes.extend(maximum);
    let mut labels: Vec<String> = sizes
        .iter()
        .map(|size| {
            let tokens = format_provider_tokens(Some(u64::from(*size)), "?");
            if Some(*size) == maximum {
                format!("{tokens} jetons : le maximum du modèle, le plus de mémoire")
            } else if Some(size) == presets.first() {
                format!("{tokens} jetons : convient à la plupart des machines")
            } else {
                format!("{tokens} jetons : plus de texte, nettement plus de mémoire")
            }
        })
        .collect();
    labels.push("Saisir une autre taille".to_owned());
    loop {
        let choice = ui.choice("Fenêtre", &labels)?;
        let window = match sizes.get(choice) {
            Some(size) => *size,
            None => {
                match ask_tokens(ui, "Taille en jetons (Entrée vide : revenir au choix)", maximum)?
                {
                    Some(tokens) => tokens,
                    None => continue,
                }
            }
        };
        if !needs_window_confirmation(ProviderKind::Ollama, window)
            || ui
                .yes_no(&format!("{}. Garder cette fenêtre ?", large_window_warning(id, window)))?
        {
            return Ok(window);
        }
    }
}

/// Fenêtre d'un serveur llama.cpp qui ne la publie pas : celle de son option `-c`.
fn prompt_served_window(ui: &mut dyn Prompter, maximum: Option<u32>) -> Result<Option<u32>> {
    let mut page = PresentationModel::new();
    page.add_paragraph(match maximum {
        Some(maximum) => format!(
            "Le serveur ne dit pas quelle fenêtre il sert : c'est la valeur de son option `-c` (le modèle accepte jusqu'à {} jetons).",
            format_provider_tokens(Some(u64::from(maximum)), "?")
        ),
        None => "Le serveur ne dit pas quelle fenêtre il sert : c'est la valeur de son option `-c`.".to_owned(),
    });
    emit_presentation(false, &page)?;
    ask_tokens(ui, "Fenêtre servie, en jetons (Entrée vide : inconnue)", None)
}

/// Nombre de tokens saisi, de 1 à `maximum` si elle est donnée ; une ligne vide
/// rend `None` et chaque appelant dit ce qu'elle signifie dans son libellé.
fn ask_tokens(ui: &mut dyn Prompter, prompt: &str, maximum: Option<u32>) -> Result<Option<u32>> {
    ask_tokens_within(ui, prompt, maximum, |max| {
        format!("ce modèle n'accepte pas plus de {max} jetons ; entre un nombre de 1 à {max}")
    })
}

/// Sortie maximale : elle ne peut pas dépasser la fenêtre de contexte, sinon le
/// budget de la requête serait nul et le profil serait refusé.
fn ask_output_tokens(ui: &mut dyn Prompter, window: Option<u32>) -> Result<Option<u32>> {
    ask_tokens_within(ui, "Sortie maximale, en jetons", window, |max| {
        format!(
            "la sortie maximale ne peut pas dépasser la fenêtre de contexte ({}) ; entre un nombre de 1 à {max}",
            format_provider_tokens(Some(u64::from(max)), "?")
        )
    })
}

fn ask_tokens_within(
    ui: &mut dyn Prompter,
    prompt: &str,
    maximum: Option<u32>,
    too_large: impl Fn(u32) -> String,
) -> Result<Option<u32>> {
    ask(ui, Question::optional(prompt), |line| {
        let digits: String = line.chars().filter(|character| !character.is_whitespace()).collect();
        if digits.is_empty() {
            return Ok(None);
        }
        match (digits.parse::<u32>(), maximum) {
            (Ok(tokens), Some(max)) if tokens > max => Err(Refusal::invalid(too_large(max))),
            (Ok(tokens), _) if tokens > 0 => Ok(Some(tokens)),
            (_, Some(max)) => Err(Refusal::invalid(format!(
                "un nombre entier de jetons est attendu, de 1 à {max}"
            ))),
            _ => Err(Refusal::invalid("un nombre entier de jetons est attendu, par exemple 32768")),
        }
    })
}

/// Modèles de génération de la liste, classés selon ce que le fournisseur publie :
/// arrêt annoncé en dernier, puis sortie maximale, contexte et date de publication.
fn ranked_candidates(listing: &ModelListing) -> Vec<&DiscoveredModel> {
    let mut models: Vec<&DiscoveredModel> = listing
        .models
        .iter()
        .filter(|model| {
            model.evidence(AiCapability::TextGeneration) != Evidence::Denied && !model.is_retired()
        })
        .collect();
    models.sort_by(|left, right| {
        left.is_deprecated()
            .cmp(&right.is_deprecated())
            .then(right.output_tokens.cmp(&left.output_tokens))
            .then(right.context_tokens.cmp(&left.context_tokens))
            .then(right.created_at.cmp(&left.created_at))
            .then(left.id.cmp(&right.id))
    });
    models
}

fn candidate_label(model: &DiscoveredModel) -> String {
    let mut label = model.id.clone();
    if model.context_is_maximum && model.output_tokens.is_none() {
        label.push_str(&format!(
            " — contexte jusqu'à {}",
            format_provider_tokens(model.context_tokens.map(u64::from), "?")
        ));
    } else if model.context_tokens.is_some() || model.output_tokens.is_some() {
        label.push_str(&format!(
            " — contexte {}, sortie {}",
            format_provider_tokens(model.context_tokens.map(u64::from), "?"),
            format_provider_tokens(model.output_tokens.map(u64::from), "?")
        ));
    }
    let notes = model_notes(model);
    if notes != "—" {
        label.push_str(&format!(" · {notes}"));
    }
    label
}

/// Demande le nom exact d'un modèle jusqu'à ce que le profil l'accepte : un nom
/// vide, trop long ou avec un caractère interdit est expliqué avant que quoi que
/// ce soit soit testé ou enregistré.
fn ask_model(ui: &mut dyn Prompter, kind: ProviderKind) -> Result<String> {
    ask(ui, Question::required("Nom exact du modèle"), |line| {
        nemo_ai::validate_model_id(kind, line)
            .map(|()| line.to_owned())
            .map_err(|error| Refusal::invalid(validation_message(&error)))
    })
}

/// Choisit le modèle de génération et propose de le tester ; un échec ramène au choix.
fn choose_and_test_model(
    ui: &mut dyn Prompter,
    resolver: &nemo_ai::StoredCredentialResolver,
    connection: &ProviderConnection,
    key: Option<&str>,
    listing: Option<&ModelListing>,
    support: &DiscoverySupport,
    testable: bool,
) -> Result<(String, Vec<ProbeReport>)> {
    let kind = connection.kind;
    let candidates = listing.map(ranked_candidates).unwrap_or_default();
    if listing.is_some() {
        let mut intro = PresentationModel::with_title("Modèle pour la génération de texte")
            .with_badge(PresentationBadge::info(format!(
                "{} modèle{}",
                candidates.len(),
                if candidates.len() > 1 { "s" } else { "" }
            )));
        if candidates.is_empty() {
            intro.add_paragraph(match kind {
                ProviderKind::Ollama => {
                    "Ce serveur n'a aucun modèle : installe-en un avec `ollama pull <modèle>` (catalogue sur https://ollama.com/library), puis saisis son nom."
                }
                ProviderKind::LlamaCpp => {
                    "Ce serveur ne sert aucun modèle : lance llama-server avec un modèle GGUF, puis saisis son nom."
                }
                _ => "La liste ne contient aucun modèle de génération : saisis le nom exact du modèle.",
            });
        } else {
            intro.add_paragraph(
                "Voici les modèles que ton compte voit, classés selon ce que le fournisseur publie : sortie maximale, puis contexte. Nemo ne tient pas de classement de qualité ; un test vérifie que le modèle répond comme Nemo l'attend.",
            );
        }
        emit_presentation(false, &intro)?;
    }
    loop {
        let model = if candidates.is_empty() {
            ask_model(ui, kind)?
        } else {
            let mut labels: Vec<String> =
                candidates.iter().map(|model| candidate_label(model)).collect();
            labels.push("Saisir un autre modèle".to_owned());
            let selected = ui.choice("Modèle", &labels)?;
            match candidates.get(selected) {
                Some(model) => model.id.clone(),
                None => ask_model(ui, kind)?,
            }
        };
        // Sans clé, le test ne partirait pas : il n'est pas proposé.
        if !testable {
            return Ok((model, Vec::new()));
        }
        // Un serveur local charge le modèle en mémoire au premier appel : le test
        // est sans coût, mais l'attente s'annonce avant de commencer.
        let test = if support.probe_cost == ProbeCost::LocalCompute {
            ui.notice(&format!("Test de {model} : {}", cost_sentence(ProbeCost::LocalCompute, 1)))?;
            true
        } else {
            ui.yes_no(&format!(
                "Tester {model} maintenant ? {}",
                cost_sentence(support.probe_cost, 1)
            ))?
        };
        if !test {
            return Ok((model, Vec::new()));
        }
        let report = planned_target(resolver, connection, key)
            .and_then(ProviderDiscovery::new)
            .map_err(|error| discovery_error(error, KeyOwner::Connection(connection)))?
            .probe(&model, AiCapability::TextGeneration);
        let mut result = PresentationModel::with_title(format!("Test de {model}"))
            .with_badge(PresentationBadge::info(outcome_status(&report.outcome)));
        result.add_paragraph(outcome_label(kind, &report.outcome));
        if let Some(note) = redirect_note(&report.outcome, KeyOwner::Connection(connection)) {
            result.add_paragraph(note);
        }
        emit_presentation(false, &result)?;
        if report.outcome.is_available() || report.outcome.confirms_access() {
            return Ok((model, vec![report]));
        }
        let choices =
            ["Choisir un autre modèle".to_owned(), "Garder ce modèle quand même".to_owned()];
        if ui.choice("Le test n'a pas réussi", &choices)? == 1 {
            return Ok((model, vec![report]));
        }
    }
}

/// `<type>-main`, ou le premier identifiant libre après lui.
fn free_profile_id(registry: &ProviderRegistry, kind: ProviderKind) -> String {
    let base = format!("{}-main", kind.as_str());
    if registry.get(&base).is_none() {
        return base;
    }
    (2..)
        .map(|index| format!("{base}-{index}"))
        .find(|id| registry.get(id).is_none())
        .unwrap_or(base)
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[test]
    fn capitalize_first_starts_a_sentence_after_a_full_stop() {
        assert_eq!(capitalize_first("garde la clé"), "Garde la clé");
        assert_eq!(capitalize_first("énorme"), "Énorme");
        assert_eq!(capitalize_first(""), "");
    }

    /// Ce que le setup décide pour un serveur Ollama à `address`, sur `registry`.
    fn ollama_intent(registry: &ProviderRegistry, address: &str, model: &str) -> SetupIntent {
        ollama_intent_over(registry, address, model, false)
    }

    /// Comme [`ollama_intent`], HTTP clair autorisé ou non pour `address`.
    fn ollama_intent_over(
        registry: &ProviderRegistry,
        address: &str,
        model: &str,
        allow_insecure_http: bool,
    ) -> SetupIntent {
        let request = ConnectionRequest {
            id: "ollama".to_owned(),
            kind: ProviderKind::Ollama,
            base_url: Some(address.to_owned()),
            transport: TransportOptions { allow_insecure_http, ..TransportOptions::default() },
        };
        let plan = plan_connection(registry, &request);
        let mut planned = registry.clone();
        let seen = planned.upsert_connection(plan.connection.clone()).ok().and_then(|_| {
            planned
                .providers
                .iter()
                .find(|profile| {
                    profile.connection.as_deref() == Some("ollama") && profile.model == model
                })
                .cloned()
        });
        let mut profile = seen.clone().unwrap_or_else(|| {
            let mut profile = ProviderProfile::new(
                free_profile_id(&planned, ProviderKind::Ollama),
                ProviderKind::Ollama,
                model.to_owned(),
            );
            plan.connection.apply_to(&mut profile);
            profile
        });
        profile.max_context_tokens = Some(8_192);
        profile.max_supported_output_tokens = Some(8_192);
        SetupIntent { request, plan, seen, profile, make_default: true, asked: false }
    }

    fn store_in(directory: &Path) -> AiConfigStore {
        provider_config_store_in(directory)
    }

    #[test]
    fn a_connection_of_another_kind_under_the_default_id_is_never_taken_over() -> Result<()> {
        let mut registry = ProviderRegistry::default();
        assert_eq!(free_connection_id(&registry, ProviderKind::OpenAi), "openai");
        let mut other =
            ProviderConnection::new("openai".to_owned(), ProviderKind::OpenAiCompatible);
        other.base_url = Some("https://openrouter.ai/api/v1".to_owned());
        registry.upsert_connection(other)?;
        assert_eq!(free_connection_id(&registry, ProviderKind::OpenAi), "openai-2");
        registry.upsert_connection(ProviderConnection::new(
            "openai-2".to_owned(),
            ProviderKind::OpenAi,
        ))?;
        assert_eq!(free_connection_id(&registry, ProviderKind::OpenAi), "openai-2");
        Ok(())
    }

    #[test]
    fn the_setup_writes_connection_profile_and_default_at_once() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let store = store_in(directory.path());
        let mut registry = load_provider_registry(&store)?;
        let intent = ollama_intent(&registry, "http://127.0.0.1:11434", "qwen3:8b");
        assert!(!store.path().exists(), "rien n'est écrit avant la fin");

        let (_, saved) = save_ai_setup(&store, &mut registry, &intent)?;
        let on_disk = load_provider_registry(&store)?;
        assert!(on_disk.connection("ollama").is_some());
        assert_eq!(on_disk.get(&saved.id).map(|profile| profile.model.as_str()), Some("qwen3:8b"));
        assert_eq!(
            on_disk.default_for(AiCapability::TextGeneration).map(|profile| profile.id.as_str()),
            Some(saved.id.as_str())
        );
        Ok(())
    }

    #[test]
    fn a_connection_changed_during_the_setup_writes_nothing() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let store = store_in(directory.path());
        let mut registry = load_provider_registry(&store)?;
        let first = ollama_intent(&registry, "http://127.0.0.1:11434", "qwen3:8b");
        save_ai_setup(&store, &mut registry, &first)?;
        let intent = ollama_intent(&registry, "http://127.0.0.1:11500", "llama3.2:3b");

        // Une autre commande déplace la connexion pendant que le setup attend.
        let mut other = load_provider_registry(&store)?;
        update_provider_registry(&store, &mut other, |registry| {
            let mut moved = registry.connection("ollama").cloned().context("connexion")?;
            moved.base_url = Some("http://127.0.0.1:11600".to_owned());
            registry.upsert_connection(moved).map(|_| ()).map_err(anyhow::Error::from)
        })?;
        let before = fs::read_to_string(store.path())?;

        let error = save_ai_setup(&store, &mut registry, &intent)
            .err()
            .context("le setup aurait dû s'arrêter")?;
        assert!(error.to_string().contains("a changé pendant le setup"), "{error}");
        assert!(error.to_string().contains("nemo setup --section ai"), "{error}");
        assert_eq!(fs::read_to_string(store.path())?, before, "rien n'est écrit");
        Ok(())
    }

    #[test]
    fn a_profile_changed_during_the_setup_writes_nothing() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let store = store_in(directory.path());
        let mut registry = load_provider_registry(&store)?;
        let initial = ollama_intent(&registry, "http://127.0.0.1:11434", "qwen3:8b");
        let (_, first) = save_ai_setup(&store, &mut registry, &initial)?;
        // Le setup reprend le même profil…
        let intent = ollama_intent(&registry, "http://127.0.0.1:11434", "qwen3:8b");
        assert_eq!(intent.seen.as_ref().map(|seen| seen.id.as_str()), Some(first.id.as_str()));
        // …qu'une autre commande modifie entre-temps.
        let mut other = load_provider_registry(&store)?;
        update_provider_registry(&store, &mut other, |registry| {
            let mut tuned = registry.get(&first.id).cloned().context("profil")?;
            tuned.temperature = 0.7;
            registry.upsert(tuned).map_err(anyhow::Error::from)
        })?;
        let before = fs::read_to_string(store.path())?;
        assert!(save_ai_setup(&store, &mut registry, &intent).is_err());
        assert_eq!(fs::read_to_string(store.path())?, before);
        Ok(())
    }

    #[test]
    fn a_name_taken_during_the_setup_gives_the_new_profile_another_one() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let store = store_in(directory.path());
        let mut registry = load_provider_registry(&store)?;
        let intent = ollama_intent(&registry, "http://127.0.0.1:11434", "qwen3:8b");
        let planned_id = intent.profile.id.clone();
        let mut other = load_provider_registry(&store)?;
        update_provider_registry(&store, &mut other, |registry| {
            registry
                .upsert(ProviderProfile::new(
                    planned_id.clone(),
                    ProviderKind::Ollama,
                    "mistral:7b".to_owned(),
                ))
                .map_err(anyhow::Error::from)
        })?;

        let (_, saved) = save_ai_setup(&store, &mut registry, &intent)?;
        assert_ne!(saved.id, planned_id);
        let on_disk = load_provider_registry(&store)?;
        assert_eq!(
            on_disk.get(&planned_id).map(|profile| profile.model.as_str()),
            Some("mistral:7b")
        );
        assert_eq!(on_disk.get(&saved.id).map(|profile| profile.model.as_str()), Some("qwen3:8b"));
        Ok(())
    }

    use crate::cli::prompter::Script;

    fn address_question() -> Question<'static> {
        Question::required("Adresse du serveur")
    }

    #[test]
    fn a_malformed_address_is_explained_and_asked_again() -> Result<()> {
        let mut script =
            Script::new("pas une adresse\nhttp://\nftp://host/v1\nhttps://api.example.org/v1/\n");
        let (address, allow_http) = ask_address(
            &mut script,
            address_question(),
            "compatible",
            ProviderKind::OpenAiCompatible,
            None,
        )?;
        assert_eq!(address, "https://api.example.org/v1");
        assert!(!allow_http);
        let shown = script.shown();
        assert_eq!(shown.matches("corrige ou Ctrl+C pour arrêter").count(), 3, "{shown}");
        assert!(!shown.contains("--allow-insecure-http"), "{shown}");
        assert!(shown.contains("doit commencer par https://"), "{shown}");
        Ok(())
    }

    #[test]
    fn plain_http_to_a_public_server_is_refused_with_the_forcing_command() -> Result<()> {
        let mut script = Script::new("http://example.com/v1\nhttps://example.com/v1\n");
        let (address, allow_http) = ask_address(
            &mut script,
            address_question(),
            "compatible",
            ProviderKind::OpenAiCompatible,
            None,
        )?;
        assert_eq!((address.as_str(), allow_http), ("https://example.com/v1", false));
        let shown = script.shown();
        assert!(shown.contains("un serveur public doit utiliser https"), "{shown}");
        assert!(
            shown.contains(
                "`nemo config providers connections add compatible --kind openai-compatible --base-url http://example.com/v1 --allow-insecure-http`"
            ),
            "{shown}"
        );
        assert!(!shown.contains("Autoriser HTTP"), "aucune question : c'est un refus");
        Ok(())
    }

    #[test]
    fn plain_http_on_the_local_network_is_confirmed() -> Result<()> {
        let mut script = Script::new("http://192.168.1.5:8080/v1\noui\n");
        let (address, allow_http) = ask_address(
            &mut script,
            address_question(),
            "compatible",
            ProviderKind::OpenAiCompatible,
            None,
        )?;
        assert_eq!((address.as_str(), allow_http), ("http://192.168.1.5:8080/v1", true));
        assert!(script.shown().contains("circuleront en clair sur ton réseau"));
        Ok(())
    }

    #[test]
    fn declining_plain_http_on_the_local_network_asks_for_another_address() -> Result<()> {
        let mut script = Script::new("http://nas.local:8080\nnon\nhttps://nas.example.org\n");
        let (address, allow_http) = ask_address(
            &mut script,
            address_question(),
            "compatible",
            ProviderKind::OpenAiCompatible,
            None,
        )?;
        assert_eq!((address.as_str(), allow_http), ("https://nas.example.org", false));
        assert_eq!(script.shown().matches("Autoriser HTTP").count(), 1);
        Ok(())
    }

    #[test]
    fn an_address_already_trusted_over_http_is_not_asked_again() -> Result<()> {
        let mut script = Script::new("http://192.168.1.5:8080/v1\n");
        let (address, allow_http) = ask_address(
            &mut script,
            address_question(),
            "compatible",
            ProviderKind::OpenAiCompatible,
            Some("http://192.168.1.5:8080/v1"),
        )?;
        assert_eq!((address.as_str(), allow_http), ("http://192.168.1.5:8080/v1", true));
        assert!(!script.shown().contains("Autoriser HTTP"));
        Ok(())
    }

    #[test]
    fn a_public_address_already_trusted_over_http_is_kept() -> Result<()> {
        let mut script = Script::new("http://example.com/v1\n");
        let (address, allow_http) = ask_address(
            &mut script,
            address_question(),
            "compatible",
            ProviderKind::OpenAiCompatible,
            Some("http://example.com/v1/"),
        )?;
        assert_eq!((address.as_str(), allow_http), ("http://example.com/v1", true));
        let shown = script.shown();
        assert!(!shown.contains("un serveur public doit utiliser https"), "{shown}");
        assert!(!shown.contains("Autoriser HTTP"), "{shown}");
        Ok(())
    }

    #[test]
    fn the_local_server_default_is_accepted_without_a_question() -> Result<()> {
        let mut script = Script::new("\n");
        let question =
            Question::with_default("Adresse du serveur", ProviderKind::Ollama.default_base_url());
        let (address, allow_http) =
            ask_address(&mut script, question, "ollama", ProviderKind::Ollama, None)?;
        assert_eq!(address, ProviderKind::Ollama.default_base_url().trim_end_matches('/'));
        assert!(!allow_http);
        Ok(())
    }

    #[test]
    fn a_model_name_is_checked_before_anything_is_tested_or_saved() -> Result<()> {
        let mut script = Script::new("gpt\u{7}x\n\ngpt-5.1\n");
        assert_eq!(ask_model(&mut script, ProviderKind::OpenAi)?, "gpt-5.1");
        let shown = script.shown();
        assert!(shown.contains("caractères interdits ; corrige ou Ctrl+C pour arrêter"), "{shown}");
        assert!(shown.contains("Cette valeur est obligatoire."), "{shown}");

        let mut script = Script::new("models/gemini\ngemini-2.5-pro\n");
        assert_eq!(ask_model(&mut script, ProviderKind::Gemini)?, "gemini-2.5-pro");
        assert!(script.shown().contains("caractères interdits"));
        Ok(())
    }

    fn inspection(
        source: CredentialSource,
        keyring: CredentialKeyringStatus,
        variable: Option<&str>,
    ) -> nemo_ai::ProviderCredentialInspection {
        nemo_ai::ProviderCredentialInspection {
            connection: Some("google".to_owned()),
            source,
            keyring,
            environment_variable: variable.map(str::to_owned),
            keyring_error: None,
            keyring_failure: None,
            bound_url: None,
        }
    }

    fn labels(choices: &[(String, KeyChoice)]) -> Vec<&str> {
        choices.iter().map(|(label, _)| label.as_str()).collect()
    }

    #[test]
    fn a_key_from_the_environment_is_named_after_its_variable() {
        let env = inspection(
            CredentialSource::Environment,
            CredentialKeyringStatus::Missing,
            Some("GEMINI_API_KEY"),
        );
        let choices = credential_choices(&env, Some("GEMINI_API_KEY"), false, |_| true);
        assert_eq!(
            labels(&choices),
            [
                "Garder la clé de la variable GEMINI_API_KEY",
                "Saisir la clé (gardée dans le trousseau)"
            ]
        );
        assert_eq!(choices[0].1, KeyChoice::Variable("GEMINI_API_KEY".to_owned()));
        assert!(choices.iter().all(|(_, choice)| *choice != KeyChoice::Stored));
    }

    #[test]
    fn a_key_in_the_keyring_is_named_as_such() {
        let stored =
            inspection(CredentialSource::SystemKeyring, CredentialKeyringStatus::Present, None);
        let choices = credential_choices(&stored, Some("GEMINI_API_KEY"), false, |_| false);
        assert_eq!(
            labels(&choices),
            [
                "Garder la clé déjà enregistrée (trousseau)",
                "Saisir la clé (gardée dans le trousseau)"
            ]
        );
        assert_eq!(choices[0].1, KeyChoice::Stored);
    }

    #[test]
    fn a_variable_that_holds_a_value_is_offered_next_to_the_stored_key() {
        let stored =
            inspection(CredentialSource::SystemKeyring, CredentialKeyringStatus::Present, None);
        let choices = credential_choices(&stored, Some("GEMINI_API_KEY"), false, |_| true);
        assert_eq!(
            labels(&choices),
            [
                "Garder la clé déjà enregistrée (trousseau)",
                "Utiliser la variable GEMINI_API_KEY",
                "Saisir la clé (gardée dans le trousseau)"
            ]
        );
    }

    #[test]
    fn an_unreachable_keyring_does_not_offer_to_type_the_key() {
        let none = inspection(CredentialSource::None, CredentialKeyringStatus::Unavailable, None);
        assert!(credential_choices(&none, Some("GEMINI_API_KEY"), true, |_| false).is_empty());
        let choices = credential_choices(&none, Some("GEMINI_API_KEY"), true, |_| true);
        assert_eq!(labels(&choices), ["Utiliser la variable GEMINI_API_KEY"]);
    }

    #[test]
    fn choosing_the_variable_of_an_environment_key_never_keeps_a_stored_key() -> Result<()> {
        let env = inspection(
            CredentialSource::Environment,
            CredentialKeyringStatus::Missing,
            Some("GEMINI_API_KEY"),
        );
        let mut connection = ProviderConnection::new("google".to_owned(), ProviderKind::Gemini);
        connection.credential_env = Some("GEMINI_API_KEY".to_owned());
        let mut request = ConnectionRequest {
            id: "google".to_owned(),
            kind: ProviderKind::Gemini,
            base_url: None,
            transport: TransportOptions::default(),
        };
        let support = DiscoverySupport::for_kind(ProviderKind::Gemini);
        let mut script = Script::new("1\n");
        let typed = choose_credential(
            &mut script,
            &mut request,
            &connection,
            &env,
            &support,
            &mut Vec::new(),
        )?;
        assert_eq!(typed, None);
        assert_eq!(request.transport.api_key_env.as_deref(), Some("GEMINI_API_KEY"));
        assert!(script.shown().contains("Garder la clé de la variable"), "{}", script.shown());
        assert!(!script.shown().contains("déjà enregistrée"));
        Ok(())
    }

    #[test]
    fn an_unreachable_keyring_without_a_value_still_asks_for_a_variable() -> Result<()> {
        // Aucun nom usuel pour un service compatible : la variable suggérée est
        // celle du conseil, et la connexion la déclare.
        let mut inspected =
            inspection(CredentialSource::None, CredentialKeyringStatus::Unavailable, None);
        inspected.keyring_failure = Some(nemo_ai::SecretStoreFailure::Unavailable);
        let connection =
            ProviderConnection::new("zz-nemo-test".to_owned(), ProviderKind::OpenAiCompatible);
        let mut request = ConnectionRequest {
            id: "zz-nemo-test".to_owned(),
            kind: ProviderKind::OpenAiCompatible,
            base_url: Some("http://127.0.0.1:9".to_owned()),
            transport: TransportOptions::default(),
        };
        let support = DiscoverySupport::for_kind(ProviderKind::OpenAiCompatible);
        let mut notes = Vec::new();
        let mut script = Script::new("\n");
        let typed = choose_credential(
            &mut script,
            &mut request,
            &connection,
            &inspected,
            &support,
            &mut notes,
        )?;
        assert_eq!(typed, None);
        assert_eq!(request.transport.api_key_env.as_deref(), Some("NEMO_ZZ_NEMO_TEST_API_KEY"));
        assert_eq!(notes, [environment_variable_note("NEMO_ZZ_NEMO_TEST_API_KEY")]);
        Ok(())
    }

    #[test]
    fn a_key_problem_offers_to_retype_the_key_not_to_retry() {
        let labels = |options: Vec<(String, Recovery)>| {
            options.into_iter().map(|(label, _)| label).collect::<Vec<_>>()
        };
        assert!(is_credential_problem(&DiscoveryError::Unauthorized(401)));
        assert!(is_credential_problem(&DiscoveryError::MissingVariable("X".to_owned())));
        assert!(!is_credential_problem(&DiscoveryError::Transport("x".to_owned())));
        assert_eq!(
            labels(recovery_options(true, true)),
            ["Ressaisir la clé", "Saisir le nom du modèle à la main"]
        );
        assert_eq!(labels(recovery_options(true, false)), ["Saisir le nom du modèle à la main"]);
        assert_eq!(
            labels(recovery_options(false, true)),
            ["Réessayer", "Saisir le nom du modèle à la main"]
        );
    }

    #[test]
    fn a_service_that_needs_a_key_is_never_read_without_one() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let resolver = store_in(directory.path()).credential_resolver();
        let mut connection = unreachable_connection(ProviderKind::OpenAiCompatible, "zz-nemo-test");
        connection.credential_env = Some("NEMO_ZZ_NEMO_TEST_UNSET_KEY".to_owned());
        assert!(key_missing(&resolver, &connection, true, None));
        assert!(!key_missing(&resolver, &connection, true, Some("sk-typed")));
        // Un service qui n'en demande pas se lit sans clé.
        assert!(!key_missing(&resolver, &connection, false, None));
        Ok(())
    }

    #[test]
    fn an_unreachable_service_still_offers_to_retry_the_model_list() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let resolver = store_in(directory.path()).credential_resolver();
        let connection = unreachable_connection(ProviderKind::OpenAiCompatible, "zz-nemo-test");
        let mut script = Script::new("2\n");
        let step =
            list_models(&mut script, &resolver, &connection, None, ProviderKind::OpenAiCompatible)?;
        assert!(matches!(step, ModelsStep::Listed(None)));
        assert!(script.shown().contains("Réessayer"), "{}", script.shown());
        Ok(())
    }

    fn gemini_request() -> ConnectionRequest {
        ConnectionRequest {
            id: "google".to_owned(),
            kind: ProviderKind::Gemini,
            base_url: None,
            transport: TransportOptions::default(),
        }
    }

    #[test]
    fn two_different_keys_offer_to_retype_or_to_use_a_variable() -> Result<()> {
        // Resaisie : la seconde paire est confirmée.
        let mut request = gemini_request();
        let mut script = Script::new("a\nb\n1\nsecret\nsecret\n");
        let typed = enter_key(&mut script, &mut request, Some("GEMINI_API_KEY"))?;
        assert_eq!(typed.as_deref(), Some("secret"));
        assert!(script.shown().contains("ne sont pas identiques"), "{}", script.shown());

        // Variable : un nom invalide est redemandé, puis aucune clé n'est à ranger.
        let mut request = gemini_request();
        let mut script = Script::new("a\nb\n2\nma cle\nMA_CLE\n");
        let typed = enter_key(&mut script, &mut request, None)?;
        assert_eq!(typed, None);
        assert_eq!(request.transport.api_key_env.as_deref(), Some("MA_CLE"));
        let shown = script.shown();
        assert!(shown.contains("MA_CLE"), "{shown}");
        assert!(shown.contains("en majuscules, chiffres et _"), "{shown}");
        assert!(shown.contains("corrige ou Ctrl+C pour arrêter"), "{shown}");
        Ok(())
    }

    #[test]
    fn an_empty_key_is_refused_and_asked_again() -> Result<()> {
        // Entrée seule (ou Ctrl+D) n'est pas une clé : la saisie reprend.
        let mut request = gemini_request();
        let mut script = Script::new("\n1\nsecret\nsecret\n");
        let typed = enter_key(&mut script, &mut request, Some("GEMINI_API_KEY"))?;
        assert_eq!(typed.as_deref(), Some("secret"));
        assert!(script.shown().contains("La clé est vide"), "{}", script.shown());

        // Deux saisies vides ne valent pas une confirmation.
        let mut request = gemini_request();
        let mut script = Script::new("  \n2\nMA_CLE\n");
        let typed = enter_key(&mut script, &mut request, None)?;
        assert_eq!(typed, None);
        assert_eq!(request.transport.api_key_env.as_deref(), Some("MA_CLE"));
        Ok(())
    }

    #[test]
    fn a_keyring_that_refuses_the_key_moves_it_to_a_variable_after_one_more_write() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let store = store_in(directory.path());
        let mut registry = load_provider_registry(&store)?;
        let intent = ollama_intent(&registry, "http://127.0.0.1:11434", "qwen3:8b");
        save_ai_setup(&store, &mut registry, &intent)?;
        let connection = registry.connection("ollama").cloned().context("connexion enregistrée")?;

        let secrets = test_secret_store(directory.path());
        secrets.fail_on_with("connection:ollama", nemo_ai::SecretStoreFailure::Other);
        let refusal = store
            .store_connection_credential("ollama", "secret")
            .err()
            .context("le trousseau en panne aurait dû refuser")?;
        assert!(refusal.credential_store_failure().is_some());

        let mut notes = Vec::new();
        let mut script = Script::new("ollama\nOLLAMA_API_KEY\n");
        let (updated, in_keyring) = store_entered_key(
            &mut script,
            &store,
            &mut registry,
            &connection,
            "secret",
            &intent.profile.id,
            &mut notes,
        )?;
        assert!(!in_keyring);
        assert_eq!(updated.credential_env.as_deref(), Some("OLLAMA_API_KEY"));
        let shown = script.shown();
        assert!(shown.contains("Le trousseau du système refuse la clé"), "{shown}");
        let on_disk = load_provider_registry(&store)?;
        assert_eq!(
            on_disk.connection("ollama").and_then(|saved| saved.credential_env.as_deref()),
            Some("OLLAMA_API_KEY")
        );
        assert!(on_disk.get(&intent.profile.id).is_some(), "le profil reste enregistré");
        assert_eq!(secrets.secret("connection:ollama"), None, "aucune clé n'est rangée");
        // Les commandes affichées redéclarent la variable, sans `set-credential`.
        let commands = replay_commands(&ReplayPlan {
            connection: &updated,
            key_in_keyring: in_keyring,
            profile: &intent.profile,
            make_default: true,
            chosen_limits: &[],
            refreshed: false,
            tested: false,
            listed: false,
        });
        assert_eq!(commands.len(), 2, "{commands:?}");
        assert!(commands[0].contains("connections add"), "{commands:?}");
        assert!(commands[0].contains("--api-key-env OLLAMA_API_KEY"), "{commands:?}");
        assert!(commands.iter().all(|command| !command.contains("set-credential")), "{commands:?}");
        assert_eq!(notes, [environment_variable_note("OLLAMA_API_KEY")]);
        Ok(())
    }

    #[test]
    fn an_abandoned_variable_question_says_what_is_already_saved() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let store = store_in(directory.path());
        let mut registry = load_provider_registry(&store)?;
        let intent = ollama_intent(&registry, "http://127.0.0.1:11434", "qwen3:8b");
        save_ai_setup(&store, &mut registry, &intent)?;
        let connection = registry.connection("ollama").cloned().context("connexion enregistrée")?;
        let secrets = test_secret_store(directory.path());
        secrets.fail_on_with("connection:ollama", nemo_ai::SecretStoreFailure::Other);
        // L'entrée se ferme avant que le nom de la variable soit donné.
        let mut script = Script::new("");
        let error = store_entered_key(
            &mut script,
            &store,
            &mut registry,
            &connection,
            "secret",
            &intent.profile.id,
            &mut Vec::new(),
        )
        .err()
        .context("la question abandonnée aurait dû échouer")?;
        let message = format!("{error:#}");
        assert!(message.contains("sont enregistrés, sans clé"), "{message}");
        assert!(message.contains("set-credential"), "{message}");
        Ok(())
    }

    /// Tout ce que le setup a décidé, pour construire les commandes à rejouer.
    fn full_plan<'a>(
        connection: &'a ProviderConnection,
        profile: &'a ProviderProfile,
    ) -> ReplayPlan<'a> {
        ReplayPlan {
            connection,
            key_in_keyring: true,
            profile,
            make_default: true,
            chosen_limits: &[ModelLimit::ContextTokens, ModelLimit::OutputTokens],
            refreshed: true,
            tested: true,
            listed: true,
        }
    }

    fn position(commands: &[String], needle: &str) -> Result<usize> {
        commands
            .iter()
            .position(|command| command.contains(needle))
            .with_context(|| format!("`{needle}` absente de {commands:?}"))
    }

    #[test]
    fn the_printed_commands_come_in_replay_order() -> Result<()> {
        let intent = ollama_intent(&ProviderRegistry::default(), "http://127.0.0.1:11434", "m");
        let commands = replay_commands(&full_plan(&intent.plan.connection, &intent.profile));
        let order = [
            "connections add",
            "connections set-credential",
            "providers add",
            "set-model-limits",
            "providers refresh",
            "providers test",
            "providers models",
        ];
        let at: Vec<usize> =
            order.iter().map(|needle| position(&commands, needle)).collect::<Result<_>>()?;
        assert!(at.windows(2).all(|pair| pair[0] < pair[1]), "{commands:?}");
        assert_eq!(commands.len(), order.len(), "{commands:?}");
        Ok(())
    }

    #[test]
    fn a_test_that_did_not_run_and_limits_not_chosen_are_not_printed() -> Result<()> {
        let intent = ollama_intent(&ProviderRegistry::default(), "http://127.0.0.1:11434", "m");
        let plan = ReplayPlan {
            key_in_keyring: false,
            chosen_limits: &[],
            refreshed: false,
            tested: false,
            listed: false,
            ..full_plan(&intent.plan.connection, &intent.profile)
        };
        let commands = replay_commands(&plan);
        assert_eq!(commands.len(), 2, "{commands:?}");
        assert!(commands[0].contains("connections add") && commands[1].contains("providers add"));
        Ok(())
    }

    #[test]
    fn only_the_limits_chosen_here_are_set_and_every_command_parses() -> Result<()> {
        let mut intent = ollama_intent(&ProviderRegistry::default(), "http://127.0.0.1:11434", "m");
        intent.profile.max_context_tokens = Some(65_536);
        intent.profile.max_supported_output_tokens = Some(4_096);
        intent.profile.large_context_confirmed = Some(65_536);
        let plan = ReplayPlan {
            chosen_limits: &[ModelLimit::ContextTokens, ModelLimit::OutputTokens],
            ..full_plan(&intent.plan.connection, &intent.profile)
        };
        let commands = replay_commands(&plan);
        // Une grande fenêtre se confirme : `set-context-limit --yes`, puis la sortie.
        let window = &commands[position(&commands, "set-context-limit")?];
        assert!(window.contains("--tokens 65536") && window.contains("--yes"), "{window}");
        let output = &commands[position(&commands, "set-model-limits")?];
        assert!(output.contains("--max-output-capacity-tokens 4096"), "{output}");
        assert!(!output.contains("--max-context-tokens"), "{output}");
        for command in &commands {
            let words = command.split_whitespace().skip(1);
            Cli::try_parse_from(std::iter::once("nemo").chain(words))
                .with_context(|| format!("`{command}` ne se rejoue pas"))?;
        }
        Ok(())
    }

    /// Rejoue une commande `nemo config providers ...` imprimée, dans `config`.
    fn replay(config: &Path, printed: &str) -> Result<()> {
        let words = printed.strip_prefix("nemo ").context("une commande nemo est attendue")?;
        let cli = Cli::try_parse_from(std::iter::once("nemo").chain(words.split_whitespace()))
            .with_context(|| format!("`{printed}` ne se rejoue pas"))?;
        let Command::Config { command: ConfigCommand::Providers { command } } = cli.command else {
            anyhow::bail!("`{printed}` n'est pas une commande de fournisseurs");
        };
        crate::cli::configuration::paths::with_config_directory(config, || {
            run_provider_config(command, true, true, cli.yes)
        })
    }

    /// Le registre sans l'horodatage de ses écritures, pour le comparer.
    fn comparable(store: &AiConfigStore) -> Result<serde_json::Value> {
        let mut registry = serde_json::to_value(load_provider_registry(store)?)?;
        fn strip(value: &mut serde_json::Value) {
            match value {
                serde_json::Value::Object(map) => {
                    map.retain(|key, _| !key.ends_with("_at"));
                    map.values_mut().for_each(strip);
                }
                serde_json::Value::Array(items) => items.iter_mut().for_each(strip),
                _ => {}
            }
        }
        strip(&mut registry);
        Ok(registry)
    }

    #[test]
    fn the_printed_commands_rebuild_the_same_registry() -> Result<()> {
        // (adresse, HTTP clair permis, fenêtre choisie)
        for (address, allow_http, window) in [
            ("http://127.0.0.1:11434", false, 8_192),
            ("http://192.168.1.20:11434", true, 8_192),
            ("http://127.0.0.1:11434", false, 65_536),
        ] {
            let first = tempfile::tempdir()?;
            let store = store_in(first.path());
            let mut registry = load_provider_registry(&store)?;
            let mut intent = ollama_intent_over(&registry, address, "qwen3:8b", allow_http);
            intent.profile.max_context_tokens = Some(window);
            intent.profile.max_supported_output_tokens = Some(window);
            intent.profile.large_context_confirmed = (window > 32_768).then_some(window);
            let (_, saved) = save_ai_setup(&store, &mut registry, &intent)?;
            let connection = load_provider_registry(&store)?
                .connection("ollama")
                .cloned()
                .context("connexion enregistrée")?;

            let commands = replay_commands(&ReplayPlan {
                key_in_keyring: false,
                refreshed: false,
                tested: false,
                listed: false,
                ..full_plan(&connection, &saved)
            });
            let second = tempfile::tempdir()?;
            for command in &commands {
                replay(second.path(), command)?;
            }
            assert_eq!(
                comparable(&store_in(second.path()))?,
                comparable(&store)?,
                "{address} {window} : {commands:?}"
            );
        }
        Ok(())
    }

    /// Faux serveur Ollama sur la boucle locale : `/api/tags`, `/api/show` et
    /// `/api/chat`, une requête à la fois, jusqu'à ce qu'on l'arrête.
    struct OllamaStub {
        address: String,
        stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
        handle: Option<std::thread::JoinHandle<()>>,
    }

    impl OllamaStub {
        fn start() -> Result<Self> {
            use std::io::{Read, Write};
            let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
            let address = format!("http://{}", listener.local_addr()?);
            let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let flag = stop.clone();
            let handle = std::thread::spawn(move || {
                for stream in listener.incoming() {
                    if flag.load(std::sync::atomic::Ordering::SeqCst) {
                        return;
                    }
                    let Ok(mut stream) = stream else { continue };
                    let mut request = Vec::new();
                    let mut chunk = [0_u8; 4096];
                    while !request.windows(4).any(|window| window == b"\r\n\r\n") {
                        match stream.read(&mut chunk) {
                            Ok(0) | Err(_) => break,
                            Ok(read) => request.extend_from_slice(&chunk[..read]),
                        }
                    }
                    let head = String::from_utf8_lossy(&request).into_owned();
                    let body = if head.contains("/api/tags") {
                        serde_json::json!({ "models": [{ "name": "qwen3:8b" }] })
                    } else if head.contains("/api/show") {
                        serde_json::json!({
                            "capabilities": ["completion"],
                            "model_info": {
                                "general.architecture": "qwen3",
                                "qwen3.context_length": 40_960
                            }
                        })
                    } else {
                        serde_json::json!({
                            "message": { "role": "assistant", "content": "{\"ok\":true}" },
                            "done": true
                        })
                    }
                    .to_string();
                    let response = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = stream.write_all(response.as_bytes());
                }
            });
            Ok(Self { address, stop, handle: Some(handle) })
        }
    }

    impl Drop for OllamaStub {
        fn drop(&mut self) {
            self.stop.store(true, std::sync::atomic::Ordering::SeqCst);
            let _ = std::net::TcpStream::connect(self.address.trim_start_matches("http://"));
            if let Some(handle) = self.handle.take() {
                let _ = handle.join();
            }
        }
    }

    /// Une adresse de la boucle locale où rien n'écoute.
    fn dead_address() -> Result<String> {
        let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
        Ok(format!("http://{}", listener.local_addr()?))
    }

    #[test]
    fn the_guided_flow_runs_connection_listing_test_window_and_one_write() -> Result<()> {
        let stub = OllamaStub::start()?;
        let directory = tempfile::tempdir()?;
        let store = store_in(directory.path());
        let mut registry = load_provider_registry(&store)?;
        let mut session = SetupSession::new(directory.path().to_path_buf(), None);
        // adresse, premier modèle listé, première fenêtre proposée.
        let answers = format!("{}\n1\n1\n", stub.address);
        let mut script = Script::new(&answers);
        configure_provider(&mut script, &mut session, &store, &mut registry, ProviderKind::Ollama)?;

        let on_disk = load_provider_registry(&store)?;
        let connection = on_disk.connection("ollama").context("connexion enregistrée")?;
        assert_eq!(connection.base_url.as_deref(), Some(stub.address.as_str()));
        let profile = on_disk
            .default_for(AiCapability::TextGeneration)
            .context("profil par défaut enregistré")?
            .clone();
        assert_eq!(profile.model, "qwen3:8b");
        assert_eq!(profile.connection.as_deref(), Some("ollama"));
        let window = ollama_window_presets().first().copied();
        assert_eq!(profile.max_context_tokens, window);
        assert!(
            session.recap.iter().any(|(function, choice)| function == "IA"
                && choice == &format!("{} · qwen3:8b", profile.id)),
            "{:?}",
            session.recap
        );
        let shown = script.shown();
        let order = [
            "Adresse du serveur",
            "contexte jusqu'à 40 960",
            "Test de qwen3:8b",
            "jetons : le maximum",
        ];
        let positions: Vec<usize> = order.iter().filter_map(|text| shown.find(text)).collect();
        assert_eq!(positions.len(), order.len(), "{shown}");
        assert!(positions.is_sorted(), "{shown}");

        // Les commandes imprimées reconstruisent le même registre.
        let commands = replay_commands(&ReplayPlan {
            key_in_keyring: false,
            refreshed: false,
            tested: false,
            listed: false,
            ..full_plan(connection, &profile)
        });
        let second = tempfile::tempdir()?;
        for command in &commands {
            replay(second.path(), command)?;
        }
        assert_eq!(comparable(&store_in(second.path()))?, comparable(&store)?, "{commands:?}");
        Ok(())
    }

    #[test]
    fn the_guided_flow_with_a_server_down_takes_the_typed_model_and_writes_a_valid_registry()
    -> Result<()> {
        let address = dead_address()?;
        let directory = tempfile::tempdir()?;
        let store = store_in(directory.path());
        let mut registry = load_provider_registry(&store)?;
        let mut session = SetupSession::new(directory.path().to_path_buf(), None);
        // adresse, « saisir le nom à la main », nom, « garder ce modèle quand même »,
        // première fenêtre proposée.
        let answers = format!("{address}\n2\nqwen3:8b\n2\n1\n");
        let mut script = Script::new(&answers);
        configure_provider(&mut script, &mut session, &store, &mut registry, ProviderKind::Ollama)?;

        let on_disk = load_provider_registry(&store)?;
        let profile = on_disk
            .default_for(AiCapability::TextGeneration)
            .context("profil par défaut enregistré")?;
        assert_eq!(profile.model, "qwen3:8b");
        profile.validate()?;
        assert!(on_disk.connection("ollama").is_some());
        assert_eq!(on_disk.providers.len(), 1);
        Ok(())
    }

    /// Une connexion `kind` vers une adresse où rien n'écoute : le test échoue
    /// aussitôt, sans réseau.
    fn unreachable_connection(kind: ProviderKind, id: &str) -> ProviderConnection {
        let request = ConnectionRequest {
            id: id.to_owned(),
            kind,
            base_url: Some("http://127.0.0.1:9".to_owned()),
            transport: TransportOptions {
                allow_insecure_http: true,
                ..TransportOptions::default()
            },
        };
        plan_connection(&ProviderRegistry::default(), &request).connection
    }

    #[test]
    fn without_a_key_the_model_is_taken_by_name_and_never_tested() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let resolver = store_in(directory.path()).credential_resolver();
        let connection = unreachable_connection(ProviderKind::OpenAiCompatible, "zz-nemo-test");
        let support = DiscoverySupport::for_kind(ProviderKind::OpenAiCompatible);
        let mut script = Script::new("gpt-x\n");
        let (model, probes) = choose_and_test_model(
            &mut script,
            &resolver,
            &connection,
            None,
            None,
            &support,
            false,
        )?;
        assert_eq!(model, "gpt-x");
        assert!(probes.is_empty());
        assert!(!script.shown().contains("Tester"), "{}", script.shown());
        Ok(())
    }

    #[test]
    fn a_local_server_test_is_announced_before_it_starts() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let resolver = store_in(directory.path()).credential_resolver();
        let connection = unreachable_connection(ProviderKind::Ollama, "ollama");
        let support = DiscoverySupport::for_kind(ProviderKind::Ollama);
        // Le modèle se saisit, le test part sans question, échoue, et l'on garde.
        let mut script = Script::new("qwen3:8b\n2\n");
        let (model, probes) =
            choose_and_test_model(&mut script, &resolver, &connection, None, None, &support, true)?;
        assert_eq!(model, "qwen3:8b");
        assert_eq!(probes.len(), 1);
        let shown = script.shown();
        assert!(
            shown.contains("Test de qwen3:8b : ")
                && shown.contains("le premier appel charge le modèle en mémoire"),
            "{shown}"
        );
        assert!(!shown.contains("Tester qwen3:8b maintenant"), "{shown}");
        let announced = shown.find("le premier appel charge").unwrap_or(usize::MAX);
        let failed = shown.find("Le test n'a pas réussi").unwrap_or(0);
        assert!(announced < failed, "{shown}");
        Ok(())
    }

    #[test]
    fn a_test_with_a_cost_still_asks_before_it_starts() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let resolver = store_in(directory.path()).credential_resolver();
        let connection = unreachable_connection(ProviderKind::OpenAi, "openai");
        let support = DiscoverySupport::for_kind(ProviderKind::OpenAi);
        assert_ne!(support.probe_cost, ProbeCost::LocalCompute);
        let mut script = Script::new("gpt-5.1\nn\n");
        let (model, probes) =
            choose_and_test_model(&mut script, &resolver, &connection, None, None, &support, true)?;
        assert_eq!((model.as_str(), probes.len()), ("gpt-5.1", 0));
        assert!(script.shown().contains("Tester gpt-5.1 maintenant ?"), "{}", script.shown());
        Ok(())
    }

    #[test]
    fn an_empty_size_goes_back_to_the_window_menu() -> Result<()> {
        // Menu : 8 192, 32 768, le maximum 40 000, puis « Saisir une autre taille ».
        let mut script = Script::new("4\n\n1\n");
        let window = choose_ollama_window(&mut script, "ollama-qwen", "qwen3:8b", Some(40_000))?;
        assert_eq!(window, 8_192);
        let shown = script.shown();
        assert_eq!(shown.matches("Saisir une autre taille").count(), 2, "{shown}");
        assert!(shown.contains("Entrée vide : revenir au choix"), "{shown}");
        Ok(())
    }

    #[test]
    fn a_refused_size_says_why_and_a_valid_one_is_accepted() -> Result<()> {
        let mut script = Script::new("4\nabc\n0\n50000\n30000\n");
        let window = choose_ollama_window(&mut script, "ollama-qwen", "qwen3:8b", Some(40_000))?;
        assert_eq!(window, 30_000);
        let shown = script.shown();
        assert_eq!(
            shown.matches("un nombre entier de jetons est attendu, de 1 à 40000").count(),
            2
        );
        assert!(shown.contains("ce modèle n'accepte pas plus de 40000 jetons"), "{shown}");
        Ok(())
    }

    #[test]
    fn an_unpublished_served_window_may_stay_unknown() -> Result<()> {
        let mut profile =
            ProviderProfile::new("llama".to_owned(), ProviderKind::LlamaCpp, "m".to_owned());
        let mut script = Script::new("\n");
        let chosen = complete_model_limits(&mut script, &mut profile, None)?;
        assert!(chosen.is_empty());
        assert_eq!(profile.max_context_tokens, None);
        assert_eq!(profile.max_supported_output_tokens, None);
        assert!(script.shown().contains("Entrée vide : inconnue"), "{}", script.shown());

        let mut script = Script::new("16384\n");
        let mut profile =
            ProviderProfile::new("llama".to_owned(), ProviderKind::LlamaCpp, "m".to_owned());
        complete_model_limits(&mut script, &mut profile, None)?;
        assert_eq!(profile.max_context_tokens, Some(16_384));
        assert_eq!(profile.max_supported_output_tokens, Some(16_384));
        Ok(())
    }

    #[test]
    fn a_maximum_output_above_the_window_is_refused_and_asked_again() -> Result<()> {
        let mut profile = ProviderProfile::new(
            "service".to_owned(),
            ProviderKind::OpenAiCompatible,
            "gpt-x".to_owned(),
        );
        let mut script = Script::new("4096\n99999\n4097\n4000\n");
        complete_model_limits(&mut script, &mut profile, None)?;
        assert_eq!(profile.max_context_tokens, Some(4_096));
        assert_eq!(profile.max_supported_output_tokens, Some(4_000));
        let shown = script.shown();
        assert!(
            shown
                .contains("la sortie maximale ne peut pas dépasser la fenêtre de contexte (4 096)"),
            "{shown}"
        );
        assert_eq!(shown.matches("ne peut pas dépasser").count(), 2, "{shown}");
        Ok(())
    }
}
