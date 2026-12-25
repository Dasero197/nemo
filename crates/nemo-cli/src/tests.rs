use super::*;

use clap::Parser;
use nemo_ai::{ProviderRegistry, ProviderTokenizerBackend};
use nemo_app::{QuestionEvidence, QuestionOption, QuestionType};
use nemo_domain::{MaterialId, TopicId};
use std::ffi::OsString;

use super::{
    Cli, PdfBuildCatalogRecord, PdfTheme, ProviderKind, ProviderProfile, build_file_exists,
    format_provider_tokens, list_pdf_builds, provider_summary_presentation,
};

#[test]
fn clean_and_dependency_prune_default_to_previews() -> Result<(), Box<dyn std::error::Error>> {
    let clean = Cli::try_parse_from(["nemo", "clean"])?;
    assert!(matches!(
        clean.command,
        Command::Clean(super::commands::CleanArgs { level: 0, deps: false, .. })
    ));
    let clean_level_one = Cli::try_parse_from(["nemo", "clean", "--level", "1", "--yes"])?;
    assert!(matches!(
        clean_level_one.command,
        Command::Clean(super::commands::CleanArgs { level: 1, deps: false, .. })
    ));
    let clean_level_three = Cli::try_parse_from([
        "nemo",
        "clean",
        "--level",
        "3",
        "--operation",
        "01234567-89ab-cdef-0123-456789abcdef",
        "--include-paid",
        "--confirm-operation",
        "01234567-89ab-cdef-0123-456789abcdef",
        "--yes",
    ])?;
    assert!(matches!(
        clean_level_three.command,
        Command::Clean(super::commands::CleanArgs { level: 3, include_paid: true, .. })
    ));
    let clean_level_two = Cli::try_parse_from([
        "nemo",
        "clean",
        "--level",
        "2",
        "--run",
        "01234567-89ab-cdef-0123-456789abcdef",
        "--confirm-run",
        "01234567-89ab-cdef-0123-456789abcdef",
        "--yes",
    ])?;
    assert!(matches!(
        clean_level_two.command,
        Command::Clean(super::commands::CleanArgs { level: 2, run: Some(_), .. })
    ));
    assert!(Cli::try_parse_from(["nemo", "clean", "--level", "4"]).is_err());
    let prune = Cli::try_parse_from(["nemo", "deps", "prune"])?;
    assert!(matches!(
        prune.command,
        Command::Deps(super::DepsArgs { command: super::DepsCommand::Prune })
    ));
    let backup_prune = Cli::try_parse_from(["nemo", "backup", "prune", "--keep", "3"])?;
    assert!(matches!(
        backup_prune.command,
        Command::Backup(super::BackupArgs {
            command: Some(super::BackupCommand::Prune { keep: 3 }),
            ..
        })
    ));
    let backup_remove = Cli::try_parse_from(["nemo", "backup", "remove", "01234567"])?;
    assert!(matches!(
        backup_remove.command,
        Command::Backup(super::BackupArgs {
            command: Some(super::BackupCommand::Remove { .. }),
            ..
        })
    ));
    Ok(())
}

#[test]
fn context_and_new_resource_commands_parse() -> Result<(), Box<dyn std::error::Error>> {
    let upgrade = Cli::try_parse_from(["nemo", "upgrade"])?;
    assert!(matches!(upgrade.command, super::Command::Upgrade));
    let update_alias = Cli::try_parse_from(["nemo", "update"])?;
    assert!(matches!(update_alias.command, super::Command::Upgrade));

    let set = Cli::try_parse_from([
        "nemo",
        "context",
        "set",
        "--year",
        "2026",
        "--course",
        "analyse",
        "--session",
        "cours-1",
    ])?;
    assert!(matches!(
        set.command,
        super::Command::Context { command: super::ContextCommand::Set(_) }
    ));

    let clear = Cli::try_parse_from(["nemo", "context", "clear"])?;
    assert!(matches!(
        clear.command,
        super::Command::Context { command: super::ContextCommand::Clear }
    ));
    let use_reference = Cli::try_parse_from(["nemo", "context", "use", "course-ref"])?;
    assert!(matches!(
        use_reference.command,
        super::Command::Context { command: super::ContextCommand::Use { .. } }
    ));

    let rename = Cli::try_parse_from(["nemo", "year", "rename", "2026", "2026-2027"])?;
    assert!(matches!(rename.command, super::Command::Year { .. }));

    let archive = Cli::try_parse_from(["nemo", "year", "archive", "2026"])?;
    assert!(matches!(archive.command, super::Command::Year { .. }));

    let audio_list = Cli::try_parse_from(["nemo", "audio", "list", "--session", "cours-1"])?;
    assert!(matches!(audio_list.command, super::Command::Audio { .. }));

    let audio_show =
        Cli::try_parse_from(["nemo", "audio", "show", "audio-1", "--course", "analyse"])?;
    assert!(matches!(audio_show.command, super::Command::Audio { .. }));

    let ai_show = Cli::try_parse_from(["nemo", "ai", "show", "operation-1"])?;
    assert!(matches!(ai_show.command, super::Command::Ai { .. }));
    let ai_list = Cli::try_parse_from(["nemo", "ai", "list", "--type", "digest", "--limit", "5"])?;
    assert!(matches!(
        ai_list.command,
        super::Command::Ai {
            command: super::AiCommand::List { operation_type: Some(_), limit: 5 }
        }
    ));
    let ai_usage = Cli::try_parse_from(["nemo", "ai", "usage", "--days", "7", "--by", "model"])?;
    assert!(matches!(
        ai_usage.command,
        super::Command::Ai {
            command: super::AiCommand::Usage(super::AiUsageArgs {
                days: Some(7),
                by: Some(super::AiUsageBy::Model),
                ..
            })
        }
    ));
    // Les reprises locales héritées n'existent plus : les commandes métier reprennent
    // leurs opérations par l'empreinte des entrées.
    for removed in [
        &["nemo", "ai", "retry", "operation-1"][..],
        &["nemo", "ai", "repair", "operation-1", "--file", "x.json"],
        &["nemo", "digest", "inspect", "operation-1"],
        &["nemo", "digest", "retry", "operation-1"],
        &["nemo", "digest", "usage", "run-1"],
        &["nemo", "find", "audit"],
        &[
            "nemo",
            "config",
            "providers",
            "set-digest-ratios",
            "p",
            "--map-input-context-divisor",
            "8",
        ],
        &[
            "nemo",
            "config",
            "providers",
            "set-request-accounting",
            "p",
            "--multimodal-accounting",
            "unsupported",
        ],
    ] {
        assert!(Cli::try_parse_from(removed).is_err(), "commande retirée acceptée : {removed:?}");
    }
    // Effacer la limite de contexte est un choix explicite, jamais un oubli de --tokens.
    let limit = |args: &[&str]| {
        Cli::try_parse_from(
            ["nemo", "config", "providers", "set-context-limit", "p"].iter().chain(args),
        )
    };
    assert!(limit(&[]).is_err());
    assert!(limit(&["--tokens", "8000", "--clear"]).is_err());
    assert!(limit(&["--tokens", "8000"]).is_ok());
    assert!(limit(&["--clear"]).is_ok());

    // `nemo search` : termes multiples sans guillemets, types combinables, pagination, --use.
    let parsed = Cli::try_parse_from([
        "nemo",
        "search",
        "audit",
        "2026",
        "--type",
        "course,session",
        "--page",
        "2",
        "--limit",
        "5",
        "--use",
        "7",
    ])?;
    assert!(matches!(
        parsed.command,
        Command::Search(super::SearchArgs { ref terms, ref kinds, page: 2, limit: 5, use_result: Some(Some(7)) })
            if terms == &["audit", "2026"] && kinds.len() == 2
    ));
    let interactive = Cli::try_parse_from(["nemo", "search", "audit", "--use"])?;
    assert!(matches!(
        interactive.command,
        Command::Search(super::SearchArgs { use_result: Some(None), page: 1, .. })
    ));
    // Valeurs hors bornes : refusées par clap avec le nom de l'option.
    for (arguments, expected) in [
        (["nemo", "search", "x", "--use", "0"], "--use"),
        (["nemo", "search", "x", "--limit", "0"], "--limit"),
        (["nemo", "search", "x", "--limit", "101"], "--limit"),
        (["nemo", "search", "x", "--page", "0"], "--page"),
    ] {
        let error = Cli::try_parse_from(arguments).err().map(|error| error.to_string());
        assert!(
            error.as_deref().is_some_and(|text| text.contains(expected)),
            "{arguments:?}: {error:?}"
        );
    }
    assert!(Cli::try_parse_from(["nemo", "search"]).is_err());
    assert!(Cli::try_parse_from(["nemo", "search", "x", "--type", "topic"]).is_err());

    // Le cours courant peut fournir la cible des opérations sur le profil ASR.
    let course_profile = |command: super::Command| match command {
        super::Command::Config {
            command:
                super::ConfigCommand::Asr {
                    command: super::AsrConfigCommand::CourseProfile { command },
                },
        } => Some(command),
        _ => None,
    };
    let profile_set_from_context = Cli::try_parse_from([
        "nemo",
        "config",
        "asr",
        "course-profile",
        "set",
        "--language",
        "fr",
        "--prompt",
        "Contexte du cours courant",
        "--lexicon",
        "lexicon.txt",
    ])?;
    assert!(matches!(
        course_profile(profile_set_from_context.command),
        Some(super::CourseProfileCommand::Set { reference: None, .. })
    ));
    let profile_reset_from_context =
        Cli::try_parse_from(["nemo", "config", "asr", "course-profile", "reset"])?;
    assert!(matches!(
        course_profile(profile_reset_from_context.command),
        Some(super::CourseProfileCommand::Reset { reference: None })
    ));

    // Une référence explicite reste disponible pour cibler un autre cours.
    let profile_set_explicit = Cli::try_parse_from([
        "nemo",
        "config",
        "asr",
        "course-profile",
        "set",
        "course-1",
        "--language",
        "en",
    ])?;
    assert!(matches!(
        course_profile(profile_set_explicit.command),
        Some(super::CourseProfileCommand::Set { reference: Some(reference), .. })
            if reference == "course-1"
    ));

    // L'ancienne forme reste reconnue, pour nommer la nouvelle.
    let moved = Cli::try_parse_from([
        "nemo",
        "course",
        "transcription-profile-set",
        "course-1",
        "--language",
        "en",
    ])?;
    assert!(matches!(
        moved.command,
        super::Command::Course {
            command: super::CourseCommand::TranscriptionProfileSet(super::MovedArgs { args })
        } if args == ["course-1", "--language", "en"]
    ));
    Ok(())
}

#[test]
fn discover_tree_exposes_commands_arguments_and_subcommands() {
    let discovery = super::discover_cli_tree(None);
    assert_eq!(discovery["name"], "nemo");
    assert!(discovery["subcommands"].as_array().is_some_and(|items| {
        items.iter().any(|item| item["name"] == "year")
            && items.iter().any(|item| item["name"] == "audio")
            && items.iter().any(|item| item["name"] == "discover")
    }));
}

#[test]
fn discovery_uses_one_structured_model_for_pretty_and_json() -> Result<()> {
    let discovery = super::discover_cli_tree(Some("audio"));
    let model = super::discovery_presentation_model(&discovery);
    assert_eq!(model.data(), Some(&discovery));

    let pretty =
        nemo_core::PresentationRenderer::render(&nemo_core::PrettyRenderer::new(false), &model)?;
    assert!(pretty.contains("Découverte de la CLI Nemo"));
    assert!(pretty.contains("audio"));
    assert!(pretty.contains("Commandes"));

    let json =
        nemo_core::PresentationRenderer::render(&nemo_core::JsonRenderer::new(false), &model)?;
    let payload: serde_json::Value = serde_json::from_str(&json)?;
    assert_eq!(payload["data"]["name"], "audio");
    assert!(
        payload["sections"]
            .as_array()
            .is_some_and(|sections| { sections.iter().any(|section| section["kind"] == "tree") })
    );
    Ok(())
}

#[test]
fn discovery_resolves_nested_command_paths_with_multiple_separators() {
    let dotted = super::discover_cli_tree(Some("digest.runs.list"));
    assert_eq!(dotted["name"], "list");
    assert!(dotted["error"].is_null());

    let spaced = super::discover_cli_tree(Some("nemo digest runs list"));
    assert_eq!(spaced["name"], "list");
    assert!(spaced["error"].is_null());

    let invalid = super::discover_cli_tree(Some("digest.runs.inconnue"));
    assert!(invalid["error"].as_str().is_some());
    assert!(
        invalid["available_subcommands"]
            .as_array()
            .is_some_and(|items| { items.iter().any(|item| item.as_str() == Some("list")) })
    );
}

#[test]
fn discover_command_accepts_a_nested_command_path() -> Result<(), Box<dyn std::error::Error>> {
    let parsed = Cli::try_parse_from(["nemo", "discover", "--command", "digest.runs.list"])?;
    assert!(matches!(
        parsed.command,
        super::Command::Discover(args)
            if args.command.as_deref() == Some("digest.runs.list")
    ));
    Ok(())
}

#[test]
fn unknown_discovery_command_is_a_warning_presentation() -> Result<()> {
    let discovery = super::discover_cli_tree(Some("commande-inconnue"));
    let model = super::discovery_presentation_model(&discovery);
    let rendered =
        nemo_core::PresentationRenderer::render(&nemo_core::PrettyRenderer::new(false), &model)?;
    assert!(rendered.contains("Commande inconnue"));
    assert!(rendered.contains("commande inconnue"));
    assert!(rendered.contains("Sous-commandes disponibles"));
    Ok(())
}

#[test]
fn provider_presentation_contains_calculated_budgets_and_unavailable_capacities() {
    let mut configured = ProviderProfile::new(
        "gemini-main".to_owned(),
        ProviderKind::Gemini,
        "gemini-flash".to_owned(),
    );
    configured.max_context_tokens = Some(1_000_000);
    configured.max_input_tokens = Some(1_000_000);
    configured.max_supported_output_tokens = Some(65_536);
    let unconfigured = ProviderProfile::new(
        "openai-missing-limits".to_owned(),
        ProviderKind::OpenAi,
        "model-x".to_owned(),
    );

    let mut transcription = ProviderProfile::new(
        "gemini-transcribe".to_owned(),
        ProviderKind::Gemini,
        "gemini-transcribe-1".to_owned(),
    );
    transcription.capabilities = vec![AiCapability::Transcription];

    let defaults = std::collections::BTreeMap::from([(
        AiCapability::TextGeneration,
        "gemini-main".to_owned(),
    )]);
    let model =
        provider_summary_presentation(&[configured, unconfigured, transcription], &defaults);
    let rendered =
        nemo_core::PresentationRenderer::render(&nemo_core::JsonRenderer::new(true), &model)
            .unwrap_or_default();

    assert!(rendered.contains("Budgets Digest calculés"));
    assert!(rendered.contains("Map"));
    assert!(rendered.contains("1 000 000"));
    assert!(rendered.contains("65 536"));
    assert!(!rendered.contains("Erreur:"));
    assert!(rendered.contains("non déclaré : déclare-le avec `nemo config providers set-model-limits openai-missing-limits"));
    assert!(rendered.contains("Trousseau système"));
    assert!(rendered.contains("Profils et capacités"));
    assert!(rendered.contains("Défaut pour"));
    assert!(rendered.contains("text_generation"));
    // Le profil de transcription seule est signalé « sans objet » et n'entre dans
    // aucun tableau de budgets : seule l'erreur du profil texte incomplet subsiste.
    assert!(rendered.contains("sans objet pour gemini-transcribe"));
    assert!(!rendered.contains("`gemini-transcribe` doit déclarer"));
    assert!(!rendered.contains("max_context_tokens requis"));
    assert!(!rendered.contains("<profil>"));
}

#[test]
fn provider_token_counts_are_grouped_without_overflow() {
    assert_eq!(format_provider_tokens(Some(1_234_567_890), "—"), "1 234 567 890");
    assert_eq!(format_provider_tokens(None, "non déclaré"), "non déclaré");
}

#[test]
fn setup_command_parses_interactive_and_explicit_provider_options()
-> Result<(), Box<dyn std::error::Error>> {
    let interactive = Cli::try_parse_from(["nemo", "setup"])?;
    assert!(matches!(interactive.command, super::Command::Setup(_)));

    let configured = Cli::try_parse_from([
        "nemo",
        "--no-interactive",
        "--vault",
        "/tmp/nemo-vault",
        "setup",
        "--timezone",
        "Africa/Porto-Novo",
        "--provider",
        "openai",
        "--model",
        "model-x",
        "--api-key-env",
        "OPENAI_API_KEY",
        "--default-provider",
    ])?;
    let super::Command::Setup(args) = configured.command else {
        return Err("commande setup attendue".into());
    };
    assert_eq!(args.provider.as_deref(), Some("openai"));
    assert_eq!(args.model.as_deref(), Some("model-x"));
    assert_eq!(args.api_key_env.as_deref(), Some("OPENAI_API_KEY"));
    assert!(args.default_provider);
    assert!(Cli::try_parse_from(["nemo", "setup", "--provider", "openai"]).is_err());
    assert!(
        Cli::try_parse_from([
            "nemo",
            "setup",
            "--skip-provider",
            "--provider",
            "openai",
            "--model",
            "x"
        ])
        .is_err()
    );
    Ok(())
}

#[test]
fn provider_tokenizer_paths_are_config_relative_and_remain_relative_on_save()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = config_tempdir()?;
    let config_directory = directory.path().join("config");
    let providers_store = super::provider_config_store_in(&config_directory);
    let providers_path = providers_store.path().to_path_buf();
    let mut profile = ProviderProfile::new(
        "local-tokenizer".to_owned(),
        ProviderKind::OpenAiCompatible,
        "test-model".to_owned(),
    );
    profile.model_contract.tokenizer.backend = ProviderTokenizerBackend::HuggingFace;
    profile.model_contract.tokenizer.tokenizer_file = Some("models/tokenizer.json".to_owned());
    profile.model_contract.tokenizer.sha256 = Some("a".repeat(64));
    let mut registry = ProviderRegistry::default();
    registry.default_providers.insert(AiCapability::TextGeneration, profile.id.clone());
    registry.providers = vec![profile];
    save_registry(&providers_store, &registry)?;
    let loaded = super::load_provider_registry(&providers_store)?;
    let resolved_tokenizer = loaded.providers[0]
        .model_contract
        .tokenizer
        .tokenizer_file
        .as_deref()
        .ok_or("chemin de tokenizer absent")?;
    // La configuration IA vit dans `ai/` : ses chemins relatifs partent de là.
    let expected_tokenizer = std::fs::canonicalize(config_directory.join("ai"))?
        .join("models/tokenizer.json")
        .to_string_lossy()
        .into_owned();
    assert_eq!(resolved_tokenizer, expected_tokenizer.as_str());
    save_registry(&providers_store, &loaded)?;
    let persisted = std::fs::read_to_string(&providers_path)?;
    assert!(persisted.contains("tokenizer_file = \"models/tokenizer.json\""));
    assert!(!config_directory.join("providers.toml").exists());
    Ok(())
}

#[test]
fn provider_http_opt_in_is_persisted_in_the_profile_registry()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = config_tempdir()?;
    let providers_store = super::provider_config_store_in(directory.path());
    let mut profile = ProviderProfile::new(
        "reverse-proxy".to_owned(),
        ProviderKind::OpenAiCompatible,
        "test-model".to_owned(),
    );
    profile.base_url = Some("http://gateway.home.arpa/v1".to_owned());
    profile.allow_insecure_http = true;
    let mut registry = ProviderRegistry::default();
    registry.default_providers.insert(AiCapability::TextGeneration, profile.id.clone());
    registry.providers = vec![profile];

    save_registry(&providers_store, &registry)?;
    let persisted = std::fs::read_to_string(providers_store.path())?;
    assert!(persisted.contains("allow_insecure_http = true"));
    let loaded = super::load_provider_registry(&providers_store)?;
    assert!(loaded.providers[0].allow_insecure_http);
    assert!(loaded.providers[0].validate().is_ok());
    Ok(())
}

#[test]
fn technical_verbosity_is_independent_from_interface_quiet_mode()
-> Result<(), Box<dyn std::error::Error>> {
    let info = Cli::try_parse_from(["nemo", "--info", "discover"])?;
    assert!(info.info);
    assert!(!info.debug);

    let debug = Cli::try_parse_from(["nemo", "--debug", "discover"])?;
    assert!(debug.debug);

    let quiet = Cli::try_parse_from(["nemo", "--quiet", "discover"])?;
    assert!(quiet.quiet);

    assert!(Cli::try_parse_from(["nemo", "--info", "--debug", "discover"]).is_err());
    let quiet_info = Cli::try_parse_from(["nemo", "--quiet", "--info", "discover"])?;
    assert!(quiet_info.quiet && quiet_info.info);
    let quiet_debug = Cli::try_parse_from(["nemo", "--quiet", "--debug", "discover"])?;
    assert!(quiet_debug.quiet && quiet_debug.debug);
    Ok(())
}

