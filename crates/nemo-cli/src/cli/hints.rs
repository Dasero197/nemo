//! Commandes `nemo …` que Nemo propose avec une valeur connue à l'exécution.
//!
//! Une commande proposée qui porte une valeur (profil, modèle, chemin,
//! référence…) se construit ici, jamais par `format!` :
//! - la valeur est citée pour le shell ([`super::shell`]), et remplacée par
//!   `<nom>` si aucune citation ne la rend sûre ;
//! - une valeur qui commence par `-` ne passe pas pour une option :
//!   `--option=valeur`, ou les arguments positionnels après `--` ;
//! - le test du module fait passer chaque entrée du catalogue par le parseur de
//!   la CLI.
//!
//! Une commande sans valeur s'écrit en toutes lettres dans le texte : le test
//! des commandes écrites (`command_scan_tests`) la vérifie.

use std::fmt;

use super::shell::{self, ShellKind};

/// Une commande `nemo` à proposer ; s'affiche citée pour [`ShellKind::for_hints`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use]
pub(crate) struct NemoCommand {
    path: &'static [&'static str],
    arguments: Vec<Argument>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Argument {
    Positional(Text),
    /// Sous-commande qui suit un argument positionnel (`review <run> approve`).
    Subcommand(&'static str),
    Option(&'static str, Text),
    Flag(&'static str),
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Text {
    /// Valeur connue ; `name` la remplace si elle ne peut pas être citée.
    Value { name: &'static str, value: String },
    /// Valeur à fournir par le lecteur : `<name>`.
    Placeholder(&'static str),
    /// Nombre à fournir par le lecteur : `N`.
    Number,
}

impl Text {
    fn value(name: &'static str, value: impl Into<String>) -> Self {
        Self::Value { name, value: value.into() }
    }

    fn starts_with_dash(&self) -> bool {
        self.raw().is_some_and(|value| value.starts_with('-'))
    }

    /// La valeur connue, sans citation.
    fn raw(&self) -> Option<&str> {
        match self {
            Self::Value { value, .. } => Some(value),
            Self::Placeholder(_) | Self::Number => None,
        }
    }

    fn render(&self, shell: ShellKind) -> String {
        match self {
            Self::Value { name, value } => {
                shell::quote_or_placeholder(value, shell, name).into_owned()
            }
            Self::Placeholder(name) => format!("<{name}>"),
            Self::Number => "N".to_owned(),
        }
    }
}

impl NemoCommand {
    fn new(path: &'static [&'static str]) -> Self {
        Self { path, arguments: Vec::new() }
    }

    fn positional(mut self, text: Text) -> Self {
        self.arguments.push(Argument::Positional(text));
        self
    }

    fn subcommand(mut self, word: &'static str) -> Self {
        self.arguments.push(Argument::Subcommand(word));
        self
    }

    fn value(self, name: &'static str, value: impl Into<String>) -> Self {
        self.positional(Text::value(name, value))
    }

    fn option(mut self, option: &'static str, text: Text) -> Self {
        self.arguments.push(Argument::Option(option, text));
        self
    }

    fn option_value(
        self,
        option: &'static str,
        name: &'static str,
        value: impl Into<String>,
    ) -> Self {
        self.option(option, Text::value(name, value))
    }

    fn option_if(self, option: &'static str, name: &'static str, value: Option<&str>) -> Self {
        match value {
            Some(value) => self.option_value(option, name, value),
            None => self,
        }
    }

    fn flag(mut self, flag: &'static str) -> Self {
        self.arguments.push(Argument::Flag(flag));
        self
    }

    fn flag_if(self, flag: &'static str, condition: bool) -> Self {
        if condition { self.flag(flag) } else { self }
    }

    /// Les mots de la commande après `nemo`, dans l'ordre où le parseur les lit.
    fn pieces(&self) -> Vec<Piece<'_>> {
        // Un positionnel qui commence par `-` serait lu comme une option : les
        // options passent devant, et les positionnels après `--`.
        let dash_positional = self.arguments.iter().any(
            |argument| matches!(argument, Argument::Positional(text) if text.starts_with_dash()),
        );
        let mut ordered: Vec<&Argument> = self.arguments.iter().collect();
        if dash_positional {
            ordered.sort_by_key(|argument| {
                matches!(argument, Argument::Positional(_) | Argument::Subcommand(_))
            });
        }
        let mut pieces: Vec<Piece<'_>> =
            self.path.iter().map(|word| Piece::Literal(word)).collect();
        let mut separated = false;
        for argument in ordered {
            match argument {
                Argument::Positional(text) => {
                    if dash_positional && !separated {
                        pieces.push(Piece::Literal("--"));
                        separated = true;
                    }
                    pieces.push(Piece::Text(text));
                }
                Argument::Option(option, text) if text.starts_with_dash() => {
                    pieces.push(Piece::Joined(option, text));
                }
                Argument::Option(option, text) => {
                    pieces.push(Piece::Literal(option));
                    pieces.push(Piece::Text(text));
                }
                Argument::Subcommand(word) | Argument::Flag(word) => {
                    pieces.push(Piece::Literal(word))
                }
            }
        }
        pieces
    }

    /// La commande citée pour `shell`.
    pub(crate) fn render(&self, shell: ShellKind) -> String {
        std::iter::once("nemo".to_owned())
            .chain(self.pieces().into_iter().map(|piece| match piece {
                Piece::Literal(word) => word.to_owned(),
                Piece::Text(text) => text.render(shell),
                Piece::Joined(option, text) => {
                    let joined = format!("{option}={}", text.raw().unwrap_or_default());
                    match shell::quote(&joined, shell) {
                        Ok(quoted) => quoted.into_owned(),
                        Err(shell::Unquotable) => format!("{option} {}", text.render(shell)),
                    }
                }
            }))
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// Arguments à passer à `nemo` pour l'exécuter ; `None` si une valeur reste à
    /// fournir par le lecteur.
    pub(crate) fn arguments(&self) -> Option<Vec<String>> {
        self.pieces()
            .into_iter()
            .map(|piece| match piece {
                Piece::Literal(word) => Some(word.to_owned()),
                Piece::Text(text) => text.raw().map(str::to_owned),
                Piece::Joined(option, text) => text.raw().map(|value| format!("{option}={value}")),
            })
            .collect()
    }

    /// Arguments tels que le parseur les recevrait, `<nom>` et `N` remplacés par `sample`.
    #[cfg(test)]
    fn parsed_arguments(&self, sample: &str) -> Vec<String> {
        std::iter::once("nemo".to_owned())
            .chain(self.pieces().into_iter().map(|piece| match piece {
                Piece::Literal(word) => word.to_owned(),
                Piece::Text(text) => text.raw().unwrap_or(sample).to_owned(),
                Piece::Joined(option, text) => {
                    format!("{option}={}", text.raw().unwrap_or(sample))
                }
            }))
            .collect()
    }
}

/// Un mot de la commande, avant citation.
enum Piece<'a> {
    Literal(&'a str),
    Text(&'a Text),
    /// `--option=valeur`, pour une valeur qui commence par `-`.
    Joined(&'a str, &'a Text),
}

impl fmt::Display for NemoCommand {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.render(ShellKind::for_hints()))
    }
}

// --- Fournisseurs IA -------------------------------------------------------

/// Un fournisseur désigné par son type et son adresse, sans rien d'enregistré.
#[derive(Debug, Clone, Copy)]
pub(crate) struct KindTarget<'a> {
    pub(crate) kind: &'a str,
    /// `None` : l'adresse par défaut du type.
    pub(crate) base_url: Option<&'a str>,
    pub(crate) allow_insecure_http: bool,
    pub(crate) api_key_env: Option<&'a str>,
}

#[cfg(test)]
impl<'a> KindTarget<'a> {
    /// Le type seul, à son adresse par défaut.
    pub(crate) const fn new(kind: &'a str) -> Self {
        Self { kind, base_url: None, allow_insecure_http: false, api_key_env: None }
    }
}

/// Ce que vise une commande de fournisseur.
#[derive(Debug, Clone, Copy)]
pub(crate) enum ProviderTarget<'a> {
    Profile(&'a str),
    Connection(&'a str),
    Kind(KindTarget<'a>),
}

impl NemoCommand {
    fn provider_target(self, target: ProviderTarget<'_>) -> Self {
        match target {
            ProviderTarget::Profile(profile) => self.option_value("--profile", "profil", profile),
            ProviderTarget::Connection(connection) => {
                self.option_value("--connection", "connexion", connection)
            }
            ProviderTarget::Kind(target) => self.kind_target(target),
        }
    }

    fn kind_target(self, target: KindTarget<'_>) -> Self {
        self.option_value("--kind", "type", target.kind)
            .option_if("--base-url", "adresse", target.base_url)
            .flag_if("--allow-insecure-http", target.allow_insecure_http)
            .option_if("--api-key-env", "variable", target.api_key_env)
    }
}

/// D'où un nouveau profil tient son adresse et sa clé.
#[derive(Debug, Clone, Copy)]
pub(crate) enum ProfileSource<'a> {
    Connection(&'a str),
    Kind(KindTarget<'a>),
    /// Type à choisir par le lecteur.
    AnyKind,
}

/// Quota de requêtes d'un profil.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Quota {
    RequestsPerMinute,
    TokensPerMinute,
    RequestsPerDay,
    /// Requêtes simultanées ; absent de `ALL`, qui liste les quotas de débit.
    Concurrency,
}

impl Quota {
    pub(crate) const ALL: [Self; 3] =
        [Self::RequestsPerMinute, Self::TokensPerMinute, Self::RequestsPerDay];

    const fn option(self) -> &'static str {
        match self {
            Self::RequestsPerMinute => "--rpm",
            Self::TokensPerMinute => "--tpm",
            Self::RequestsPerDay => "--rpd",
            Self::Concurrency => "--concurrency",
        }
    }
}

/// Limite d'un modèle déclarée dans son profil.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ModelLimit {
    ContextTokens,
    OutputTokens,
}

impl ModelLimit {
    pub(crate) const ALL: [Self; 2] = [Self::ContextTokens, Self::OutputTokens];

    const fn option(self) -> &'static str {
        match self {
            Self::ContextTokens => "--max-context-tokens",
            Self::OutputTokens => "--max-output-capacity-tokens",
        }
    }
}

fn count(value: Option<u64>) -> Text {
    value.map_or(Text::Number, |value| Text::value("nombre", value.to_string()))
}

/// `nemo config providers add` : crée ou modifie un profil.
pub(crate) fn provider_add(
    id: Option<&str>,
    source: ProfileSource<'_>,
    model: Option<&str>,
    default: bool,
) -> NemoCommand {
    let command = NemoCommand::new(&["config", "providers", "add"])
        .positional(id.map_or(Text::Placeholder("id"), |id| Text::value("profil", id)));
    let command = match source {
        ProfileSource::Connection(connection) => {
            command.option_value("--connection", "connexion", connection)
        }
        ProfileSource::Kind(target) => command.kind_target(target),
        ProfileSource::AnyKind => command.option("--kind", Text::Placeholder("type")),
    };
    command
        .option(
            "--model",
            model.map_or(Text::Placeholder("modèle"), |model| Text::value("modèle", model)),
        )
        .flag_if("--default", default)
}

/// `nemo config providers add` d'un profil de transcription ; sans type, `<type>`.
pub(crate) fn provider_add_transcription(kind: Option<&str>) -> NemoCommand {
    NemoCommand::new(&["config", "providers", "add"])
        .positional(Text::Placeholder("id"))
        .option("--kind", kind.map_or(Text::Placeholder("type"), |kind| Text::value("type", kind)))
        .option("--model", Text::Placeholder("modèle"))
        .option_value("--capability", "capacité", "transcription")
}

/// `nemo config providers add` qui donne une nouvelle adresse à un profil, en
/// gardant son type et son modèle.
pub(crate) fn provider_readdress(id: &str, kind: &str, model: &str) -> NemoCommand {
    NemoCommand::new(&["config", "providers", "add"])
        .value("profil", id)
        .option_value("--kind", "type", kind)
        .option_value("--model", "modèle", model)
        .option("--base-url", Text::Placeholder("adresse"))
}

/// `nemo config providers add` qui autorise HTTP sur un profil sans connexion,
/// en gardant son type et son modèle.
pub(crate) fn provider_allow_insecure_http(id: &str, kind: &str, model: &str) -> NemoCommand {
    provider_readdress(id, kind, model).flag("--allow-insecure-http")
}

/// `nemo config providers test` : essaie un modèle, coût annoncé.
pub(crate) fn provider_test(target: ProviderTarget<'_>, model: &str) -> NemoCommand {
    NemoCommand::new(&["config", "providers", "test"])
        .provider_target(target)
        .option_value("--model", "modèle", model)
}

/// `nemo config providers test <profil>` : essaie le modèle du profil, coût annoncé.
pub(crate) fn provider_test_profile(profile: &str) -> NemoCommand {
    NemoCommand::new(&["config", "providers", "test"]).value("profil", profile)
}

/// `nemo config providers add <profil> --kind <type> --model <modèle> --timeout-seconds N` :
/// le délai d'un profil se change en redonnant son type et son modèle.
pub(crate) fn provider_set_timeout(profile: &str) -> NemoCommand {
    provider_add(Some(profile), ProfileSource::AnyKind, None, false)
        .option("--timeout-seconds", Text::Number)
}

/// `nemo config providers set-tokenizer <profil> --backend provider-estimate` : retour à
/// l'estimation, qui n'a besoin d'aucun fichier.
pub(crate) fn provider_tokenizer_estimate(profile: &str) -> NemoCommand {
    NemoCommand::new(&["config", "providers", "set-tokenizer"])
        .value("profil", profile)
        .option_value("--backend", "moteur", "provider-estimate")
}

/// `nemo config providers models` : modèles visibles, sans rien générer.
pub(crate) fn provider_models(target: ProviderTarget<'_>, capability: Option<&str>) -> NemoCommand {
    NemoCommand::new(&["config", "providers", "models"]).provider_target(target).option_if(
        "--capability",
        "capacité",
        capability,
    )
}

/// `nemo config providers models --profile <p> --search <modèle>` : cherche un
/// modèle dans la liste que voit le profil.
pub(crate) fn provider_model_search(profile: &str, model: &str) -> NemoCommand {
    NemoCommand::new(&["config", "providers", "models"])
        .provider_target(ProviderTarget::Profile(profile))
        .option_value("--search", "texte", model)
}

/// `nemo config providers remove <p>` : retire un profil.
pub(crate) fn provider_remove(profile: &str) -> NemoCommand {
    NemoCommand::new(&["config", "providers", "remove"]).value("profil", profile)
}

/// `nemo config providers refresh --no-probe` : relit ce que le fournisseur publie.
pub(crate) fn provider_refresh(profile: &str) -> NemoCommand {
    NemoCommand::new(&["config", "providers", "refresh"])
        .option_value("--profile", "profil", profile)
        .flag("--no-probe")
}

/// `nemo config providers refresh` rejoué avec la sélection d'origine
/// (`--connection`, `--kind` ou chaque `--profile`) ; `--no-probe` seulement
/// s'il avait été demandé.
pub(crate) fn provider_refresh_selection(
    connection: Option<&str>,
    kind: Option<&str>,
    profiles: &[String],
    no_probe: bool,
) -> NemoCommand {
    let mut command = NemoCommand::new(&["config", "providers", "refresh"]);
    if let Some(connection) = connection {
        command = command.option_value("--connection", "connexion", connection);
    }
    if let Some(kind) = kind {
        command = command.option_value("--kind", "type", kind);
    }
    for profile in profiles {
        command = command.option_value("--profile", "profil", profile.as_str());
    }
    command.flag_if("--no-probe", no_probe)
}

/// `nemo config providers refresh --profile <p>` : relit et teste un seul profil.
pub(crate) fn provider_refresh_profile(profile: &str) -> NemoCommand {
    NemoCommand::new(&["config", "providers", "refresh"]).option_value(
        "--profile",
        "profil",
        profile,
    )
}

/// `nemo config providers set-context-limit <p> --tokens <n> [--yes]` ; `--yes`
/// confirme une grande fenêtre Ollama.
pub(crate) fn provider_set_context_limit(
    profile: &str,
    tokens: u32,
    confirmed: bool,
) -> NemoCommand {
    NemoCommand::new(&["config", "providers", "set-context-limit"])
        .value("profil", profile)
        .option_value("--tokens", "tokens", tokens.to_string())
        .flag_if("--yes", confirmed)
}

/// `nemo config providers set-pricing <p> --currency <devise> --input-per-million <prix>
/// --output-per-million <prix>` : tarif à déclarer.
pub(crate) fn provider_set_pricing_choose(profile: &str) -> NemoCommand {
    NemoCommand::new(&["config", "providers", "set-pricing"])
        .value("profil", profile)
        .option("--currency", Text::Placeholder("devise"))
        .option("--input-per-million", Text::Placeholder("prix"))
        .option("--output-per-million", Text::Placeholder("prix"))
}

/// `nemo ai cooldowns clear <profil>` : lève l'attente de quota d'un profil.
pub(crate) fn ai_cooldowns_clear(profile: &str) -> NemoCommand {
    NemoCommand::new(&["ai", "cooldowns", "clear"]).value("profil", profile)
}

/// `nemo doctor` : diagnostic de l'installation, fournisseurs IA compris.
pub(crate) fn doctor() -> NemoCommand {
    NemoCommand::new(&["doctor"])
}

/// `nemo config providers set-context-limit <p> --tokens N` : taille à choisir.
pub(crate) fn provider_set_context_limit_choose(profile: &str) -> NemoCommand {
    NemoCommand::new(&["config", "providers", "set-context-limit"])
        .value("profil", profile)
        .option("--tokens", Text::Number)
}

/// `nemo config providers set-runtime` ; un quota sans valeur s'écrit `N`.
pub(crate) fn provider_set_runtime(profile: &str, quotas: &[(Quota, Option<u64>)]) -> NemoCommand {
    quotas.iter().fold(
        NemoCommand::new(&["config", "providers", "set-runtime"]).value("profil", profile),
        |command, (quota, value)| command.option(quota.option(), count(*value)),
    )
}

/// `nemo config providers set-model-limits` ; une limite sans valeur s'écrit `N`.
pub(crate) fn provider_set_model_limits(
    profile: &str,
    limits: &[(ModelLimit, Option<u64>)],
) -> NemoCommand {
    limits.iter().fold(
        NemoCommand::new(&["config", "providers", "set-model-limits"]).value("profil", profile),
        |command, (limit, value)| command.option(limit.option(), count(*value)),
    )
}

/// `nemo config providers set-capabilities` : remplace la liste des capacités.
pub(crate) fn provider_set_capabilities(profile: &str, capabilities: &[&str]) -> NemoCommand {
    capabilities.iter().fold(
        NemoCommand::new(&["config", "providers", "set-capabilities"]).value("profil", profile),
        |command, capability| command.option_value("--capability", "capacité", *capability),
    )
}

/// `nemo config providers defaults set` ; sans profil, `<profil>`.
pub(crate) fn provider_defaults_set(capability: &str, profile: Option<&str>) -> NemoCommand {
    NemoCommand::new(&["config", "providers", "defaults", "set"])
        .value("capacité", capability)
        .positional(
            profile.map_or(Text::Placeholder("profil"), |profile| Text::value("profil", profile)),
        )
}

/// `nemo config providers defaults clear`.
pub(crate) fn provider_defaults_clear(capability: &str) -> NemoCommand {
    NemoCommand::new(&["config", "providers", "defaults", "clear"]).value("capacité", capability)
}

/// `nemo config providers set-credential` : clé propre d'un profil.
pub(crate) fn profile_set_credential(profile: &str) -> NemoCommand {
    NemoCommand::new(&["config", "providers", "set-credential"]).value("profil", profile)
}

/// `nemo config providers remove-credential` : retire la clé propre d'un profil.
pub(crate) fn profile_remove_credential(profile: &str) -> NemoCommand {
    NemoCommand::new(&["config", "providers", "remove-credential"]).value("profil", profile)
}

/// `nemo config providers remove-all-credentials --yes`, après son aperçu.
pub(crate) fn remove_all_credentials() -> NemoCommand {
    NemoCommand::new(&["config", "providers", "remove-all-credentials"]).flag("--yes")
}

/// `nemo config providers rebind-credential` : garde la clé propre d'un profil
/// pour son adresse actuelle.
pub(crate) fn profile_rebind_credential(profile: &str) -> NemoCommand {
    NemoCommand::new(&["config", "providers", "rebind-credential"]).value("profil", profile)
}

/// Clé à enregistrer pour un profil : celle de sa connexion s'il en a une.
pub(crate) fn credential_command(profile: &str, connection: Option<&str>) -> NemoCommand {
    match connection {
        Some(connection) => connection_set_credential(connection),
        None => profile_set_credential(profile),
    }
}

/// Une connexion telle qu'enregistrée par `connections add`.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ConnectionSpec<'a> {
    pub(crate) id: &'a str,
    pub(crate) kind: &'a str,
    pub(crate) address: ConnectionAddress<'a>,
    pub(crate) allow_insecure_http: bool,
    pub(crate) api_key_env: Option<&'a str>,
}

/// Adresse donnée à `connections add`.
#[derive(Debug, Clone, Copy)]
pub(crate) enum ConnectionAddress<'a> {
    /// Adresse par défaut du type : aucune option.
    Default,
    Url(&'a str),
    /// Adresse à fournir par le lecteur.
    Placeholder,
}

/// `nemo config providers connections add`.
pub(crate) fn connection_add(spec: ConnectionSpec<'_>) -> NemoCommand {
    let command = NemoCommand::new(&["config", "providers", "connections", "add"])
        .value("connexion", spec.id)
        .option_value("--kind", "type", spec.kind);
    let command = match spec.address {
        ConnectionAddress::Default => command,
        ConnectionAddress::Url(url) => command.option_value("--base-url", "adresse", url),
        ConnectionAddress::Placeholder => {
            command.option("--base-url", Text::Placeholder("adresse"))
        }
    };
    command.flag_if("--allow-insecure-http", spec.allow_insecure_http).option_if(
        "--api-key-env",
        "variable",
        spec.api_key_env,
    )
}

/// `nemo config providers connections set-credential`.
pub(crate) fn connection_set_credential(connection: &str) -> NemoCommand {
    NemoCommand::new(&["config", "providers", "connections", "set-credential"])
        .value("connexion", connection)
}

/// `nemo config providers connections remove-credential`.
pub(crate) fn connection_remove_credential(connection: &str) -> NemoCommand {
    NemoCommand::new(&["config", "providers", "connections", "remove-credential"])
        .value("connexion", connection)
}

/// `nemo config providers connections rebind-credential`.
pub(crate) fn connection_rebind_credential(connection: &str) -> NemoCommand {
    NemoCommand::new(&["config", "providers", "connections", "rebind-credential"])
        .value("connexion", connection)
}

/// `nemo config providers connections detach` : le profil reprend une clé propre.
pub(crate) fn connection_detach(profile: &str) -> NemoCommand {
    NemoCommand::new(&["config", "providers", "connections", "detach"]).value("profil", profile)
}

/// `nemo config providers connections detach <p1> <p2> …` : détache plusieurs profils.
pub(crate) fn connection_detach_all(profiles: &[String]) -> NemoCommand {
    profiles.iter().fold(
        NemoCommand::new(&["config", "providers", "connections", "detach"]),
        |command, profile| command.value("profil", profile.as_str()),
    )
}

// --- Transcription, audio et ressources -----------------------------------

/// `nemo config asr engine set`.
pub(crate) fn asr_engine_set(engine: &str) -> NemoCommand {
    NemoCommand::new(&["config", "asr", "engine", "set"]).value("moteur", engine)
}

/// `nemo config asr local set-model`.
pub(crate) fn asr_local_set_model(model: &str) -> NemoCommand {
    NemoCommand::new(&["config", "asr", "local", "set-model"]).value("modèle", model)
}

/// `nemo config asr local transcribe-set set-default`.
pub(crate) fn asr_local_transcribe_set_default(set: &str) -> NemoCommand {
    NemoCommand::new(&["config", "asr", "local", "transcribe-set", "set-default"]).value("set", set)
}

/// `nemo config asr local transcribe-set validate`.
pub(crate) fn asr_transcribe_set_validate(set: &str) -> NemoCommand {
    NemoCommand::new(&["config", "asr", "local", "transcribe-set", "validate"]).value("id", set)
}

/// `nemo config asr remote set-provider`.
pub(crate) fn asr_remote_set_provider(profile: &str) -> NemoCommand {
    NemoCommand::new(&["config", "asr", "remote", "set-provider"]).value("profil", profile)
}

/// `nemo config asr remote set-provider <id>`, profil à choisir.
pub(crate) fn asr_remote_set_provider_choose() -> NemoCommand {
    NemoCommand::new(&["config", "asr", "remote", "set-provider"])
        .positional(Text::Placeholder("id"))
}

/// `nemo config asr engine set <moteur>`, moteur à choisir.
pub(crate) fn asr_engine_set_choose() -> NemoCommand {
    NemoCommand::new(&["config", "asr", "engine", "set"]).positional(Text::Placeholder("moteur"))
}

/// `nemo config asr set-language`.
pub(crate) fn asr_set_language(language: &str) -> NemoCommand {
    NemoCommand::new(&["config", "asr", "set-language"]).value("langue", language)
}

/// `nemo config audio voice-enhancement set`.
pub(crate) fn voice_enhancement_set(method: &str) -> NemoCommand {
    NemoCommand::new(&["config", "audio", "voice-enhancement", "set"]).value("débruiteur", method)
}

/// `nemo deps asr-models download`, confirmé d'avance ou non ; le moteur lève
/// l'ambiguïté d'un modèle servi par plusieurs moteurs.
pub(crate) fn asr_model_download(
    model: &str,
    engine: Option<&str>,
    confirmed: bool,
) -> NemoCommand {
    NemoCommand::new(&["deps", "asr-models", "download"])
        .value("modèle", model)
        .option_if("--engine", "moteur", engine)
        .flag_if("--yes", confirmed)
}

/// `nemo deps asr-models verify`.
pub(crate) fn asr_model_verify(model: &str, engine: Option<&str>) -> NemoCommand {
    NemoCommand::new(&["deps", "asr-models", "verify"])
        .value("modèle", model)
        .option_if("--engine", "moteur", engine)
}

/// `nemo deps asr-models remove`.
pub(crate) fn asr_model_remove(model: &str, engine: Option<&str>) -> NemoCommand {
    NemoCommand::new(&["deps", "asr-models", "remove"])
        .value("modèle", model)
        .option_if("--engine", "moteur", engine)
}

/// `nemo deps tools install`, confirmé d'avance ou non.
pub(crate) fn tools_install(tools: &[&str], confirmed: bool) -> NemoCommand {
    tools
        .iter()
        .fold(NemoCommand::new(&["deps", "tools", "install"]), |command, tool| {
            command.value("outil", *tool)
        })
        .flag_if("--yes", confirmed)
}

/// `nemo deps tools install --needed` : les outils requis qui manquent.
pub(crate) fn tools_install_needed(confirmed: bool) -> NemoCommand {
    NemoCommand::new(&["deps", "tools", "install"]).flag("--needed").flag_if("--yes", confirmed)
}

/// `nemo deps voice-enhancement install`, confirmé d'avance ou non.
pub(crate) fn voice_enhancement_install(method: &str, confirmed: bool) -> NemoCommand {
    NemoCommand::new(&["deps", "voice-enhancement", "install"])
        .value("débruiteur", method)
        .flag_if("--yes", confirmed)
}

/// `nemo deps voice-enhancement install --managed` : la copie épinglée de Nemo,
/// même si un exécutable du système est déjà présent.
pub(crate) fn voice_enhancement_install_managed(method: &str) -> NemoCommand {
    NemoCommand::new(&["deps", "voice-enhancement", "install"])
        .value("débruiteur", method)
        .flag("--managed")
}

/// `nemo deps voice-enhancement remove`, confirmé d'avance ou non.
pub(crate) fn voice_enhancement_remove(method: &str, confirmed: bool) -> NemoCommand {
    NemoCommand::new(&["deps", "voice-enhancement", "remove"])
        .value("débruiteur", method)
        .flag_if("--yes", confirmed)
}

/// `nemo deps tools remove`, confirmé d'avance ou non.
pub(crate) fn tool_remove(tool: &str, confirmed: bool) -> NemoCommand {
    NemoCommand::new(&["deps", "tools", "remove"]).value("outil", tool).flag_if("--yes", confirmed)
}

// --- Vault et cours ---------------------------------------------------------

/// `nemo init --vault` ; le fuseau horaire est facultatif.
pub(crate) fn init(vault: &str, timezone: Option<&str>) -> NemoCommand {
    NemoCommand::new(&["init"]).option_value("--vault", "chemin", vault).option_if(
        "--timezone",
        "fuseau",
        timezone,
    )
}

/// `nemo setup --section <section>` : relance une seule section du setup guidé.
pub(crate) fn setup_section(section: &str) -> NemoCommand {
    NemoCommand::new(&["setup"]).option_value("--section", "section", section)
}

/// `nemo config defaults set vault.path <chemin>`.
pub(crate) fn config_defaults_set_vault_path(vault: &str) -> NemoCommand {
    NemoCommand::new(&["config", "defaults", "set", "vault.path"]).value("chemin", vault)
}

/// `nemo setup --vault <chemin>`.
pub(crate) fn setup_vault(vault: &str) -> NemoCommand {
    NemoCommand::new(&["setup"]).option_value("--vault", "chemin", vault)
}

/// `nemo year new`.
pub(crate) fn year_new(label: &str) -> NemoCommand {
    NemoCommand::new(&["year", "new"]).value("année", label)
}

/// `nemo year use <année>`.
pub(crate) fn year_use(label: &str) -> NemoCommand {
    NemoCommand::new(&["year", "use"]).value("année", label)
}

/// `nemo course new`.
pub(crate) fn course_new(name: &str) -> NemoCommand {
    NemoCommand::new(&["course", "new"]).value("cours", name)
}

/// `nemo ingest add <fichier>` qui réactive une ressource retirée.
pub(crate) fn ingest_add_again(source: &str, course: &str) -> NemoCommand {
    NemoCommand::new(&["ingest", "add"])
        .positional(Text::Placeholder("fichier"))
        .option_value("--source", "source", source)
        .option_value("--course", "cours", course)
}

/// `nemo ingest recover --import <capture>` : importe une capture interrompue.
pub(crate) fn ingest_recover_import(capture_id: &str) -> NemoCommand {
    NemoCommand::new(&["ingest", "recover"]).option_value("--import", "capture", capture_id)
}

/// `nemo ingest discard <capture>` : supprime le staging d'une capture.
pub(crate) fn ingest_discard(capture_id: &str) -> NemoCommand {
    NemoCommand::new(&["ingest", "discard"]).value("capture", capture_id)
}

/// `nemo doc open`.
pub(crate) fn doc_open(resource: &str) -> NemoCommand {
    NemoCommand::new(&["doc", "open"]).value("ressource", resource)
}

/// `nemo open` : ouvre un fichier du vault.
pub(crate) fn open(path: &str) -> NemoCommand {
    NemoCommand::new(&["open"]).value("chemin", path)
}

/// `nemo import apply`, confirmé d'avance ou non.
pub(crate) fn import_apply(plan: &str, confirmed: bool) -> NemoCommand {
    NemoCommand::new(&["import", "apply"]).value("plan", plan).flag_if("--yes", confirmed)
}

/// `nemo import abandon`.
pub(crate) fn import_abandon(plan: &str) -> NemoCommand {
    NemoCommand::new(&["import", "abandon"]).value("plan", plan)
}

/// `nemo search` à une page donnée, avec les types et la taille de page affichés.
pub(crate) fn search_page(
    query: &str,
    page: usize,
    kinds: Option<&str>,
    limit: Option<usize>,
) -> NemoCommand {
    let command = NemoCommand::new(&["search"])
        .value("recherche", query)
        .option_value("--page", "page", page.to_string())
        .option_if("--type", "types", kinds);
    match limit {
        Some(limit) => command.option_value("--limit", "nombre", limit.to_string()),
        None => command,
    }
}

/// `nemo import <package> --expect` : vérifie le code de contrôle.
pub(crate) fn import_expecting(check_code: &str) -> NemoCommand {
    NemoCommand::new(&["import"])
        .positional(Text::Placeholder("package"))
        .option_value("--expect", "code", check_code)
}

// --- Traitements ------------------------------------------------------------

/// `nemo extract`.
pub(crate) fn extract(resource: &str) -> NemoCommand {
    NemoCommand::new(&["extract"]).value("ressource", resource)
}

/// `nemo doc remove <ressource> --yes`.
#[cfg(test)]
pub(crate) fn doc_remove(resource: &str) -> NemoCommand {
    NemoCommand::new(&["doc", "remove"]).value("ressource", resource).flag("--yes")
}

/// `nemo doc show`.
pub(crate) fn doc_show(resource: &str) -> NemoCommand {
    NemoCommand::new(&["doc", "show"]).value("ressource", resource)
}

/// `nemo audio play`, l'original ou la version préparée.
pub(crate) fn audio_play(resource: &str, normalized: bool) -> NemoCommand {
    NemoCommand::new(&["audio", "play"])
        .value("ressource", resource)
        .flag_if("--normalized", normalized)
}

/// `nemo transcript edit`.
pub(crate) fn transcript_edit(resource: &str) -> NemoCommand {
    NemoCommand::new(&["transcript", "edit"]).value("ressource", resource)
}

/// `nemo transcript path`.
pub(crate) fn transcript_path(resource: &str) -> NemoCommand {
    NemoCommand::new(&["transcript", "path"]).value("ressource", resource)
}

/// `nemo transcript edit --quarantine`.
pub(crate) fn transcript_quarantine_edit(resource: &str) -> NemoCommand {
    NemoCommand::new(&["transcript", "edit"]).value("ressource", resource).flag("--quarantine")
}

/// `nemo transcript reconcile`.
pub(crate) fn transcript_reconcile(resource: &str) -> NemoCommand {
    NemoCommand::new(&["transcript", "reconcile"]).value("ressource", resource)
}

/// `nemo transcript validate`.
pub(crate) fn transcript_validate(resource: &str) -> NemoCommand {
    NemoCommand::new(&["transcript", "validate"]).value("ressource", resource)
}

/// `nemo audio normalize`.
pub(crate) fn audio_normalize(resource: &str) -> NemoCommand {
    NemoCommand::new(&["audio", "normalize"]).value("ressource", resource)
}

/// `nemo transcribe`.
pub(crate) fn transcribe(resource: &str) -> NemoCommand {
    NemoCommand::new(&["transcribe"]).value("ressource", resource)
}

/// `nemo transcript show`.
pub(crate) fn transcript_show(reference: &str) -> NemoCommand {
    NemoCommand::new(&["transcript", "show"]).value("référence", reference)
}

/// `nemo extract <ressource> --ocr` : relit un PDF scanné avec l'OCR.
pub(crate) fn extract_with_ocr(material: &str) -> NemoCommand {
    NemoCommand::new(&["extract"]).value("ressource", material).flag("--ocr")
}

/// `nemo compact run --mode`.
pub(crate) fn compact_run(mode: &str, session: &str) -> NemoCommand {
    NemoCommand::new(&["compact", "run"])
        .option_value("--mode", "mode", mode)
        .value("séance", session)
}

/// Options d'un `nemo compact run` qui décident de l'opération IA : une
/// reprise ne retrouve l'opération interrompue que si elles sont reprises à
/// l'identique (profil, modèle, extraits et leur texte, recalcul).
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct CompactRunOptions<'a> {
    pub(crate) provider: Option<&'a str>,
    pub(crate) model: Option<&'a str>,
    pub(crate) excluded: &'a [String],
    pub(crate) ocr: bool,
    pub(crate) no_ocr: bool,
    pub(crate) ocr_languages: Option<&'a str>,
    pub(crate) recompute: bool,
}

