use super::*;
use crate::cli::prompter::{Prompter, Question, Refusal, Terminal, as_typed, ask, ask_path};
use nemo_fs::ReadablePath;

mod guided;

#[cfg(test)]
pub(crate) use guided::vault_section as guided_vault_section;
pub(crate) use guided::{
    DownloadsOutcome, SetupSession, final_downloads, offer_downloads, run_setup_section,
};

#[derive(Debug, Clone)]
pub(crate) struct SetupProviderOptions {
    pub(crate) id: String,
    pub(crate) kind: ProviderKind,
    pub(crate) model: String,
    pub(crate) base_url: Option<String>,
    pub(crate) credential_env: Option<String>,
}

const SETUP_PROVIDER_CHOICES: &[(&str, &str, ProviderKind)] = &[
    ("1", "Anthropic / Claude", ProviderKind::Anthropic),
    ("2", "Google / Gemini", ProviderKind::Gemini),
    ("3", "OpenAI", ProviderKind::OpenAi),
    ("4", "API compatible OpenAI", ProviderKind::OpenAiCompatible),
    ("5", "Ollama local", ProviderKind::Ollama),
    ("6", "llama.cpp local", ProviderKind::LlamaCpp),
];

pub(crate) fn run_setup(
    args: SetupArgs,
    no_interactive: bool,
    json: bool,
    default_path: Option<PathBuf>,
) -> Result<()> {
    let config_directory = user_config_directory()?;
    run_setup_with_config_directory(
        args,
        no_interactive,
        json,
        default_path,
        &config_directory,
        crate::cli::dependency_commands::doctor_checks,
    )
}

/// Diagnostic des dépendances système ; les tests en fournissent un sans effet de bord.
pub(crate) type SystemChecks = fn() -> Vec<nemo_app::DoctorCheck>;

/// Refus d'une section que le parcours historique ne traite pas. Dans un terminal,
/// c'est `--provider` qui l'a imposé : le message le dit au lieu de renvoyer vers
/// un terminal que la personne utilise déjà.
fn unsupported_section_message(section: SetupSectionArg, in_terminal: bool) -> String {
    let name = clap::ValueEnum::to_possible_value(&section)
        .map_or_else(String::new, |value| value.get_name().to_owned());
    if in_terminal {
        format!(
            "la section `{name}` ne se combine pas avec `--provider`, qui ne configure que le vault et l'IA ; lance `{}` sans `--provider`",
            crate::cli::hints::setup_section(&name)
        )
    } else {
        format!(
            "la section `{name}` se configure dans un terminal ; sans terminal, utilise ses commandes : {}",
            guided::section_commands_hint(section)
        )
    }
}

