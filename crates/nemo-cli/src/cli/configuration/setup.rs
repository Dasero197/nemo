use super::*;

mod guided;

pub(crate) use guided::{
    SetupSession, final_downloads, offer_downloads, run_setup_section, setup_section_title,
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
        bail!(
            "la section `{}` se configure dans un terminal ; sans terminal, utilise ses commandes : {}",
            setup_section_title(*section),
            guided::section_commands_hint(*section)
        );
    }
    let interactive = !no_interactive && !json && io::stdin().is_terminal();
    let mut selected_path = default_path;
    if interactive {
        let fallback = selected_path.as_ref().map(|path| path.display().to_string());
        let entered = match fallback.as_deref() {
            Some(value) => prompt_line_default("Emplacement du vault Nemo", value)?,
            None => prompt_required_line("Emplacement du vault Nemo")?,
        };
        if !entered.trim().is_empty() {
            selected_path = Some(PathBuf::from(entered));
        }
    }
    let vault_path = selected_path.context(
        "impossible de déterminer le vault ; indique --vault PATH ou un emplacement interactif",
    )?;

    let has_config = vault_config_file_exists(&vault_path)?;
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
    let timezone = if has_config {
        None
    } else if let Some(timezone) = args.timezone.as_deref() {
        validate_setup_timezone(timezone)?;
        Some(timezone.trim().to_owned())
    } else if interactive {
        crate::nemo_println!("\nÉtape 1/3 — Fuseau horaire");
        crate::nemo_println!(
            "Le fuseau sert à afficher les dates et à déterminer le jour local. Il reste propre à ce vault."
        );
        Some(prompt_timezone(nemo_app::default_timezone())?)
    } else {
        Some(nemo_app::default_timezone().to_owned())
    };

    let allow_non_empty_directory = if !has_config
        && interactive
        && directory_has_entries(&vault_path)?
    {
        crate::nemo_println!(
            "\nLe dossier existe déjà et contient des fichiers, mais ce n'est pas encore un vault Nemo."
        );
        prompt_yes_no("Ajouter la structure Nemo sans supprimer les fichiers existants ?")?
    } else {
        false
    };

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
        let credential_env =
            args.api_key_env.clone().or_else(|| default_credential_env(parsed).map(str::to_owned));
        Some(SetupProviderOptions {
            id,
            kind: parsed,
            model,
            base_url: args.base_url.clone(),
            credential_env,
        })
    } else if interactive && !args.skip_provider {
        crate::nemo_println!("\nÉtape 2/3 — Fournisseur IA (facultatif)");
        crate::nemo_println!(
            "La gestion du vault, l'import, la recherche, la transcription locale et les quiz déterministes fonctionnent sans API IA. Un fournisseur est nécessaire pour générer des digests."
        );
        if prompt_yes_no("Configurer un fournisseur IA maintenant ?")? {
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
                && prompt_yes_no(&format!(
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

    let app = ensure_setup_vault(
        &vault_path,
        timezone.as_deref().unwrap_or(nemo_app::default_timezone()),
        allow_non_empty_directory,
    )?;
    let absolute_vault_path = vault_path
        .canonicalize()
        .with_context(|| format!("résolution du chemin du vault {}", vault_path.display()))?;
    defaults.set("vault.path", &absolute_vault_path.to_string_lossy())?;
    save_defaults(&defaults_path, &defaults)?;

    let mut configured_profile: Option<ProviderProfile> = None;
    if let Some(options) = provider_options {
        let profile = configure_setup_provider(&mut registry, options, make_default)?;
        save_provider_registry(&providers_store, &registry)?;
        if setup_should_offer_credential_prompt(interactive, &profile)
            && prompt_yes_no(&format!(
                "Saisir et enregistrer le secret du profil `{}` dans le trousseau maintenant ?",
                profile.id
            ))?
        {
            prompt_and_store_provider_credential(&profile.id)?;
            credential_stored_in_keyring = true;
        }
        configured_profile = Some(profile);
    }

    let mut doctor = app.doctor_use_case(&DoctorInput { full: false }).data;
    doctor.checks.extend(system_checks());
    if doctor.has_errors() {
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
                "vault": app.vault().root().display().to_string(),
                "timezone": app.config().timezone,
                "database": app.vault().database_path().display().to_string(),
                "provider": configured_profile,
                "environment_credential_available": environment_credential_available,
                "credential_stored_in_keyring": credential_stored_in_keyring,
                "default_providers": registry.default_providers,
                "doctor": doctor,
            }),
        )?;
    } else {
        crate::nemo_println!("\nÉtape 3/3 — Vérification");
        crate::nemo_println!("Vault : {}", app.vault().root().display());
        crate::nemo_println!("Fuseau : {}", app.config().timezone);
        crate::nemo_println!("Base SQLite : {}", app.vault().database_path().display());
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
        for check in &doctor.checks {
            let marker = match check.status {
                nemo_app::CheckStatus::Ok => "OK",
                nemo_app::CheckStatus::NotConfigured => "INFO",
                nemo_app::CheckStatus::OptionalMissing => "OPTIONNEL",
                nemo_app::CheckStatus::Warning => "ATTENTION",
                nemo_app::CheckStatus::Error => "ERREUR",
            };
            crate::nemo_println!("[{marker}] {}: {}", check.name, check.detail);
        }
        crate::nemo_println!(
            "\nConfiguration terminée. Lance `nemo doctor` pour relancer le diagnostic."
        );
        crate::nemo_println!(
            "Aide : `nemo --help` · fournisseurs : `nemo config providers list` · configuration : `nemo config show`"
        );
    }
    Ok(())
}

