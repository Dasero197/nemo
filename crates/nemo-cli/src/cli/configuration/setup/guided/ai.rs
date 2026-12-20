//! Section IA du setup guidé : accès, connexion et clé, liste des modèles du
//! compte, test facultatif au coût annoncé, puis profil par défaut.
//!
//! Chaque étape est celle d'une commande existante : `connections add`,
//! `connections set-credential`, `models`, `test`, `add` et `refresh`. Nemo ne
//! tient aucun classement des modèles : la liste suit ce que le fournisseur
//! publie, et le choix revient à l'utilisateur.
use super::*;
use crate::cli::prompter::{Question, Refusal, Terminal, as_typed, ask};

use crate::cli::hints::{
    self, ConnectionAddress, ConnectionSpec, ModelLimit, ProfileSource, ProviderTarget, Quota,
};
use nemo_ai::{
    CredentialKeyringStatus, DiscoveredModel, DiscoveryError, DiscoverySupport, DiscoveryTarget,
    Evidence, ModelListing, ProbeCost, ProbeReport, ProviderDiscovery, apply_refresh,
    plan_profile_refresh,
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

fn kind_label(kind: ProviderKind) -> &'static str {
    match kind {
        ProviderKind::Anthropic => "Anthropic (Claude)",
        ProviderKind::Gemini => "Google (Gemini)",
        ProviderKind::OpenAi => "OpenAI",
        ProviderKind::OpenAiCompatible => "Service compatible OpenAI",
        ProviderKind::Ollama => "Ollama",
        ProviderKind::LlamaCpp => "llama.cpp (llama-server)",
    }
}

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