pub(crate) fn run_setup_with_config_directory(
    args: SetupArgs,
    no_interactive: bool,
    json: bool,
    default_path: Option<PathBuf>,
    config_directory: &Path,
    system_checks: SystemChecks,
) -> Result<()> {
    // Dans un terminal, sans fournisseur imposé par les options, chaque fonction est
    // configurée section par section ; sinon le parcours historique s'applique.
    if args.provider.is_none() && can_ask(json, no_interactive) {
        return guided::run_guided_setup(args, default_path, config_directory, system_checks);
    }
    if let Some(section) = args
        .sections
        .iter()
        .find(|section| !matches!(section, SetupSectionArg::Vault | SetupSectionArg::Ai))
    {
        bail!("{}", unsupported_section_message(*section, can_ask(json, no_interactive)));
    }
    let (wants_vault, wants_ai) = legacy_sections(&args)?;
    let interactive = can_ask(json, no_interactive);
    let mut selected_path = default_path;
    let mut chosen = None;
    if let Some(timezone) = args.timezone.as_deref() {
        validate_setup_timezone(timezone)?;
    }
    if interactive && wants_vault {
        let choice = choose_vault(
            &mut Terminal,
            "Emplacement du vault Nemo",
            selected_path.as_deref(),
            args.timezone.is_some(),
        )?;
        selected_path = Some(choice.path.clone());
        chosen = Some(choice);
    }
    let vault_path = if wants_vault {
        selected_path.context(
            "impossible de déterminer le vault ; indique --vault PATH ou un emplacement interactif",
        )?
    } else {
        PathBuf::new()
    };

    let has_config = match &chosen {
        Some(choice) => choice.has_config,
        None if wants_vault => vault_config_file_exists(&vault_path)?,
        None => false,
    };
    if interactive {
        crate::nemo_println!("Bienvenue dans la configuration de Nemo.");
        crate::nemo_println!(
            "Le vault est nécessaire. Un fournisseur IA est facultatif : seuls les digests nécessitent un modèle configuré."
        );
    }
    if has_config && args.timezone.is_some() {
        bail!(
            "le fuseau d'un vault existant est conservé ; `setup --timezone` ne modifie que les nouveaux vaults"
        );
    }
    let timezone = if has_config || !wants_vault {
        None
    } else if let Some(timezone) = args.timezone.as_deref() {
        Some(timezone.trim().to_owned())
    } else if interactive {
        crate::nemo_println!("\nÉtape 1/3 — Fuseau horaire");
        crate::nemo_println!(
            "Le fuseau sert à afficher les dates et à déterminer le jour local. Il reste propre à ce vault."
        );
        Some(prompt_timezone(&mut Terminal, nemo_app::default_timezone())?)
    } else {
        Some(nemo_app::default_timezone().to_owned())
    };

    let allow_non_empty_directory = chosen.is_some_and(|choice| choice.allow_non_empty);

    // Lire et valider la configuration utilisateur avant toute création de vault :
    // un registre corrompu ou un profil invalide ne doit pas laisser un setup partiel.
    let providers_store = provider_config_store_in(config_directory);
    let defaults_path = config_directory.join("defaults.toml");
    let mut registry = load_provider_registry(&providers_store)?;
    let mut defaults = load_defaults(&defaults_path)?;
    let mut credential_stored_in_keyring = false;

    if interactive && !registry.providers.is_empty() {
        crate::nemo_println!("Profils IA déjà configurés (ils seront conservés) :");
        for profile in &registry.providers {
            let default_for = registry
                .default_capabilities_of(&profile.id)
                .iter()
                .map(|capability| capability.as_str())
                .collect::<Vec<_>>();
            let marker = if default_for.is_empty() {
                String::new()
            } else {
                format!(" [défaut : {}]", default_for.join(", "))
            };
            crate::nemo_println!(
                "  {} — {} — {}{}",
                profile.id,
                profile.kind.as_str(),
                profile.model,
                marker
            );
        }
    }

    // Le wizard et la validation du profil sont exécutés avant l'initialisation du vault.
    let provider_options = if let Some(kind) = args.provider.as_deref() {
        let parsed = crate::cli::commands::values::parse_provider_kind(kind)?;
        let id = args.provider_id.clone().unwrap_or_else(|| format!("{}-main", parsed.as_str()));
        let model = args.model.clone().context("--model est requis avec --provider")?;
        Some(SetupProviderOptions {
            id,
            kind: parsed,
            model,
            base_url: args.base_url.clone(),
            credential_env: args.api_key_env.clone(),
        })
    } else if interactive && wants_ai && !args.skip_provider {
        crate::nemo_println!("\nÉtape 2/3 — Fournisseur IA (facultatif)");
        crate::nemo_println!(
            "La gestion du vault, l'import, la recherche, la transcription locale et les quiz déterministes fonctionnent sans API IA. Un fournisseur est nécessaire pour générer des digests."
        );
        if prompt_yes_no_or_cancel("Configurer un fournisseur IA maintenant ?")? {
            Some(prompt_provider_profile()?)
        } else {
            None
        }
    } else {
        None
    };

    let make_default = if let Some(options) = provider_options.as_ref() {
        args.default_provider
            || registry.default_for(AiCapability::TextGeneration).is_none()
            || (interactive
                && prompt_yes_no_or_cancel(&format!(
                    "Définir `{}` comme profil par défaut de la génération de texte ?",
                    options.id
                ))?)
    } else {
        false
    };

    if let Some(options) = provider_options.as_ref() {
        let mut validation_registry = registry.clone();
        configure_setup_provider(&mut validation_registry, options.clone(), make_default)
            .context("prévalidation du fournisseur avant initialisation du vault")?;
    }

    let app = if wants_vault {
        let app = ensure_setup_vault(
            &vault_path,
            timezone.as_deref().unwrap_or(nemo_app::default_timezone()),
            allow_non_empty_directory,
        )?;
        let absolute_vault_path = readable_canonical_path(&vault_path)
            .with_context(|| format!("résolution du chemin du vault {}", vault_path.readable()))?;
        defaults.set("vault.path", &absolute_vault_path.to_string_lossy())?;
        save_defaults(&defaults_path, &defaults)?;
        Some(app)
    } else {
        None
    };

    let mut configured_profile: Option<ProviderProfile> = None;
    let mut target_change = None;
    let mut dropped_target_settings = None;
    let mut credential_cleanup = None;
    if let Some(options) = provider_options {
        let (configured, cleanup) =
            update_provider_registry_reporting(&providers_store, &mut registry, |registry| {
                configure_setup_provider(registry, options, make_default)
            })?;
        let ConfiguredProvider { profile, target_change: change, dropped } = configured;
        // Une clé saisie pour l'ancienne adresse ne part jamais vers la nouvelle :
        // la transaction l'a retirée.
        report_credential_cleanup(&cleanup);
        report_target_changes(change.as_slice());
        report_dropped_transport(
            &format!("Le profil `{}`", profile.id),
            profile.effective_base_url(),
            &dropped,
        );
        target_change = change;
        dropped_target_settings = (!dropped.is_empty()).then_some(dropped);
        credential_cleanup = (!cleanup.is_empty()).then_some(cleanup);
        if setup_should_offer_credential_prompt(interactive, &profile)
            && prompt_yes_no_or_cancel(&format!(
                "Saisir et enregistrer le secret du profil `{}` dans le trousseau maintenant ?",
                profile.id
            ))?
        {
            credential_stored_in_keyring =
                prompt_and_store_provider_credential(&providers_store, &registry, &profile)?;
        }
        configured_profile = Some(profile);
    }

    let doctor = app.as_ref().map(|app| {
        let mut doctor = app.doctor_use_case(&DoctorInput { full: false }).data;
        doctor.checks.extend(system_checks());
        doctor
    });
    if doctor.as_ref().is_some_and(|doctor| doctor.has_errors()) {
        bail!(
            "la configuration du vault a été créée, mais `doctor` a détecté une erreur bloquante ; exécute `nemo doctor` pour le détail"
        );
    }

    let environment_credential_available = configured_profile
        .as_ref()
        .and_then(|profile| profile.credential_env.as_deref())
        .map(credential_env_available);
    if json {
        emit(
            true,
            &serde_json::json!({
                "status": "configured",
                "vault": app.as_ref().map(|app| app.vault().display_root().readable()),
                "timezone": app.as_ref().map(|app| app.config().timezone.clone()),
                "database": app.as_ref().map(|app| app.vault().readable_path(&app.vault().database_path()).readable()),
                "provider": configured_profile,
                "target_change": target_change,
                "dropped_target_settings": dropped_target_settings,
                "credential_cleanup": credential_cleanup,
                "environment_credential_available": environment_credential_available,
                "credential_stored_in_keyring": credential_stored_in_keyring,
                "default_providers": registry.default_providers,
                "doctor": doctor,
            }),
        )?;
    } else {
        crate::nemo_println!("\nÉtape 3/3 — Vérification");
        if let Some(app) = app.as_ref() {
            crate::nemo_println!("Vault : {}", app.vault().display_root().readable());
            crate::nemo_println!("Fuseau : {}", app.config().timezone);
            crate::nemo_println!(
                "Base SQLite : {}",
                app.vault().readable_path(&app.vault().database_path()).readable()
            );
        }
        if let Some(profile) = configured_profile {
            crate::nemo_println!(
                "Fournisseur : {} · {} · modèle {}",
                profile.id,
                profile.kind.as_str(),
                profile.model
            );
            if credential_stored_in_keyring {
                crate::nemo_println!(
                    "Clé API : identifiant enregistré dans le trousseau système (valeur masquée)"
                );
            } else if profile.kind.requires_api_credential() || profile.credential_env.is_some() {
                if let Some(variable) = profile.credential_env.as_deref() {
                    if std::env::var_os(variable).is_some_and(|value| !value.is_empty()) {
                        crate::nemo_println!(
                            "Clé API : trousseau système prioritaire ; variable {variable} disponible en repli (valeur masquée)"
                        );
                    } else {
                        crate::nemo_println!(
                            "Clé API : trousseau système à configurer avec `{}` ou variable {variable} en repli.",
                            crate::cli::hints::profile_set_credential(&profile.id)
                        );
                    }
                } else {
                    crate::nemo_println!(
                        "Clé API : trousseau système à configurer avec `{}` (ou ajoute une variable avec `--api-key-env`).",
                        crate::cli::hints::profile_set_credential(&profile.id)
                    );
                }
            } else {
                crate::nemo_println!(
                    "Clé API : facultative pour ce type de profil ; si configurée, le trousseau système est prioritaire."
                );
            }
        } else if !wants_ai {
        } else if registry.providers.is_empty() {
            crate::nemo_println!(
                "Fournisseur IA : non configuré (facultatif ; les fonctions locales restent disponibles)."
            );
        } else {
            crate::nemo_println!(
                "Fournisseur IA : {} profil(s) déjà configuré(s), configuration conservée.",
                registry.providers.len()
            );
        }
        for check in doctor.iter().flat_map(|doctor| &doctor.checks) {
            let marker = match check.status {
                nemo_app::CheckStatus::Ok => "OK",
                nemo_app::CheckStatus::NotConfigured => "INFO",
                nemo_app::CheckStatus::OptionalMissing => "OPTIONNEL",
                nemo_app::CheckStatus::Warning => "ATTENTION",
                nemo_app::CheckStatus::Error => "ERREUR",
            };
            crate::nemo_println!("[{marker}] {}: {}", check.name, check.detail);
        }
        if doctor.is_some() {
            crate::nemo_println!(
                "\nConfiguration terminée. Lance `nemo doctor` pour relancer le diagnostic."
            );
        } else {
            crate::nemo_println!("\nConfiguration terminée.");
        }
        crate::nemo_println!(
            "Aide : `nemo --help` · fournisseurs : `nemo config providers list` · configuration : `nemo config show`"
        );
    }
    Ok(())
}