#[test]
fn open_command_parses_a_resource_reference_or_legacy_path()
-> Result<(), Box<dyn std::error::Error>> {
    let parsed = Cli::try_parse_from(["nemo", "--json", "open", "/tmp/course.pdf"])?;
    assert!(parsed.json);
    assert!(matches!(
        parsed.command,
        super::Command::Open { target } if target == "/tmp/course.pdf"
    ));
    Ok(())
}

#[test]
fn open_target_must_be_a_regular_non_symlink_file() -> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let file_path = directory.path().join("report.txt");
    std::fs::write(&file_path, "rapport")?;
    assert_eq!(super::validate_open_target(&file_path)?, std::fs::canonicalize(&file_path)?);
    assert!(super::validate_open_target(directory.path()).is_err());

    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        let link_path = directory.path().join("report-link.txt");
        symlink(&file_path, &link_path)?;
        assert!(super::validate_open_target(&link_path).is_err());
    }
    Ok(())
}

#[test]
fn history_passthrough_requires_separator_and_preserves_git_arguments()
-> Result<(), Box<dyn std::error::Error>> {
    let parsed =
        Cli::try_parse_from(["nemo", "history", "--", "status", "--short", "path with spaces"])?;
    let super::Command::History(args) = parsed.command else {
        return Err("commande history attendue".into());
    };
    assert_eq!(
        args.git_args,
        [OsString::from("status"), OsString::from("--short"), OsString::from("path with spaces")]
    );
    assert!(args.command.is_none());
    assert!(matches!(
        Cli::try_parse_from(["nemo", "history", "status"])?.command,
        super::Command::History(super::history::HistoryArgs {
            command: Some(super::history::HistoryCommand::Status),
            ..
        })
    ));
    Ok(())
}

#[test]
fn history_high_level_commands_parse_with_expected_options()
-> Result<(), Box<dyn std::error::Error>> {
    let log = Cli::try_parse_from(["nemo", "history", "log", "--limit", "25"])?;
    assert!(matches!(
        log.command,
        super::Command::History(super::history::HistoryArgs {
            command: Some(super::history::HistoryCommand::Log { limit: 25 }),
            ..
        })
    ));
    let diff = Cli::try_parse_from(["nemo", "history", "diff", "HEAD~2"])?;
    assert!(matches!(
        diff.command,
        super::Command::History(super::history::HistoryArgs {
            command: Some(super::history::HistoryCommand::Diff { reference: Some(ref value) }),
            ..
        }) if value == "HEAD~2"
    ));
    let restore = Cli::try_parse_from([
        "nemo",
        "history",
        "restore",
        "HEAD",
        "prompts/digest.md",
        "--to",
        "/tmp/digest.md",
    ])?;
    assert!(matches!(
        restore.command,
        super::Command::History(super::history::HistoryArgs {
            command: Some(super::history::HistoryCommand::Restore { .. }),
            ..
        })
    ));
    assert!(Cli::try_parse_from(["nemo", "history", "log", "--limit", "101"]).is_err());
    Ok(())
}

#[cfg(unix)]
#[test]
fn history_passthrough_uses_vault_root_and_relays_git_exit_code()
-> Result<(), Box<dyn std::error::Error>> {
    use std::os::unix::fs::PermissionsExt;

    let directory = tempfile::tempdir()?;
    let vault_root = directory.path().join("vault");
    std::fs::create_dir(&vault_root)?;
    let fake_git = directory.path().join("git-fixture");
    std::fs::write(
        &fake_git,
        "#!/bin/sh\n{\n  printf 'cwd=%s\\n' \"$PWD\"\n  for argument do printf 'arg=%s\\n' \"$argument\"; done\n} > invocation.txt\nexit 37\n",
    )?;
    let mut permissions = std::fs::metadata(&fake_git)?.permissions();
    permissions.set_mode(0o700);
    std::fs::set_permissions(&fake_git, permissions)?;

    let git_args = [
        OsString::from("status"),
        OsString::from("--short"),
        OsString::from("argument with spaces; still one argument"),
    ];
    let exit_code =
        super::run_git_history_with_binary(&vault_root, &git_args, fake_git.as_os_str())?;
    assert_eq!(exit_code, super::ExitCode::from(37));
    assert_eq!(
        std::fs::read_to_string(vault_root.join("invocation.txt"))?,
        format!(
            "cwd={}\narg=status\narg=--short\narg=argument with spaces; still one argument\n",
            std::fs::canonicalize(&vault_root)?.display()
        )
    );
    Ok(())
}

fn empty_setup_args() -> super::SetupArgs {
    super::SetupArgs {
        timezone: None,
        provider: None,
        model: None,
        provider_id: None,
        base_url: None,
        api_key_env: None,
        default_provider: false,
        skip_provider: false,
        sections: Vec::new(),
    }
}

#[test]
fn doc_list_respects_context_all_and_archived_filters() -> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let app = nemo_app::NemoApp::initialize(directory.path().join("vault"), None)?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.id.to_string())?;
    let course = app.create_course("Systèmes distribués", None)?;
    let session = app.create_session(
        &course.id.to_string(),
        chrono::NaiveDate::from_ymd_opt(2026, 11, 26),
        Some("Réplication".to_owned()),
    )?;

    let session_source = directory.path().join("session-notes.txt");
    std::fs::write(&session_source, "Notes associées à la séance.")?;
    let session_material = app.ingest_add(
        &session_source,
        "professor_material",
        Some(&course.id.to_string()),
        Some(&session.id.to_string()),
    )?;
    let course_source = directory.path().join("course-reference.txt");
    std::fs::write(&course_source, "Référence générale du cours.")?;
    let _course_material =
        app.ingest_add(&course_source, "professor_material", Some(&course.id.to_string()), None)?;
    app.use_reference(&session.id.to_string())?;

    let current_entries = super::list_doc_entries(
        &app,
        &super::DocListArgs { all: false, archived: false, course: None, session: None },
    )?;
    assert_eq!(current_entries.len(), 1);
    assert_eq!(current_entries[0].id, session_material.material.id.to_string());
    assert_eq!(current_entries[0].sessions.len(), 1);
    assert_eq!(current_entries[0].sessions[0].id, session.id.to_string());

    let all_entries = super::list_doc_entries(
        &app,
        &super::DocListArgs { all: true, archived: false, course: None, session: None },
    )?;
    assert_eq!(all_entries.len(), 2);

    app.remove_material(&session_material.material.id.to_string())?;
    let archived_entries = super::list_doc_entries(
        &app,
        &super::DocListArgs {
            all: false,
            archived: true,
            course: None,
            session: Some(session.id.to_string()),
        },
    )?;
    assert_eq!(archived_entries.len(), 1);
    assert_eq!(archived_entries[0].id, session_material.material.id.to_string());
    assert!(archived_entries[0].archived_at.is_some());
    assert!(archived_entries[0].open_command.is_none());
    assert!(archived_entries[0].sessions.iter().any(|item| item.id == session.id.to_string()));
    Ok(())
}

#[test]
fn doc_list_names_its_scope_and_points_to_all_when_empty() -> Result<(), Box<dyn std::error::Error>>
{
    let directory = tempfile::tempdir()?;
    let app = nemo_app::NemoApp::initialize(directory.path().join("vault"), None)?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.id.to_string())?;
    let course = app.create_course("Systèmes distribués", None)?;
    let session = app.create_session(
        &course.id.to_string(),
        chrono::NaiveDate::from_ymd_opt(2026, 11, 26),
        Some("Réplication".to_owned()),
    )?;
    let source = directory.path().join("course-reference.txt");
    std::fs::write(&source, "Référence générale du cours.")?;
    app.ingest_add(&source, "professor_material", Some(&course.id.to_string()), None)?;
    app.use_reference(&session.id.to_string())?;

    let (entries, scope) = super::list_doc_entries_with_scope(
        &app,
        &super::DocListArgs { all: false, archived: false, course: None, session: None },
    )?;
    assert!(entries.is_empty());
    assert_eq!(scope, super::DocListScope::Session("Réplication".to_owned()));
    assert_eq!(scope.title(), "Documents de la séance « Réplication »");
    let message = scope.empty_message();
    assert!(
        message.contains("`nemo doc list --all`") && message.contains("cette séance"),
        "{message}"
    );
    let (all, scope) = super::list_doc_entries_with_scope(
        &app,
        &super::DocListArgs { all: true, archived: false, course: None, session: None },
    )?;
    assert_eq!(all.len(), 1);
    assert_eq!(scope, super::DocListScope::Vault);
    Ok(())
}

#[test]
fn initialization_creates_an_empty_vault() -> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let app = nemo_app::NemoApp::initialize(directory.path().join("vault"), None)?;
    assert!(app.list_years()?.is_empty());
    assert!(app.list_courses(None)?.is_empty());
    assert!(app.list_sessions(None)?.is_empty());
    assert!(app.list_materials(None, None)?.is_empty());
    Ok(())
}

#[test]
fn non_interactive_setup_creates_a_vault_without_requiring_an_ai_provider()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = config_tempdir()?;
    let vault_path = directory.path().join("vault");
    let config_directory = directory.path().join("config");
    super::run_setup_with_config_directory(
        empty_setup_args(),
        true,
        false,
        Some(vault_path.clone()),
        &config_directory,
        no_system_checks,
    )?;
    let app = nemo_app::NemoApp::open(&vault_path)?;
    assert_eq!(app.config().timezone, "Africa/Porto-Novo");
    assert!(!config_directory.join("providers.toml").exists());
    Ok(())
}

#[test]
fn non_interactive_setup_configures_local_provider_and_is_safe_to_rerun()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = config_tempdir()?;
    let vault_path = directory.path().join("vault");
    let config_directory = directory.path().join("config");
    let mut args = empty_setup_args();
    args.provider = Some("ollama".to_owned());
    args.model = Some("qwen-local".to_owned());
    args.provider_id = Some("ollama-local".to_owned());
    super::run_setup_with_config_directory(
        args,
        true,
        false,
        Some(vault_path.clone()),
        &config_directory,
        no_system_checks,
    )?;

    let vault_id = nemo_app::NemoApp::open(&vault_path)?.config().vault_id.clone();
    let registry =
        super::load_provider_registry(&super::provider_config_store_in(&config_directory))?;
    let defaults = super::load_defaults(&config_directory.join("defaults.toml"))?;
    assert_eq!(registry.providers.len(), 1);
    assert_eq!(
        registry.default_for(AiCapability::TextGeneration).map(|profile| profile.id.as_str()),
        Some("ollama-local")
    );
    assert!(!defaults.values.contains_key("digest.provider"));

    let mut rerun_args = empty_setup_args();
    rerun_args.skip_provider = true;
    super::run_setup_with_config_directory(
        rerun_args,
        true,
        false,
        Some(vault_path.clone()),
        &config_directory,
        no_system_checks,
    )?;
    assert_eq!(nemo_app::NemoApp::open(&vault_path)?.config().vault_id, vault_id);
    let after = super::load_provider_registry(&super::provider_config_store_in(&config_directory))?;
    assert_eq!(after, registry);
    Ok(())
}

/// `setup --provider … --base-url` qui change l'adresse d'un profil retire la
/// clé saisie pour l'ancienne : elle ne part jamais vers la nouvelle.
#[test]
fn setup_that_readdresses_a_profile_removes_the_key_of_the_old_address()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = config_tempdir()?;
    let vault_path = directory.path().join("vault");
    let config_directory = directory.path().join("config");
    let setup = |base_url: Option<&str>| {
        let mut args = empty_setup_args();
        args.provider = Some("openai-compatible".to_owned());
        args.model = Some("m".to_owned());
        args.provider_id = Some("cloud".to_owned());
        args.base_url = base_url.map(str::to_owned);
        super::run_setup_with_config_directory(
            args,
            true,
            false,
            Some(vault_path.clone()),
            &config_directory,
            no_system_checks,
        )
    };
    setup(Some("https://a.example/v1"))?;
    let store = super::provider_config_store_in(&config_directory);
    let registry = super::load_provider_registry(&store)?;
    let profile = registry.get("cloud").ok_or("profil créé")?;
    store.store_profile_credential(&profile.id, "sk-old")?;
    assert!(store.credential_resolver().has_own_credential(profile)?);

    setup(Some("https://b.example/v1"))?;
    let registry = super::load_provider_registry(&store)?;
    let profile = registry.get("cloud").ok_or("profil gardé")?;
    assert_eq!(profile.effective_base_url(), "https://b.example/v1");
    // Retirée du coffre, pas seulement refusée à la lecture.
    let secrets = super::test_secret_store(&config_directory);
    assert_eq!(nemo_ai::SecretStore::get(secrets.as_ref(), "provider:cloud")?, None);
    Ok(())
}

#[test]
fn setup_vault_creation_is_idempotent_and_preserves_existing_vaults()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let vault_path = directory.path().join("vault");
    let first = super::ensure_setup_vault(&vault_path, "Africa/Porto-Novo", false)?;
    let vault_id = first.config().vault_id.clone();
    drop(first);

    let second = super::ensure_setup_vault(&vault_path, "Europe/Paris", false)?;
    assert_eq!(second.config().vault_id, vault_id);
    assert_eq!(second.config().timezone, "Africa/Porto-Novo");
    Ok(())
}

#[test]
fn setup_refuses_non_empty_non_vault_directories_without_confirmation()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let vault_path = directory.path().join("existing");
    std::fs::create_dir(&vault_path)?;
    std::fs::write(vault_path.join("keep.txt"), "keep")?;
    assert!(super::ensure_setup_vault(&vault_path, "Africa/Porto-Novo", false).is_err());
    assert!(!vault_path.join("nemo-vault.toml").exists());

    let app = super::ensure_setup_vault(&vault_path, "Africa/Porto-Novo", true)?;
    assert_eq!(std::fs::read_to_string(vault_path.join("keep.txt"))?, "keep");
    assert_eq!(app.config().timezone, "Africa/Porto-Novo");
    Ok(())
}

#[test]
fn setup_provider_configuration_preserves_existing_profiles_and_never_stores_secret_values()
-> Result<(), Box<dyn std::error::Error>> {
    let mut registry = ProviderRegistry::default();
    let existing = ProviderProfile::new(
        "ollama-local".to_owned(),
        ProviderKind::Ollama,
        "qwen-local".to_owned(),
    );
    registry.upsert(existing)?;
    registry.set_default_for(AiCapability::TextGeneration, "ollama-local")?;

    let profile = super::configure_setup_provider(
        &mut registry,
        super::SetupProviderOptions {
            id: "openai-main".to_owned(),
            kind: ProviderKind::OpenAi,
            model: "model-x".to_owned(),
            base_url: None,
            credential_env: Some("OPENAI_API_KEY".to_owned()),
        },
        false,
    )?
    .profile;
    assert_eq!(registry.providers.len(), 2);
    assert_eq!(registry.default_capabilities_of("ollama-local"), [AiCapability::TextGeneration]);
    assert_eq!(profile.credential_env.as_deref(), Some("OPENAI_API_KEY"));
    let serialized = toml::to_string(&registry)?;
    assert!(!serialized.contains("sk-secret"));
    assert!(serialized.contains("OPENAI_API_KEY"));
    Ok(())
}

#[test]
fn setup_can_select_a_new_provider_as_default_for_its_capabilities()
-> Result<(), Box<dyn std::error::Error>> {
    let mut registry = ProviderRegistry::default();
    super::configure_setup_provider(
        &mut registry,
        super::SetupProviderOptions {
            id: "gemini-main".to_owned(),
            kind: ProviderKind::Gemini,
            model: "gemini-model".to_owned(),
            base_url: None,
            credential_env: Some("GEMINI_API_KEY".to_owned()),
        },
        true,
    )?;
    assert_eq!(registry.default_capabilities_of("gemini-main"), [AiCapability::TextGeneration]);
    Ok(())
}

#[test]
fn setup_keeps_existing_provider_settings_and_refuses_a_kind_change()
-> Result<(), Box<dyn std::error::Error>> {
    let mut registry = ProviderRegistry::default();
    let mut existing =
        ProviderProfile::new("gemini-main".to_owned(), ProviderKind::Gemini, "old".to_owned());
    existing.timeout_seconds = 777;
    existing.max_context_tokens = Some(123_456);
    registry.upsert(existing)?;

    let options = |kind| super::SetupProviderOptions {
        id: "gemini-main".to_owned(),
        kind,
        model: "new-model".to_owned(),
        base_url: None,
        credential_env: None,
    };
    let configured =
        super::configure_setup_provider(&mut registry, options(ProviderKind::Gemini), false)?;
    let profile = &configured.profile;
    assert_eq!(profile.model, "new-model");
    assert_eq!(profile.timeout_seconds, 777);
    // La fenêtre de contexte décrivait l'ancien modèle : elle est remise à zéro et nommée.
    assert_eq!(profile.max_context_tokens, None);
    assert!(
        configured
            .target_change
            .as_ref()
            .is_some_and(|change| change.reset.contains(&nemo_ai::ModelBoundValue::ContextWindow))
    );
    assert_eq!(registry.providers.len(), 1);

    let before = registry.clone();
    assert!(
        super::configure_setup_provider(&mut registry, options(ProviderKind::OpenAi), false)
            .is_err()
    );
    assert_eq!(registry, before);
    Ok(())
}

/// Omise, la variable de clé d'un profil existant reste tant que son adresse ne
/// change pas ; la variable usuelle du type ne la remplace jamais.
#[test]
fn setup_keeps_the_key_variable_of_an_unchanged_address_only()
-> Result<(), Box<dyn std::error::Error>> {
    let mut registry = ProviderRegistry::default();
    let mut existing =
        ProviderProfile::new("gemini-main".to_owned(), ProviderKind::Gemini, "old".to_owned());
    existing.credential_env = Some("MY_GEMINI_KEY".to_owned());
    registry.upsert(existing)?;
    let options = |base_url: Option<&str>| super::SetupProviderOptions {
        id: "gemini-main".to_owned(),
        kind: ProviderKind::Gemini,
        model: "old".to_owned(),
        base_url: base_url.map(str::to_owned),
        credential_env: None,
    };

    let same = super::configure_setup_provider(&mut registry, options(None), false)?;
    assert_eq!(same.profile.credential_env.as_deref(), Some("MY_GEMINI_KEY"));
    assert!(same.dropped.is_empty());
    assert!(same.target_change.is_none());

    let moved = super::configure_setup_provider(
        &mut registry,
        options(Some("https://gemini-proxy.example/v1beta")),
        false,
    )?;
    assert_eq!(moved.profile.credential_env, None);
    assert_eq!(moved.dropped.credential_env.as_deref(), Some("MY_GEMINI_KEY"));

    // Un nouveau profil reçoit la variable usuelle de son type.
    let created = super::configure_setup_provider(
        &mut registry,
        super::SetupProviderOptions { id: "gemini-other".to_owned(), ..options(None) },
        false,
    )?;
    assert_eq!(created.profile.credential_env.as_deref(), Some("GEMINI_API_KEY"));
    Ok(())
}

/// Un profil rattaché à une connexion garde son adresse : setup refuse de la
/// changer et renvoie vers la connexion, mais change son modèle.
#[test]
fn setup_keeps_an_attached_profile_on_its_connection() -> Result<(), Box<dyn std::error::Error>> {
    let mut registry = ProviderRegistry::default();
    let mut connection =
        nemo_ai::ProviderConnection::new("shared".to_owned(), ProviderKind::OpenAiCompatible);
    connection.base_url = Some("https://llm.example/v1".to_owned());
    registry.upsert_connection(connection)?;
    let profile =
        ProviderProfile::new("local".to_owned(), ProviderKind::OpenAiCompatible, "m".to_owned());
    registry.upsert(profile)?;
    registry.attach_connection("local", "shared")?;
    let options = |base_url: Option<&str>| super::SetupProviderOptions {
        id: "local".to_owned(),
        kind: ProviderKind::OpenAiCompatible,
        model: "m2".to_owned(),
        base_url: base_url.map(str::to_owned),
        credential_env: None,
    };
    let before = registry.clone();
    let error = super::configure_setup_provider(
        &mut registry,
        options(Some("https://other.example/v1")),
        false,
    )
    .err()
    .ok_or("le changement d'adresse aurait dû être refusé")?;
    assert!(error.to_string().contains("utilise la connexion `shared`"), "{error}");
    assert_eq!(registry, before);

    let configured = super::configure_setup_provider(&mut registry, options(None), false)?;
    assert_eq!(configured.profile.connection.as_deref(), Some("shared"));
    assert_eq!(configured.profile.model, "m2");

    // Un profil Gemini rattaché change de modèle sans recevoir `GEMINI_API_KEY`,
    // qui le ferait diverger de sa connexion.
    registry.upsert_connection(nemo_ai::ProviderConnection::new(
        "google".to_owned(),
        ProviderKind::Gemini,
    ))?;
    registry.upsert(ProviderProfile::new(
        "gemini-main".to_owned(),
        ProviderKind::Gemini,
        "old".to_owned(),
    ))?;
    registry.attach_connection("gemini-main", "google")?;
    let gemini = super::configure_setup_provider(
        &mut registry,
        super::SetupProviderOptions {
            id: "gemini-main".to_owned(),
            kind: ProviderKind::Gemini,
            model: "new".to_owned(),
            base_url: None,
            credential_env: None,
        },
        false,
    )?;
    assert_eq!(gemini.profile.credential_env, None);
    registry.validate()?;
    Ok(())
}