/// `nemo compact run --mode` avec les options de l'exécution à reprendre.
pub(crate) fn compact_run_with(
    mode: &str,
    session: &str,
    options: &CompactRunOptions<'_>,
) -> NemoCommand {
    let mut command = NemoCommand::new(&["compact", "run"]).option_value("--mode", "mode", mode);
    if let Some(provider) = options.provider {
        command = command.option_value("--provider", "profil", provider);
    }
    if let Some(model) = options.model {
        command = command.option_value("--model", "modèle", model);
    }
    for material in options.excluded {
        command = command.option_value("--exclude", "ressource", material.as_str());
    }
    if let Some(languages) = options.ocr_languages {
        command = command.option_value("--ocr-languages", "langues", languages);
    }
    command
        .flag_if("--ocr", options.ocr)
        .flag_if("--no-ocr", options.no_ocr)
        .flag_if("--recompute", options.recompute)
        .value("séance", session)
}

/// `nemo questions generate --run`.
pub(crate) fn questions_generate(run: &str) -> NemoCommand {
    NemoCommand::new(&["questions", "generate"]).option_value("--run", "run", run)
}

/// `nemo topics suggest`.
pub(crate) fn topics_suggest(session: &str) -> NemoCommand {
    NemoCommand::new(&["topics", "suggest"]).value("séance", session)
}