/// Sections que le parcours historique applique : `(vault, ia)`. Sans `--section`,
/// les deux. Une section demandée explicitement doit avoir de quoi s'exécuter, sinon
/// la commande le dit au lieu de faire autre chose en silence.
fn legacy_sections(args: &SetupArgs) -> Result<(bool, bool)> {
    if args.sections.is_empty() {
        return Ok((true, true));
    }
    let wants_vault = args.sections.contains(&SetupSectionArg::Vault);
    let wants_ai = args.sections.contains(&SetupSectionArg::Ai);
    if args.provider.is_some() && !wants_ai {
        bail!(
            "`--provider` configure l'IA et ne se combine pas avec `--section vault` seul ; ajoute `--section ai` ou retire `--provider`"
        );
    }
    if wants_ai && args.provider.is_none() && !(args.skip_provider && wants_vault) {
        bail!(
            "la section `ai` demande un fournisseur : lance `nemo setup --section ai --provider <type> --model <modèle>`, ou ajoute une connexion avec `nemo config providers connections add <id> --kind <type>`"
        );
    }
    Ok((wants_vault, wants_ai))
}

pub(crate) fn validate_setup_timezone(value: &str) -> Result<()> {
    if value.trim().parse::<chrono_tz::Tz>().is_err() {
        bail!(
            "fuseau horaire IANA inconnu : `{}` ; écris-le avec ses majuscules, par exemple Europe/Paris, America/St_Johns ou UTC",
            value.trim()
        );
    }
    Ok(())
}