pub(crate) fn validate_setup_timezone(value: &str) -> Result<()> {
    value
        .trim()
        .parse::<chrono_tz::Tz>()
        .map(|_| ())
        .with_context(|| format!("fuseau horaire IANA inconnu : `{}`", value.trim()))
}

pub(crate) fn prompt_timezone(default: &str) -> Result<String> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut input = stdin.lock();
    let mut output = stdout.lock();
    prompt_timezone_from(&mut input, &mut output, default)
}

pub(crate) fn prompt_timezone_from<R: BufRead, W: Write>(
    input: &mut R,
    output: &mut W,
    default: &str,
) -> Result<String> {
    loop {
        let value = prompt_line_default_from(input, output, "Fuseau IANA", default)?;
        match validate_setup_timezone(&value) {
            Ok(()) => return Ok(value.trim().to_owned()),
            Err(error) => super::super::output::render_paragraph_to(
                output,
                &format!("{error:#}. Réessaie avec un fuseau IANA, par exemple Africa/Porto-Novo."),
                true,
                false,
            )?,
        }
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
            bail!("le chemin du vault est un lien symbolique refusé : {}", path.display());
        }
        Ok(metadata) if !metadata.is_dir() => {
            bail!("le chemin du vault n'est pas un dossier : {}", path.display());
        }
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => {
            return Err(error).with_context(|| format!("inspection du vault {}", path.display()));
        }
    }
    let config = path.join("nemo-vault.toml");
    match fs::symlink_metadata(&config) {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_file() => {
            bail!("la configuration du vault doit être un fichier régulier : {}", config.display());
        }
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error).with_context(|| format!("inspection de {}", config.display())),
    }
}

pub(crate) fn directory_has_entries(path: &Path) -> Result<bool> {
    match fs::read_dir(path) {
        Ok(mut entries) => Ok(entries.next().transpose()?.is_some()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error).with_context(|| format!("lecture du dossier {}", path.display())),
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
            path.display()
        );
    }
    if vault_config_file_exists(path)? {
        return NemoApp::open(path)
            .with_context(|| format!("ouverture du vault existant {}", path.display()));
    }
    if directory_has_entries(path)? && !allow_non_empty_directory {
        bail!(
            "le dossier {} existe et n'est pas vide, mais ne contient pas de vault Nemo ; confirme son initialisation interactive ou choisis un nouveau chemin",
            path.display()
        );
    }
    validate_setup_timezone(timezone)?;
    NemoApp::initialize(path, Some(timezone))
        .with_context(|| format!("initialisation du vault {}", path.display()))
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
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut input = stdin.lock();
    let mut output = stdout.lock();
    prompt_provider_profile_details_from(&mut input, &mut output, kind)
}

/// Variante textuelle injectée pour les tests et les hôtes qui ne disposent pas d'un terminal
/// capable de lire les touches fonctionnelles.
#[cfg(test)]
pub(crate) fn prompt_provider_profile_from<R: BufRead, W: Write>(
    input: &mut R,
    output: &mut W,
) -> Result<SetupProviderOptions> {
    super::super::output::render_paragraph_to(output, "Choisis le fournisseur :", true, false)?;
    for (number, label, _) in SETUP_PROVIDER_CHOICES {
        super::super::output::render_paragraph_to(
            output,
            &format!("  {number}. {label}"),
            true,
            false,
        )?;
    }
    let kind = loop {
        let choice = prompt_line_from(input, output, "Fournisseur [1-6] > ")?;
        if let Some(kind) = provider_kind_from_setup_choice(&choice) {
            break kind;
        }
        super::super::output::render_paragraph_to(
            output,
            "Choix invalide ; sélectionne un nombre entre 1 et 6.",
            true,
            false,
        )?;
    };
    prompt_provider_profile_details_from(input, output, kind)
}

