//! Section IA du setup guidé : accès, connexion et clé, liste des modèles du
//! compte, test facultatif au coût annoncé, puis profil par défaut.
//!
//! Chaque étape est celle d'une commande existante : `connections add`,
//! `connections set-credential`, `models`, `test`, `add` et `refresh`. Nemo ne
//! tient aucun classement des modèles : la liste suit ce que le fournisseur
//! publie, et le choix revient à l'utilisateur.
use super::*;

use nemo_ai::{
    DiscoveredModel, DiscoverySupport, DiscoveryTarget, Evidence, ModelListing, ProbeCost,
    ProbeReport, ProviderDiscovery, apply_refresh, plan_profile_refresh,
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

    // 1. La connexion : une adresse et une clé, partagées par les profils du compte.
    let connection_id = default_connection_id(kind);
    let mut connection = registry
        .connection(connection_id)
        .filter(|existing| existing.kind == kind)
        .cloned()
        .unwrap_or_else(|| ProviderConnection::new(connection_id.to_owned(), kind));
    if matches!(
        kind,
        ProviderKind::OpenAiCompatible | ProviderKind::Ollama | ProviderKind::LlamaCpp
    ) {
        let current = connection.base_url.clone();
        let address = match (kind, current.as_deref()) {
            (ProviderKind::OpenAiCompatible, None) => prompt_required_line(
                "Adresse du service, par exemple https://openrouter.ai/api/v1",
            )?,
            (_, current) => prompt_line_default(
                "Adresse du serveur",
                current.unwrap_or_else(|| kind.default_base_url()),
            )?,
        };
        let address = address.trim().trim_end_matches('/').to_owned();
        connection.base_url =
            (address != kind.default_base_url().trim_end_matches('/')).then_some(address);
    }
    // Un service compatible OpenAI peut exiger une clé ou non : il faut le demander.
    let needs_key = kind.requires_api_credential()
        || (kind == ProviderKind::OpenAiCompatible
            && (nemo_ai::inspect_connection_credential(&connection).is_available()
                || prompt_yes_no("Ce service demande-t-il une clé d'API ?")?));
    let entered_key = if needs_key { choose_credential(&mut connection, &support)? } else { None };
    save_connection(registry, store, connection.clone())?;
    commands.push(connection_command(&connection));
    if let Some(key) = entered_key {
        nemo_ai::store_connection_credential(&connection.id, &key).with_context(|| {
            format!(
                "le trousseau du système refuse la clé ; définis plutôt une variable d'environnement, puis relance `nemo setup --section ai` (la connexion `{}` est enregistrée)",
                connection.id
            )
        })?;
        commands
            .push(format!("nemo config providers connections set-credential {}", connection.id));
    }

    // 2. Les modèles que le compte voit, puis le choix et le test.
    let listing = list_models(&connection, kind, &mut commands)?;
    let (model, probes) = choose_and_test_model(&connection, listing.as_ref(), &support)?;
    commands
        .push(format!("nemo config providers test --connection {} --model {model}", connection.id));

    // 3. Le profil, rempli de ce que la liste publie, valeurs notées comme découvertes.
    let existing = registry
        .providers
        .iter()
        .find(|profile| {
            profile.connection.as_deref() == Some(connection.id.as_str()) && profile.model == model
        })
        .cloned();
    let mut profile = match existing {
        Some(profile) => profile,
        None => {
            let mut profile = ProviderProfile::new(free_profile_id(registry, kind), kind, model);
            connection.apply_to(&mut profile);
            profile
        }
    };
    let refresh = plan_profile_refresh(&profile, listing.as_ref(), &probes);
    apply_refresh(&mut profile, &refresh.updates, &Utc::now().to_rfc3339())
        .map_err(anyhow::Error::from)?;
    profile.validate().context("profil fournisseur invalide ; rien n'a été enregistré")?;
    registry.upsert(profile.clone()).map_err(anyhow::Error::from)?;
    let make_default = registry.default_for(AiCapability::TextGeneration).is_none()
        || prompt_yes_no(&format!(
            "Utiliser `{}` par défaut pour la génération de texte ?",
            profile.id
        ))?;
    if make_default {
        for capability in profile.capabilities.clone() {
            registry
                .set_default_for(capability, &profile.id)
                .context("impossible de choisir le profil par défaut")?;
        }
    }
    save_provider_registry(store, registry)?;
    commands.push(format!(
        "nemo config providers add {} --connection {} --model {}{}",
        profile.id,
        connection.id,
        profile.model,
        if make_default { " --default" } else { "" }
    ));
    if !refresh.updates.is_empty() {
        commands.push(format!("nemo config providers refresh --profile {} --no-probe", profile.id));
    }

    // 4. Les quotas du compte : jamais devinés.
    match (support.rate_limits_page.as_deref(), kind) {
        (_, ProviderKind::Ollama | ProviderKind::LlamaCpp) => {}
        (Some(page), _) => notes.push(format!(
            "Tes limites (requêtes par minute, tokens par minute, requêtes par jour) sont sur {page}. Reporte-les pour que Nemo espace ses requêtes : `nemo config providers set-runtime {} --rpm N --tpm N --rpd N`.",
            profile.id
        )),
        (None, _) => notes.push(format!(
            "Si ton service publie des limites de requêtes, reporte-les : `nemo config providers set-runtime {} --rpm N --tpm N --rpd N`.",
            profile.id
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
        rows.push(("Clé", credential_summary(&connection)));
    }
    session.note("IA", format!("{} · {}", profile.id, profile.model));
    emit_section_done(SetupSectionArg::Ai, &rows, &commands, &notes)
}

/// Où lire la clé : celle déjà enregistrée, une variable d'environnement, ou une
/// saisie masquée rangée dans le trousseau. Retourne la clé saisie, jamais affichée.
fn choose_credential(
    connection: &mut ProviderConnection,
    support: &DiscoverySupport,
) -> Result<Option<String>> {
    let kind = connection.kind;
    let variable = connection
        .credential_env
        .clone()
        .or_else(|| default_credential_env(kind).map(str::to_owned));
    let stored = nemo_ai::inspect_connection_credential(connection).is_available();
    let mut choices: Vec<(String, u8)> = Vec::new();
    if stored {
        choices.push(("Garder la clé déjà enregistrée".to_owned(), 0));
    }
    if let Some(variable) = variable.as_deref().filter(|name| credential_env_available(name)) {
        choices.push((format!("Utiliser la variable {variable}"), 1));
    }
    choices.push(("Saisir la clé (gardée dans le trousseau)".to_owned(), 2));
    if !stored && let Some(page) = support.api_keys_page.as_deref() {
        let mut hint = PresentationModel::new();
        hint.add_paragraph(format!("Ta clé se crée et se retrouve sur {page}."));
        emit_presentation(false, &hint)?;
    }
    let action = if choices.len() == 1 {
        2
    } else {
        let labels: Vec<String> = choices.iter().map(|(label, _)| label.clone()).collect();
        choices[prompt_function_key_choice("Clé d'API", &labels)?].1
    };
    match action {
        1 => {
            connection.credential_env = variable;
            Ok(None)
        }
        2 => prompt_masked_credential().map(Some),
        _ => Ok(None),
    }
}

fn credential_summary(connection: &ProviderConnection) -> String {
    let inspection = nemo_ai::inspect_connection_credential(connection);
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

fn connection_command(connection: &ProviderConnection) -> String {
    let mut command = format!(
        "nemo config providers connections add {} --kind {}",
        connection.id,
        connection.kind.as_str()
    );
    if let Some(base_url) = connection.base_url.as_deref() {
        command.push_str(&format!(" --base-url {base_url}"));
    }
    if let Some(variable) = connection.credential_env.as_deref() {
        command.push_str(&format!(" --api-key-env {variable}"));
    }
    command
}

/// Liste les modèles de la connexion ; en cas d'échec, propose de réessayer ou
/// de saisir le modèle à la main (`None`).
fn list_models(
    connection: &ProviderConnection,
    kind: ProviderKind,
    commands: &mut Vec<String>,
) -> Result<Option<ModelListing>> {
    loop {
        let listed = DiscoveryTarget::from_connection(connection)
            .and_then(ProviderDiscovery::new)
            .and_then(|discovery| discovery.list_models());
        match listed {
            Ok(listing) => {
                commands.push(format!(
                    "nemo config providers models --connection {} --capability text_generation",
                    connection.id
                ));
                return Ok(Some(listing));
            }
            Err(error) => {
                let error = discovery_error(error, None, Some(&connection.id));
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
    if model.context_tokens.is_some() || model.output_tokens.is_some() {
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
    connection: &ProviderConnection,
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
            prompt_required_line("Nom exact du modèle")?.trim().to_owned()
        } else {
            let mut labels: Vec<String> =
                candidates.iter().map(|model| candidate_label(model)).collect();
            labels.push("Saisir un autre modèle".to_owned());
            let selected = prompt_function_key_choice("Modèle", &labels)?;
            match candidates.get(selected) {
                Some(model) => model.id.clone(),
                None => prompt_required_line("Nom exact du modèle")?.trim().to_owned(),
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
        let report = DiscoveryTarget::from_connection(connection)
            .and_then(ProviderDiscovery::new)
            .map_err(|error| discovery_error(error, None, Some(&connection.id)))?
            .probe(&model, AiCapability::TextGeneration);
        let mut result = PresentationModel::with_title(format!("Test de {model}"))
            .with_badge(PresentationBadge::info(outcome_status(&report.outcome)));
        result.add_paragraph(outcome_label(kind, &report.outcome));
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