#[test]
fn setup_provider_configuration_rejects_invalid_profile_without_mutating_registries()
-> Result<(), Box<dyn std::error::Error>> {
    let mut registry = ProviderRegistry::default();
    let before_registry = registry.clone();
    assert!(
        super::configure_setup_provider(
            &mut registry,
            super::SetupProviderOptions {
                id: "invalid id".to_owned(),
                kind: ProviderKind::Gemini,
                model: "model-x".to_owned(),
                base_url: None,
                credential_env: Some("INVALID-NAME".to_owned()),
            },
            true,
        )
        .is_err()
    );
    assert_eq!(registry, before_registry);
    Ok(())
}

#[test]
fn setup_prevalidates_provider_configuration_before_creating_vault_or_defaults()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;

    let invalid_kind_vault = directory.path().join("invalid-kind-vault");
    let invalid_kind_config = directory.path().join("invalid-kind-config");
    let mut invalid_kind = empty_setup_args();
    invalid_kind.provider = Some("unknown-provider".to_owned());
    invalid_kind.model = Some("model-x".to_owned());
    assert!(
        super::run_setup_with_config_directory(
            invalid_kind,
            true,
            false,
            Some(invalid_kind_vault.clone()),
            &invalid_kind_config,
            no_system_checks,
        )
        .is_err()
    );
    assert!(!invalid_kind_vault.exists());
    assert!(!invalid_kind_config.exists());

    let invalid_profile_vault = directory.path().join("invalid-profile-vault");
    let invalid_profile_config = directory.path().join("invalid-profile-config");
    let mut invalid_profile = empty_setup_args();
    invalid_profile.provider = Some("openai".to_owned());
    invalid_profile.model = Some("model-x".to_owned());
    invalid_profile.provider_id = Some("invalid id".to_owned());
    assert!(
        super::run_setup_with_config_directory(
            invalid_profile,
            true,
            false,
            Some(invalid_profile_vault.clone()),
            &invalid_profile_config,
            no_system_checks,
        )
        .is_err()
    );
    assert!(!invalid_profile_vault.exists());
    assert!(!invalid_profile_config.exists());
    Ok(())
}

#[test]
fn setup_validates_existing_provider_registry_before_creating_vault()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let vault_path = directory.path().join("vault");
    let config_directory = directory.path().join("config");
    std::fs::create_dir_all(&config_directory)?;
    std::fs::write(config_directory.join("providers.toml"), "providers = [not-valid\n")?;

    assert!(
        super::run_setup_with_config_directory(
            empty_setup_args(),
            true,
            false,
            Some(vault_path.clone()),
            &config_directory,
            no_system_checks,
        )
        .is_err()
    );
    assert!(!vault_path.exists());

    let defaults_vault = directory.path().join("defaults-vault");
    let defaults_config = directory.path().join("defaults-config");
    std::fs::create_dir_all(&defaults_config)?;
    std::fs::write(defaults_config.join("defaults.toml"), "values = [not-valid\n")?;
    assert!(
        super::run_setup_with_config_directory(
            empty_setup_args(),
            true,
            false,
            Some(defaults_vault.clone()),
            &defaults_config,
            no_system_checks,
        )
        .is_err()
    );
    assert!(!defaults_vault.exists());
    Ok(())
}

#[test]
fn setup_timezone_validation_accepts_iana_and_rejects_unknown_values() {
    assert!(super::validate_setup_timezone("Africa/Porto-Novo").is_ok());
    assert!(super::validate_setup_timezone("UTC").is_ok());
    assert!(super::validate_setup_timezone("Mars/Olympus").is_err());
    assert!(super::validate_setup_timezone(" ").is_err());
    assert!(matches!(
        super::validate_setup_timezone("Foo/Bar"),
        Err(error)
            if format!("{error:#}")
                == "fuseau horaire IANA inconnu : `Foo/Bar` ; écris-le avec ses majuscules, par exemple Europe/Paris, America/St_Johns ou UTC"
    ));
}

#[test]
fn setup_interactive_provider_wizard_reprompts_and_uses_safe_defaults()
-> Result<(), Box<dyn std::error::Error>> {
    let scripted = "7\n5\n\n\nqwen-local\n\n\n";
    let mut input = std::io::Cursor::new(scripted.as_bytes());
    let mut output = Vec::new();
    let options = super::prompt_provider_profile_from(&mut input, &mut output)?;
    assert_eq!(options.kind, ProviderKind::Ollama);
    assert_eq!(options.id, "ollama-main");
    assert_eq!(options.model, "qwen-local");
    assert_eq!(options.base_url, None);
    assert_eq!(options.credential_env, None);
    let output = String::from_utf8(output)?;
    assert!(output.contains("Choix invalide"));
    assert!(output.contains("Ollama local"));
    Ok(())
}

#[test]
fn setup_interactive_gemini_prompt_distinguishes_environment_name_from_api_key()
-> Result<(), Box<dyn std::error::Error>> {
    let scripted = "2\n\ngemini-flash-latest\n\n\n";
    let mut input = std::io::Cursor::new(scripted.as_bytes());
    let mut output = Vec::new();
    let options = super::prompt_provider_profile_from(&mut input, &mut output)?;
    assert_eq!(options.kind, ProviderKind::Gemini);
    assert_eq!(options.credential_env.as_deref(), Some("GEMINI_API_KEY"));
    let output = String::from_utf8(output)?;
    assert!(output.contains("Nom de variable d'environnement"));
    assert!(output.contains("pas la clé elle-même"));
    assert!(output.contains("[GEMINI_API_KEY]"));
    Ok(())
}

#[test]
fn setup_interactive_provider_wizard_rechecks_the_model_and_the_address()
-> Result<(), Box<dyn std::error::Error>> {
    let scripted = "2\n\ngemini flash\ngemini-flash-latest\nftp://exemple.fr\nhttp://192.168.1.5:8080\nhttps://api.exemple.fr/v1/\n\n";
    let mut input = std::io::Cursor::new(scripted.as_bytes());
    let mut output = Vec::new();
    let options = super::prompt_provider_profile_from(&mut input, &mut output)?;
    assert_eq!(options.model, "gemini-flash-latest");
    assert_eq!(options.base_url.as_deref(), Some("https://api.exemple.fr/v1"));
    let output = String::from_utf8(output)?;
    assert!(output.contains("nom de modèle vide, trop long ou contenant des caractères interdits"));
    assert!(output.contains("l'adresse doit commencer par https://"));
    assert!(output.contains("HTTP sans chiffrement n'est accepté que vers cette machine"));
    assert!(output.contains("nemo config providers connections add"));
    Ok(())
}

#[test]
fn a_masked_key_mismatch_offers_to_retype_or_use_an_environment_variable()
-> Result<(), Box<dyn std::error::Error>> {
    // Deux saisies différentes, ressaisie (1), puis deux saisies identiques.
    let mut script = crate::cli::prompter::Script::new("a\nb\n1\nsecret\nsecret\n");
    let key = super::prompt_masked_credential(&mut script, || "AIDE".to_owned())?;
    assert_eq!(key.as_deref(), Some("secret"));
    assert!(script.shown().contains("Les deux saisies ne sont pas identiques"));

    // Même désaccord, puis la variable d'environnement (2) : aucune clé, l'aide s'affiche.
    let mut script = crate::cli::prompter::Script::new("a\nb\n2\n");
    let key = super::prompt_masked_credential(&mut script, || "AIDE-VARIABLE".to_owned())?;
    assert_eq!(key, None);
    assert!(script.shown().contains("AIDE-VARIABLE"));
    Ok(())
}

/// `prompt_masked_credential` sert la saisie du profil (setup, `providers models`)
/// et celle de `connections set-credential` : une clé vide y est refusée.
#[test]
fn an_empty_masked_key_is_refused_by_the_legacy_prompt() -> Result<(), Box<dyn std::error::Error>> {
    // Entrée seule : refus, puis ressaisie (1) d'une vraie clé.
    let mut script = crate::cli::prompter::Script::new("\n1\nsecret\nsecret\n");
    let key = super::prompt_masked_credential(&mut script, || "AIDE".to_owned())?;
    assert_eq!(key.as_deref(), Some("secret"));
    assert!(script.shown().contains("La clé est vide : aucune clé n'est gardée."));

    // Deux saisies vides (ou Ctrl+D) ne valent pas une confirmation ; variable (2).
    let mut script = crate::cli::prompter::Script::new("secret\n  \n2\n");
    let key = super::prompt_masked_credential(&mut script, || "AIDE-VARIABLE".to_owned())?;
    assert_eq!(key, None);
    assert!(script.shown().contains("La clé est vide"));
    assert!(script.shown().contains("AIDE-VARIABLE"));
    Ok(())
}

#[test]
fn setup_interactive_prompts_validate_timezone_and_retry_yes_no()
-> Result<(), Box<dyn std::error::Error>> {
    let mut script = crate::cli::prompter::Script::new("Mars/Olympus\nAfrica/Porto-Novo\n");
    let timezone = super::prompt_timezone(&mut script, "UTC")?;
    assert_eq!(timezone, "Africa/Porto-Novo");
    assert!(script.shown().contains("fuseau horaire IANA inconnu"));
    assert!(!script.shown().contains("failed to parse"), "{}", script.shown());

    let mut yes_no_input = std::io::Cursor::new("peut-être\noui\n".as_bytes());
    let mut yes_no_output = Vec::new();
    assert!(super::prompt_yes_no_from(&mut yes_no_input, &mut yes_no_output, "Continuer ?")?);
    assert!(String::from_utf8(yes_no_output)?.contains("Réponds par oui ou non"));
    Ok(())
}

#[test]
fn setup_prompt_reports_end_of_input_without_silently_accepting_defaults() {
    let mut input = std::io::Cursor::new(b"");
    let mut output = Vec::new();
    assert!(super::prompt_line_from(&mut input, &mut output, "Question > ").is_err());
}

#[test]
fn setup_provider_menu_choices_are_complete_and_unambiguous() {
    let choices = [
        ("1", ProviderKind::Anthropic),
        ("2", ProviderKind::Gemini),
        ("3", ProviderKind::OpenAi),
        ("4", ProviderKind::OpenAiCompatible),
        ("5", ProviderKind::Ollama),
        ("6", ProviderKind::LlamaCpp),
    ];
    for (choice, expected) in choices {
        assert_eq!(super::provider_kind_from_setup_choice(choice), Some(expected));
    }
    assert_eq!(super::provider_kind_from_setup_choice("7"), None);
    assert_eq!(super::provider_kind_from_setup_choice("openai"), None);
}

#[test]
fn setup_credential_check_reports_presence_without_returning_secret_contents() {
    assert!(!super::credential_env_available("NEMO_TEST_SETUP_MISSING_SECRET_9F41"));
}

#[test]
fn setup_default_credential_environment_names_match_provider_families() {
    assert_eq!(super::default_credential_env(ProviderKind::Anthropic), Some("ANTHROPIC_API_KEY"));
    assert_eq!(super::default_credential_env(ProviderKind::Gemini), Some("GEMINI_API_KEY"));
    assert_eq!(super::default_credential_env(ProviderKind::OpenAi), Some("OPENAI_API_KEY"));
    assert_eq!(super::default_credential_env(ProviderKind::Ollama), None);
    assert_eq!(super::default_credential_env(ProviderKind::LlamaCpp), None);
}

#[test]
fn setup_offers_keyring_input_for_remote_profiles_and_configured_local_credentials() {
    let remote = ProviderProfile::new(
        "remote".to_owned(),
        ProviderKind::OpenAiCompatible,
        "remote-model".to_owned(),
    );
    assert!(super::setup_should_offer_credential_prompt(true, &remote));
    assert!(!super::setup_should_offer_credential_prompt(false, &remote));

    let mut local =
        ProviderProfile::new("local".to_owned(), ProviderKind::Ollama, "local-model".to_owned());
    assert!(!super::setup_should_offer_credential_prompt(true, &local));
    local.credential_env = Some("LOCAL_API_KEY".to_owned());
    assert!(super::setup_should_offer_credential_prompt(true, &local));
}

#[cfg(unix)]
#[test]
fn setup_refuses_a_symlink_vault_path() -> Result<(), Box<dyn std::error::Error>> {
    use std::os::unix::fs::symlink;
    let directory = tempfile::tempdir()?;
    let target = directory.path().join("target");
    std::fs::create_dir(&target)?;
    let link = directory.path().join("vault-link");
    symlink(&target, &link)?;
    assert!(super::ensure_setup_vault(&link, "Africa/Porto-Novo", false).is_err());
    assert!(!target.join("nemo-vault.toml").exists());
    Ok(())
}

#[test]
fn quiz_and_stats_commands_parse_the_phase_five_contract() -> Result<(), Box<dyn std::error::Error>>
{
    let start = Cli::try_parse_from([
        "nemo",
        "quiz",
        "--course",
        "course-ref",
        "--topic",
        "regularisation",
        "--resource",
        "support.txt",
        "--resource",
        "notes.pdf",
        "--mode",
        "deterministic",
        "--count",
        "2",
        "--repeat-after-days",
        "7",
        "--answer",
        "a",
        "--answer",
        "b,c",
    ])?;
    let super::Command::Quiz(args) = start.command else {
        return Err("commande quiz attendue".into());
    };
    assert!(args.action.is_none());
    assert_eq!(args.course.as_deref(), Some("course-ref"));
    assert_eq!(args.topics, vec!["regularisation"]);
    assert_eq!(args.resources, vec!["support.txt", "notes.pdf"]);
    assert_eq!(args.mode, super::QuizMode::Deterministic);
    assert_eq!(args.count, Some(2));
    assert_eq!(args.repeat_after_days, Some(7));
    assert_eq!(args.answers, vec!["a", "b,c"]);

    let defaults = nemo_config::DefaultsRegistry::default();
    let omitted = Cli::try_parse_from(["nemo", "quiz"])?;
    let super::Command::Quiz(omitted_args) = omitted.command else {
        return Err("commande quiz attendue".into());
    };
    assert_eq!(super::resolve_quiz_settings(&omitted_args, &defaults)?, (5, 0));

    let resume =
        Cli::try_parse_from(["nemo", "quiz", "resume", "01a1b163fd385b85", "--answer", "a"])?;
    assert!(matches!(
        resume.command,
        super::Command::Quiz(super::QuizArgs {
            action: Some(super::QuizCommand::Resume { .. }),
            ..
        })
    ));

    let abandon = Cli::try_parse_from(["nemo", "quiz", "abandon", "session-ref"])?;
    assert!(matches!(
        abandon.command,
        super::Command::Quiz(super::QuizArgs {
            action: Some(super::QuizCommand::Abandon { .. }),
            ..
        })
    ));

    let export = Cli::try_parse_from([
        "nemo",
        "quiz",
        "export-anki",
        "--course",
        "course-ref",
        "--output",
        "/tmp/cards.tsv",
    ])?;
    assert!(matches!(
        export.command,
        super::Command::Quiz(super::QuizArgs {
            action: Some(super::QuizCommand::ExportAnki(_)),
            ..
        })
    ));

    let web = Cli::try_parse_from([
        "nemo",
        "quiz",
        "web",
        "--lan",
        "--ttl",
        "45",
        "--resource",
        "support.txt",
    ])?;
    let super::Command::Quiz(web_args) = web.command else {
        return Err("commande quiz web attendue".into());
    };
    assert!(matches!(web_args.action, Some(super::QuizCommand::Web { lan: true, ttl: 45 })));
    assert_eq!(web_args.resources, vec!["support.txt"]);

    let stats = Cli::try_parse_from([
        "nemo",
        "stats",
        "--course",
        "course-ref",
        "--topic",
        "regularisation",
        "--sessions",
    ])?;
    let super::Command::Stats(args) = stats.command else {
        return Err("commande stats attendue".into());
    };
    assert!(args.sessions);
    assert_eq!(args.topics, vec!["regularisation"]);
    Ok(())
}

#[test]
fn scripted_quiz_cli_flow_completes_and_persists_a_session()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let app = nemo_app::NemoApp::initialize(directory.path().join("vault"), None)?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Apprentissage automatique", None)?;
    app.use_reference(&course.id.short_ref())?;
    let topic =
        app.create_topic("Régularisation", Some(&course.id.short_ref()), None, Vec::new(), None)?;
    let source_path = directory.path().join("support.txt");
    std::fs::write(&source_path, "La régularisation L2 pénalise les coefficients élevés.")?;
    let material =
        app.ingest_add(&source_path, "professor_material", Some(&course.id.short_ref()), None)?;
    let payload = nemo_app::QuestionPayload::new(
        QuestionType::SingleChoice,
        "Quel est l'effet de la régularisation L2 ?",
        vec![
            QuestionOption::new("a", "Pénaliser les coefficients élevés", true)?,
            QuestionOption::new("b", "Supprimer les variables", false)?,
        ],
        "La pénalité L2 limite l'amplitude des coefficients.",
        vec![topic.id],
        vec![QuestionEvidence::new(
            material.material.id,
            None,
            Some(0),
            Some(1_000),
            Some("pénalise les coefficients élevés".to_owned()),
        )?],
    )?;
    let (question, version) = app.create_question_draft(payload, Some(&course.id.short_ref()))?;
    app.start_question_review_iteration(Some(&course.id.short_ref()))?;
    app.choose_review_iteration_item(&version.id.to_string(), "approve", None)?;
    app.confirm_review_iteration()?;

    let details =
        app.start_quiz(Some(&course.id.short_ref()), &["regularisation".to_owned()], 1, 0)?;
    let session_id = details.session.id;
    super::run_quiz_flow(&app, details, &["A".to_owned()], false, false)?;

    let persisted = app.show_quiz_session(&session_id.short_ref())?;
    assert_eq!(persisted.session.state, nemo_app::QuizSessionState::Completed);
    let grade = persisted.session.grade.as_ref().ok_or("correction persistée absente")?;
    assert_eq!(grade.correct_count, 1);
    assert_eq!(grade.total_count, 1);
    assert_eq!(persisted.answers.len(), 1);
    assert_eq!(persisted.answers[0].question_id, question.id);
    assert_eq!(persisted.answers[0].version_id, version.id);
    Ok(())
}

#[test]
fn quiz_answer_and_anki_tsv_fields_are_normalized() {
    assert_eq!(super::parse_quiz_answer(" a, B ,, c "), vec!["a", "b", "c"]);
    assert!(super::parse_quiz_answer("pass").is_empty());
    assert_eq!(super::anki_tsv_field("a\tb\nc"), "a b<br>c");
    assert_eq!(super::anki_tsv_field("<x> & y"), "&lt;x&gt; &amp; y");
    assert_eq!(super::anki_tsv_field("#include <stdio.h>"), "&#35;include &lt;stdio.h&gt;");
    assert_eq!(super::anki_tsv_field("\"Big O\" désigne"), "&quot;Big O&quot; désigne");
}

#[test]
fn anki_export_does_not_overwrite_an_existing_file() -> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("cards.tsv");
    let cards = vec![nemo_app::AnkiExportCard {
        front: "Recto".to_owned(),
        back: "Verso".to_owned(),
        tags: vec!["notion".to_owned()],
    }];
    super::write_anki_export(&path, &cards)?;
    let expected = "#separator:tab\n#html:true\n#tags column:3\nRecto\tVerso\tnotion\n";
    assert_eq!(std::fs::read_to_string(&path)?, expected);
    assert!(super::write_anki_export(&path, &cards).is_err());
    assert_eq!(std::fs::read_to_string(&path)?, expected);
    Ok(())
}

#[test]
fn configured_boolean_defaults_respect_explicit_cli_overrides()
-> Result<(), Box<dyn std::error::Error>> {
    assert!(super::resolve_boolean_option(false, false, Some("true"), false)?);
    assert!(!super::resolve_boolean_option(false, false, Some("false"), true)?);
    assert!(!super::resolve_boolean_option(false, true, Some("true"), false)?);
    assert!(super::resolve_boolean_option(true, false, Some("false"), false)?);
    assert!(super::resolve_boolean_option(false, false, None, true)?);
    Ok(())
}