/// `nemo digest resume`.
pub(crate) fn digest_resume(run: &str) -> NemoCommand {
    NemoCommand::new(&["digest", "resume"]).value("run", run)
}

/// `nemo digest runs show`.
pub(crate) fn digest_runs_show(run: &str) -> NemoCommand {
    NemoCommand::new(&["digest", "runs", "show"]).value("run", run)
}

/// `nemo digest prepare`.
pub(crate) fn digest_prepare(session: &str) -> NemoCommand {
    NemoCommand::new(&["digest", "prepare"]).value("séance", session)
}

/// Décision de revue sur un élément de digest.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReviewStep {
    Approve,
    Reject,
    Edit,
    /// Adopte le run revu : aucun élément à désigner.
    Adopt,
}

/// `nemo review <run> approve|reject|edit <item-id>` ou `adopt`.
pub(crate) fn review(run: &str, step: ReviewStep) -> NemoCommand {
    // Le run précède l'action ; après `--`, l'action serait lue comme une valeur :
    // un run qui commence par `-` reste à saisir.
    let run = if run.starts_with('-') { Text::Placeholder("run") } else { Text::value("run", run) };
    let command = NemoCommand::new(&["review"]).positional(run);
    let item = Text::Placeholder("item-id");
    match step {
        ReviewStep::Approve => command.subcommand("approve").positional(item),
        ReviewStep::Reject => command.subcommand("reject").positional(item),
        ReviewStep::Edit => command.subcommand("edit").positional(item),
        ReviewStep::Adopt => command.subcommand("adopt"),
    }
}