pub(crate) fn prompt_timezone(ui: &mut dyn Prompter, default: &str) -> Result<String> {
    ask(ui, Question::with_default("Fuseau IANA", default), |value| {
        validate_setup_timezone(value)
            .map(|()| value.to_owned())
            .map_err(|error| Refusal::invalid(crate::cli::support::error_text(&error).to_owned()))
    })
}

/// Ce que la question du vault a réglé.
pub(crate) struct VaultChoice {
    pub(crate) path: PathBuf,
    /// Le dossier contient déjà un vault Nemo.
    pub(crate) has_config: bool,
    /// Le dossier n'est pas vide, sans être un vault, et l'utilisateur accepte
    /// d'y ajouter la structure Nemo.
    pub(crate) allow_non_empty: bool,
}

/// Pourquoi `path` ne peut pas devenir le vault, avant d'y écrire quoi que ce
/// soit. `Ok(true)` : un vault Nemo y existe déjà.
fn check_vault_candidate(path: &Path, timezone_given: bool) -> Result<bool, Refusal> {
    if path.join(".nemo-restore-in-progress").exists() {
        return Err(Refusal::invalid(format!(
            "ce dossier contient un marqueur de restauration incomplète et ne peut pas être configuré : {}",
            path.readable()
        )));
    }
    let has_config = vault_config_file_exists(path)
        .map_err(|error| Refusal::invalid(crate::cli::support::error_text(&error)))?;
    if has_config && timezone_given {
        return Err(Refusal::invalid(
            "ce vault existe déjà : son fuseau est conservé et `--timezone` ne s'y applique pas ; choisis un autre dossier ou relance sans `--timezone`",
        ));
    }
    Ok(has_config)
}