/// Les valeurs que la CLI propose et celles que `defaults.toml` accepte viennent
/// de la même déclaration (`nemo_config::KEY_SPECS`).
#[test]
fn cli_values_match_the_configuration_vocabulary() {
    use clap::ValueEnum;
    fn names<T: ValueEnum>() -> Vec<String> {
        T::value_variants()
            .iter()
            .filter_map(|variant| variant.to_possible_value())
            .map(|value| value.get_name().to_owned())
            .collect()
    }
    assert_eq!(names::<super::AudioEnhancementArg>(), nemo_config::AUDIO_PROFILES);
    assert_eq!(names::<super::VoiceEnhancementChoice>(), nemo_config::VOICE_ENHANCEMENT_METHODS);
    for mode in nemo_config::DIGEST_COMPACTIONS {
        assert_eq!(
            nemo_app::CompactionSelection::parse(mode).map(|parsed| parsed.as_str()),
            Some(*mode)
        );
    }
}

/// `config defaults list` présente chaque clé réglable puis les clés obsolètes,
/// avec les valeurs de leur déclaration.
#[test]
fn the_defaults_listing_comes_from_the_key_declarations() -> Result<(), Box<dyn std::error::Error>>
{
    let listing = super::defaults_catalogue();
    let rows = listing.as_array().ok_or("liste")?;
    let keys: Vec<&str> = rows.iter().filter_map(|row| row["key"].as_str()).collect();
    let expected: Vec<&str> = nemo_config::KEY_SPECS
        .iter()
        .filter(|spec| spec.owner == nemo_config::KeyOwner::Defaults)
        .chain(
            nemo_config::KEY_SPECS
                .iter()
                .filter(|spec| spec.owner == nemo_config::KeyOwner::Obsolete),
        )
        .map(|spec| spec.key)
        .collect();
    assert_eq!(keys, expected);
    let repeat = rows.iter().find(|row| row["key"] == "quiz.repeat_after_days").ok_or("quiz")?;
    assert_eq!(repeat["type"], "entier");
    assert_eq!(repeat["accepted"], "entier de 0 à 365");
    let level = rows.iter().find(|row| row["key"] == "digest.detail_level").ok_or("niveau")?;
    assert_eq!(level["accepted"], serde_json::json!(["concise", "standard", "detailed"]));
    Ok(())
}

#[test]
fn defaults_validate_known_option_values() -> Result<(), Box<dyn std::error::Error>> {
    assert!(super::validate_default_value("digest.detail_level", "concise").is_ok());
    assert!(super::validate_default_value("digest.detail_level", "verbose").is_err());
    assert!(super::validate_default_value("question_generation.max_questions", "500").is_ok());
    assert!(super::validate_default_value("question_generation.max_questions", "501").is_err());
    assert!(super::validate_default_value("quiz.count", "100").is_ok());
    assert!(super::validate_default_value("quiz.count", "101").is_err());
    assert!(super::validate_default_value("quiz.repeat_after_days", "365").is_ok());
    assert!(super::validate_default_value("quiz.repeat_after_days", "366").is_err());
    assert!(super::validate_default_value("extract.ocr", "true").is_ok());
    assert!(super::validate_default_value("extract.ocr", "yes").is_err());
    assert!(super::validate_default_value("extract.ocr_languages", "fra+eng").is_ok());
    assert!(super::validate_default_value("transcription.threads", "64").is_err());
    // Les clés ASR se règlent sous `nemo config asr`, les profils par capacité.
    assert!(super::validate_default_value("asr.whisper_cpp_program", "whisper-cli").is_err());
    assert!(super::validate_default_value("asr.remote.segment_seconds", "420").is_err());
    assert!(super::validate_default_value("digest.provider", "gemini-main").is_err());
    assert!(super::validate_default_value("compaction.provider", "gemini-main").is_err());
    assert!(super::validate_default_value("digest.temperature", "0.7").is_ok());
    assert!(super::validate_default_value("digest.temperature", "2.1").is_err());
    assert!(super::validate_default_value("digest.max_output_tokens", "8192").is_err());
    assert!(super::validate_default_value("digest.max_output_tokens", "0").is_err());
    assert!(super::validate_default_value("digest.timeout_seconds", "240").is_ok());
    assert!(super::validate_default_value("digest.timeout_seconds", "601").is_err());
    assert!(super::validate_default_value("update.check", "true").is_ok());
    assert!(super::validate_default_value("update.check", "false").is_ok());
    assert!(super::validate_default_value("update.check", "yes").is_err());
    let mut defaults = nemo_config::DefaultsRegistry::default();
    defaults.set("update.check", "false")?;
    assert_eq!(defaults.values.get("update.check").map(String::as_str), Some("false"));
    Ok(())
}

#[test]
fn digest_defaults_apply_to_every_route_without_choosing_the_model()
-> Result<(), Box<dyn std::error::Error>> {
    let mut defaults = nemo_config::DefaultsRegistry::default();
    assert_eq!(super::digest_route_overrides(&defaults)?, nemo_ai::AiRouteOverrides::default());
    defaults.set("digest.temperature", "0.6")?;
    defaults.set("digest.max_output_tokens", "8192")?;
    defaults.set("digest.timeout_seconds", "240")?;

    let overrides = super::digest_route_overrides(&defaults)?;
    assert!(overrides.temperature.is_some_and(|value| (value - 0.6).abs() < f32::EPSILON));
    assert_eq!(overrides.timeout_seconds, Some(240));
    assert!(super::validate_default_value("digest.model", "configured-model").is_err());
    Ok(())
}

#[test]
fn provider_configuration_commands_parse_without_a_vault() -> Result<(), Box<dyn std::error::Error>>
{
    let add = Cli::try_parse_from([
        "nemo",
        "config",
        "providers",
        "add",
        "claude-main",
        "--kind",
        "anthropic",
        "--model",
        "claude-sonnet-latest",
        "--api-key-env",
        "ANTHROPIC_API_KEY",
        "--max-context-tokens",
        "200000",
        "--default",
    ])?;
    assert!(matches!(
        add.command,
        super::Command::Config {
            command: super::ConfigCommand::Providers {
                command: super::ProviderConfigCommand::Add { .. }
            }
        }
    ));

    let http_add = Cli::try_parse_from([
        "nemo",
        "config",
        "providers",
        "add",
        "omniroute-best",
        "--kind",
        "openai-compatible",
        "--model",
        "best-model",
        "--base-url",
        "http://omniroute.home.arpa/v1",
        "--force-http",
    ])?;
    assert!(matches!(
        http_add.command,
        super::Command::Config {
            command: super::ConfigCommand::Providers {
                command: super::ProviderConfigCommand::Add { allow_insecure_http: true, .. }
            }
        }
    ));

    // Retirer et accorder à la fois n'a pas de sens ; une connexion porte
    // elle-même sa variable et son transport.
    let add_with = |extra: &[&str]| {
        let mut args =
            vec!["nemo", "config", "providers", "add", "local", "--kind", "openai", "--model", "m"];
        args.extend_from_slice(extra);
        Cli::try_parse_from(args)
    };
    assert!(add_with(&["--https-only", "--allow-insecure-http"]).is_err());
    assert!(add_with(&["--no-api-key-env", "--api-key-env", "KEY"]).is_err());
    assert!(add_with(&["--connection", "shared", "--https-only"]).is_err());
    assert!(add_with(&["--connection", "shared", "--no-api-key-env"]).is_err());
    assert!(matches!(
        add_with(&["--https-only", "--no-api-key-env"])?.command,
        super::Command::Config {
            command: super::ConfigCommand::Providers {
                command: super::ProviderConfigCommand::Add {
                    https_only: true,
                    no_api_key_env: true,
                    ..
                }
            }
        }
    ));

    let fallbacks = Cli::try_parse_from([
        "nemo",
        "config",
        "providers",
        "set-fallbacks",
        "claude-main",
        "--fallback",
        "gemini-backup",
        "--fallback",
        "local-ollama",
    ])?;
    assert!(matches!(
        fallbacks.command,
        super::Command::Config {
            command: super::ConfigCommand::Providers {
                command: super::ProviderConfigCommand::SetFallbacks { .. }
            }
        }
    ));

    let context_limit = Cli::try_parse_from([
        "nemo",
        "config",
        "providers",
        "set-context-limit",
        "gemini-backup",
        "--tokens",
        "128000",
    ])?;
    assert!(matches!(
        context_limit.command,
        super::Command::Config {
            command: super::ConfigCommand::Providers {
                command: super::ProviderConfigCommand::SetContextLimit { .. }
            }
        }
    ));

    let model_limits = Cli::try_parse_from([
        "nemo",
        "config",
        "providers",
        "set-model-limits",
        "gemini-main",
        "--max-context-tokens",
        "1048576",
        "--max-output-capacity-tokens",
        "65536",
        "--max-input-tokens",
        "1048576",
        "--context-accounting",
        "shared-window",
        "--context-utilization-percent",
        "85",
        "--output-utilization-percent",
        "85",
    ])?;
    assert!(matches!(
        model_limits.command,
        super::Command::Config {
            command: super::ConfigCommand::Providers {
                command: super::ProviderConfigCommand::SetModelLimits { .. }
            }
        }
    ));

    let tokenizer = Cli::try_parse_from([
        "nemo",
        "config",
        "providers",
        "set-tokenizer",
        "gemini-main",
        "--backend",
        "hugging-face",
        "--tokenizer-file",
        "models/gemini/tokenizer.json",
        "--sha256",
        "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        "--counting-scope",
        "provider-specific",
    ])?;
    assert!(matches!(
        tokenizer.command,
        super::Command::Config {
            command: super::ConfigCommand::Providers {
                command: super::ProviderConfigCommand::SetTokenizer { .. }
            }
        }
    ));

    let accounting = Cli::try_parse_from([
        "nemo",
        "config",
        "providers",
        "set-request-accounting",
        "gemini-main",
        "--fixed-overhead-tokens",
        "12",
        "--per-message-overhead-tokens",
        "4",
    ])?;
    assert!(matches!(
        accounting.command,
        super::Command::Config {
            command: super::ConfigCommand::Providers {
                command: super::ProviderConfigCommand::SetRequestAccounting { .. }
            }
        }
    ));

    let budget_ratios = Cli::try_parse_from([
        "nemo",
        "config",
        "providers",
        "set-budget-ratios",
        "gemini-main",
        "--map-input-context-divisor",
        "32",
        "--reduce-input-context-divisor",
        "8",
        "--reduce-output-capacity-divisor",
        "4",
        "--single-shot-output-compression-divisor",
        "4",
        "--reduce-fan-in-divisor",
        "2",
    ])?;
    assert!(matches!(
        budget_ratios.command,
        super::Command::Config {
            command: super::ConfigCommand::Providers {
                command: super::ProviderConfigCommand::SetBudgetRatios { .. }
            }
        }
    ));

    let runtime = Cli::try_parse_from([
        "nemo",
        "config",
        "providers",
        "set-runtime",
        "openai-main",
        "--rpm",
        "60",
        "--tpm",
        "90000",
        "--concurrency",
        "2",
        "--cooldown-base-seconds",
        "30",
        "--cooldown-max-seconds",
        "300",
    ])?;
    assert!(matches!(
        runtime.command,
        super::Command::Config {
            command: super::ConfigCommand::Providers {
                command: super::ProviderConfigCommand::SetRuntime { .. }
            }
        }
    ));

    let clear_runtime = Cli::try_parse_from([
        "nemo",
        "config",
        "providers",
        "set-runtime",
        "openai-main",
        "--clear-rpm",
        "--clear-tpm",
        "--clear-rpd",
    ])?;
    assert!(matches!(
        clear_runtime.command,
        super::Command::Config {
            command: super::ConfigCommand::Providers {
                command: super::ProviderConfigCommand::SetRuntime {
                    clear_rpm: true,
                    clear_tpm: true,
                    clear_rpd: true,
                    ..
                }
            }
        }
    ));

    let retry = Cli::try_parse_from([
        "nemo",
        "config",
        "providers",
        "set-retry",
        "gemini-main",
        "--max-attempts",
        "4",
        "--base-delay-ms",
        "3000",
        "--max-delay-ms",
        "20000",
    ])?;
    assert!(matches!(
        retry.command,
        super::Command::Config {
            command: super::ConfigCommand::Providers {
                command: super::ProviderConfigCommand::SetRetry {
                    max_attempts: Some(4),
                    base_delay_ms: Some(3000),
                    max_delay_ms: Some(20000),
                    reset: false,
                    ..
                }
            }
        }
    ));

    let cooldowns = Cli::try_parse_from(["nemo", "ai", "cooldowns", "clear", "gemini-main"])?;
    assert!(matches!(
        cooldowns.command,
        super::Command::Ai {
            command: super::AiCommand::Cooldowns {
                command: Some(super::AiCooldownCommand::Clear { all: false, .. })
            }
        }
    ));
    assert!(Cli::try_parse_from(["nemo", "ai", "cooldowns", "clear"]).is_err());
    assert!(
        Cli::try_parse_from(["nemo", "ai", "cooldowns", "clear", "gemini-main", "--all"]).is_err()
    );

    let list = Cli::try_parse_from(["nemo", "config", "providers", "list"])?;
    assert!(matches!(
        list.command,
        super::Command::Config {
            command: super::ConfigCommand::Providers {
                command: super::ProviderConfigCommand::List
            }
        }
    ));

    let selected = Cli::try_parse_from([
        "nemo",
        "config",
        "providers",
        "defaults",
        "set",
        "transcription",
        "gemini-audio",
    ])?;
    assert!(matches!(
        selected.command,
        super::Command::Config {
            command: super::ConfigCommand::Providers {
                command: super::ProviderConfigCommand::Defaults {
                    command: super::ProviderDefaultsCommand::Set { .. }
                }
            }
        }
    ));
    assert!(Cli::try_parse_from(["nemo", "config", "providers", "defaults", "show"]).is_ok());
    assert!(
        Cli::try_parse_from(["nemo", "config", "providers", "defaults", "clear", "decision"])
            .is_ok()
    );
    assert!(
        Cli::try_parse_from([
            "nemo",
            "config",
            "providers",
            "set-capabilities",
            "gemini-main",
            "--capability",
            "text_generation",
            "--capability",
            "transcription",
        ])
        .is_ok()
    );
    assert!(Cli::try_parse_from(["nemo", "config", "providers", "use", "ollama-local"]).is_err());

    let set_credential =
        Cli::try_parse_from(["nemo", "config", "providers", "set-credential", "claude-main"])?;
    assert!(matches!(
        set_credential.command,
        super::Command::Config {
            command: super::ConfigCommand::Providers {
                command: super::ProviderConfigCommand::SetCredential { .. }
            }
        }
    ));

    let credential_status =
        Cli::try_parse_from(["nemo", "config", "providers", "credential-status", "claude-main"])?;
    assert!(matches!(
        credential_status.command,
        super::Command::Config {
            command: super::ConfigCommand::Providers {
                command: super::ProviderConfigCommand::CredentialStatus { .. }
            }
        }
    ));

    let remove_credential =
        Cli::try_parse_from(["nemo", "config", "providers", "remove-credential", "claude-main"])?;
    assert!(matches!(
        remove_credential.command,
        super::Command::Config {
            command: super::ConfigCommand::Providers {
                command: super::ProviderConfigCommand::RemoveCredential { .. }
            }
        }
    ));

    // `--list-only` est réservé aux désinstalleurs et n'a de sens qu'avec `--dry-run`.
    assert!(
        Cli::try_parse_from([
            "nemo",
            "config",
            "providers",
            "remove-all-credentials",
            "--list-only"
        ])
        .is_err()
    );
    assert!(
        Cli::try_parse_from([
            "nemo",
            "config",
            "providers",
            "remove-all-credentials",
            "--dry-run",
            "--list-only"
        ])
        .is_ok()
    );
    let remove_all_credentials =
        Cli::try_parse_from(["nemo", "config", "providers", "remove-all-credentials"])?;
    assert!(matches!(
        remove_all_credentials.command,
        super::Command::Config {
            command: super::ConfigCommand::Providers {
                command: super::ProviderConfigCommand::RemoveAllCredentials {
                    dry_run: false,
                    list_only: false
                }
            }
        }
    ));
    assert!(
        Cli::try_parse_from([
            "nemo",
            "config",
            "providers",
            "set-credential",
            "claude-main",
            "plain-text-secret",
        ])
        .is_err()
    );
    Ok(())
}

#[test]
fn a_missing_lexicon_file_is_named_in_french_and_says_what_the_option_expects()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let error = super::read_lexicon_file(&directory.path().join("absent.txt"))
        .err()
        .map(|error| crate::cli::support::error_text(&error))
        .ok_or("erreur attendue")?;
    assert!(error.contains("n'existe pas") && error.contains("--lexicon"), "{error}");
    assert!(!error.contains("os error") && !error.contains("No such file"), "{error}");
    Ok(())
}

#[test]
fn lexicon_parser_trims_empty_lines_and_deduplicates_case_insensitively()
-> Result<(), Box<dyn std::error::Error>> {
    let terms = super::parse_lexicon_contents("\n  QoS  \nVoIP\nqos\nMikroTik\n")?;
    assert_eq!(terms, vec!["QoS", "VoIP", "MikroTik"]);
    Ok(())
}

#[test]
fn lexicon_parser_deduplicates_compatibility_forms_but_keeps_accents()
-> Result<(), Box<dyn std::error::Error>> {
    let terms = super::parse_lexicon_contents("ﬂux\nＦlux\nflux\nHélène\nHelene\n")?;
    assert_eq!(terms, vec!["ﬂux", "Hélène", "Helene"]);
    Ok(())
}

#[test]
fn lexicon_parser_drops_byte_order_mark_and_invisible_characters()
-> Result<(), Box<dyn std::error::Error>> {
    let terms = super::parse_lexicon_contents("\u{feff}OSPF\r\nVoIP\r\n")?;
    assert_eq!(terms, vec!["OSPF", "VoIP"]);
    let terms = super::parse_lexicon_contents("OSPF\n\u{200b}VoIP\nos\u{200b}pf\nVo\u{2060}IP\n")?;
    assert_eq!(terms, vec!["OSPF", "VoIP"]);
    let terms = super::parse_lexicon_contents("OSPF\n\u{200d}\n\u{200c}\nVoIP\n")?;
    assert_eq!(terms, vec!["OSPF", "VoIP"]);
    Ok(())
}

#[test]
fn lexicon_parser_rejects_empty_oversized_and_controlled_entries() {
    assert!(super::parse_lexicon_contents("  \n\t\n").is_err());
    assert!(super::parse_lexicon_contents(&"x".repeat(65)).is_err());
    assert!(super::parse_lexicon_contents("terme\u{0000}invalide").is_err());
    let too_many = (0..33).map(|index| format!("term-{index}\n")).collect::<String>();
    assert!(super::parse_lexicon_contents(&too_many).is_err());
}