/// `nemo digest plan`.
pub(crate) fn digest_plan(session: &str) -> NemoCommand {
    NemoCommand::new(&["digest", "plan"]).value("séance", session)
}

/// `nemo digest prepare --exclude <ressource>` : un digest avec moins de documents.
pub(crate) fn digest_prepare_exclude(session: &str) -> NemoCommand {
    NemoCommand::new(&["digest", "prepare"])
        .value("séance", session)
        .option("--exclude", Text::Placeholder("ressource"))
}

/// `nemo digest prepare --compaction <mode>` : sources condensées.
pub(crate) fn digest_prepare_compaction(session: &str, mode: &str) -> NemoCommand {
    NemoCommand::new(&["digest", "prepare"]).value("séance", session).option_value(
        "--compaction",
        "mode",
        mode,
    )
}

/// `nemo digest plan --provider <profil>` : le plan avec un autre profil.
pub(crate) fn digest_plan_with_provider(session: &str) -> NemoCommand {
    digest_plan(session).option("--provider", Text::Placeholder("profil"))
}

/// `nemo digest run --provider <profil>` : le digest avec un autre profil.
pub(crate) fn digest_run_with_provider(session: &str) -> NemoCommand {
    NemoCommand::new(&["digest", "run"])
        .value("séance", session)
        .option("--provider", Text::Placeholder("profil"))
}