/// Demande le dossier du vault jusqu'à ce qu'il puisse servir : un chemin
/// refusé (fichier, lien symbolique, dossier illisible, vault existant avec
/// `--timezone`) est expliqué puis redemandé, et un dossier non vide sans vault
/// qu'on ne veut pas remplir ramène à la question du chemin. Rien n'est écrit.
pub(crate) fn choose_vault(
    ui: &mut dyn Prompter,
    label: &str,
    default: Option<&Path>,
    timezone_given: bool,
) -> Result<VaultChoice> {
    let fallback = default.map(|path| path.readable());
    loop {
        let question = match fallback.as_deref() {
            Some(value) => Question::with_default(label, value),
            None => Question::required(label),
        };
        let (path, has_config, non_empty) = ask_path(ui, question, |path| {
            let has_config = check_vault_candidate(path, timezone_given)?;
            let non_empty = !has_config
                && directory_has_entries(path)
                    .map_err(|error| Refusal::invalid(crate::cli::support::error_text(&error)))?;
            Ok((path.to_path_buf(), has_config, non_empty))
        })?;
        if non_empty
            && !ui.yes_no(
                "Ce dossier contient déjà des fichiers, mais pas de vault Nemo. Y ajouter la structure Nemo, sans rien supprimer ?",
            )?
        {
            continue;
        }
        return Ok(VaultChoice { path, has_config, allow_non_empty: non_empty });
    }
}

pub(crate) fn credential_env_available(name: &str) -> bool {
    std::env::var_os(name).is_some_and(|value| !value.is_empty())
}

#[cfg(test)]
pub(crate) fn provider_kind_from_setup_choice(value: &str) -> Option<ProviderKind> {
    SETUP_PROVIDER_CHOICES
        .iter()
        .find(|(number, _, _)| *number == value.trim())
        .map(|(_, _, kind)| *kind)
}

pub(crate) fn vault_config_file_exists(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            bail!("le chemin du vault est un lien symbolique refusé : {}", path.readable());
        }
        Ok(metadata) if !metadata.is_dir() => {
            bail!("le chemin du vault n'est pas un dossier : {}", path.readable());
        }
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => {
            return Err(error).with_context(|| format!("inspection du vault {}", path.readable()));
        }
    }
    let config = path.join("nemo-vault.toml");
    match fs::symlink_metadata(&config) {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_file() => {
            bail!(
                "la configuration du vault doit être un fichier régulier : {}",
                config.readable()
            );
        }
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error).with_context(|| format!("inspection de {}", config.readable())),
    }
}

pub(crate) fn directory_has_entries(path: &Path) -> Result<bool> {
    match fs::read_dir(path) {
        Ok(mut entries) => Ok(entries.next().transpose()?.is_some()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error).with_context(|| format!("lecture du dossier {}", path.readable())),
    }
}

pub(crate) fn ensure_setup_vault(
    path: &Path,
    timezone: &str,
    allow_non_empty_directory: bool,
) -> Result<NemoApp> {
    if path.join(".nemo-restore-in-progress").exists() {
        bail!(
            "ce dossier contient un marqueur de restauration incomplète et ne peut pas être configuré : {}",
            path.readable()
        );
    }
    if vault_config_file_exists(path)? {
        return NemoApp::open(path)
            .with_context(|| format!("ouverture du vault existant {}", path.readable()));
    }
    if directory_has_entries(path)? && !allow_non_empty_directory {
        bail!(
            "le dossier {} existe et n'est pas vide, mais ne contient pas de vault Nemo ; confirme son initialisation interactive ou choisis un nouveau chemin",
            path.readable()
        );
    }
    validate_setup_timezone(timezone)?;
    NemoApp::initialize(path, Some(timezone))
        .with_context(|| format!("initialisation du vault {}", path.readable()))
}

pub(crate) fn default_credential_env(kind: ProviderKind) -> Option<&'static str> {
    match kind {
        ProviderKind::Anthropic => Some("ANTHROPIC_API_KEY"),
        ProviderKind::Gemini => Some("GEMINI_API_KEY"),
        ProviderKind::OpenAi => Some("OPENAI_API_KEY"),
        ProviderKind::OpenAiCompatible | ProviderKind::Ollama | ProviderKind::LlamaCpp => None,
    }
}

pub(crate) fn prompt_provider_profile() -> Result<SetupProviderOptions> {
    let labels =
        SETUP_PROVIDER_CHOICES.iter().map(|(_, label, _)| (*label).to_owned()).collect::<Vec<_>>();
    let selected = prompt_function_key_choice("Choisis le fournisseur IA", &labels)?;
    let kind = SETUP_PROVIDER_CHOICES
        .get(selected)
        .map(|(_, _, kind)| *kind)
        .context("fournisseur sélectionné indisponible")?;
    prompt_provider_profile_details(&mut Terminal, kind)
}