#[test]
fn ingest_record_and_recover_parse_explicit_contract_options()
-> Result<(), Box<dyn std::error::Error>> {
    let local_import = Cli::try_parse_from([
        "nemo",
        "ingest",
        "add",
        "/tmp/support.pdf",
        "--source",
        "professor_material",
    ])?;
    assert!(matches!(
        local_import.command,
        super::Command::Ingest {
            command: super::IngestCommand::Add(super::IngestAddArgs {
                path: Some(_),
                upload: false,
                ..
            })
        }
    ));

    let remote_report = Cli::try_parse_from([
        "nemo",
        "ingest",
        "add",
        "--upload",
        "--source",
        "lab_report",
        "--session",
        "session-ref",
    ])?;
    match remote_report.command {
        super::Command::Ingest {
            command:
                super::IngestCommand::Add(super::IngestAddArgs {
                    path: None, upload: true, source, ..
                }),
        } => assert_eq!(source, "lab_report"),
        _ => panic!("remote report import did not parse to the expected command"),
    }
    assert!(Cli::try_parse_from(["nemo", "ingest", "add", "--source", "exercise",]).is_err());
    assert!(
        Cli::try_parse_from([
            "nemo",
            "ingest",
            "add",
            "/tmp/tp.pdf",
            "--upload",
            "--source",
            "exercise",
        ])
        .is_err()
    );

    let remote_doc =
        Cli::try_parse_from(["nemo", "doc", "add", "--upload", "--source", "exercise"])?;
    assert!(matches!(
        remote_doc.command,
        super::Command::Doc {
            command: super::DocCommand::Add(super::IngestAddArgs { path: None, upload: true, .. })
        }
    ));

    let tunnel_report = Cli::try_parse_from([
        "nemo",
        "ingest",
        "add",
        "--upload",
        "--upload-tunnel",
        "--source",
        "lab_report",
    ])?;
    assert!(matches!(
        tunnel_report.command,
        super::Command::Ingest {
            command: super::IngestCommand::Add(super::IngestAddArgs {
                upload: true,
                upload_tunnel: true,
                path: None,
                ..
            })
        }
    ));

    let record = Cli::try_parse_from([
        "nemo",
        "ingest",
        "record",
        "--session",
        "01a1b163fd385b85",
        "--source",
        "professor_lecture",
        "--sensitive",
        "--device",
        "alsa:default",
    ])?;
    assert!(matches!(
        record.command,
        super::Command::Ingest {
            command: super::IngestCommand::Record(super::IngestRecordCommandArgs {
                args: super::IngestRecordArgs { source: Some(_), sensitive: true, .. },
                ..
            })
        }
    ));
    let bounded_record = Cli::try_parse_from([
        "nemo",
        "--json",
        "ingest",
        "record",
        "--duration",
        "90",
        "--source",
        "professor_lecture",
        "--session",
        "01a1b163fd385b85",
    ])?;
    assert!(matches!(
        bounded_record.command,
        super::Command::Ingest {
            command: super::IngestCommand::Record(super::IngestRecordCommandArgs {
                args: super::IngestRecordArgs { duration_seconds: Some(90), .. },
                ..
            })
        }
    ));
    let bounded_record_legacy_alias = Cli::try_parse_from([
        "nemo",
        "ingest",
        "record",
        "--duration-seconds",
        "90",
        "--source",
        "professor_lecture",
        "--session",
        "01a1b163fd385b85",
    ])?;
    assert!(matches!(
        bounded_record_legacy_alias.command,
        super::Command::Ingest {
            command: super::IngestCommand::Record(super::IngestRecordCommandArgs {
                args: super::IngestRecordArgs { duration_seconds: Some(90), .. },
                ..
            })
        }
    ));
    assert!(
        Cli::try_parse_from([
            "nemo",
            "ingest",
            "record",
            "--duration",
            "0",
            "--source",
            "exercise"
        ])
        .is_err()
    );
    assert!(
        Cli::try_parse_from([
            "nemo",
            "ingest",
            "record",
            "--duration",
            "86401",
            "--source",
            "exercise"
        ])
        .is_err()
    );
    let record_without_source =
        Cli::try_parse_from(["nemo", "ingest", "record", "--session", "01a1b163fd385b85"])?;
    assert!(matches!(
        record_without_source.command,
        super::Command::Ingest {
            command: super::IngestCommand::Record(super::IngestRecordCommandArgs {
                args: super::IngestRecordArgs { source: None, .. },
                ..
            })
        }
    ));
    let record_from_context = Cli::try_parse_from(["nemo", "ingest", "record"])?;
    assert!(matches!(
        record_from_context.command,
        super::Command::Ingest {
            command: super::IngestCommand::Record(super::IngestRecordCommandArgs {
                args: super::IngestRecordArgs { session: None, .. },
                ..
            })
        }
    ));
    let record_devices = Cli::try_parse_from(["nemo", "ingest", "record", "devices"])?;
    assert!(matches!(
        record_devices.command,
        super::Command::Ingest {
            command: super::IngestCommand::Record(super::IngestRecordCommandArgs {
                command: Some(super::IngestRecordCommand::Devices),
                ..
            })
        }
    ));

    let recover =
        Cli::try_parse_from(["nemo", "ingest", "recover", "--session", "01a1b163fd385b85"])?;
    assert!(matches!(
        recover.command,
        super::Command::Ingest {
            command: super::IngestCommand::Recover(super::IngestRecoverArgs { import: None, .. })
        }
    ));

    let import =
        Cli::try_parse_from(["nemo", "--json", "ingest", "recover", "--import", "capture-uuid"])?;
    assert!(import.json);
    assert!(matches!(
        import.command,
        super::Command::Ingest {
            command: super::IngestCommand::Recover(super::IngestRecoverArgs {
                import: Some(_),
                ..
            })
        }
    ));
    let discard = Cli::try_parse_from(["nemo", "ingest", "discard", "01a1b163fd385b85"])?;
    assert!(matches!(discard.command, super::Command::Ingest {
            command: super::IngestCommand::Discard { capture_ids }
        } if capture_ids == ["01a1b163fd385b85"]));
    let archived_list =
        Cli::try_parse_from(["nemo", "doc", "list", "--archived", "--session", "session-1"])?;
    assert!(matches!(
        archived_list.command,
        super::Command::Doc {
            command: super::DocCommand::List(super::DocListArgs {
                archived: true,
                session: Some(session),
                ..
            })
        } if session == "session-1"
    ));
    assert!(Cli::try_parse_from(["nemo", "doc", "list", "--archived", "--all"]).is_err());
    let remove = Cli::try_parse_from(["nemo", "--yes", "doc", "remove", "01a1b163fd385b85"])?;
    assert!(remove.yes);
    assert!(matches!(remove.command, super::Command::Doc {
            command: super::DocCommand::Remove { references }
        } if references == ["01a1b163fd385b85"]));
    // Forme par lots : plusieurs ressources en une commande.
    let remove = Cli::try_parse_from(["nemo", "--yes", "doc", "remove", "a.pdf", "b.pdf"])?;
    assert!(matches!(remove.command, super::Command::Doc {
            command: super::DocCommand::Remove { references }
        } if references == ["a.pdf", "b.pdf"]));
    let link = Cli::try_parse_from([
        "nemo",
        "doc",
        "link",
        "a.pdf",
        "b.pdf",
        "--session",
        "s1",
        "--session",
        "s2",
        "--pages",
        "12-15",
        "--pages",
        "3",
        "--pages",
        "7-9,1",
    ])?;
    let super::Command::Doc { command: super::DocCommand::Link { resources, sessions, pages } } =
        link.command
    else {
        return Err("commande doc link attendue".into());
    };
    assert_eq!(
        (resources.as_slice(), sessions.as_slice()),
        (
            ["a.pdf".to_owned(), "b.pdf".to_owned()].as_slice(),
            ["s1".to_owned(), "s2".to_owned()].as_slice()
        )
    );
    let combined = super::combine_page_selections(&pages)?
        .and_then(|selection| selection.ranges().map(ToString::to_string));
    assert_eq!(combined.as_deref(), Some("1,3,7-9,12-15"));
    // `all` rend tout le document mais ne se combine pas avec des plages.
    let whole = Cli::try_parse_from(["nemo", "doc", "link", "a.pdf", "--pages", "all"])?;
    let super::Command::Doc { command: super::DocCommand::Link { pages, .. } } = whole.command
    else {
        return Err("commande doc link attendue".into());
    };
    assert_eq!(super::combine_page_selections(&pages)?, Some(nemo_domain::PageSelection::All));
    let mixed =
        Cli::try_parse_from(["nemo", "doc", "link", "a.pdf", "--pages", "all", "--pages", "3"])?;
    let super::Command::Doc { command: super::DocCommand::Link { pages, .. } } = mixed.command
    else {
        return Err("commande doc link attendue".into());
    };
    assert!(super::combine_page_selections(&pages).is_err());
    for invalid in ["0", "5-2", "a", "1,,2"] {
        assert!(
            Cli::try_parse_from(["nemo", "doc", "link", "a.pdf", "--pages", invalid]).is_err(),
            "{invalid}"
        );
    }
    let add = Cli::try_parse_from([
        "nemo",
        "doc",
        "add",
        "poly.pdf",
        "--source",
        "professor_material",
        "--session",
        "s1",
        "--pages",
        "2-4",
        "--pages",
        "10",
    ])?;
    assert!(matches!(add.command, super::Command::Doc {
        command: super::DocCommand::Add(args)
    } if args.pages.len() == 2));
    assert!(Cli::try_parse_from(["nemo", "doc", "remove"]).is_err());
    Ok(())
}

#[test]
fn ingest_record_source_validation_uses_known_provenance_values() {
    assert!(matches!(
        super::validate_ingest_source("  PROFESSOR_LECTURE "),
        Ok(source) if source == "professor_lecture"
    ));
    assert!(matches!(
        super::validate_ingest_source("lab_report"),
        Ok(source) if source == "lab_report"
    ));
    assert!(super::validate_ingest_source("audio_recording").is_err());
}

#[test]
fn ingest_record_requires_a_bounded_duration_for_non_interactive_modes() -> Result<()> {
    let duration = super::validate_ingest_record_mode(Some(90), true, true, true, false)?;
    assert_eq!(duration, Some(std::time::Duration::from_secs(90)));

    assert!(super::validate_ingest_record_mode(Some(90), false, true, true, false,).is_err());
    assert!(super::validate_ingest_record_mode(Some(0), true, true, true, false,).is_err());
    assert!(super::validate_ingest_record_mode(None, true, true, false, false,).is_err());
    assert!(super::validate_ingest_record_mode(None, true, false, true, true,).is_err());
    assert_eq!(super::validate_ingest_record_mode(None, true, false, false, true)?, None,);
    Ok(())
}

#[test]
fn bounded_capture_progress_is_monotonic_and_reaches_completion() {
    let duration = std::time::Duration::from_secs(100);
    assert_eq!(super::bounded_capture_percent(std::time::Duration::ZERO, duration), 0,);
    assert_eq!(super::bounded_capture_percent(std::time::Duration::from_secs(50), duration), 50,);
    assert_eq!(super::bounded_capture_percent(std::time::Duration::from_secs(100), duration), 100,);
    assert_eq!(
        super::bounded_capture_percent(std::time::Duration::ZERO, std::time::Duration::ZERO),
        100,
    );
}

#[test]
fn digest_prepare_parses_session_and_ocr_options() -> Result<(), Box<dyn std::error::Error>> {
    let parsed = Cli::try_parse_from([
        "nemo",
        "digest",
        "prepare",
        "session-ref",
        "--ocr",
        "--ocr-languages",
        "fra+eng",
        "--exclude",
        "material-one",
        "--exclude",
        "material-two",
    ])?;
    let super::Command::Digest { command: super::DigestCommand::Prepare(args) } = parsed.command
    else {
        return Err("commande digest prepare attendue".into());
    };
    assert_eq!(args.session.as_deref(), Some("session-ref"));
    assert!(args.ocr);
    assert_eq!(args.ocr_languages.as_deref(), Some("fra+eng"));
    assert_eq!(args.excluded_materials, vec!["material-one", "material-two"]);
    Ok(())
}

#[test]
fn digest_run_parses_provider_and_packet_selection() -> Result<(), Box<dyn std::error::Error>> {
    let parsed = Cli::try_parse_from([
        "nemo",
        "digest",
        "run",
        "session-ref",
        "--provider",
        "claude",
        "--model",
        "claude-latest",
        "--detail-level",
        "concise",
        "--packet",
        "packet-ref",
        "--no-fallback",
        "--instructions",
        "Approfondis la comparaison.",
    ])?;
    let super::Command::Digest { command: super::DigestCommand::Run(args) } = parsed.command else {
        return Err("commande digest run attendue".into());
    };
    assert_eq!(args.session.as_deref(), Some("session-ref"));
    assert_eq!(args.provider.as_deref(), Some("claude"));
    assert_eq!(args.model.as_deref(), Some("claude-latest"));
    assert_eq!(args.detail_level.as_deref(), Some("concise"));
    assert_eq!(args.packet_reference.as_deref(), Some("packet-ref"));
    assert!(args.no_fallback);
    assert_eq!(args.instructions.as_deref(), Some("Approfondis la comparaison."));
    let mut defaults = nemo_config::DefaultsRegistry::default();
    defaults.set("digest.detail_level", "concise")?;
    assert_eq!(
        super::resolve_digest_detail_level(None, &defaults)?,
        nemo_app::DigestDetailLevel::Concise
    );
    assert_eq!(
        super::resolve_digest_detail_level(Some("standard"), &defaults)?,
        nemo_app::DigestDetailLevel::Standard
    );
    Ok(())
}

#[test]
fn digest_runs_list_and_resume_parse() -> Result<(), Box<dyn std::error::Error>> {
    let list = Cli::try_parse_from(["nemo", "digest", "runs", "list", "--limit", "12"])?;
    assert!(matches!(
        list.command,
        super::Command::Digest {
            command: super::DigestCommand::Runs {
                command: super::DigestRunsCommand::List { limit: 12 }
            }
        }
    ));
    let resume = Cli::try_parse_from(["nemo", "digest", "resume", "01a1b163fd385b86"])?;
    assert!(matches!(resume.command, super::Command::Digest {
            command: super::DigestCommand::Resume(super::DigestResumeArgs { run_reference, no_fallback: false })
        } if run_reference == "01a1b163fd385b86"));
    assert!(
        Cli::try_parse_from(["nemo", "digest", "resume", "01a1b163fd385b86", "--force"]).is_err()
    );
    // Décisions explicites de `digest run` face aux runs existants.
    let recompute = Cli::try_parse_from(["nemo", "digest", "run", "--recompute"])?;
    assert!(matches!(
        recompute.command,
        super::Command::Digest {
            command: super::DigestCommand::Run(super::DigestRunArgs {
                recompute: true,
                abandon: false,
                resume: None,
                ..
            })
        }
    ));
    let abandon = Cli::try_parse_from(["nemo", "digest", "run", "--abandon", "--provider", "p"])?;
    assert!(matches!(
        abandon.command,
        super::Command::Digest {
            command: super::DigestCommand::Run(super::DigestRunArgs { abandon: true, .. })
        }
    ));
    // L'enrichissement hors sources s'active explicitement.
    let enrich = Cli::try_parse_from(["nemo", "digest", "run", "--enrich"])?;
    assert!(matches!(
        enrich.command,
        super::Command::Digest {
            command: super::DigestCommand::Run(super::DigestRunArgs {
                enrich: true,
                no_enrich: false,
                ..
            })
        }
    ));
    let resume_run = Cli::try_parse_from(["nemo", "digest", "run", "--resume", "01a1b163"])?;
    assert!(matches!(resume_run.command, super::Command::Digest {
            command: super::DigestCommand::Run(super::DigestRunArgs { resume: Some(run), .. })
        } if run == "01a1b163"));
    for rejected in [
        &["nemo", "digest", "run", "--recompute", "--abandon"][..],
        &["nemo", "digest", "run", "--recompute", "--resume", "r"],
        &["nemo", "digest", "run", "--abandon", "--resume", "r"],
        &["nemo", "digest", "run", "--resume", "r", "--provider", "p"],
        &["nemo", "digest", "run", "--resume", "r", "--instructions", "x"],
        &["nemo", "digest", "run", "--enrich", "--no-enrich"],
        &["nemo", "digest", "run", "--resume", "r", "--enrich"],
    ] {
        assert!(Cli::try_parse_from(rejected).is_err(), "combinaison acceptée : {rejected:?}");
    }
    let primary_only =
        Cli::try_parse_from(["nemo", "digest", "resume", "01a1b163fd385b86", "--primary-only"])?;
    assert!(matches!(primary_only.command, super::Command::Digest {
            command: super::DigestCommand::Resume(super::DigestResumeArgs { run_reference, no_fallback: true, .. })
        } if run_reference == "01a1b163fd385b86"));
    Ok(())
}

#[test]
fn extract_parses_ocr_languages_and_output() -> Result<(), Box<dyn std::error::Error>> {
    let parsed = Cli::try_parse_from([
        "nemo",
        "extract",
        "pdf-ref",
        "--ocr",
        "--ocr-languages",
        "fra+eng",
        "--output",
        "/tmp/extraction.txt",
    ])?;
    let super::Command::Extract(args) = parsed.command else {
        return Err("commande extract attendue".into());
    };
    assert!(args.ocr);
    assert_eq!(args.ocr_languages.as_deref(), Some("fra+eng"));
    assert_eq!(args.output, Some(std::path::PathBuf::from("/tmp/extraction.txt")));
    Ok(())
}

#[test]
fn pdf_build_parses_profile_filters_and_detail_level() -> Result<(), Box<dyn std::error::Error>> {
    let parsed = Cli::try_parse_from([
        "nemo",
        "build",
        "session-ref",
        "--format",
        "pdf",
        "--profile",
        "exam",
        "--run",
        "digest-run-ref",
        "--include",
        "definition,formula",
        "--resource",
        "support.txt",
        "--resource",
        "notes.pdf",
        "--detail-level",
        "compact",
    ])?;
    let super::Command::Build { command, args } = parsed.command else {
        return Err("commande build attendue".into());
    };
    assert_eq!(args.session.as_deref(), Some("session-ref"));
    assert_eq!(args.run.as_deref(), Some("digest-run-ref"));
    assert!(matches!(args.format, super::PdfBuildFormat::Pdf));
    assert!(matches!(args.profile, super::PdfBuildProfile::Exam));
    assert_eq!(args.include.as_deref(), Some("definition,formula"));
    assert_eq!(args.exclude, None);
    assert_eq!(args.resources, vec!["support.txt", "notes.pdf"]);
    assert!(matches!(args.detail_level, super::PdfBuildDetailLevel::Compact));
    assert!(!args.open);
    assert!(command.is_none());
    Ok(())
}

#[test]
fn pdf_build_listing_commands_parse() -> Result<(), Box<dyn std::error::Error>> {
    let elements = Cli::try_parse_from(["nemo", "build", "list-elements", "session-ref"])?;
    assert!(matches!(
        elements.command,
        super::Command::Build {
            command: Some(super::PdfBuildCommand::ListElements {
                session: Some(session),
                ..
            }),
            ..
        } if session == "session-ref"
    ));
    let filtered = Cli::try_parse_from([
        "nemo",
        "build",
        "list-elements",
        "--profile",
        "exam",
        "--run",
        "digest-run-ref",
        "--include",
        "definition,formula",
        "--resource",
        "support.txt",
        "--detail-level",
        "compact",
    ])?;
    assert!(matches!(
        filtered.command,
        super::Command::Build {
            command: Some(super::PdfBuildCommand::ListElements {
                profile: Some(super::PdfBuildProfile::Exam),
                run: Some(run),
                include: Some(include),
                resources,
                detail_level: Some(super::PdfBuildDetailLevel::Compact),
                ..
            }),
            ..
        } if include == "definition,formula"
            && run == "digest-run-ref"
            && resources == vec!["support.txt"]
    ));
    let builds = Cli::try_parse_from(["nemo", "build", "list-builds", "--course", "course-ref"])?;
    assert!(matches!(
        builds.command,
        super::Command::Build {
            command: Some(super::PdfBuildCommand::ListBuilds { course }),
            ..
        } if course == "course-ref"
    ));
    Ok(())
}

#[test]
fn pdf_build_parses_explicit_open_option() -> Result<(), Box<dyn std::error::Error>> {
    let parsed = Cli::try_parse_from([
        "nemo",
        "build",
        "session-ref",
        "--format",
        "pdf",
        "--output",
        "support.pdf",
        "--open",
    ])?;
    let super::Command::Build { args, .. } = parsed.command else {
        return Err("commande build attendue".into());
    };
    assert!(args.open);
    assert_eq!(args.output, Some(std::path::PathBuf::from("support.pdf")));
    Ok(())
}

#[test]
fn pdf_build_parses_course_build_listing() -> Result<(), Box<dyn std::error::Error>> {
    let parsed = Cli::try_parse_from(["nemo", "build", "list-builds", "--course", "course-ref"])?;
    assert!(matches!(
        parsed.command,
        super::Command::Build {
            command: Some(super::PdfBuildCommand::ListBuilds { course }),
            ..
        } if course == "course-ref"
    ));
    Ok(())
}