pub(super) fn ai_section(session: &mut SetupSession, badge: &str) -> Result<()> {
    let store = provider_config_store_in(&session.config_directory);
    let mut registry = load_provider_registry(&store)?;
    let mut page = section_page(SetupSectionArg::Ai, badge);
    page.add_paragraph(
        "L'IA est facultative. Elle rédige les digests de séance et sert aux autres fonctions marquées IA ; tout le reste fonctionne sans.",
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
    configure_provider(session, &store, &mut registry, kind)
}

fn choose_kind(kinds: &[ProviderKind]) -> Result<ProviderKind> {
    let labels: Vec<String> = kinds.iter().map(|kind| kind_label(*kind).to_owned()).collect();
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
    session: &mut SetupSession,
    store: &AiConfigStore,
    registry: &mut ProviderRegistry,
    kind: ProviderKind,
) -> Result<()> {
    let support = DiscoverySupport::for_kind(kind);
    let mut commands = Vec::new();
    let mut notes = Vec::new();
    let resolver = store.credential_resolver();
    // Rien n'est écrit avant la fin : questions, liste et test travaillent sur ce
    // qui sera enregistré, puis une seule transaction l'écrit sur le registre relu.

    // 1. La connexion : une adresse et une clé, partagées par les profils du compte.
    let connection_id = default_connection_id(kind);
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
        let address = ask(&mut Terminal, question, as_typed)?;
        let address = address.trim().trim_end_matches('/').to_owned();
        // L'adresse par défaut reste implicite, sauf pour quitter une adresse choisie.
        let default = address == kind.default_base_url().trim_end_matches('/');
        request.base_url = (!default || current_url.is_some()).then_some(address);
    }
    let draft = plan_connection(registry, &request);
    // Une adresse qui change emmène les profils de la connexion : l'utilisateur
    // le confirme avant toute autre question.
    if let Some(question) = connection_retarget_question(registry, &resolver, &draft)
        && !prompt_yes_no(&question)?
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
                || prompt_yes_no("Ce service demande-t-il une clé d'API ?")?));
    let entered_key = if needs_key {
        choose_credential(&mut request, &draft.connection, &inspection, &support)?
    } else {
        None
    };
    let plan = plan_connection(registry, &request);
    let connection = plan.connection.clone();
    commands.push(connection_command(&connection));
    if entered_key.is_some() {
        commands.push(hints::connection_set_credential(&connection.id).to_string());
    }
    // Le registre tel qu'il sera après l'enregistrement de la connexion : ses
    // profils suivent sa nouvelle adresse.
    let mut planned = registry.clone();
    planned.upsert_connection(connection.clone()).map_err(anyhow::Error::from)?;

    // 2. Les modèles que le compte voit, puis le choix et le test.
    let key = entered_key.as_deref();
    let listing = list_models(&resolver, &connection, key, kind, &mut commands)?;
    let (model, probes) =
        choose_and_test_model(&resolver, &connection, key, listing.as_ref(), &support)?;
    commands
        .push(hints::provider_test(ProviderTarget::Connection(&connection.id), &model).to_string());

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
    if complete_model_limits(&mut profile, listing.as_ref())? {
        commands.push(
            hints::provider_set_model_limits(
                &profile.id,
                &[
                    (ModelLimit::ContextTokens, profile.max_context_tokens.map(u64::from)),
                    (ModelLimit::OutputTokens, profile.max_supported_output_tokens.map(u64::from)),
                ],
            )
            .to_string(),
        );
    }
    profile.validate().context("profil fournisseur invalide ; rien n'a été enregistré")?;
    let asked = planned.default_for(AiCapability::TextGeneration).is_some();
    let make_default = !asked
        || prompt_yes_no(&format!(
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
    if let Some(key) = entered_key {
        store.store_connection_credential(&connection.id, &key).map_err(|error| {
            anyhow::anyhow!(
                "{:#} ; la connexion `{}` et le profil `{}` sont enregistrés",
                connection_store_failure(&error, &connection),
                connection.id,
                profile.id
            )
        })?;
    }
    if profile.max_context_tokens.is_none() || profile.max_supported_output_tokens.is_none() {
        notes.push(format!(
            "Sans fenêtre de contexte ni sortie maximale, le moteur IA refuse ce profil : relève-les dans la documentation du modèle, puis `{}`.",
            hints::provider_set_model_limits(&profile.id, &ModelLimit::ALL.map(|limit| (limit, None)))
        ));
    }
    commands.push(
        hints::provider_add(
            Some(&profile.id),
            ProfileSource::Connection(&connection.id),
            Some(&profile.model),
            make_default,
        )
        .to_string(),
    );
    if !refresh.updates.is_empty() {
        commands.push(hints::provider_refresh(&profile.id).to_string());
    }
    let quotas = hints::provider_set_runtime(&profile.id, &Quota::ALL.map(|quota| (quota, None)));

    // 5. Les quotas du compte : jamais devinés.
    match (support.rate_limits_page.as_deref(), kind) {
        (_, ProviderKind::Ollama | ProviderKind::LlamaCpp) => {}
        (Some(page), _) => notes.push(format!(
            "Tes limites (requêtes par minute, tokens par minute, requêtes par jour) sont sur {page}. Reporte-les pour que Nemo espace ses requêtes : `{quotas}`."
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
    if kind.requires_api_credential() {
        rows.push(("Clé", credential_summary(&resolver, &connection)));
    }
    session.note("IA", format!("{} · {}", profile.id, profile.model));
    emit_section_done(SetupSectionArg::Ai, &rows, &commands, &notes)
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

/// Où lire la clé : celle déjà enregistrée, une variable d'environnement, ou une
/// saisie masquée rangée dans le trousseau à la fin du setup. Retourne la clé
/// saisie, jamais affichée. Un trousseau hors d'atteinte n'est pas proposé : la
/// saisie serait perdue.
fn choose_credential(
    request: &mut ConnectionRequest,
    connection: &ProviderConnection,
    inspection: &nemo_ai::ProviderCredentialInspection,
    support: &DiscoverySupport,
) -> Result<Option<String>> {
    let kind = connection.kind;
    let variable = connection
        .credential_env
        .clone()
        .or_else(|| default_credential_env(kind).map(str::to_owned));
    let stored = inspection.keyring == CredentialKeyringStatus::Present;
    let unreachable =
        inspection.keyring_failure.is_some_and(nemo_ai::SecretStoreFailure::is_unreachable);
    let mut choices: Vec<(String, KeyChoice)> = Vec::new();
    if stored {
        choices.push(("Garder la clé déjà enregistrée".to_owned(), KeyChoice::Stored));
    }
    if let Some(variable) = variable.as_deref().filter(|name| credential_env_available(name)) {
        choices.push((format!("Utiliser la variable {variable}"), KeyChoice::Variable));
    }
    if !unreachable {
        choices.push(("Saisir la clé (gardée dans le trousseau)".to_owned(), KeyChoice::Enter));
    }
    let mut hint = PresentationModel::new();
    if unreachable {
        hint.add_paragraph(format!(
            "Le trousseau du système est hors d'atteinte ({}) : la clé ne peut pas y être rangée. {}",
            inspection.keyring_error.as_deref().unwrap_or("aucun service de secrets"),
            connection_environment_key_advice(connection)
        ));
    }
    if !stored && let Some(page) = support.api_keys_page.as_deref() {
        hint.add_paragraph(format!("Ta clé se crée et se retrouve sur {page}."));
    }
    if !hint.sections.is_empty() {
        emit_presentation(false, &hint)?;
    }
    let action = match choices.as_slice() {
        [] => return Ok(None),
        [(_, only)] => *only,
        _ => {
            let labels: Vec<String> = choices.iter().map(|(label, _)| label.clone()).collect();
            choices[prompt_function_key_choice("Clé d'API", &labels)?].1
        }
    };
    match action {
        KeyChoice::Variable => {
            request.transport.api_key_env = variable;
            Ok(None)
        }
        KeyChoice::Enter => prompt_masked_credential(&mut Terminal).map(Some),
        KeyChoice::Stored => Ok(None),
    }
}

/// Réponse à « Clé d'API ».
#[derive(Clone, Copy)]
enum KeyChoice {
    Stored,
    Variable,
    Enter,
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
        "absente".to_owned()
    }
}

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

/// Liste les modèles de la connexion ; en cas d'échec, propose de réessayer ou
/// de saisir le modèle à la main (`None`).
fn list_models(
    resolver: &nemo_ai::StoredCredentialResolver,
    connection: &ProviderConnection,
    key: Option<&str>,
    kind: ProviderKind,
    commands: &mut Vec<String>,
) -> Result<Option<ModelListing>> {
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
                commands.push(
                    hints::provider_models(
                        ProviderTarget::Connection(&connection.id),
                        Some(AiCapability::TextGeneration.as_str()),
                    )
                    .to_string(),
                );
                return Ok(Some(listing));
            }
            Err(error) => {
                let error = discovery_error(error, KeyOwner::Connection(connection));
                let mut failure = PresentationModel::with_title("Liste des modèles indisponible")
                    .with_badge(PresentationBadge::warning("Attention"));
                failure.add_paragraph(format!("{error:#}"));
                if matches!(kind, ProviderKind::Ollama | ProviderKind::LlamaCpp) {
                    failure.add_paragraph(
                        "Vérifie que le serveur est lancé (`ollama serve`, ou llama-server), puis réessaie.",
                    );
                }
                emit_presentation(false, &failure)?;
                let choices =
                    ["Réessayer".to_owned(), "Saisir le nom du modèle à la main".to_owned()];
                if prompt_function_key_choice("Que faire ?", &choices)? == 1 {
                    return Ok(None);
                }
            }
        }
    }
}

/// Complète la fenêtre et la sortie maximale que la liste n'a pas données ; rend
/// `true` si une valeur a été choisie ici. Un serveur Ollama réserve la mémoire de
/// la fenêtre demandée : elle se choisit. Un serveur local génère jusqu'à remplir sa
/// fenêtre : sa sortie maximale est la fenêtre elle-même. Ailleurs, les valeurs
/// viennent de la documentation du modèle, et rien n'est supposé.
fn complete_model_limits(
    profile: &mut ProviderProfile,
    listing: Option<&ModelListing>,
) -> Result<bool> {
    let missing_context = profile.max_context_tokens.is_none();
    let missing_output = profile.max_supported_output_tokens.is_none();
    if !missing_context && !missing_output {
        return Ok(false);
    }
    let maximum = listing
        .and_then(|listing| listing.get(&profile.model))
        .and_then(|model| model.context_tokens);
    match profile.kind {
        ProviderKind::Ollama | ProviderKind::LlamaCpp => {
            if missing_context {
                profile.max_context_tokens = Some(match profile.kind {
                    ProviderKind::Ollama => {
                        let window = choose_ollama_window(&profile.id, &profile.model, maximum)?;
                        // Une grande fenêtre vient d'être confirmée par sa question.
                        profile.large_context_confirmed =
                            needs_window_confirmation(ProviderKind::Ollama, window)
                                .then_some(window);
                        window
                    }
                    _ => prompt_served_window(maximum)?,
                });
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
                    prompt_optional_tokens("Fenêtre de contexte, en tokens")?;
            }
            if missing_output {
                profile.max_supported_output_tokens =
                    prompt_optional_tokens("Sortie maximale, en tokens")?;
            }
        }
    }
    // Des valeurs choisies ici n'appartiennent pas au rafraîchissement.
    if missing_context && profile.max_context_tokens.is_some() {
        nemo_ai::RefreshField::MaxContextTokens.forget(profile);
    }
    if missing_output && profile.max_supported_output_tokens.is_some() {
        nemo_ai::RefreshField::MaxSupportedOutputTokens.forget(profile);
    }
    Ok(profile.max_context_tokens.is_some() || profile.max_supported_output_tokens.is_some())
}

/// Fenêtre d'un modèle Ollama : Nemo la lui demande à chaque appel (`num_ctx`), et
/// Ollama en réserve toute la mémoire. Les tailles proposées viennent de
/// `ai.ollama.context_window_presets` et ne dépassent jamais le maximum publié par
/// le modèle ; une fenêtre plus grande que ces tailles se confirme.
fn choose_ollama_window(id: &str, model: &str, maximum: Option<u32>) -> Result<u32> {
    let mut page = PresentationModel::with_title(format!("Fenêtre de contexte de {model}"))
        .with_badge(PresentationBadge::info("Mémoire"));
    page.add_paragraph(
        "Ollama réserve la mémoire de toute la fenêtre demandée, avant même de lire le texte. Une grande fenêtre envoie plus de texte à la fois, mais demande plus de RAM (ou de mémoire vidéo).",
    );
    if let Some(maximum) = maximum {
        page.add_paragraph(format!(
            "Ce modèle accepte jusqu'à {} tokens.",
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
                format!("{tokens} tokens : le maximum du modèle, le plus de mémoire")
            } else if Some(size) == presets.first() {
                format!("{tokens} tokens : convient à la plupart des machines")
            } else {
                format!("{tokens} tokens : plus de texte, nettement plus de mémoire")
            }
        })
        .collect();
    labels.push("Saisir une autre taille".to_owned());
    loop {
        let choice = prompt_function_key_choice("Fenêtre", &labels)?;
        let window = match sizes.get(choice) {
            Some(size) => *size,
            None => loop {
                if let Some(tokens) = prompt_optional_tokens("Fenêtre, en tokens")? {
                    if maximum.is_none_or(|max| tokens <= max) {
                        break tokens;
                    }
                    crate::nemo_eprintln!(
                        "Ce modèle n'accepte pas plus de {} tokens.",
                        maximum.unwrap_or(tokens)
                    );
                }
            },
        };
        if !needs_window_confirmation(ProviderKind::Ollama, window)
            || prompt_yes_no(&format!(
                "{}. Garder cette fenêtre ?",
                large_window_warning(id, window)
            ))?
        {
            return Ok(window);
        }
    }
}

/// Fenêtre d'un serveur llama.cpp qui ne la publie pas : celle de son option `-c`.
fn prompt_served_window(maximum: Option<u32>) -> Result<u32> {
    let mut page = PresentationModel::new();
    page.add_paragraph(match maximum {
        Some(maximum) => format!(
            "Le serveur ne dit pas quelle fenêtre il sert : c'est la valeur de son option `-c` (le modèle accepte jusqu'à {} tokens).",
            format_provider_tokens(Some(u64::from(maximum)), "?")
        ),
        None => "Le serveur ne dit pas quelle fenêtre il sert : c'est la valeur de son option `-c`.".to_owned(),
    });
    emit_presentation(false, &page)?;
    loop {
        if let Some(tokens) = prompt_optional_tokens("Fenêtre servie, en tokens")? {
            return Ok(tokens);
        }
    }
}

/// Nombre de tokens saisi ; une ligne vide rend `None`.
fn prompt_optional_tokens(prompt: &str) -> Result<Option<u32>> {
    ask(&mut Terminal, Question::optional(prompt), |line| {
        let digits: String = line.chars().filter(|character| !character.is_whitespace()).collect();
        if digits.is_empty() {
            return Ok(None);
        }
        match digits.parse::<u32>() {
            Ok(tokens) if tokens > 0 => Ok(Some(tokens)),
            _ => Err(Refusal::invalid("un nombre entier de tokens est attendu, par exemple 32768")),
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

/// Choisit le modèle de génération et propose de le tester ; un échec ramène au choix.
fn choose_and_test_model(
    resolver: &nemo_ai::StoredCredentialResolver,
    connection: &ProviderConnection,
    key: Option<&str>,
    listing: Option<&ModelListing>,
    support: &DiscoverySupport,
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
            ask(&mut Terminal, Question::required("Nom exact du modèle"), as_typed)?
        } else {
            let mut labels: Vec<String> =
                candidates.iter().map(|model| candidate_label(model)).collect();
            labels.push("Saisir un autre modèle".to_owned());
            let selected = prompt_function_key_choice("Modèle", &labels)?;
            match candidates.get(selected) {
                Some(model) => model.id.clone(),
                None => ask(&mut Terminal, Question::required("Nom exact du modèle"), as_typed)?,
            }
        };
        let test = support.probe_cost == ProbeCost::LocalCompute
            || prompt_yes_no(&format!(
                "Tester {model} maintenant ? {}",
                cost_sentence(support.probe_cost, 1)
            ))?;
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
        if prompt_function_key_choice("Le test n'a pas réussi", &choices)? == 1 {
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

    /// Ce que le setup décide pour un serveur Ollama à `address`, sur `registry`.
    fn ollama_intent(registry: &ProviderRegistry, address: &str, model: &str) -> SetupIntent {
        let request = ConnectionRequest {
            id: "ollama".to_owned(),
            kind: ProviderKind::Ollama,
            base_url: Some(address.to_owned()),
            transport: TransportOptions::default(),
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
}