/// Variante textuelle injectée pour les tests et les hôtes qui ne disposent pas d'un terminal
/// capable de lire les touches fonctionnelles.
#[cfg(test)]
pub(crate) fn prompt_provider_profile_from<R: BufRead, W: Write>(
    input: &mut R,
    output: &mut W,
) -> Result<SetupProviderOptions> {
    let mut ui = crate::cli::prompter::Script { input, output };
    ui.notice("Choisis le fournisseur :")?;
    for (number, label, _) in SETUP_PROVIDER_CHOICES {
        ui.notice(&format!("  {number}. {label}"))?;
    }
    let kind = ask(&mut ui, Question::required("Fournisseur [1-6]"), |choice| {
        provider_kind_from_setup_choice(choice)
            .ok_or_else(|| Refusal::invalid("Choix invalide : sélectionne un nombre entre 1 et 6"))
    })?;
    prompt_provider_profile_details(&mut ui, kind)
}

fn prompt_provider_profile_details(
    ui: &mut dyn Prompter,
    kind: ProviderKind,
) -> Result<SetupProviderOptions> {
    let default_id = format!("{}-main", kind.as_str());
    let id = ask(ui, Question::with_default("Identifiant local du profil", &default_id), as_typed)?;
    let model = ask(
        ui,
        Question::required("Nom exact du modèle (voir la documentation du fournisseur)"),
        |line| {
            nemo_ai::validate_model_id(kind, line)
                .map(|()| line.to_owned())
                .map_err(|error| Refusal::invalid(guided::validation_message(&error)))
        },
    )?;
    let base_label = format!("URL personnalisée (Entrée = {})", kind.default_base_url());
    let base = ask(ui, Question::optional(&base_label), |line| {
        let address = line.trim().trim_end_matches('/');
        if address.is_empty() {
            return Ok(String::new());
        }
        if let Some((scheme, _)) = address.split_once("://")
            && !scheme.eq_ignore_ascii_case("http")
            && !scheme.eq_ignore_ascii_case("https")
        {
            return Err(Refusal::invalid("l'adresse doit commencer par https://"));
        }
        match nemo_ai::validate_base_url(address, false) {
            Ok(()) => Ok(address.to_owned()),
            Err(nemo_ai::ProviderConfigError::InsecureHttp) => Err(Refusal::invalid(format!(
                "HTTP sans chiffrement n'est accepté que vers cette machine ; {}",
                crate::cli::insecure_http_setup_fix()
            ))),
            Err(error) => Err(Refusal::invalid(guided::validation_message(&error))),
        }
    })?;
    let base_url = (!base.is_empty()).then_some(base);
    let credential = match default_credential_env(kind) {
        Some(default) => ask(
            ui,
            Question::with_default(
                "Nom de variable d'environnement contenant la clé API (pas la clé elle-même)",
                default,
            ),
            as_typed,
        )?,
        None => ask(
            ui,
            Question::optional(
                "Nom de variable d'environnement contenant la clé API (facultatif, pas la clé elle-même)",
            ),
            as_typed,
        )?,
    };
    let credential_env = (!credential.is_empty()).then_some(credential);
    Ok(SetupProviderOptions { id, kind, model, base_url, credential_env })
}

/// Profil écrit par `setup`, et ce que la mise à jour a laissé derrière.
#[derive(Debug, Clone)]
pub(crate) struct ConfiguredProvider {
    pub(crate) profile: ProviderProfile,
    /// Valeurs de l'ancienne cible remises à zéro, si le modèle ou l'adresse a changé.
    pub(crate) target_change: Option<nemo_ai::TargetChangeReport>,
    /// Variable de clé et autorisation HTTP de l'ancienne adresse, non reprises.
    pub(crate) dropped: Transport,
}