#[test]
fn build_catalog_lists_outputs_by_course() -> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let app = nemo_app::NemoApp::initialize(directory.path().join("vault"), None)?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Cours avec builds", None)?;
    let course_id = course.id.to_string();
    let output = directory.path().join("cours.pdf");
    std::fs::write(&output, b"%PDF-1.7\n")?;
    let record = PdfBuildCatalogRecord {
        schema_version: 1,
        artifact_kind: "nemo_build".to_owned(),
        course_id: course_id.clone(),
        course_title: course.name,
        session_id: "session-id".to_owned(),
        session_title: "Séance 1".to_owned(),
        format: "pdf".to_owned(),
        output_path: output.canonicalize()?.display().to_string(),
        manifest_path: None,
        digest_run_reference: "run-ref".to_owned(),
        review_revision: 1,
        profile: "understanding".to_owned(),
        detail_level: "standard".to_owned(),
        generated_at: "2026-11-23T12:00:00+01:00".to_owned(),
    };
    let course_directory =
        std::path::PathBuf::from(super::PDF_BUILD_CATALOG_DIRECTORY).join(&course_id);
    app.vault().ensure_directory(&course_directory)?;
    app.vault()
        .write_atomic(course_directory.join("fixture.json"), &serde_json::to_vec(&record)?)?;

    let records = list_pdf_builds(&app, &course_id)?.records;
    assert_eq!(records, vec![record]);

    // Un enregistrement abîmé n'empêche pas de lister les autres : il est écarté et signalé.
    let course_absolute = app.vault().resolve_relative(&course_directory)?;
    std::fs::write(course_absolute.join("zz-garbage.json"), b"garbage")?;
    std::fs::write(course_absolute.join("zz-schema.json"), br#"{"schema_version":99}"#)?;
    #[cfg(unix)]
    std::os::unix::fs::symlink(
        course_absolute.join("fixture.json"),
        course_absolute.join("zz-link.json"),
    )?;
    let listing = list_pdf_builds(&app, &course_id)?;
    assert_eq!(listing.records, records);
    let skipped: Vec<_> = listing
        .skipped
        .iter()
        .filter_map(|path| path.file_name()?.to_str().map(str::to_owned))
        .collect();
    assert!(skipped.contains(&"zz-garbage.json".to_owned()), "{skipped:?}");
    assert!(skipped.contains(&"zz-schema.json".to_owned()), "{skipped:?}");
    #[cfg(unix)]
    assert!(skipped.contains(&"zz-link.json".to_owned()), "{skipped:?}");
    assert!(build_file_exists(&records[0].output_path)?);
    assert!(
        super::open_command(std::path::Path::new(&records[0].output_path))
            .starts_with("nemo open ")
    );
    Ok(())
}

#[test]
fn typst_build_parses_output_and_theme_file() -> Result<(), Box<dyn std::error::Error>> {
    let parsed = Cli::try_parse_from([
        "nemo",
        "build",
        "session-ref",
        "--format",
        "typst",
        "--output",
        "support.typ",
        "--theme-file",
        "theme.toml",
    ])?;
    let super::Command::Build { args, .. } = parsed.command else {
        return Err("commande build attendue".into());
    };
    assert!(matches!(args.format, super::PdfBuildFormat::Typst));
    assert_eq!(args.output, Some(std::path::PathBuf::from("support.typ")));
    assert_eq!(args.theme_file, Some(std::path::PathBuf::from("theme.toml")));
    assert!(!args.open);
    Ok(())
}

#[test]
fn pdf_build_and_theme_commands_parse() -> Result<(), Box<dyn std::error::Error>> {
    let parsed = Cli::try_parse_from([
        "nemo",
        "build",
        "session-ref",
        "--format",
        "pdf",
        "--theme",
        "academic",
        "--output",
        "support.pdf",
    ])?;
    let super::Command::Build { args, .. } = parsed.command else {
        return Err("commande build attendue".into());
    };
    assert_eq!(args.theme.as_deref(), Some("academic"));
    assert_eq!(args.output, Some(std::path::PathBuf::from("support.pdf")));
    let theme = |command: super::Command| match command {
        super::Command::Config {
            command:
                super::ConfigCommand::Pdf { command: super::PdfConfigCommand::Theme { command } },
        } => Some(command),
        _ => None,
    };
    let list = Cli::try_parse_from(["nemo", "config", "pdf", "theme", "list"])?;
    assert!(matches!(theme(list.command), Some(super::PdfThemeCommand::List)));
    let init = Cli::try_parse_from(["nemo", "config", "pdf", "theme", "init", "academic"])?;
    assert!(matches!(theme(init.command), Some(super::PdfThemeCommand::Init { .. })));
    let demo_builtin = Cli::try_parse_from(["nemo", "config", "pdf", "theme", "demo"])?;
    assert!(matches!(
        theme(demo_builtin.command),
        Some(super::PdfThemeCommand::Demo { name: None, output: None, open: false })
    ));
    let demo_custom = Cli::try_parse_from([
        "nemo",
        "config",
        "pdf",
        "theme",
        "demo",
        "academic",
        "--output",
        "preview.pdf",
        "--open",
    ])?;
    assert!(matches!(
        theme(demo_custom.command),
        Some(super::PdfThemeCommand::Demo { name: Some(name), output: Some(output), open: true })
            if name == "academic" && output == std::path::Path::new("preview.pdf")
    ));
    // L'ancienne forme reste reconnue, pour nommer la nouvelle.
    let moved = Cli::try_parse_from(["nemo", "pdf", "theme", "init", "academic"])?;
    assert!(matches!(
        moved.command,
        super::Command::Pdf(super::MovedArgs { args }) if args == ["theme", "init", "academic"]
    ));
    Ok(())
}

#[test]
fn pdf_theme_file_is_bounded_and_validated() -> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("theme.toml");
    let serialized = toml::to_string(&PdfTheme::default())?;
    std::fs::write(&path, &serialized)?;
    assert_eq!(super::read_pdf_theme_file(&path)?, PdfTheme::default());

    std::fs::write(&path, "[theme]\nname = 'bad'\nversion = 2\n")?;
    assert!(super::read_pdf_theme_file(&path).is_err());
    Ok(())
}

#[test]
fn digest_commands_allow_the_current_context_to_supply_the_session()
-> Result<(), Box<dyn std::error::Error>> {
    let prepare = Cli::try_parse_from(["nemo", "digest", "prepare"])?;
    assert!(matches!(
        prepare.command,
        super::Command::Digest {
            command: super::DigestCommand::Prepare(super::DigestPrepareArgs { session: None, .. })
        }
    ));
    let run = Cli::try_parse_from(["nemo", "digest", "run", "--provider", "local"])?;
    assert!(matches!(
        run.command,
        super::Command::Digest {
            command: super::DigestCommand::Run(super::DigestRunArgs { session: None, .. })
        }
    ));
    Ok(())
}

#[test]
fn defaults_and_context_commands_parse_separately() -> Result<(), Box<dyn std::error::Error>> {
    let set = Cli::try_parse_from([
        "nemo",
        "config",
        "defaults",
        "set",
        "digest.provider",
        "gemini-main",
    ])?;
    assert!(matches!(
        set.command,
        super::Command::Config {
            command: super::ConfigCommand::Defaults { command: super::DefaultsCommand::Set { .. } }
        }
    ));
    let clear_defaults = Cli::try_parse_from(["nemo", "config", "defaults", "reset"])?;
    assert!(matches!(
        clear_defaults.command,
        super::Command::Config {
            command: super::ConfigCommand::Defaults {
                command: super::DefaultsCommand::Reset { key: None }
            }
        }
    ));
    let list_defaults = Cli::try_parse_from(["nemo", "config", "defaults", "list"])?;
    assert!(matches!(
        list_defaults.command,
        super::Command::Config {
            command: super::ConfigCommand::Defaults { command: super::DefaultsCommand::List }
        }
    ));
    let show_context = Cli::try_parse_from(["nemo", "context", "show"])?;
    assert!(matches!(
        show_context.command,
        super::Command::Context { command: super::ContextCommand::Show(_) }
    ));
    let clear_context = Cli::try_parse_from(["nemo", "context", "clear"])?;
    assert!(matches!(
        clear_context.command,
        super::Command::Context { command: super::ContextCommand::Clear }
    ));
    let open_resource = Cli::try_parse_from(["nemo", "open", "short-resource-id"])?;
    assert!(matches!(
        open_resource.command,
        super::Command::Open { target } if target == "short-resource-id"
    ));
    Ok(())
}

#[test]
fn review_commands_parse_show_approve_reject_edit_and_adopt()
-> Result<(), Box<dyn std::error::Error>> {
    let show = Cli::try_parse_from(["nemo", "review", "01a1b163fd385b85"])?;
    let super::Command::Review(args) = show.command else {
        return Err("commande review attendue".into());
    };
    assert!(args.action.is_none());

    let approve = Cli::try_parse_from(["nemo", "review", "run-ref", "approve", "definition-1"])?;
    assert!(matches!(
        approve.command,
        super::Command::Review(super::ReviewArgs {
            action: Some(super::ReviewAction::Approve { .. }),
            ..
        })
    ));

    let reject = Cli::try_parse_from([
        "nemo",
        "review",
        "run-ref",
        "reject",
        "definition-1",
        "--reason",
        "non conforme",
    ])?;
    let super::Command::Review(super::ReviewArgs {
        action: Some(super::ReviewAction::Reject { reason, .. }),
        ..
    }) = reject.command
    else {
        return Err("commande review reject attendue".into());
    };
    assert_eq!(reason.as_deref(), Some("non conforme"));

    let edit = Cli::try_parse_from([
        "nemo",
        "review",
        "run-ref",
        "edit",
        "definition-1",
        "--content",
        "Texte corrigé",
    ])?;
    assert!(matches!(
        edit.command,
        super::Command::Review(super::ReviewArgs {
            action: Some(super::ReviewAction::Edit { .. }),
            ..
        })
    ));
    let formula_edit = Cli::try_parse_from([
        "nemo",
        "review",
        "run-ref",
        "edit",
        "formula-1",
        "--latex",
        r"\beta_0 + \beta_1 x",
        "--explanation",
        "Explication corrigée",
    ])?;
    assert!(matches!(
        formula_edit.command,
        super::Command::Review(super::ReviewArgs {
            action: Some(super::ReviewAction::Edit {
                content: None,
                latex: Some(_),
                explanation: Some(_),
                ..
            }),
            ..
        })
    ));

    let adopt = Cli::try_parse_from(["nemo", "review", "run-ref", "adopt"])?;
    assert!(matches!(
        adopt.command,
        super::Command::Review(super::ReviewArgs { action: Some(super::ReviewAction::Adopt), .. })
    ));
    Ok(())
}

#[test]
fn runs_diff_parses_automatic_and_explicit_base_references()
-> Result<(), Box<dyn std::error::Error>> {
    let automatic = Cli::try_parse_from(["nemo", "runs", "diff", "run-ref"])?;
    assert!(matches!(
        automatic.command,
        super::Command::Runs {
            command: super::RunsCommand::Diff { reference, against: None }
        } if reference == "run-ref"
    ));

    let explicit =
        Cli::try_parse_from(["nemo", "runs", "diff", "target-run", "--against", "base-run"])?;
    assert!(matches!(
        explicit.command,
        super::Command::Runs {
            command: super::RunsCommand::Diff { reference, against: Some(against) }
        } if reference == "target-run" && against == "base-run"
    ));

    let previous_alias =
        Cli::try_parse_from(["nemo", "runs", "diff", "target-run", "--previous", "base-run"])?;
    assert!(matches!(
        previous_alias.command,
        super::Command::Runs {
            command: super::RunsCommand::Diff { reference, against: Some(against) }
        } if reference == "target-run" && against == "base-run"
    ));
    Ok(())
}

#[test]
fn iterative_review_commands_parse_resume_pause_and_bulk_choice()
-> Result<(), Box<dyn std::error::Error>> {
    let start = super::Cli::try_parse_from([
        "nemo",
        "iter",
        "start",
        "topics",
        "--session",
        "session-ref",
    ])?;
    assert!(matches!(
        start.command,
        super::Command::Iter { command: Some(super::IterCommand::Start { .. }) }
    ));
    let pause = super::Cli::try_parse_from(["nemo", "iter", "pause"])?;
    assert!(matches!(
        pause.command,
        super::Command::Iter { command: Some(super::IterCommand::Pause) }
    ));
    let all = super::Cli::try_parse_from(["nemo", "iter", "all", "accept"])?;
    assert!(
        matches!(all.command, super::Command::Iter { command: Some(super::IterCommand::All { option }) } if option == "accept")
    );
    let digest = super::Cli::try_parse_from(["nemo", "iter", "start", "digest", "--run", "run-1"])?;
    assert!(
        matches!(digest.command, super::Command::Iter { command: Some(super::IterCommand::Start { kind, run: Some(run), .. }) } if kind == "digest" && run == "run-1")
    );
    let questions =
        super::Cli::try_parse_from(["nemo", "iter", "start", "questions", "--course", "ml"])?;
    assert!(
        matches!(questions.command, super::Command::Iter { command: Some(super::IterCommand::Start { kind, course: Some(course), session: None, run: None }) } if kind == "questions" && course == "ml")
    );
    let response =
        super::Cli::try_parse_from(["nemo", "iter", "respond", "item-1", "Explication utile"])?;
    assert!(
        matches!(response.command, super::Command::Iter { command: Some(super::IterCommand::Respond { item, text }) } if item == "item-1" && text == "Explication utile")
    );
    let history = super::Cli::try_parse_from(["nemo", "iter", "history", "--limit", "15"])?;
    assert!(matches!(
        history.command,
        super::Command::Iter { command: Some(super::IterCommand::History { limit: 15 }) }
    ));
    Ok(())
}

#[test]
fn question_commands_parse_crud_and_version_workflow() -> Result<(), Box<dyn std::error::Error>> {
    let generate = Cli::try_parse_from([
        "nemo",
        "questions",
        "generate",
        "--run",
        "run-ref",
        "--topic",
        "topic-ref",
        "--max-questions",
        "12",
        "--no-fallback",
    ])?;
    assert!(matches!(
        generate.command,
        super::Command::Questions {
            command: super::QuestionsCommand::Generate(super::QuestionGenerateArgs {
                run,
                topics,
                max_questions,
                no_fallback: true,
                ..
            })
        } if run == "run-ref" && topics == ["topic-ref"] && max_questions == Some(12)
    ));
    assert_eq!(
        super::effective_default_value(
            &nemo_config::DefaultsRegistry::default(),
            "question_generation.max_questions"
        )?,
        "50"
    );

    let new = Cli::try_parse_from([
        "nemo",
        "questions",
        "new",
        "--input",
        "question.json",
        "--course",
        "ml",
    ])?;
    assert!(matches!(new.command, super::Command::Questions {
            command: super::QuestionsCommand::New(super::QuestionCreateArgs { course: Some(course), .. })
        } if course == "ml"));
    let new_example = Cli::try_parse_from(["nemo", "questions", "new", "--example"])?;
    assert!(matches!(
        new_example.command,
        super::Command::Questions {
            command: super::QuestionsCommand::New(super::QuestionCreateArgs { example: true, .. })
        }
    ));

    let list =
        Cli::try_parse_from(["nemo", "questions", "list", "--state", "active", "--limit", "25"])?;
    assert!(matches!(list.command, super::Command::Questions {
            command: super::QuestionsCommand::List(super::QuestionListArgs { state: Some(state), limit: 25, .. })
        } if state == "active"));

    let show = Cli::try_parse_from(["nemo", "questions", "show", "question-ref"])?;
    assert!(
        matches!(show.command, super::Command::Questions { command: super::QuestionsCommand::Show { reference, .. } } if reference == "question-ref")
    );

    let revise = Cli::try_parse_from([
        "nemo",
        "questions",
        "revise",
        "question-ref",
        "--input",
        "revised.json",
    ])?;
    assert!(matches!(revise.command, super::Command::Questions {
            command: super::QuestionsCommand::Revise(super::QuestionReviseArgs {
                reference: Some(reference),
                ..
            })
        } if reference == "question-ref"));
    let revise_example = Cli::try_parse_from(["nemo", "questions", "revise", "--example"])?;
    assert!(matches!(
        revise_example.command,
        super::Command::Questions {
            command: super::QuestionsCommand::Revise(super::QuestionReviseArgs {
                example: true,
                reference: None,
                ..
            })
        }
    ));

    let archive = Cli::try_parse_from(["nemo", "questions", "archive", "question-ref", "--yes"])?;
    assert!(matches!(archive.command, super::Command::Questions {
            command: super::QuestionsCommand::Archive { references, .. }
        } if references == ["question-ref"]));
    Ok(())
}

#[test]
fn question_input_reader_validates_json_and_refuses_symlinks()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("question.json");
    let input = serde_json::json!({
        "question_type": "single_choice",
        "prompt": "Quelle option est correcte ?",
        "options": [
            {"key": "a", "text": "A", "is_correct": true},
            {"key": "b", "text": "B", "is_correct": false}
        ],
        "explanation": "La première option est correcte.",
        "topic_ids": ["00000000-0000-7000-8000-000000000001"],
        "evidence": [{
            "material_id": "00000000-0000-7000-8000-000000000002",
            "page_number": 1
        }]
    });
    std::fs::write(&path, serde_json::to_vec(&input)?)?;
    let payload = super::read_question_payload(&path)?;
    assert_eq!(payload.correct_option_ids, vec!["a"]);

    let oversized_path = directory.path().join("oversized-question.json");
    let oversized_len = usize::try_from(super::MAX_QUESTION_INPUT_BYTES + 1)?;
    std::fs::write(&oversized_path, vec![b' '; oversized_len])?;
    assert!(super::read_question_payload(&oversized_path).is_err());

    #[cfg(unix)]
    {
        let link = directory.path().join("question-link.json");
        std::os::unix::fs::symlink(&path, &link)?;
        assert!(super::read_question_payload(&link).is_err());
    }
    Ok(())
}

#[test]
fn question_examples_are_valid_for_every_supported_type() -> Result<(), Box<dyn std::error::Error>>
{
    let examples = super::question_input_examples();
    let items = examples["examples"].as_array().ok_or("examples must be an array")?;
    assert_eq!(items.len(), 3);
    for item in items {
        let input: super::QuestionInputFile = serde_json::from_value(item.clone())?;
        input.into_payload()?;
    }
    assert_eq!(
        examples["accepted_values"][0]["values"],
        serde_json::json!(["single_choice", "multi_select", "true_false"])
    );
    Ok(())
}

#[test]
fn open_target_resolves_resource_ids_and_existing_paths() -> Result<(), Box<dyn std::error::Error>>
{
    let directory = tempfile::tempdir()?;
    let vault_path = directory.path().join("vault");
    let app = nemo_app::NemoApp::initialize(&vault_path, None)?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Cours de test", None)?;
    let source_path = directory.path().join("support.txt");
    std::fs::write(&source_path, "contenu de test")?;
    let material =
        app.ingest_add(&source_path, "professor_material", Some(&course.id.short_ref()), None)?;

    let (resolved_short, short_id) =
        super::resolve_open_target(&material.material.id.short_ref(), Some(&vault_path))?;
    let (resolved_long, long_id) =
        super::resolve_open_target(&material.material.id.to_string(), Some(&vault_path))?;
    let (resolved_path, path_id) =
        super::resolve_open_target(&source_path.display().to_string(), Some(&vault_path))?;
    assert_eq!(resolved_short, app.vault().resolve_relative(&material.material.stored_path)?);
    assert_eq!(resolved_long, resolved_short);
    let expected_id = material.material.id.to_string();
    assert_eq!(short_id.as_deref(), Some(expected_id.as_str()));
    assert_eq!(long_id, short_id);
    assert_eq!(resolved_path, source_path);
    assert_eq!(path_id, None);
    Ok(())
}

#[test]
fn question_input_file_builds_derived_correct_option_ids() -> Result<(), Box<dyn std::error::Error>>
{
    let input = super::QuestionInputFile {
        question_type: QuestionType::SingleChoice,
        prompt: "Quelle option est correcte ?".to_owned(),
        options: vec![QuestionOption::new("a", "A", true)?, QuestionOption::new("b", "B", false)?],
        explanation: "La première option est correcte.".to_owned(),
        topic_ids: vec![TopicId::new()],
        evidence: vec![QuestionEvidence::new(MaterialId::new(), Some(1), None, None, None)?],
    };
    let payload = input.into_payload()?;
    assert_eq!(payload.correct_option_ids, vec!["a"]);
    assert!(payload.validate().is_ok());
    Ok(())
}