/// `nemo digest run --yes` : accepte un digest volumineux.
pub(crate) fn digest_run_yes(session: &str) -> NemoCommand {
    NemoCommand::new(&["digest", "run"]).value("séance", session).flag("--yes")
}

/// `nemo digest resume --yes` : accepte la reprise d'un digest volumineux.
pub(crate) fn digest_resume_yes(run: &str) -> NemoCommand {
    digest_resume(run).flag("--yes")
}

/// `nemo topics suggest --yes` : accepte une suggestion volumineuse.
pub(crate) fn topics_suggest_yes(session: &str) -> NemoCommand {
    NemoCommand::new(&["topics", "suggest"]).value("séance", session).flag("--yes")
}

/// `nemo questions generate --run --yes` : accepte une génération volumineuse.
pub(crate) fn questions_generate_yes(run: &str) -> NemoCommand {
    NemoCommand::new(&["questions", "generate"]).option_value("--run", "run", run).flag("--yes")
}

/// `nemo config defaults set workload.… N` : un seuil de charge IA.
pub(crate) fn config_defaults_set_workload(key: &str) -> NemoCommand {
    NemoCommand::new(&["config", "defaults", "set"]).value("clé", key).positional(Text::Number)
}

/// `nemo topics suggest --provider <profil>` : la suggestion avec un autre profil.
pub(crate) fn topics_suggest_with_provider(session: &str) -> NemoCommand {
    topics_suggest(session).option("--provider", Text::Placeholder("profil"))
}