pub(crate) fn configure_setup_provider(
    registry: &mut ProviderRegistry,
    options: SetupProviderOptions,
    make_default: bool,
) -> Result<ConfiguredProvider> {
    // Un profil existant garde ses réglages : setup ne change que le modèle et les
    // champs saisis, avec les règles de `providers add`. Changer de type reste
    // l'affaire de `providers add`.
    let existing = registry.get(&options.id).cloned();
    if let Some(existing) = existing.as_ref().filter(|existing| existing.kind != options.kind) {
        bail!(
            "le profil `{}` existe déjà avec un autre type de fournisseur ; utilise `{}` pour le modifier ou choisis un autre identifiant",
            existing.id,
            crate::cli::hints::provider_add(
                Some(&existing.id),
                crate::cli::hints::ProfileSource::AnyKind,
                None,
                false
            )
        );
    }
    let transport =
        TransportOptions { api_key_env: options.credential_env, ..TransportOptions::default() };
    let connection = resolve_profile_connection(
        registry,
        existing.as_ref(),
        None,
        Some(options.kind),
        options.base_url.is_some() || transport.given(),
    )?;
    let (mut profile, previous) = match existing {
        Some(existing) => {
            let previous = (
                existing.model_target(),
                nemo_ai::KeyTarget::of_profile(&existing),
                Transport::of_profile(&existing),
            );
            (existing, Some(previous))
        }
        None => {
            // Seul un nouveau profil reçoit la variable usuelle de son type.
            let mut profile = ProviderProfile::new(options.id, options.kind, options.model.clone());
            profile.credential_env = default_credential_env(options.kind).map(str::to_owned);
            (profile, None)
        }
    };
    profile.model = options.model;
    let mut dropped = Transport::default();
    match &connection {
        Some(connection) => connection.apply_to(&mut profile),
        None => {
            if options.base_url.is_some() {
                profile.base_url = options.base_url;
            }
            if let Some((_, key_target, kept)) = &previous {
                let (resolved, left_behind) = transport
                    .resolve(Some((key_target, kept)), &nemo_ai::KeyTarget::of_profile(&profile));
                profile.credential_env = resolved.credential_env;
                profile.allow_insecure_http = resolved.allow_insecure_http;
                dropped = left_behind;
            } else if transport.api_key_env.is_some() {
                profile.credential_env = transport.api_key_env;
            }
        }
    }
    let target_change = previous
        .as_ref()
        .and_then(|(model_target, _, _)| profile.reset_after_target_change(model_target));
    profile
        .validate()
        .map_err(anyhow::Error::from)
        .map_err(|error| {
            crate::cli::explain_insecure_http(error, crate::cli::insecure_http_setup_fix)
        })
        .context("profil fournisseur invalide ; aucune configuration n'a été écrite")?;
    registry.upsert(profile.clone()).context("impossible d'ajouter le profil fournisseur")?;
    // Le profil devient le défaut de chacune des capacités qu'il déclare.
    if make_default {
        for capability in profile.capabilities.clone() {
            registry
                .set_default_for(capability, &profile.id)
                .context("impossible de sélectionner le profil par défaut")?;
        }
    }
    Ok(ConfiguredProvider { profile, target_change, dropped })
}

pub(crate) fn setup_should_offer_credential_prompt(
    interactive: bool,
    profile: &ProviderProfile,
) -> bool {
    interactive
        && (matches!(
            profile.kind,
            ProviderKind::Anthropic
                | ProviderKind::Gemini
                | ProviderKind::OpenAi
                | ProviderKind::OpenAiCompatible
        ) || profile.credential_env.is_some())
}

/// Résultat de la double saisie d'une clé.
pub(crate) enum MaskedKey {
    /// Les deux saisies sont identiques.
    Confirmed(String),
    /// Elles diffèrent : rien n'est gardé.
    Mismatch,
    /// Une saisie est vide (Entrée seule, ou Ctrl+D) : une clé vide n'existe pas.
    Empty,
}

impl MaskedKey {
    /// Ce que l'utilisateur lit quand la saisie n'a pas donné de clé ; `None` pour
    /// une clé confirmée.
    pub(crate) fn refusal(&self) -> Option<&'static str> {
        match self {
            Self::Confirmed(_) => None,
            Self::Mismatch => {
                Some("Les deux saisies ne sont pas identiques : aucune clé n'est gardée.")
            }
            Self::Empty => Some("La clé est vide : aucune clé n'est gardée."),
        }
    }
}

/// Saisit une clé API deux fois, sans écho. Deux saisies différentes ne sont pas
/// une erreur : l'appelant décide quoi proposer.
pub(crate) fn read_masked_credential(ui: &mut dyn Prompter) -> Result<MaskedKey> {
    let credential = ui
        .masked("Clé API (saisie masquée) : ")
        .context("impossible de lire la clé API de façon masquée")?;
    if credential.trim().is_empty() {
        return Ok(MaskedKey::Empty);
    }
    let confirmation = ui
        .masked("Confirme la clé API : ")
        .context("impossible de confirmer la clé API de façon masquée")?;
    // Une espace collée avec la clé ne doit pas faire échouer la confirmation ; le
    // stockage la retire aussi.
    Ok(if confirmation.trim().is_empty() {
        MaskedKey::Empty
    } else if credential.trim() == confirmation.trim() {
        MaskedKey::Confirmed(credential)
    } else {
        MaskedKey::Mismatch
    })
}