#[test]
fn topic_commands_parse_taxonomy_and_target_contracts() -> Result<(), Box<dyn std::error::Error>> {
    let new = Cli::try_parse_from([
        "nemo",
        "topics",
        "new",
        "Régularisation",
        "--course",
        "ml",
        "--alias",
        "penalty",
        "--alias",
        "regularization",
        "--description",
        "Contrôle de complexité",
    ])?;
    let super::Command::Topics { command: super::TopicsCommand::New(args) } = new.command else {
        return Err("topics new attendu".into());
    };
    assert_eq!(args.name, "Régularisation");
    assert_eq!(args.course.as_deref(), Some("ml"));
    assert_eq!(args.aliases, vec!["penalty", "regularization"]);

    let relate = Cli::try_parse_from([
        "nemo",
        "topics",
        "relate",
        "regularisation",
        "validation",
        "--kind",
        "related_to",
    ])?;
    let kind = match relate.command {
        super::Command::Topics { command: super::TopicsCommand::Relate { kind, .. } } => kind,
        _ => return Err("topics relate attendu".into()),
    };
    assert_eq!(kind, "related_to");

    let attach = Cli::try_parse_from([
        "nemo",
        "topics",
        "attach",
        "regularisation",
        "--session",
        "session-ref",
    ])?;
    assert!(matches!(
        attach.command,
        super::Command::Topics {
            command: super::TopicsCommand::Attach(super::TopicTargetArgs {
                session: Some(_),
                material: None,
                ..
            })
        }
    ));
    let detach = Cli::try_parse_from([
        "nemo",
        "topics",
        "detach",
        "regularisation",
        "--material",
        "material-ref",
    ])?;
    assert!(matches!(
        detach.command,
        super::Command::Topics {
            command: super::TopicsCommand::Detach(super::TopicTargetArgs {
                session: None,
                material: Some(_),
                ..
            })
        }
    ));
    let attach_from_context = Cli::try_parse_from(["nemo", "topics", "attach", "regularisation"])?;
    assert!(matches!(
        attach_from_context.command,
        super::Command::Topics {
            command: super::TopicsCommand::Attach(super::TopicTargetArgs {
                session: None,
                material: None,
                ..
            })
        }
    ));
    assert!(
        Cli::try_parse_from([
            "nemo",
            "topics",
            "attach",
            "regularisation",
            "--session",
            "s",
            "--material",
            "m"
        ])
        .is_err()
    );
    let suggest = Cli::try_parse_from([
        "nemo",
        "topics",
        "suggest",
        "session-ref",
        "--provider",
        "local",
        "--model",
        "gemma4:e2b",
    ])?;
    assert!(matches!(
        suggest.command,
        super::Command::Topics { command: super::TopicsCommand::Suggest { .. } }
    ));
    let suggest_from_context = Cli::try_parse_from(["nemo", "topics", "suggest"])?;
    assert!(matches!(
        suggest_from_context.command,
        super::Command::Topics { command: super::TopicsCommand::Suggest { session: None, .. } }
    ));
    let list = Cli::try_parse_from(["nemo", "topics", "suggestions", "--state", "pending"])?;
    assert!(matches!(
        list.command,
        super::Command::Topics { command: super::TopicsCommand::Suggestions { .. } }
    ));
    assert!(matches!(
        Cli::try_parse_from(["nemo", "topics", "accept", "suggestion-ref"])?.command,
        super::Command::Topics { command: super::TopicsCommand::Accept { .. } }
    ));
    assert!(matches!(
        Cli::try_parse_from(["nemo", "topics", "reject", "suggestion-ref"])?.command,
        super::Command::Topics { command: super::TopicsCommand::Reject { .. } }
    ));
    Ok(())
}

#[test]
fn transcript_show_parses_format_and_output_options() -> Result<(), Box<dyn std::error::Error>> {
    let parsed = Cli::try_parse_from([
        "nemo",
        "transcript",
        "show",
        "job-ref",
        "run-ref",
        "--format",
        "srt",
        "--output",
        "/tmp/course.srt",
        "--open",
    ])?;
    let super::Command::Transcript { command: super::TranscriptCommand::Show(args) } =
        parsed.command
    else {
        return Err("commande transcript show attendue".into());
    };
    assert!(matches!(args.format, super::TranscriptFormat::Srt));
    assert_eq!(args.output, Some(std::path::PathBuf::from("/tmp/course.srt")));
    assert!(args.open);
    Ok(())
}

#[test]
fn transcript_recover_parses_failed_job_reference() -> Result<(), Box<dyn std::error::Error>> {
    let parsed = Cli::try_parse_from(["nemo", "transcript", "recover", "01a2114cf979a0cc"])?;
    let super::Command::Transcript { command: super::TranscriptCommand::Recover(args) } =
        parsed.command
    else {
        return Err("commande transcript recover attendue".into());
    };
    assert_eq!(args.job_reference, "01a2114cf979a0cc");
    Ok(())
}

#[test]
fn transcript_export_formats_preserve_timestamps_and_clean_segment_lines() {
    let draft = nemo_app::TranscriptionEditDraft {
        job_reference: "job-ref".to_owned(),
        run_reference: "run-ref".to_owned(),
        run_id: "run-id".to_owned(),
        material_id: "material-id".to_owned(),
        transcript_path: "derived/transcripts/run/transcript.json".to_owned(),
        transcript_sha256: "a".repeat(64),
        parent_revision_id: None,
        detected_language: Some("fr".to_owned()),
        audio_duration_ms: Some(3_000),
        diagnostics: Vec::new(),
        segments: vec![nemo_app::TranscriptionSegmentEdit {
            start_ms: 1_250,
            end_ms: 2_480,
            text: "Bonjour\n tout le monde".to_owned(),
            speaker_label: Some("Professeur".to_owned()),
            confidence: Some(0.9),
        }],
    };
    let srt = match super::render_transcript(&draft, super::TranscriptFormat::Srt) {
        Ok(value) => value,
        Err(error) => panic!("format SRT valide attendu : {error}"),
    };
    assert!(srt.contains("00:00:01,250 --> 00:00:02,480"));
    assert!(srt.contains("[Professeur] Bonjour tout le monde"));

    let vtt = match super::render_transcript(&draft, super::TranscriptFormat::Vtt) {
        Ok(value) => value,
        Err(error) => panic!("format VTT valide attendu : {error}"),
    };
    assert!(vtt.starts_with("WEBVTT\n\n"));
    assert!(vtt.contains("00:00:01.250 --> 00:00:02.480"));

    let text = match super::render_transcript(&draft, super::TranscriptFormat::Text) {
        Ok(value) => value,
        Err(error) => panic!("format texte valide attendu : {error}"),
    };
    assert!(text.contains("Langue : fr"));
    assert!(text.contains("[00:00:01.250 → 00:00:02.480] [Professeur] Bonjour tout le monde"));
}

#[test]
fn transcript_export_refuses_to_overwrite_an_existing_file()
-> Result<(), Box<dyn std::error::Error>> {
    let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_nanos();
    let directory = std::env::temp_dir().join(format!("nemo-transcript-export-test-{nonce}"));
    std::fs::create_dir(&directory)?;
    let path = directory.join("transcript.txt");
    super::write_new_export(&path, b"premier export")?;
    let second = super::write_new_export(&path, b"ne doit pas remplacer le premier");
    let message = format!("{:#}", second.err().ok_or("second export refusé attendu")?);
    assert!(message.contains("existe déjà") && message.contains("--output"), "{message}");
    assert_eq!(std::fs::read(&path)?, b"premier export");
    let missing = directory.join("absent").join("t.txt");
    let message = format!("{:#}", super::write_new_export(&missing, b"x").err().ok_or("erreur")?);
    assert!(message.contains("n'existe pas") && message.contains("absent"), "{message}");
    assert!(!message.contains("os error"), "{message}");
    std::fs::remove_dir_all(directory)?;
    Ok(())
}

#[test]
fn export_open_error_names_the_fix_for_a_refused_write() {
    let denied = std::io::Error::from(std::io::ErrorKind::PermissionDenied);
    let message =
        format!("{:#}", super::export_open_error(Path::new("/lecture/seule/t.txt"), &denied, true));
    assert!(message.contains("pas le droit") && message.contains("/lecture/seule"), "{message}");
    assert!(message.contains("--output") && !message.contains("os error"), "{message}");
    let workspace = format!(
        "{:#}",
        super::export_open_error(Path::new("/coffre/travail/t.json"), &denied, false)
    );
    assert!(workspace.contains("nemo doctor") && !workspace.contains("--output"), "{workspace}");
    let missing = std::io::Error::from(std::io::ErrorKind::NotFound);
    let workspace = format!(
        "{:#}",
        super::export_open_error(Path::new("/coffre/travail/t.json"), &missing, false)
    );
    assert!(workspace.contains("nemo doctor") && !workspace.contains("--output"), "{workspace}");
}

#[test]
fn restore_command_requires_source_destination_and_parses_dry_run()
-> Result<(), Box<dyn std::error::Error>> {
    let dry_run = Cli::try_parse_from([
        "nemo",
        "restore",
        "/media/backup-snapshot",
        "--to",
        "/tmp/nemo-restored",
        "--dry-run",
    ])?;
    assert!(matches!(
        dry_run.command,
        super::Command::Restore(super::RestoreArgs { backup_path, destination, dry_run: true })
            if backup_path.as_path() == std::path::Path::new("/media/backup-snapshot")
                && destination.as_path() == std::path::Path::new("/tmp/nemo-restored")
    ));
    assert!(Cli::try_parse_from(["nemo", "restore", "/media/backup-snapshot"]).is_err());
    Ok(())
}

#[test]
fn backup_command_parses_creation_catalogue_and_targeted_verification()
-> Result<(), Box<dyn std::error::Error>> {
    let backup = Cli::try_parse_from([
        "nemo",
        "--vault",
        "/tmp/nemo-vault",
        "backup",
        "--exclude-media",
        "--verify",
    ])?;
    let super::Command::Backup(args) = backup.command else {
        return Err("commande backup attendue".into());
    };
    assert!(args.exclude_media);
    assert!(args.verify);
    assert!(args.command.is_none());

    let default_backup = Cli::try_parse_from(["nemo", "backup"])?;
    let super::Command::Backup(args) = default_backup.command else {
        return Err("commande backup attendue".into());
    };
    assert!(!args.exclude_media);
    assert!(!args.verify);
    assert!(args.command.is_none());

    let list = Cli::try_parse_from(["nemo", "backup", "list"])?;
    assert!(matches!(
        list.command,
        super::Command::Backup(super::BackupArgs { command: Some(super::BackupCommand::List), .. })
    ));

    let verify = Cli::try_parse_from(["nemo", "backup", "verify", "01a2b3c4"])?;
    assert!(matches!(
        verify.command,
        super::Command::Backup(super::BackupArgs {
            command: Some(super::BackupCommand::Verify { reference }),
            ..
        }) if reference == "01a2b3c4"
    ));
    Ok(())
}

#[test]
fn jobs_subcommands_parse_contract_options() -> Result<(), Box<dyn std::error::Error>> {
    let list = Cli::try_parse_from([
        "nemo",
        "--vault",
        "/tmp/nemo-vault",
        "jobs",
        "list",
        "--state",
        "failed",
        "--limit",
        "10",
    ])?;
    assert!(matches!(list.command, super::Command::Jobs { command: super::JobsCommand::List(_) }));

    let retry = Cli::try_parse_from(["nemo", "jobs", "retry", "01a1b163fd385b85"])?;
    assert!(matches!(
        retry.command,
        super::Command::Jobs { command: super::JobsCommand::Retry { .. } }
    ));

    let devices = Cli::try_parse_from(["nemo", "audio", "devices"])?;
    assert!(matches!(
        devices.command,
        super::Command::Audio { command: super::AudioCommand::Devices }
    ));

    let json_devices = Cli::try_parse_from(["nemo", "--json", "audio", "devices"])?;
    assert!(json_devices.json);
    assert!(matches!(
        json_devices.command,
        super::Command::Audio { command: super::AudioCommand::Devices }
    ));

    let inspect = Cli::try_parse_from(["nemo", "audio", "inspect", "01a1b163fd385b85"])?;
    assert!(matches!(
        inspect.command,
        super::Command::Audio { command: super::AudioCommand::Inspect { .. } }
    ));

    let normalize = Cli::try_parse_from(["nemo", "audio", "normalize", "01a1b163fd385b85"])?;
    assert!(matches!(
        normalize.command,
        super::Command::Audio { command: super::AudioCommand::Normalize { .. } }
    ));

    let play_original = Cli::try_parse_from(["nemo", "audio", "play", "01a1b163fd385b85"])?;
    assert!(matches!(
        play_original.command,
        super::Command::Audio { command: super::AudioCommand::Play { normalized: false, .. } }
    ));
    let play_normalized =
        Cli::try_parse_from(["nemo", "audio", "play", "01a1b163fd385b85", "--normalized"])?;
    assert!(matches!(
        play_normalized.command,
        super::Command::Audio { command: super::AudioCommand::Play { normalized: true, .. } }
    ));

    let transcribe = Cli::try_parse_from([
        "nemo",
        "transcribe",
        "01a1b163fd385b85",
        "--model",
        "small",
        "--language",
        "fr",
        "--threads",
        "4",
        "--prompt",
        "Cours de sécurité réseau",
        "--lexicon",
        "/tmp/nemo-lexicon.txt",
    ])?;
    let super::Command::Transcribe(args) = transcribe.command else {
        return Err("commande transcribe attendue".into());
    };
    assert_eq!(args.model.as_deref(), Some("small"));
    assert_eq!(args.engine, None);
    for (value, expected) in [
        ("local", super::AsrEngineArg::Local),
        ("remote", super::AsrEngineArg::Remote),
        ("faster-whisper", super::AsrEngineArg::FasterWhisper),
        ("whisper.cpp", super::AsrEngineArg::WhisperCpp),
    ] {
        let parsed = Cli::try_parse_from(["nemo", "transcribe", "a.m4a", "--engine", value])?;
        let super::Command::Transcribe(args) = parsed.command else {
            return Err("commande transcribe attendue".into());
        };
        assert_eq!(args.engine, Some(expected));
    }
    assert!(Cli::try_parse_from(["nemo", "transcribe", "a.m4a", "--engine", "gpu"]).is_err());
    assert_eq!(args.prompt.as_deref(), Some("Cours de sécurité réseau"));
    assert_eq!(args.lexicon, Some(std::path::PathBuf::from("/tmp/nemo-lexicon.txt")));

    let edit = Cli::try_parse_from([
        "nemo",
        "transcript",
        "edit",
        "01a1b163fd385b85",
        "01a1b163fd385b86",
        "--editor",
        "/usr/bin/nano",
    ])?;
    let super::Command::Transcript { command: super::TranscriptCommand::Edit(args) } = edit.command
    else {
        return Err("commande transcript edit attendue".into());
    };
    assert_eq!(args.reference, "01a1b163fd385b85");
    assert_eq!(args.legacy_run_reference.as_deref(), Some("01a1b163fd385b86"));
    assert_eq!(args.editor, Some(std::path::PathBuf::from("/usr/bin/nano")));
    assert!(args.editor_args.is_empty());
    assert!(!args.quarantine);
    let with_editor_args = Cli::try_parse_from([
        "nemo",
        "transcript",
        "edit",
        "01a1b163fd385b85",
        "--editor",
        "code",
        "--editor-arg=--wait",
        "--quarantine",
    ])?;
    let super::Command::Transcript { command: super::TranscriptCommand::Edit(args) } =
        with_editor_args.command
    else {
        return Err("commande transcript edit avec options d'éditeur attendue".into());
    };
    assert_eq!(args.editor_args, vec!["--wait".to_owned()]);
    assert!(args.quarantine);
    let path =
        Cli::try_parse_from(["nemo", "transcript", "path", "01a1b163fd385b85", "--quarantine"])?;
    assert!(matches!(
        path.command,
        super::Command::Transcript { command: super::TranscriptCommand::Path(_) }
    ));
    let validate = Cli::try_parse_from([
        "nemo",
        "transcript",
        "validate",
        "01a1b163fd385b85",
        "--document",
        "draft.json",
    ])?;
    assert!(matches!(
        validate.command,
        super::Command::Transcript { command: super::TranscriptCommand::Validate(_) }
    ));
    let reconcile = Cli::try_parse_from(["nemo", "transcript", "reconcile", "01a1b163fd385b85"])?;
    assert!(matches!(
        reconcile.command,
        super::Command::Transcript { command: super::TranscriptCommand::Reconcile(_) }
    ));
    let by_material = Cli::try_parse_from([
        "nemo",
        "transcript",
        "edit",
        "01a1b163fd385b85",
        "--editor",
        "/usr/bin/nano",
    ])?;
    let super::Command::Transcript { command: super::TranscriptCommand::Edit(args) } =
        by_material.command
    else {
        return Err("commande transcript edit par ressource attendue".into());
    };
    assert_eq!(args.reference, "01a1b163fd385b85");
    assert_eq!(args.legacy_run_reference, None);
    Ok(())
}

#[test]
fn export_and_import_commands_parse_scopes_targets_and_shortcut()
-> Result<(), Box<dyn std::error::Error>> {
    let export = Cli::try_parse_from([
        "nemo",
        "export",
        "course",
        "anglais",
        "--output",
        "/tmp/anglais.nemo-pack",
        "--compression",
        "fast",
        "--force",
    ])?;
    assert!(matches!(
        export.command,
        super::Command::Export(super::commands::ExportArgs {
            scope: super::commands::ExportScopeArg::Course,
            compression: super::commands::ExportCompressionArg::Fast,
            force: true,
            ..
        })
    ));
    let default =
        Cli::try_parse_from(["nemo", "export", "year", "2026-2027", "-o", "a.nemo-pack"])?;
    assert!(matches!(
        default.command,
        super::Command::Export(super::commands::ExportArgs {
            compression: super::commands::ExportCompressionArg::Maximum,
            force: false,
            ..
        })
    ));
    assert!(Cli::try_parse_from(["nemo", "export", "course", "anglais"]).is_err());
    assert!(Cli::try_parse_from(["nemo", "export", "topic", "x", "-o", "a"]).is_err());

    let plan = Cli::try_parse_from([
        "nemo",
        "import",
        "plan",
        "doc.nemo-pack",
        "--into-course",
        "anglais",
        "--into-session",
        "abcd1234",
    ])?;
    assert!(matches!(
        plan.command,
        super::Command::Import(super::commands::ImportArgs {
            command: Some(super::commands::ImportCommand::Plan {
                target: super::commands::ImportTargetArgs {
                    into_course: Some(_),
                    into_session: Some(_),
                    into_year: None,
                    ..
                },
                ..
            }),
            ..
        })
    ));
    let shortcut = Cli::try_parse_from([
        "nemo",
        "import",
        "annee.nemo-pack",
        "--into-year",
        "2026-2027",
        "--dry-run",
    ])?;
    let partial = Cli::try_parse_from([
        "nemo",
        "import",
        "annee.nemo-pack",
        "--only",
        "0190abcdef012345",
        "--only",
        "0190fedcba543210",
        "--into-course",
        "anglais",
    ])?;
    match partial.command {
        super::Command::Import(super::commands::ImportArgs { target, .. }) => {
            assert_eq!(target.input().only, vec!["0190abcdef012345", "0190fedcba543210"]);
        }
        _ => return Err("`nemo import --only` mal interprété".into()),
    }
    assert!(matches!(
        shortcut.command,
        super::Command::Import(super::commands::ImportArgs {
            command: None,
            package: Some(_),
            dry_run: true,
            keep_local: false,
            ..
        })
    ));
    let apply = Cli::try_parse_from(["nemo", "--yes", "import", "apply", "01a2", "--keep-local"])?;
    assert!(matches!(
        apply.command,
        super::Command::Import(super::commands::ImportArgs {
            command: Some(super::commands::ImportCommand::Apply { keep_local: true, .. }),
            ..
        })
    ));
    let encrypted =
        Cli::try_parse_from(["nemo", "export", "document", "x", "-o", "a.nemo-pack", "--encrypt"])?;
    assert!(matches!(
        encrypted.command,
        super::Command::Export(super::commands::ExportArgs {
            encrypt: true,
            passphrase_stdin: false,
            ..
        })
    ));
    let expect = Cli::try_parse_from([
        "nemo",
        "import",
        "a.nemo-pack",
        "--into-course",
        "anglais",
        "--expect",
        "ABCD-EFGH-JKMN-PQRS",
        "--passphrase-stdin",
    ])?;
    assert!(matches!(
        expect.command,
        super::Command::Import(super::commands::ImportArgs {
            access: super::commands::PackageAccessArgs { passphrase_stdin: true, expect: Some(_) },
            ..
        })
    ));
    for args in [
        vec!["nemo", "import", "verify", "a.nemo-pack", "--expect", "ABCD-EFGH-JKMN-PQRS"],
        vec!["nemo", "import", "plan", "a.nemo-pack", "--into-year", "y", "--passphrase-stdin"],
        vec!["nemo", "import", "list"],
        vec!["nemo", "import", "inspect", "a.nemo-pack"],
        vec!["nemo", "import", "verify", "a.nemo-pack"],
        vec!["nemo", "import", "abandon", "01a2"],
    ] {
        Cli::try_parse_from(args)?;
    }
    Ok(())
}

/// Diagnostic système vide : les tests ne lancent aucun outil du système.
fn no_system_checks() -> Vec<nemo_app::DoctorCheck> {
    Vec::new()
}