fn prompt_provider_profile_details_from<R: BufRead, W: Write>(
    input: &mut R,
    output: &mut W,
    kind: ProviderKind,
) -> Result<SetupProviderOptions> {
    let default_id = format!("{}-main", kind.as_str());
    let id = prompt_line_default_from(input, output, "Identifiant local du profil", &default_id)?;
    let model = prompt_required_line_from(
        input,
        output,
        "Nom exact du modèle (voir la documentation du fournisseur)",
    )?;
    let default_base = kind.default_base_url();
    let base = prompt_line_from(
        input,
        output,
        &format!("URL personnalisée (Entrée = {default_base}) > "),
    )?;
    let base_url = (!base.is_empty()).then_some(base);
    let credential_default = default_credential_env(kind).unwrap_or("");
    let credential_prompt = if credential_default.is_empty() {
        "Nom de variable d'environnement contenant la clé API (facultatif, pas la clé elle-même)"
    } else {
        "Nom de variable d'environnement contenant la clé API (pas la clé elle-même)"
    };
    let credential =
        prompt_line_default_from(input, output, credential_prompt, credential_default)?;
    let credential_env = (!credential.is_empty()).then_some(credential);
    Ok(SetupProviderOptions { id, kind, model, base_url, credential_env })
}

pub(crate) fn prompt_line_default(prompt: &str, default: &str) -> Result<String> {
    let answer = prompt_line(&format!("{prompt} [{default}] > "))?;
    Ok(if answer.is_empty() { default.to_owned() } else { answer })
}

pub(crate) fn prompt_line_default_from<R: BufRead, W: Write>(
    input: &mut R,
    output: &mut W,
    prompt: &str,
    default: &str,
) -> Result<String> {
    let answer = prompt_line_from(input, output, &format!("{prompt} [{default}] > "))?;
    Ok(if answer.is_empty() { default.to_owned() } else { answer })
}

pub(crate) fn prompt_required_line(prompt: &str) -> Result<String> {
    loop {
        let answer = prompt_line(&format!("{prompt} > "))?;
        if !answer.trim().is_empty() {
            return Ok(answer);
        }
        crate::nemo_eprintln!("Cette valeur est obligatoire.");
    }
}

pub(crate) fn prompt_required_line_from<R: BufRead, W: Write>(
    input: &mut R,
    output: &mut W,
    prompt: &str,
) -> Result<String> {
    loop {
        let answer = prompt_line_from(input, output, &format!("{prompt} > "))?;
        if !answer.trim().is_empty() {
            return Ok(answer);
        }
        super::super::output::render_paragraph_to(
            output,
            "Cette valeur est obligatoire.",
            true,
            false,
        )?;
    }
}

pub(crate) fn configure_setup_provider(
    registry: &mut ProviderRegistry,
    options: SetupProviderOptions,
    make_default: bool,
) -> Result<ProviderProfile> {
    // Un profil existant garde ses réglages (capacités, limites, quotas, contrat) : setup
    // ne remplace que le modèle et les champs saisis. Changer de type passe par
    // `nemo config providers add`, qui gère la suppression du secret associé.
    let profile = match registry.providers.iter().find(|profile| profile.id == options.id) {
        Some(existing) if existing.kind != options.kind => bail!(
            "le profil `{}` existe déjà avec un autre type de fournisseur ; utilise `{}` pour le modifier ou choisis un autre identifiant",
            options.id,
            crate::cli::hints::provider_add(
                Some(&options.id),
                crate::cli::hints::ProfileSource::AnyKind,
                None,
                false
            )
        ),
        Some(existing) => {
            let mut profile = existing.clone();
            profile.model = options.model;
            if options.base_url.is_some() {
                profile.base_url = options.base_url;
            }
            if options.credential_env.is_some() {
                profile.credential_env = options.credential_env;
            }
            profile
        }
        None => {
            let mut profile = ProviderProfile::new(options.id, options.kind, options.model);
            profile.base_url = options.base_url;
            profile.credential_env = options.credential_env;
            profile
        }
    };
    profile
        .validate()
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
    Ok(profile)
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

/// Saisit une clé API deux fois, sans écho, et retourne la valeur confirmée.
pub(crate) fn prompt_masked_credential() -> Result<String> {
    let credential = rpassword::prompt_password("Clé API (saisie masquée) : ")
        .context("impossible de lire la clé API de façon masquée")?;
    let confirmation = rpassword::prompt_password("Confirme la clé API : ")
        .context("impossible de confirmer la clé API de façon masquée")?;
    // Une espace collée avec la clé ne doit pas faire échouer la confirmation ; le
    // stockage la retire aussi.
    if credential.trim() != confirmation.trim() {
        bail!("les deux saisies ne correspondent pas ; aucun identifiant n'a été enregistré");
    }
    Ok(credential)
}

pub(crate) fn prompt_and_store_provider_credential(profile_id: &str) -> Result<()> {
    let credential = prompt_masked_credential()?;
    store_provider_credential(profile_id, &credential).with_context(|| {
        format!(
            "impossible d'enregistrer l'identifiant dans le trousseau ; le profil `{profile_id}` reste configuré, réessaie avec `{}`",
            crate::cli::hints::profile_set_credential(profile_id)
        )
    })
}