/// Saisit une clé API deux fois, sans écho. Deux saisies différentes ne perdent
/// rien : on peut ressaisir, ou confier la clé à une variable d'environnement
/// (`None` : aucune clé n'est à ranger ; `advice` dit comment la définir).
pub(crate) fn prompt_masked_credential(
    ui: &mut dyn Prompter,
    advice: impl FnOnce() -> String,
) -> Result<Option<String>> {
    loop {
        match read_masked_credential(ui)? {
            MaskedKey::Confirmed(credential) => return Ok(Some(credential)),
            refused => {
                ui.notice(refused.refusal().unwrap_or_default())?;
                let options = [
                    "Ressaisir la clé".to_owned(),
                    "Lire la clé dans une variable d'environnement".to_owned(),
                ];
                if ui.choice("Que faire ?", &options)? == 1 {
                    ui.notice(&advice())?;
                    return Ok(None);
                }
            }
        }
    }
}

/// Demande la clé d'un profil et la range dans le trousseau. Un trousseau hors
/// d'atteinte est signalé avant la saisie, qui serait perdue.
pub(crate) fn prompt_and_store_provider_credential(
    store: &AiConfigStore,
    registry: &ProviderRegistry,
    profile: &ProviderProfile,
) -> Result<bool> {
    let inspection = store.credential_resolver().inspect_profile(profile);
    if let (Some(failure), Some(error)) =
        (inspection.keyring_failure, inspection.keyring_error.as_deref())
        && failure.is_unreachable()
    {
        bail!(
            "le trousseau ne peut pas recevoir la clé du profil `{}` : {error} ; {}",
            profile.id,
            environment_key_advice(registry, profile)
        );
    }
    let Some(credential) =
        prompt_masked_credential(&mut Terminal, || environment_key_advice(registry, profile))?
    else {
        return Ok(false);
    };
    store.store_profile_credential(&profile.id, &credential).map_err(|error| {
        let next =
            after_store_failure(&error, crate::cli::hints::profile_set_credential(&profile.id), || {
                environment_key_advice(registry, profile)
            });
        anyhow::anyhow!(
            "impossible d'enregistrer la clé du profil `{}` : {error} ; le profil reste configuré, {next}",
            profile.id
        )
    })?;
    Ok(true)
}

#[cfg(test)]
mod unsupported_section_tests {
    use super::*;

    #[test]
    fn terminal_refusal_names_provider_and_the_command_without_it() {
        let message = unsupported_section_message(SetupSectionArg::Audio, true);
        assert!(message.contains("--provider"), "{message}");
        assert!(message.contains("nemo setup --section audio"), "{message}");
        assert!(!message.contains("se configure dans un terminal"), "{message}");
    }

    #[test]
    fn refusals_cite_the_clap_value_not_the_display_title() {
        for in_terminal in [true, false] {
            let message = unsupported_section_message(SetupSectionArg::Transcription, in_terminal);
            assert!(message.contains("la section `transcription`"), "{message}");
            assert!(!message.contains("La transcription"), "{message}");
        }
    }

    #[test]
    fn ai_without_provider_names_the_clap_value() {
        let args = SetupArgs {
            timezone: None,
            provider: None,
            model: None,
            provider_id: None,
            base_url: None,
            api_key_env: None,
            default_provider: false,
            skip_provider: false,
            sections: vec![SetupSectionArg::Ai],
        };
        let message = match legacy_sections(&args) {
            Err(error) => error.to_string(),
            Ok(sections) => panic!("refus attendu, obtenu {sections:?}"),
        };
        assert!(message.contains("la section `ai` demande"), "{message}");
    }

    #[test]
    fn terminal_less_refusal_points_to_the_public_commands() {
        let message = unsupported_section_message(SetupSectionArg::Audio, false);
        assert!(message.contains("se configure dans un terminal"), "{message}");
    }

    #[test]
    fn timezone_refusal_matches_the_vault_error_examples() {
        let message = match validate_setup_timezone("No/Such_Zone") {
            Err(error) => error.to_string(),
            Ok(()) => panic!("un fuseau inconnu doit être refusé"),
        };
        assert!(message.contains("Europe/Paris"), "{message}");
        assert!(message.contains("America/St_Johns"), "{message}");
        assert!(message.contains("UTC"), "{message}");
        assert!(validate_setup_timezone("Africa/Porto-Novo").is_ok());
    }
}