#[test]
fn retired_feature_provider_keys_migrate_to_capability_defaults()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = config_tempdir()?;
    let config_directory = directory.path();
    let store = super::provider_config_store_in(config_directory);
    let mut registry = ProviderRegistry::default();
    registry.upsert(ProviderProfile::new(
        "ollama-local".to_owned(),
        ProviderKind::Ollama,
        "qwen".to_owned(),
    ))?;
    let mut audio =
        ProviderProfile::new("gemini-audio".to_owned(), ProviderKind::Gemini, "flash".to_owned());
    audio.capabilities = vec![AiCapability::TextGeneration, AiCapability::Transcription];
    registry.upsert(audio)?;
    save_registry(&store, &registry)?;

    let defaults_path = config_directory.join("defaults.toml");
    let mut defaults = nemo_config::DefaultsRegistry::default();
    defaults.values.insert("digest.provider".to_owned(), "ollama-local".to_owned());
    defaults.values.insert("asr.remote.provider".to_owned(), "gemini-audio".to_owned());
    defaults.values.insert("compaction.provider".to_owned(), "gemini-audio".to_owned());
    defaults.values.insert("quiz.count".to_owned(), "7".to_owned());
    super::save_defaults(&defaults_path, &defaults)?;

    let notes = super::migrate_retired_provider_defaults(config_directory)?;
    assert_eq!(notes.len(), 3, "{notes:?}");
    let migrated = super::load_provider_registry(&store)?;
    assert_eq!(migrated.default_capabilities_of("ollama-local"), [AiCapability::TextGeneration]);
    assert_eq!(migrated.default_capabilities_of("gemini-audio"), [AiCapability::Transcription]);
    let remaining = super::load_defaults(&defaults_path)?;
    assert_eq!(remaining.values.len(), 1);
    assert_eq!(remaining.values.get("quiz.count").map(String::as_str), Some("7"));

    // Une seconde ouverture ne trouve plus rien à migrer.
    assert!(super::migrate_retired_provider_defaults(config_directory)?.is_empty());
    Ok(())
}

#[test]
fn a_customised_retired_audio_profile_is_kept_once_in_audio_profile()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = config_tempdir()?;
    let config_directory = directory.path();
    let defaults_path = config_directory.join("defaults.toml");
    let profile = |path: &std::path::Path| -> Result<Option<String>, Box<dyn std::error::Error>> {
        Ok(super::load_defaults(path)?.values.get("audio.profile").cloned())
    };

    // Rien de personnalisé : rien à reprendre, aucun fichier créé.
    let nothing = nemo_config::RetiredAudioProfile::default();
    assert!(super::migrate_retired_audio_profile_from(config_directory, &nothing)?.is_empty());
    assert!(!defaults_path.exists());

    // Un ancien nom de 0.5.2 est repris sous son nom actuel, une seule fois.
    let broadcast = nemo_config::RetiredAudioProfile {
        transcription: None,
        normalize: Some("broadcast".to_owned()),
    };
    let notes = super::migrate_retired_audio_profile_from(config_directory, &broadcast)?;
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert!(notes[0].contains("lecture-room") && notes[0].contains("cli.audio_enhancement"));
    assert_eq!(profile(&defaults_path)?.as_deref(), Some("lecture-room"));
    assert!(super::migrate_retired_audio_profile_from(config_directory, &broadcast)?.is_empty());

    // Un choix déjà présent n'est jamais remplacé.
    let minimal = nemo_config::RetiredAudioProfile {
        transcription: Some("passthrough".to_owned()),
        normalize: None,
    };
    assert!(super::migrate_retired_audio_profile_from(config_directory, &minimal)?.is_empty());
    assert_eq!(profile(&defaults_path)?.as_deref(), Some("lecture-room"));

    // Après un `defaults reset`, l'ancienne clé n'est pas reprise une seconde fois.
    std::fs::remove_file(&defaults_path)?;
    assert!(super::migrate_retired_audio_profile_from(config_directory, &broadcast)?.is_empty());
    assert_eq!(profile(&defaults_path)?, None);

    // Deux anciennes valeurs divergentes : la transcription l'emporte, la note
    // nomme l'autre.
    std::fs::remove_file(config_directory.join("audio-profile-migrated"))?;
    let conflict = nemo_config::RetiredAudioProfile {
        transcription: Some("passthrough".to_owned()),
        normalize: Some("lecture_room".to_owned()),
    };
    let notes = super::migrate_retired_audio_profile_from(config_directory, &conflict)?;
    assert_eq!(profile(&defaults_path)?.as_deref(), Some("minimal"));
    assert!(notes[0].contains("audio.normalization.enhancement"), "{notes:?}");
    assert!(notes[0].contains("`cli.audio_enhancement` valait `lecture_room`"), "{notes:?}");
    Ok(())
}

#[test]
fn an_unknown_retired_audio_profile_warns_every_time_until_it_is_corrected()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = config_tempdir()?;
    let config_directory = directory.path();
    let defaults_path = config_directory.join("defaults.toml");
    let unknown = nemo_config::RetiredAudioProfile {
        transcription: None,
        normalize: Some("nope".to_owned()),
    };
    for _ in 0..2 {
        let notes = super::migrate_retired_audio_profile_from(config_directory, &unknown)?;
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert!(notes[0].contains("inconnu") && notes[0].contains("set-profile"), "{notes:?}");
        assert!(!config_directory.join("audio-profile-migrated").exists());
        assert!(!defaults_path.exists());
    }
    // La valeur corrigée est encore reprise, une fois.
    let corrected = nemo_config::RetiredAudioProfile {
        transcription: None,
        normalize: Some("broadcast".to_owned()),
    };
    let notes = super::migrate_retired_audio_profile_from(config_directory, &corrected)?;
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert!(notes[0].contains("lecture-room"), "{notes:?}");
    assert_eq!(
        super::load_defaults(&defaults_path)?.values.get("audio.profile").map(String::as_str),
        Some("lecture-room")
    );
    assert!(config_directory.join("audio-profile-migrated").exists());
    Ok(())
}

#[test]
fn a_profile_chosen_before_the_retired_audio_profile_migration_is_never_replaced()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = config_tempdir()?;
    let config_directory = directory.path();
    let defaults_path = config_directory.join("defaults.toml");
    let marker = config_directory.join("audio-profile-migrated");

    // Choix fait avec `nemo config audio set-profile` avant toute reprise : aucun
    // marqueur n'existe encore, c'est la présence de la clé qui doit écarter la reprise.
    let mut defaults = DefaultsRegistry::default();
    defaults.set("audio.profile", "minimal")?;
    super::save_defaults(&defaults_path, &defaults)?;
    assert!(!marker.exists());

    let broadcast = nemo_config::RetiredAudioProfile {
        transcription: None,
        normalize: Some("broadcast".to_owned()),
    };
    let notes = super::migrate_retired_audio_profile_from(config_directory, &broadcast)?;
    assert!(notes.is_empty(), "{notes:?}");
    assert_eq!(
        super::load_defaults(&defaults_path)?.values.get("audio.profile").map(String::as_str),
        Some("minimal")
    );
    assert!(marker.exists());
    Ok(())
}

/// Dossier temporaire pour une configuration fournisseurs passée directement,
/// hors du dossier de configuration de l'utilisateur : son chemin ne doit
/// traverser aucun lien symbolique (sur macOS, `/var` pointe vers `/private/var`,
/// que la garde de répertoires de nemo-ai refuse à juste titre).
struct ConfigTempDir {
    _guard: tempfile::TempDir,
    path: std::path::PathBuf,
}

impl ConfigTempDir {
    fn path(&self) -> &std::path::Path {
        &self.path
    }
}

fn config_tempdir() -> std::io::Result<ConfigTempDir> {
    let guard = tempfile::tempdir()?;
    #[cfg(unix)]
    let path = guard.path().canonicalize()?;
    #[cfg(not(unix))]
    let path = guard.path().to_path_buf();
    Ok(ConfigTempDir { _guard: guard, path })
}

#[test]
fn provider_models_and_test_take_one_target_and_its_options()
-> Result<(), Box<dyn std::error::Error>> {
    let local = Cli::try_parse_from([
        "nemo",
        "config",
        "providers",
        "models",
        "--kind",
        "ollama",
        "--base-url",
        "http://127.0.0.1:11434",
        "--capability",
        "embeddings",
    ])?;
    assert!(matches!(
        local.command,
        super::Command::Config {
            command: super::ConfigCommand::Providers {
                command: super::ProviderConfigCommand::Models { capability: Some(_), .. }
            }
        }
    ));
    assert!(
        Cli::try_parse_from([
            "nemo",
            "config",
            "providers",
            "models",
            "--kind",
            "gemini",
            "--connection",
            "google",
        ])
        .is_err(),
        "une seule cible à la fois"
    );
    assert!(
        Cli::try_parse_from(["nemo", "config", "providers", "models", "--base-url", "http://x"])
            .is_err(),
        "--base-url n'a de sens qu'avec --kind"
    );
    let profile = Cli::try_parse_from(["nemo", "config", "providers", "test", "gemini-flash"])?;
    assert!(matches!(
        profile.command,
        super::Command::Config {
            command: super::ConfigCommand::Providers {
                command: super::ProviderConfigCommand::Test { id: Some(_), .. }
            }
        }
    ));
    let connection = Cli::try_parse_from([
        "nemo",
        "config",
        "providers",
        "test",
        "--connection",
        "google",
        "--model",
        "a",
        "--model",
        "b",
        "--capability",
        "decision",
        "--yes",
    ])?;
    assert!(matches!(
        connection.command,
        super::Command::Config {
            command: super::ConfigCommand::Providers {
                command: super::ProviderConfigCommand::Test { id: None, ref models, .. }
            }
        } if models.len() == 2
    ));
    assert!(
        Cli::try_parse_from([
            "nemo",
            "config",
            "providers",
            "test",
            "gemini-flash",
            "--connection",
            "google",
        ])
        .is_err(),
        "un profil fixe déjà la cible"
    );
    Ok(())
}

#[test]
fn provider_add_takes_its_kind_and_target_from_a_connection()
-> Result<(), Box<dyn std::error::Error>> {
    let attached = Cli::try_parse_from([
        "nemo",
        "config",
        "providers",
        "add",
        "gemini-flash",
        "--connection",
        "google",
        "--model",
        "gemini-flash",
    ])?;
    assert!(matches!(
        attached.command,
        super::Command::Config {
            command: super::ConfigCommand::Providers {
                command: super::ProviderConfigCommand::Add { kind: None, connection: Some(_), .. }
            }
        }
    ));
    for conflicting in [["--base-url", "https://x.example/v1"], ["--api-key-env", "OTHER_KEY"]] {
        let mut arguments = vec![
            "nemo",
            "config",
            "providers",
            "add",
            "gemini-flash",
            "--connection",
            "google",
            "--model",
            "gemini-flash",
        ];
        arguments.extend(conflicting);
        assert!(Cli::try_parse_from(arguments).is_err(), "la connexion fixe l'adresse et la clé");
    }
    assert!(
        Cli::try_parse_from(["nemo", "config", "providers", "add", "x", "--model", "m"]).is_err(),
        "sans connexion, --kind reste obligatoire"
    );
    let attach = Cli::try_parse_from([
        "nemo",
        "config",
        "providers",
        "connections",
        "attach",
        "google",
        "gemini-flash",
        "gemini-pro",
    ])?;
    assert!(matches!(
        attach.command,
        super::Command::Config {
            command: super::ConfigCommand::Providers {
                command: super::ProviderConfigCommand::Connections {
                    command: super::ProviderConnectionCommand::Attach { ref profiles, .. }
                }
            }
        } if profiles.len() == 2
    ));
    Ok(())
}

/// Découpe une commande citée par l'accueil comme le ferait un shell simple
/// (espaces, guillemets doubles) et remplace les emplacements `<…>`.
fn cited_command_arguments(command: &str) -> Vec<String> {
    let mut arguments = Vec::new();
    let mut current = String::new();
    let mut quoted = false;
    for character in command.chars() {
        match character {
            '"' => quoted = !quoted,
            ' ' if !quoted => {
                if !current.is_empty() {
                    arguments.push(std::mem::take(&mut current));
                }
            }
            _ => current.push(character),
        }
    }
    if !current.is_empty() {
        arguments.push(current);
    }
    arguments
        .into_iter()
        .map(|argument| match argument.as_str() {
            "<commande>" => "doctor".to_owned(),
            "<ref>" | "<run>" | "<document>" | "<fichier>" => "abc12345".to_owned(),
            _ => argument,
        })
        .collect()
}

fn assert_cited_command_exists(command: &str) -> Result<(), Box<dyn std::error::Error>> {
    let arguments = cited_command_arguments(command);
    match Cli::try_parse_from(&arguments) {
        Ok(_) => Ok(()),
        Err(error) if error.kind() == clap::error::ErrorKind::DisplayHelp => Ok(()),
        Err(error) => Err(format!("`{command}` n'existe pas dans la CLI : {error}").into()),
    }
}

#[test]
fn every_command_cited_by_the_guide_exists() -> Result<(), Box<dyn std::error::Error>> {
    let mut cited = 0;
    for page in nemo_onboarding::guide_pages() {
        for block in &page.blocks {
            if let nemo_onboarding::GuideBlock::Commands(commands) = block {
                for (command, _) in commands {
                    assert_cited_command_exists(command)?;
                    cited += 1;
                }
            }
        }
    }
    assert!(cited > 10);
    Ok(())
}

#[test]
fn a_named_tool_install_excludes_a_selection() {
    assert!(Cli::try_parse_from(["nemo", "deps", "tools", "install"]).is_err());
    assert!(Cli::try_parse_from(["nemo", "deps", "tools", "install", "typst", "--all"]).is_err());
}

#[test]
fn an_interruption_exits_130_without_being_an_error() {
    let interrupted = anyhow::Error::from(nemo_shutdown::Interrupted).context("téléchargements");
    assert_eq!(
        super::interruption_exit_code(&interrupted),
        Some(std::process::ExitCode::from(130))
    );
    assert_eq!(super::interruption_exit_code(&anyhow::anyhow!("échec réel")), None);
}

/// Remplace tout le registre, par la transaction du registre.
fn save_registry(store: &AiConfigStore, registry: &ProviderRegistry) -> anyhow::Result<()> {
    super::update_provider_registry(store, &mut ProviderRegistry::default(), |fresh| {
        *fresh = registry.clone();
        Ok(())
    })
}

#[test]
fn the_vault_question_explains_a_refused_path_and_asks_again()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let file = directory.path().join("fichier.txt");
    std::fs::write(&file, "pas un dossier")?;
    let good = directory.path().join("nouveau");
    let answers = format!("{}\n{}\n", file.display(), good.display());
    let mut script = crate::cli::prompter::Script::new(&answers);
    let choice = super::choose_vault(&mut script, "Emplacement du vault", None, false)?;
    assert_eq!(choice.path, good);
    assert!(!choice.has_config && !choice.allow_non_empty);
    let shown = script.shown();
    assert!(shown.contains("n'est pas un dossier"), "{shown}");
    assert!(shown.contains("corrige ou Ctrl+C pour arrêter"), "{shown}");
    assert!(!good.exists(), "rien n'est créé pendant la question");
    Ok(())
}

#[test]
fn declining_a_non_empty_folder_asks_for_another_path_and_writes_nothing()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let busy = directory.path().join("occupe");
    std::fs::create_dir(&busy)?;
    std::fs::write(busy.join("garde.txt"), "garde")?;
    let fresh = directory.path().join("libre");
    let answers = format!("{}\nnon\n{}\n", busy.display(), fresh.display());
    let mut script = crate::cli::prompter::Script::new(&answers);
    let choice = super::choose_vault(&mut script, "Emplacement du vault", None, false)?;
    assert_eq!(choice.path, fresh);
    assert_eq!(std::fs::read_dir(&busy)?.count(), 1, "le dossier refusé reste intact");

    let answers = format!("{}\noui\n", busy.display());
    let mut script = crate::cli::prompter::Script::new(&answers);
    let choice = super::choose_vault(&mut script, "Emplacement du vault", None, false)?;
    assert!(choice.allow_non_empty && !choice.has_config);
    Ok(())
}

#[test]
fn an_existing_vault_with_a_timezone_flag_is_refused_then_another_folder_is_asked()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let existing = directory.path().join("vault");
    drop(super::ensure_setup_vault(&existing, "Africa/Porto-Novo", false)?);
    let fresh = directory.path().join("autre");
    let answers = format!("{}\n{}\n", existing.display(), fresh.display());
    let mut script = crate::cli::prompter::Script::new(&answers);
    let choice = super::choose_vault(&mut script, "Emplacement du vault", None, true)?;
    assert_eq!(choice.path, fresh);
    let shown = script.shown();
    assert!(shown.contains("`--timezone` ne s'y applique pas"), "{shown}");
    assert!(shown.contains("corrige ou Ctrl+C pour arrêter"), "{shown}");

    // Sans `--timezone`, le vault existant est gardé tel quel.
    let answers = format!("{}\n", existing.display());
    let mut script = crate::cli::prompter::Script::new(&answers);
    assert!(super::choose_vault(&mut script, "Emplacement du vault", None, false)?.has_config);
    Ok(())
}

#[test]
fn a_restore_marker_is_refused_when_the_path_is_typed() -> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let marked = directory.path().join("restauration");
    std::fs::create_dir(&marked)?;
    std::fs::write(marked.join(".nemo-restore-in-progress"), "")?;
    let fresh = directory.path().join("libre");
    let answers = format!("{}\n{}\n", marked.display(), fresh.display());
    let mut script = crate::cli::prompter::Script::new(&answers);
    let choice = super::choose_vault(&mut script, "Emplacement du vault", None, false)?;
    assert_eq!(choice.path, fresh);
    assert!(script.shown().contains("restauration incomplète"), "{}", script.shown());
    Ok(())
}

#[test]
fn the_guided_vault_section_survives_a_bad_path_and_a_bad_timezone()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let file = directory.path().join("fichier.txt");
    std::fs::write(&file, "x")?;
    let vault = directory.path().join("vault");
    let config = directory.path().join("config");
    let mut session = super::SetupSession::new(config.clone(), None);
    let answers =
        format!("{}\n{}\nMars/Olympus\nAfrica/Porto-Novo\n", file.display(), vault.display());
    let mut script = crate::cli::prompter::Script::new(&answers);
    super::guided_vault_section(&mut script, &mut session, "Section 1/1")?;
    let shown = script.shown();
    assert!(shown.contains("n'est pas un dossier") && shown.contains("; corrige"), "{shown}");
    assert!(shown.contains("fuseau horaire IANA inconnu"), "{shown}");
    assert!(vault.join("nemo-vault.toml").exists());
    assert_eq!(
        session.vault_path.as_deref().map(nemo_fs::without_verbatim_prefix),
        Some(nemo_fs::without_verbatim_prefix(&vault.canonicalize()?))
    );
    Ok(())
}

#[test]
fn export_selection_errors_name_the_command_that_helps() {
    use crate::cli::handlers::with_export_hint;
    use nemo_export::ExportError;
    let unknown = with_export_hint(ExportError::UnknownCategory("foo".to_owned()).into());
    let text = format!("{unknown:#}");
    assert!(text.contains("catégorie inconnue : foo"), "{text}");
    assert!(text.contains("`nemo build list-elements`"), "{text}");
    let through_app = with_export_hint(
        nemo_app::AppError::Export(ExportError::CategoryUnavailable("exercise".to_owned())).into(),
    );
    assert!(format!("{through_app:#}").contains("`nemo build list-elements`"));
    let empty = with_export_hint(nemo_app::AppError::Export(ExportError::EmptySelection).into());
    let text = format!("{empty:#}");
    assert!(text.contains("`nemo review <run> approve <item-id>`"), "{text}");
    let other = with_export_hint(ExportError::DuplicateItemId("a".to_owned()).into());
    assert!(!format!("{other:#}").contains("nemo "));
}

#[test]
fn every_export_selection_error_says_which_case_and_what_to_do() {
    use crate::cli::handlers::with_export_hint;
    use nemo_export::ExportError;
    let cases: [(ExportError, &str, &str); 8] = [
        (
            ExportError::EmptyCategoryList,
            "liste de catégories est vide",
            "`nemo build list-elements`",
        ),
        (
            ExportError::MalformedCategoryList,
            "mal formée : un nom est vide",
            "`nemo build list-elements`",
        ),
        (ExportError::TooManyCategories, "trop longue (maximum 64)", "garde au plus 64 catégories"),
        (
            ExportError::DuplicateCategory("formula".to_owned()),
            "catégorie dupliquée : formula",
            "une seule fois",
        ),
        (
            ExportError::MutuallyExclusiveFilters,
            "mutuellement exclusifs",
            "garde une seule des deux options",
        ),
        (
            ExportError::TooManyItems,
            "maximum 500",
            "réduis la sélection avec `--include`, `--exclude`",
        ),
        (
            ExportError::InvalidMetadata("le titre du document est vide"),
            "le titre du document est vide",
            "`nemo session rename <session> <titre>`",
        ),
        (
            ExportError::EmptySelection,
            "aucun élément exportable",
            "`nemo review <run> approve <item-id>`",
        ),
    ];
    for (error, message, hint) in cases {
        let text = format!("{:#}", with_export_hint(error.into()));
        assert!(text.contains(message), "{text}");
        assert!(text.contains(hint), "{text}");
    }
}