/// `nemo questions generate --provider <profil>` : la génération avec un autre profil.
pub(crate) fn questions_generate_with_provider(run: &str) -> NemoCommand {
    questions_generate(run).option("--provider", Text::Placeholder("profil"))
}

/// `nemo jobs show`.
pub(crate) fn jobs_show(job: &str) -> NemoCommand {
    NemoCommand::new(&["jobs", "show"]).value("traitement", job)
}

/// `nemo ai usage --operation`.
pub(crate) fn ai_usage_of_operation(operation: &str) -> NemoCommand {
    NemoCommand::new(&["ai", "usage"]).option_value("--operation", "opération", operation)
}

/// `nemo iter start questions --course` : revue des questions proposées.
pub(crate) fn question_review(course: &str) -> NemoCommand {
    NemoCommand::new(&["iter", "start", "questions"]).option_value("--course", "cours", course)
}

/// `nemo quiz resume`.
pub(crate) fn quiz_resume(session: &str) -> NemoCommand {
    NemoCommand::new(&["quiz", "resume"]).value("session", session)
}

/// `nemo quiz abandon`.
pub(crate) fn quiz_abandon(session: &str) -> NemoCommand {
    NemoCommand::new(&["quiz", "abandon"]).value("session", session)
}

/// `nemo questions new --example` : modèles de fichiers question valides.
pub(crate) fn questions_new_example() -> NemoCommand {
    NemoCommand::new(&["questions", "new"]).flag("--example")
}

/// `nemo config pdf theme list`.
pub(crate) fn pdf_theme_list() -> NemoCommand {
    NemoCommand::new(&["config", "pdf", "theme", "list"])
}

/// `nemo config pdf theme init`.
pub(crate) fn pdf_theme_init(name: &str) -> NemoCommand {
    NemoCommand::new(&["config", "pdf", "theme", "init"]).value("nom", name)
}

/// `nemo history -- push --set-upstream` : premier envoi d'une branche.
pub(crate) fn history_push_set_upstream(remote: &str, branch: &str) -> NemoCommand {
    NemoCommand::new(&["history", "--", "push", "--set-upstream"])
        .value("dépôt", remote)
        .value("branche", branch)
}

/// `nemo history -- ls-tree -r --name-only <révision>` : fichiers d'une révision.
pub(crate) fn history_files_of(revision: &str) -> NemoCommand {
    NemoCommand::new(&["history", "--", "ls-tree", "-r", "--name-only"]).value("révision", revision)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::Cli;
    use clap::Parser;
    use clap::error::{ContextKind, ContextValue, ErrorKind};

    const SAMPLE: &str = "valeur-exemple";

    /// Chaque fonction du catalogue, au moins une fois, avec des valeurs réalistes.
    fn catalogue() -> Vec<NemoCommand> {
        let connection = ConnectionSpec {
            id: "google",
            kind: "gemini",
            address: ConnectionAddress::Default,
            allow_insecure_http: false,
            api_key_env: None,
        };
        vec![
            provider_add(None, ProfileSource::Kind(KindTarget::new("gemini")), None, false),
            provider_add(
                Some("maison"),
                ProfileSource::Kind(KindTarget {
                    kind: "openai-compatible",
                    base_url: Some("http://serveur:8080/v1"),
                    allow_insecure_http: true,
                    api_key_env: Some("MAISON_KEY"),
                }),
                Some("m"),
                false,
            ),
            provider_add(Some("gemini-main"), ProfileSource::Connection("google"), Some("m"), true),
            provider_add(Some("local"), ProfileSource::AnyKind, None, false),
            provider_add_transcription(Some("gemini")),
            provider_add_transcription(None),
            provider_readdress("maison", "openai-compatible", "m"),
            provider_allow_insecure_http("maison", "openai-compatible", "m"),
            provider_test(ProviderTarget::Profile("gemini-main"), "m"),
            provider_test(ProviderTarget::Connection("google"), "m"),
            provider_test(
                ProviderTarget::Kind(KindTarget {
                    kind: "openai-compatible",
                    base_url: Some("http://serveur:8080/v1"),
                    allow_insecure_http: true,
                    api_key_env: Some("MAISON_KEY"),
                }),
                "m",
            ),
            provider_models(ProviderTarget::Kind(KindTarget::new("ollama")), None),
            provider_models(ProviderTarget::Profile("gemini-main"), None),
            provider_models(ProviderTarget::Connection("google"), Some("text_generation")),
            provider_refresh("gemini-main"),
            provider_refresh_profile("gemini-main"),
            provider_set_context_limit_choose("local"),
            provider_set_pricing_choose("local"),
            doctor(),
            asr_remote_set_provider_choose(),
            asr_engine_set_choose(),
            connection_detach_all(&["p1".to_owned(), "p2".to_owned()]),
            provider_refresh_selection(None, None, &[], false),
            provider_refresh_selection(Some("g"), None, &[], true),
            provider_refresh_selection(None, Some("ollama"), &[], false),
            provider_refresh_selection(None, None, &["p1".to_owned(), "p3".to_owned()], true),
            ai_cooldowns_clear("gemini-main"),
            provider_set_context_limit("local", 32_768, false),
            provider_set_context_limit("local", 131_072, true),
            provider_model_search("gemini-main", "flash"),
            provider_remove("gemini-main"),
            provider_set_runtime("gemini-main", &Quota::ALL.map(|quota| (quota, None))),
            provider_set_runtime("gemini-main", &[(Quota::RequestsPerDay, Some(250))]),
            provider_set_model_limits("gemini-main", &ModelLimit::ALL.map(|limit| (limit, None))),
            provider_set_model_limits("gemini-main", &[(ModelLimit::OutputTokens, Some(8192))]),
            provider_set_capabilities("gemini-main", &["text_generation", "transcription"]),
            provider_defaults_set("transcription", None),
            provider_defaults_set("transcription", Some("gemini-main")),
            provider_defaults_clear("transcription"),
            profile_set_credential("gemini-main"),
            profile_remove_credential("gemini-main"),
            profile_rebind_credential("gemini-main"),
            remove_all_credentials(),
            credential_command("gemini-main", Some("google")),
            connection_add(connection),
            connection_add(ConnectionSpec {
                id: "maison",
                kind: "openai-compatible",
                address: ConnectionAddress::Url("http://serveur:8080/v1"),
                allow_insecure_http: true,
                api_key_env: Some("MAISON_KEY"),
            }),
            connection_add(ConnectionSpec {
                address: ConnectionAddress::Placeholder,
                ..connection
            }),
            connection_set_credential("google"),
            connection_remove_credential("google"),
            connection_rebind_credential("google"),
            connection_detach("gemini-main"),
            asr_engine_set("whisper.cpp"),
            asr_local_set_model("small"),
            asr_remote_set_provider("gemini-main"),
            asr_set_language("fr"),
            voice_enhancement_set("rnnoise"),
            asr_model_download("small", Some("whisper.cpp"), true),
            asr_model_download("small", None, false),
            asr_model_verify("small", None),
            asr_model_remove("small", Some("faster-whisper")),
            asr_model_download("silero-vad", None, false),
            asr_local_transcribe_set_default("standard"),
            asr_transcribe_set_validate("standard"),
            asr_model_remove("silero-vad", None),
            tools_install(&["ffmpeg", "typst"], true),
            tools_install_needed(true),
            voice_enhancement_install("rnnoise", true),
            voice_enhancement_install("rnnoise", false),
            voice_enhancement_install_managed("deep-filter"),
            voice_enhancement_remove("deep-filter", true),
            tool_remove("typst", true),
            init("/home/moi/Mes cours", Some("Europe/Paris")),
            setup_vault("/home/moi/nemo"),
            config_defaults_set_vault_path("/home/moi/nemo"),
            setup_section("ai"),
            year_new("2026-2027"),
            year_use("2026-2027"),
            course_new("Analyse 1"),
            ingest_add_again("upload", "a1b2c3"),
            ingest_recover_import("11111111-2222-4333-8444-555555555555"),
            ingest_discard("11111111-2222-4333-8444-555555555555"),
            doc_open("a1b2c3"),
            open("/home/moi/nemo/builds/x.pdf"),
            import_expecting("ABCD-EFGH"),
            transcribe("a1b2c3"),
            transcript_show("a1b2c3"),
            compact_run("nettoyage", "a1b2c3"),
            extract_with_ocr("a1b2c3"),
            digest_plan("a1b2c3"),
            jobs_show("a1b2c3"),
            ai_usage_of_operation("op-1"),
            question_review("a1b2c3"),
            quiz_resume("a1b2c3"),
            quiz_abandon("a1b2c3"),
            import_apply("p1", true),
            import_abandon("p1"),
            search_page("régularisation L2", 2, Some("content,document"), Some(5)),
            search_page("-x", 2, None, None),
            extract("a1b2c3"),
            doc_show("a1b2c3"),
            audio_play("a1b2c3", true),
            transcript_edit("a1b2c3"),
            transcript_path("a1b2c3"),
            transcript_quarantine_edit("a1b2c3"),
            transcript_reconcile("a1b2c3"),
            transcript_validate("a1b2c3"),
            digest_prepare("a1b2c3"),
            digest_prepare_exclude("a1b2c3"),
            digest_prepare_compaction("a1b2c3", "condensation"),
            digest_plan_with_provider("a1b2c3"),
            digest_run_with_provider("a1b2c3"),
            digest_run_yes("a1b2c3"),
            digest_resume_yes("r1"),
            topics_suggest_yes("a1b2c3"),
            questions_generate_yes("r1"),
            topics_suggest_with_provider("a1b2c3"),
            questions_generate_with_provider("r1"),
            config_defaults_set_workload("workload.confirm_calls"),
            questions_generate("r1"),
            topics_suggest("a1b2c3"),
            digest_resume("r1"),
            digest_runs_show("r1"),
            provider_test_profile("gemini-main"),
            provider_set_timeout("gemini-main"),
            provider_tokenizer_estimate("gemini-main"),
            review("r1", ReviewStep::Approve),
            review("r1", ReviewStep::Reject),
            review("r1", ReviewStep::Edit),
            review("r1", ReviewStep::Adopt),
            history_push_set_upstream("origin", "main"),
            history_files_of("main"),
            questions_new_example(),
            pdf_theme_list(),
            pdf_theme_init("cours"),
            audio_normalize("r1"),
            doc_remove("r1"),
        ]
    }

    /// Le parseur accepte la commande, ou ne refuse que l'exemple mis à la place
    /// d'un `<nom>` qu'il valide.
    fn parses(command: &NemoCommand) -> Result<(), String> {
        let arguments = command.parsed_arguments(SAMPLE);
        let Err(error) = Cli::try_parse_from(&arguments) else { return Ok(()) };
        let refused_sample = error.context().any(|(kind, value)| {
            kind == ContextKind::InvalidValue
                && matches!(value, ContextValue::String(text) if text == SAMPLE)
        });
        match error.kind() {
            ErrorKind::InvalidValue | ErrorKind::ValueValidation if refused_sample => Ok(()),
            _ => Err(format!("{} : {}", arguments.join(" "), error.render())),
        }
    }

    #[test]
    fn every_command_of_the_catalogue_parses() {
        let failures: Vec<String> =
            catalogue().iter().filter_map(|command| parses(command).err()).collect();
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    #[test]
    fn the_catalogue_test_calls_every_function() {
        let source = include_str!("hints.rs");
        let (catalogue_source, test_source) =
            source.split_once("#[cfg(test)]\nmod tests").unwrap_or((source, ""));
        let missing: Vec<&str> = catalogue_source
            .lines()
            .filter_map(|line| line.strip_prefix("pub(crate) fn "))
            .filter_map(|rest| rest.split('(').next())
            .filter(|name| !test_source.contains(&format!("{name}(")))
            .collect();
        assert!(missing.is_empty(), "à ajouter à catalogue() : {missing:?}");
    }

    #[test]
    fn values_are_quoted_and_a_leading_dash_never_reads_as_an_option() {
        let posix = |command: NemoCommand| command.render(ShellKind::Posix);
        assert_eq!(
            posix(init("/home/moi/Mes cours", None)),
            "nemo init --vault '/home/moi/Mes cours'"
        );
        assert_eq!(
            posix(provider_test(ProviderTarget::Connection("google"), "-x")),
            "nemo config providers test --connection google --model=-x"
        );
        assert_eq!(posix(course_new("-a")), "nemo course new -- -a");
        assert_eq!(
            posix(compact_run("nettoyage", "-s")),
            "nemo compact run --mode nettoyage -- -s"
        );
        let excluded = ["support".to_owned()];
        assert_eq!(
            posix(compact_run_with(
                "condensation",
                "a1b2c3",
                &CompactRunOptions {
                    provider: Some("p16384"),
                    excluded: &excluded,
                    recompute: true,
                    ..CompactRunOptions::default()
                }
            )),
            "nemo compact run --mode condensation --provider p16384 --exclude support --recompute a1b2c3"
        );
        assert_eq!(
            posix(provider_set_runtime("p", &[(Quota::RequestsPerMinute, None)])),
            "nemo config providers set-runtime p --rpm N"
        );
        assert_eq!(
            posix(provider_add(None, ProfileSource::AnyKind, None, false)),
            "nemo config providers add <id> --kind <type> --model <modèle>"
        );
        // Un retour à la ligne ne se cite pas : le nom de la valeur le remplace.
        assert_eq!(posix(course_new("a\nb")), "nemo course new <cours>");
        assert_eq!(
            provider_test(ProviderTarget::Connection("google"), "a\nb").render(ShellKind::Posix),
            "nemo config providers test --connection google --model <modèle>"
        );
    }

    #[test]
    fn the_managed_install_hint_renders_the_documented_command() {
        assert_eq!(
            voice_enhancement_install_managed("deep-filter").render(ShellKind::Posix),
            "nemo deps voice-enhancement install deep-filter --managed"
        );
    }

    #[test]
    fn arguments_are_the_raw_words_and_need_every_value() {
        assert_eq!(
            course_new("-a").arguments(),
            Some(vec!["course".to_owned(), "new".to_owned(), "--".to_owned(), "-a".to_owned()])
        );
        assert_eq!(
            provider_test(ProviderTarget::Connection("g"), "-m").arguments(),
            Some(
                ["config", "providers", "test", "--connection", "g", "--model=-m"]
                    .map(str::to_owned)
                    .to_vec()
            )
        );
        assert_eq!(provider_add(None, ProfileSource::AnyKind, None, false).arguments(), None);
    }

    #[test]
    fn a_dash_value_parses_as_a_value() {
        let excluded = ["-r".to_owned(), "cours 2".to_owned()];
        let options = CompactRunOptions {
            provider: Some("-p"),
            model: Some("gpt 4"),
            excluded: &excluded,
            ocr_languages: Some("fra+eng"),
            ocr: true,
            recompute: true,
            ..CompactRunOptions::default()
        };
        for command in [
            course_new("-a"),
            compact_run("nettoyage", "-s"),
            compact_run_with("condensation", "-s", &options),
        ] {
            let rendered = command.render(ShellKind::Posix);
            let words = shell_words(&rendered);
            assert!(Cli::try_parse_from(&words).is_ok(), "{rendered}");
        }
    }

    /// Découpe POSIX minimale : mots séparés par des espaces, apostrophes.
    fn shell_words(text: &str) -> Vec<String> {
        let mut words = Vec::new();
        let mut current = String::new();
        let mut quoted = false;
        for character in text.chars() {
            match character {
                '\'' => quoted = !quoted,
                ' ' if !quoted => words.push(std::mem::take(&mut current)),
                other => current.push(other),
            }
        }
        words.push(current);
        words
    }
}
