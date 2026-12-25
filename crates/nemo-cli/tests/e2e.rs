use std::{
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

use anyhow::{Context, Result, bail};
use serde_json::Value;

fn string_args(values: &[&str]) -> Vec<OsString> {
    values.iter().map(OsString::from).collect()
}

/// Bus de session introuvable : sous Linux, le binaire testé ne joint jamais le
/// trousseau de la machine, ni pour lire ni pour supprimer une vraie clé
/// `nemo`/`provider:<id>` quand un test change l'adresse d'un profil.
/// Aucune variable ne choisit le coffre de secrets : sous macOS et Windows le
/// binaire joindrait le vrai trousseau. Tout test qui ajoute, retire, rattache
/// ou rafraîchit un profil ou une connexion porte donc `#[cfg(target_os = "linux")]`
/// (`scripts/check-e2e-keyring-isolation.sh` le vérifie) ; ces cas restent
/// couverts sous macOS et Windows par les tests unitaires, qui utilisent un coffre
/// en mémoire.
const NO_SESSION_BUS: &str = "unix:path=/dev/null/nemo-tests-have-no-session-bus";

/// Binaire Nemo coupé du trousseau de la session.
fn nemo_binary() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_nemo"));
    command
        .env("DBUS_SESSION_BUS_ADDRESS", NO_SESSION_BUS)
        // Aucun test ne lit le réseau ni n'écrit le cache des mises à jour.
        .env("NEMO_NO_UPDATE_CHECK", "1")
        .env("NEMO_NO_ONBOARDING", "1")
        .env("NEMO_NO_NOTIFY", "1")
        .env_remove("NEMO_VAULT")
        .env_remove("RUST_LOG")
        .env_remove("NEMO_LOG_DIR");
    command
}

/// Commande Nemo dont configuration, données, caches et état restent dans le test.
fn isolated_nemo_command(config_home: &Path) -> Command {
    let mut command = nemo_binary();
    command
        .env("XDG_CONFIG_HOME", config_home)
        .env("HOME", config_home)
        .env("XDG_CACHE_HOME", config_home.join("cache"))
        .env("XDG_STATE_HOME", config_home.join("state"))
        .env("XDG_DATA_HOME", config_home.join("data"));
    // Sous Windows, les répertoires de l'utilisateur ne suivent pas HOME.
    #[cfg(windows)]
    command
        .env("USERPROFILE", config_home)
        .env("APPDATA", config_home)
        .env("LOCALAPPDATA", config_home);
    command
}

fn run_nemo(vault: &Path, config_home: &Path, args: Vec<OsString>) -> Result<Value> {
    run_nemo_with_input(vault, config_home, args, None)
}

/// Lance Nemo, avec éventuellement un texte sur son entrée standard.
fn run_nemo_with_input(
    vault: &Path,
    config_home: &Path,
    args: Vec<OsString>,
    input: Option<&str>,
) -> Result<Value> {
    use std::io::Write as _;
    let mut command_args =
        vec![OsString::from("--vault"), vault.as_os_str().to_owned(), OsString::from("--json")];
    command_args.extend(args);
    let mut child = isolated_nemo_command(config_home)
        .args(&command_args)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .context("lancement du binaire Nemo")?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(input.unwrap_or_default().as_bytes())
            .context("écriture de l'entrée standard")?;
    }
    let output: Output = child.wait_with_output().context("attente du binaire Nemo")?;
    if !output.status.success() {
        bail!(
            "`nemo {}` a échoué (code {}) : {}",
            command_args
                .iter()
                .skip(3)
                .map(|argument| argument.to_string_lossy())
                .collect::<Vec<_>>()
                .join(" "),
            output.status.code().unwrap_or(1),
            String::from_utf8_lossy(&output.stderr)
        );
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    if stderr.contains(" INFO operation") || stderr.contains(" DEBUG operation") {
        bail!(
            "les logs INFO/DEBUG ne doivent pas atteindre stderr sans option explicite : {stderr}"
        );
    }
    let envelope: Value = serde_json::from_slice(&output.stdout).with_context(|| {
        format!("sortie JSON Nemo invalide : {}", String::from_utf8_lossy(&output.stdout))
    })?;
    if !envelope.get("sections").is_some_and(Value::is_array)
        || !envelope.as_object().is_some_and(|fields| fields.contains_key("title"))
    {
        bail!("sortie JSON sans enveloppe PresentationModel : {envelope}");
    }
    envelope.get("data").cloned().context("sortie JSON PresentationModel sans données métier")
}

fn run_nemo_human(vault: &Path, config_home: &Path, args: Vec<OsString>) -> Result<String> {
    run_nemo_human_streams(vault, config_home, args).map(|(stdout, _stderr)| stdout)
}

/// Lance Nemo en mode humain et rend ses sorties standard et d'erreur.
fn run_nemo_human_streams(
    vault: &Path,
    config_home: &Path,
    args: Vec<OsString>,
) -> Result<(String, String)> {
    let mut command_args = vec![OsString::from("--vault"), vault.as_os_str().to_owned()];
    command_args.extend(args);
    let output = isolated_nemo_command(config_home)
        .args(&command_args)
        .output()
        .context("lancement du binaire Nemo en mode humain")?;
    if !output.status.success() {
        bail!(
            "`nemo {}` a échoué (code {}) : {}",
            command_args
                .iter()
                .skip(2)
                .map(|argument| argument.to_string_lossy())
                .collect::<Vec<_>>()
                .join(" "),
            output.status.code().unwrap_or(1),
            String::from_utf8_lossy(&output.stderr)
        );
    }
    Ok((
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    ))
}

fn required_string<'a>(value: &'a Value, field: &str) -> Result<&'a str> {
    value[field]
        .as_str()
        .with_context(|| format!("champ JSON `{field}` absent ou invalide dans {value}"))
}

#[test]
fn clap_help_and_argument_errors_use_the_shared_output_path() -> Result<()> {
    let home = tempfile::tempdir()?;
    let help = nemo_binary()
        .arg("--help")
        .env("HOME", home.path())
        .env("XDG_CACHE_HOME", home.path().join("cache"))
        .env("XDG_CONFIG_HOME", home.path().join("config"))
        .env("XDG_DATA_HOME", home.path().join("data"))
        .env("XDG_STATE_HOME", home.path().join("state"))
        .env_remove("RUST_LOG")
        .output()
        .context("affichage de l'aide Nemo")?;
    assert!(help.status.success());
    assert!(help.stderr.is_empty());
    let help_text = String::from_utf8_lossy(&help.stdout);
    assert!(help_text.starts_with("Nemo"));
    assert!(help_text.contains("Utilisation :"));

    let invalid = nemo_binary()
        .arg("--option-inconnue")
        .env("HOME", home.path())
        .env("XDG_CACHE_HOME", home.path().join("cache"))
        .env("XDG_CONFIG_HOME", home.path().join("config"))
        .env("XDG_DATA_HOME", home.path().join("data"))
        .env("XDG_STATE_HOME", home.path().join("state"))
        .env_remove("RUST_LOG")
        .output()
        .context("validation des arguments Nemo")?;
    assert!(!invalid.status.success());
    assert!(invalid.stdout.is_empty());
    let error_text = String::from_utf8_lossy(&invalid.stderr);
    assert!(error_text.contains("Arguments invalides"));
    assert!(error_text.contains("Utilisation :"));
    Ok(())
}

#[test]
fn cli_e2e_initializes_imports_searches_backs_up_and_restores() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let vault = workspace.path().join("vault");
    let restored_vault = workspace.path().join("restored-vault");
    let config_home = workspace.path().join("config");
    let source = workspace.path().join("lecture.txt");
    let source_text = "Nemo integration end to end search phrase for deterministic local testing.";
    fs::write(&source, source_text)?;

    let initialized = run_nemo(&vault, &config_home, string_args(&["init", "--timezone", "UTC"]))?;
    assert_eq!(required_string(&initialized, "status")?, "initialized");

    let year = run_nemo(&vault, &config_home, string_args(&["year", "new", "2026-2027"]))?;
    let year_id = required_string(&year, "id")?;
    let course =
        run_nemo(&vault, &config_home, string_args(&["course", "new", "Integration testing"]))?;
    let course_id = required_string(&course, "id")?;
    let session = run_nemo(
        &vault,
        &config_home,
        string_args(&[
            "session",
            "new",
            "--course",
            course_id,
            "--date",
            "2026-11-18",
            "--title",
            "E2E local workflow",
        ]),
    )?;
    let session_id = required_string(&session, "id")?;
    assert_eq!(session["course_id"], course_id);

    let mut ingest_args = string_args(&["ingest", "add"]);
    ingest_args.push(source.as_os_str().to_owned());
    ingest_args.extend(string_args(&["--source", "professor_material", "--session", session_id]));
    let ingested = run_nemo(&vault, &config_home, ingest_args)?;
    assert_eq!(ingested["material"]["source_kind"], "professor_material");
    assert_eq!(fs::read_to_string(source)?, source_text);
    let material_id = required_string(&ingested["material"], "id")?;
    let report_path = workspace.path().join("rapport-tp.txt");
    fs::write(&report_path, "Rapport du TP : observations et résultat mesuré.")?;
    let report = run_nemo(
        &vault,
        &config_home,
        vec![
            OsString::from("ingest"),
            OsString::from("add"),
            report_path.as_os_str().to_owned(),
            OsString::from("--source"),
            OsString::from("lab_report"),
            OsString::from("--session"),
            OsString::from(session_id),
        ],
    )?;
    assert_eq!(report["material"]["source_kind"], "lab_report");
    let report_id = required_string(&report["material"], "id")?;

    let search = run_nemo(
        &vault,
        &config_home,
        string_args(&["search", "integration deterministic", "--type", "content", "--limit", "5"]),
    )?;
    assert!(
        search["items"].as_array().is_some_and(|hits| !hits.is_empty()),
        "expected the imported text to be searchable: {search}"
    );
    let materials =
        run_nemo(&vault, &config_home, string_args(&["doc", "list", "--course", course_id]))?;
    assert_eq!(materials.as_array().map(Vec::len), Some(2));
    let current_session_filter =
        run_nemo(&vault, &config_home, string_args(&["doc", "list", "--session"]))?;
    assert_eq!(current_session_filter.as_array().map(Vec::len), Some(2));
    let current_course_filter =
        run_nemo(&vault, &config_home, string_args(&["doc", "list", "--course"]))?;
    assert_eq!(current_course_filter.as_array().map(Vec::len), Some(2));
    run_nemo(&vault, &config_home, string_args(&["context", "use", course_id]))?;
    let current_course_default = run_nemo(&vault, &config_home, string_args(&["doc", "list"]))?;
    assert_eq!(current_course_default.as_array().map(Vec::len), Some(2));
    assert!(
        run_nemo(&vault, &config_home, string_args(&["doc", "list", "--session"])).is_err(),
        "bare --session should fail if the current context has no session"
    );
    run_nemo(&vault, &config_home, string_args(&["context", "clear"]))?;
    assert!(
        run_nemo(&vault, &config_home, string_args(&["doc", "list"])).is_err(),
        "default list should fail when neither a session nor a course is current"
    );
    assert!(
        run_nemo(&vault, &config_home, string_args(&["doc", "list", "--course"])).is_err(),
        "bare --course should fail when no course is current"
    );
    let no_context_all = run_nemo(&vault, &config_home, string_args(&["doc", "list", "--all"]))?;
    assert_eq!(no_context_all.as_array().map(Vec::len), Some(2));
    run_nemo(&vault, &config_home, string_args(&["context", "use", session_id]))?;
    run_nemo(
        &vault,
        &config_home,
        string_args(&["doc", "unlink", report_id, "--session", session_id]),
    )?;
    let current_session_materials = run_nemo(&vault, &config_home, string_args(&["doc", "list"]))?;
    assert_eq!(current_session_materials.as_array().map(Vec::len), Some(1));
    assert!(
        current_session_materials
            .as_array()
            .is_some_and(|items| items.iter().all(|item| item["id"] != report_id)),
        "default list should only include resources linked to the current session"
    );
    let unlinked_materials =
        run_nemo(&vault, &config_home, string_args(&["doc", "list", "--all"]))?;
    let orphan = unlinked_materials
        .as_array()
        .and_then(|items| items.iter().find(|item| item["id"] == report_id))
        .with_context(|| {
            format!("unlinked document missing from full list: {unlinked_materials}")
        })?;
    assert_eq!(orphan["sessions"].as_array().map(Vec::len), Some(0));
    assert_eq!(required_string(orphan, "original_name")?, "rapport-tp.txt");
    assert!(!required_string(orphan, "stored_path")?.is_empty());
    assert!(required_string(orphan, "open_command")?.contains("nemo doc open"));
    let unlinked_human_list =
        run_nemo_human(&vault, &config_home, string_args(&["doc", "list", "--all"]))?;
    assert!(unlinked_human_list.contains("SHA-256"));
    assert!(unlinked_human_list.contains("nemo doc open"));
    assert!(unlinked_human_list.contains("document non lié"));

    run_nemo(
        &vault,
        &config_home,
        string_args(&["doc", "link", report_id, "--session", session_id]),
    )?;
    let relinked_materials =
        run_nemo(&vault, &config_home, string_args(&["doc", "list", "--course", course_id]))?;
    let relinked_report = relinked_materials
        .as_array()
        .and_then(|items| items.iter().find(|item| item["id"] == report_id))
        .with_context(|| {
            format!("relinked document missing from course list: {relinked_materials}")
        })?;
    assert_eq!(relinked_report["sessions"].as_array().map(Vec::len), Some(1));
    assert_eq!(relinked_report["sessions"][0]["id"], session_id);
    assert_eq!(relinked_report["sessions"][0]["title"], "E2E local workflow");

    let empty_archived_list = run_nemo(
        &vault,
        &config_home,
        string_args(&["doc", "list", "--archived", "--session", session_id]),
    )?;
    assert_eq!(empty_archived_list.as_array().map(Vec::len), Some(0));
    let empty_archived_human = run_nemo_human(
        &vault,
        &config_home,
        string_args(&["doc", "list", "--archived", "--session", session_id]),
    )?;
    assert!(empty_archived_human.contains("Aucune ressource archivée."));

    run_nemo(&vault, &config_home, string_args(&["--yes", "doc", "remove", report_id]))?;
    let archived_documents = run_nemo(
        &vault,
        &config_home,
        string_args(&["doc", "list", "--archived", "--session", session_id]),
    )?;
    assert_eq!(archived_documents.as_array().map(Vec::len), Some(1));
    let archived_report = &archived_documents[0];
    assert_eq!(archived_report["id"], report_id);
    assert!(required_string(archived_report, "archived_at")?.contains('T'));
    assert!(archived_report.get("open_command").is_none());
    assert_eq!(archived_report["sessions"].as_array().map(Vec::len), Some(1));
    let archived_human = run_nemo_human(
        &vault,
        &config_home,
        string_args(&["doc", "list", "--archived", "--session", session_id]),
    )?;
    assert!(archived_human.contains("Ressources archivées"));
    assert!(archived_human.contains("Archivée le"));
    assert!(archived_human.contains("nemo ingest add <fichier>"));

    let mut reactivate_args = string_args(&["ingest", "add"]);
    reactivate_args.push(report_path.as_os_str().to_owned());
    reactivate_args.extend(string_args(&["--source", "lab_report", "--session", session_id]));
    let reactivated = run_nemo(&vault, &config_home, reactivate_args)?;
    assert_eq!(required_string(&reactivated["material"], "id")?, report_id);
    let active_after_reactivation =
        run_nemo(&vault, &config_home, string_args(&["doc", "list", "--session", session_id]))?;
    assert!(active_after_reactivation.as_array().is_some_and(|items| {
        items.iter().any(|item| item["id"] == report_id && item.get("archived_at").is_none())
    }));

    let topic = run_nemo(
        &vault,
        &config_home,
        string_args(&["topics", "new", "Search workflows", "--course", course_id]),
    )?;
    let topic_id = required_string(&topic, "id")?;
    let question_input = workspace.path().join("question.json");
    fs::write(
        &question_input,
        serde_json::to_vec(&serde_json::json!({
            "question_type": "single_choice",
            "prompt": "Which artifact contains the indexed lesson text?",
            "options": [
                {"key": "a", "text": "The imported text resource", "is_correct": true},
                {"key": "b", "text": "The active SQLite database file", "is_correct": false},
            ],
            "explanation": "The resource is indexed while the database stores Nemo state.",
            "topic_ids": [topic_id],
            "evidence": [{
                "material_id": material_id,
                "page_number": 1,
                "start_ms": null,
                "end_ms": null,
                "quote_or_excerpt": "deterministic local testing",
            }],
        }))?,
    )?;
    let mut question_args = string_args(&["questions", "new", "--input"]);
    question_args.push(question_input.as_os_str().to_owned());
    question_args.extend(string_args(&["--course", course_id]));
    let created_question = run_nemo(&vault, &config_home, question_args)?;
    let question_id = required_string(&created_question["question"], "id")?;
    let review = run_nemo(
        &vault,
        &config_home,
        string_args(&["iter", "start", "questions", "--course", course_id]),
    )?;
    assert_eq!(review["state"], "in_progress");
    // Le titre de l'élément montre la référence de la version, celle que `iter choose` accepte.
    let item_ref = required_string(&review["items"][0], "item_ref")?;
    let title = required_string(&review["items"][0], "title")?;
    let short = format!("{}{}", &item_ref.replace('-', "")[..4], &item_ref.replace('-', "")[20..]);
    assert!(title.contains(&short), "{short} absent de {title}");
    run_nemo(&vault, &config_home, string_args(&["iter", "all", "approve"]))?;
    run_nemo(&vault, &config_home, string_args(&["iter", "confirm", "--yes"]))?;
    let active_questions = run_nemo(
        &vault,
        &config_home,
        string_args(&["questions", "list", "--course", course_id, "--state", "active"]),
    )?;
    assert_eq!(active_questions.as_array().map(Vec::len), Some(1));
    assert_eq!(active_questions[0]["question"]["id"], question_id);

    // Une fusion de notions ne doit pas rendre la question introuvable par la notion conservée.
    run_nemo(
        &vault,
        &config_home,
        string_args(&["topics", "new", "Kept workflows", "--course", course_id]),
    )?;
    run_nemo(
        &vault,
        &config_home,
        string_args(&["--yes", "topics", "merge", "Search workflows", "Kept workflows"]),
    )?;
    let by_kept_topic = run_nemo(
        &vault,
        &config_home,
        string_args(&[
            "quiz",
            "--course",
            course_id,
            "--topic",
            "Kept workflows",
            "--count",
            "1",
            "--answer",
            "a",
        ]),
    )?;
    assert_eq!(by_kept_topic["session"]["state"], "completed");
    assert_eq!(by_kept_topic["answers"].as_array().map(Vec::len), Some(1));

    let quiz = run_nemo(
        &vault,
        &config_home,
        string_args(&["quiz", "--course", course_id, "--count", "1", "--answer", "a"]),
    )?;
    assert_eq!(quiz["session"]["state"], "completed");
    assert_eq!(quiz["session"]["grade"]["correct_count"], 1);
    assert_eq!(quiz["answers"].as_array().map(Vec::len), Some(1));
    let quiz_session_id = required_string(&quiz["session"], "id")?;
    let human_sessions = run_nemo_human(
        &vault,
        &config_home,
        string_args(&["quiz", "sessions", "--course", course_id]),
    )?;
    assert!(human_sessions.contains("+"));
    assert!(human_sessions.contains("État"));
    assert!(human_sessions.contains("terminée"), "{human_sessions}");
    assert!(!human_sessions.contains("completed"), "{human_sessions}");
    assert!(!human_sessions.contains("+00:00"), "{human_sessions}");
    assert!(human_sessions.contains(" UTC"), "{human_sessions}");
    assert!(human_sessions.contains("100,00\u{a0}%"), "{human_sessions}");
    assert!(!human_sessions.contains("100.00"), "{human_sessions}");

    let backup = run_nemo(&vault, &config_home, string_args(&["backup", "--verify"]))?;
    let backup_path = PathBuf::from(required_string(&backup["backup"], "path")?);
    assert_eq!(backup["verification"]["database_present"], true);
    let human_backups = run_nemo_human(&vault, &config_home, string_args(&["backup", "list"]))?;
    assert!(human_backups.contains("Sauvegardes locales"));
    assert!(human_backups.contains("Manifest"));
    let backup_id = required_string(&backup["backup"], "backup_id")?;
    // La liste montre la référence courte, que `backup verify` accepte comme l'UUID complet.
    let short = short_reference(backup_id);
    assert!(human_backups.contains(&short), "{human_backups}");
    assert!(!human_backups.contains(backup_id), "{human_backups}");
    let verified = run_nemo(&vault, &config_home, string_args(&["backup", "verify", &short]))?;
    assert_eq!(verified["backup_id"], backup_id);
    let dry_run = run_nemo(
        &vault,
        &config_home,
        vec![
            OsString::from("restore"),
            backup_path.as_os_str().to_owned(),
            OsString::from("--to"),
            restored_vault.as_os_str().to_owned(),
            OsString::from("--dry-run"),
        ],
    )?;
    assert_eq!(dry_run["dry_run"], true);
    assert!(!restored_vault.exists(), "dry-run must not create the destination");

    let restored = run_nemo(
        &vault,
        &config_home,
        vec![
            OsString::from("restore"),
            backup_path.as_os_str().to_owned(),
            OsString::from("--to"),
            restored_vault.as_os_str().to_owned(),
        ],
    )?;
    assert_eq!(restored["dry_run"], false);
    let restored_search = run_nemo(
        &restored_vault,
        &config_home,
        string_args(&["search", "integration deterministic", "--type", "content", "--limit", "5"]),
    )?;
    assert!(
        restored_search["items"].as_array().is_some_and(|hits| !hits.is_empty()),
        "restored database and search index should remain usable: {restored_search}"
    );
    let restored_sessions = run_nemo(
        &restored_vault,
        &config_home,
        string_args(&["session", "list", "--course", course_id]),
    )?;
    assert_eq!(restored_sessions.as_array().map(Vec::len), Some(1));
    assert_eq!(restored_sessions[0]["id"], session_id);
    let restored_quizzes = run_nemo(
        &restored_vault,
        &config_home,
        string_args(&["quiz", "sessions", "--course", course_id]),
    )?;
    assert_eq!(restored_quizzes.as_array().map(Vec::len), Some(2));
    let restored_quiz = restored_quizzes
        .as_array()
        .and_then(|items| items.iter().find(|item| item["id"] == quiz_session_id))
        .context("la séance de quiz sauvegardée manque après restauration")?;
    assert_eq!(restored_quiz["state"], "completed");
    // Une réponse refusée avant la première n'est pas enregistrée et n'abandonne pas une
    // session déjà existante : la session créée par la commande est abandonnée, sans
    // laisser de session en cours que personne n'a voulue.
    let count_in_progress = || -> Result<usize> {
        let sessions = run_nemo(
            &vault,
            &config_home,
            string_args(&["quiz", "sessions", "--course", course_id]),
        )?;
        Ok(sessions
            .as_array()
            .map_or(0, |items| items.iter().filter(|item| item["state"] == "in_progress").count()))
    };
    let in_progress_before = count_in_progress()?;
    for (answers, expected) in [
        (vec!["--answer", "zz"], "clés acceptées"),
        (vec!["--answer", "a,b"], "une seule option peut être sélectionnée"),
        (vec!["--answer", "a,a"], "est répétée"),
        (vec!["--answer", "a", "--answer", "a"], "réponses fournies pour seulement 1"),
    ] {
        let mut args = vec!["quiz", "--course", course_id, "--count", "1"];
        args.extend(answers);
        let refused = run_nemo(&vault, &config_home, string_args(&args));
        let Err(refused) = refused else { bail!("{args:?} doit être refusé") };
        let message = format!("{refused:#}");
        assert!(message.contains(expected), "{message}");
        assert!(
            message.contains("question 1 / 1") || expected.starts_with("réponses"),
            "{message}"
        );
        assert!(message.contains("abandonnée"), "{message}");
        assert_eq!(count_in_progress()?, in_progress_before, "{message}");
    }
    assert_eq!(year_id.len(), 36);
    Ok(())
}

#[cfg(target_os = "linux")]
#[test]
fn cli_setup_creates_and_reopens_a_vault_and_configures_a_local_provider() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let vault = workspace.path().join("vault");
    let config_home = workspace.path().join("config");

    let initialized = run_nemo(
        &vault,
        &config_home,
        string_args(&["setup", "--timezone", "UTC", "--skip-provider"]),
    )?;
    assert_eq!(required_string(&initialized, "timezone")?, "UTC");
    assert!(!initialized["credential_stored_in_keyring"].as_bool().unwrap_or(true));
    let database_path = Path::new(required_string(&initialized, "database")?);
    assert!(
        database_path.ends_with(Path::new(".nemo").join("state.sqlite3")),
        "database must be stored under the vault metadata directory: {}",
        database_path.display()
    );

    let reopened = run_nemo(&vault, &config_home, string_args(&["setup", "--skip-provider"]))?;
    assert_eq!(required_string(&reopened, "timezone")?, "UTC");

    let configured = run_nemo(
        &vault,
        &config_home,
        string_args(&[
            "setup",
            "--provider",
            "ollama",
            "--model",
            "setup-smoke-model",
            "--default-provider",
        ]),
    )?;
    assert_eq!(required_string(&configured["provider"], "id")?, "ollama-main");
    assert_eq!(configured["default_providers"]["text_generation"], "ollama-main");

    let providers = run_nemo(&vault, &config_home, string_args(&["config", "providers", "list"]))?;
    assert_eq!(providers["default_providers"]["text_generation"], "ollama-main");
    assert!(providers.get("default_provider").is_none());
    assert_eq!(providers["providers"][0]["model"], "setup-smoke-model");
    assert_eq!(providers["providers"][0]["capabilities"][0], "text_generation");
    let capability_defaults =
        run_nemo(&vault, &config_home, string_args(&["config", "providers", "defaults", "show"]))?;
    assert!(capability_defaults.to_string().contains("ollama-main"));
    let defaults = run_nemo(&vault, &config_home, string_args(&["config", "defaults", "show"]))?;
    assert!(defaults["configured"].get("digest.provider").is_none());
    assert_eq!(defaults["effective"]["text_generation.provider"]["value"], "ollama-main");

    let doctor = run_nemo(&vault, &config_home, string_args(&["doctor"]))?;
    assert!(
        doctor["checks"].as_array().is_some_and(|checks| checks
            .iter()
            .any(|check| check["name"] == "sqlite_integrity" && check["status"] == "ok")),
        "doctor did not report SQLite integrity for the configured vault: {doctor}"
    );
    Ok(())
}

#[test]
fn cli_keeps_technical_logs_in_rotating_files_without_console_output() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let vault = workspace.path().join("vault");
    let config_home = workspace.path().join("config");

    let initialized = nemo_binary()
        .args(["--vault"])
        .arg(&vault)
        .args(["--json", "init", "--timezone", "UTC"])
        .env("XDG_CONFIG_HOME", &config_home)
        // Isolé du HOME réel : cache, état et notifications restent dans le test.
        .env("HOME", &config_home)
        .env("XDG_CACHE_HOME", config_home.join("cache"))
        .env("XDG_STATE_HOME", config_home.join("state"))
        .env("NEMO_NO_NOTIFY", "1")
        .env("XDG_DATA_HOME", config_home.join("data"))
        .env_remove("RUST_LOG")
        .env_remove("NEMO_LOG_DIR")
        .output()?;
    assert!(initialized.status.success(), "{}", String::from_utf8_lossy(&initialized.stderr));
    let _: Value = serde_json::from_slice(&initialized.stdout)?;

    let default_logs = nemo_binary()
        .args(["--vault"])
        .arg(&vault)
        .args(["--json", "backup", "--verify"])
        .env("XDG_CONFIG_HOME", &config_home)
        // Isolé du HOME réel : cache, état et notifications restent dans le test.
        .env("HOME", &config_home)
        .env("XDG_CACHE_HOME", config_home.join("cache"))
        .env("XDG_STATE_HOME", config_home.join("state"))
        .env("NEMO_NO_NOTIFY", "1")
        .env("XDG_DATA_HOME", config_home.join("data"))
        .env_remove("RUST_LOG")
        .env_remove("NEMO_LOG_DIR")
        .output()?;
    assert!(default_logs.status.success(), "{}", String::from_utf8_lossy(&default_logs.stderr));
    let _: Value = serde_json::from_slice(&default_logs.stdout)?;
    let default_stderr = String::from_utf8_lossy(&default_logs.stderr);
    assert!(!default_stderr.contains(" INFO operation"));
    assert!(!default_stderr.contains(" DEBUG operation"));

    let log_directory = vault.join(".nemo/logs");
    let log_file = fs::read_dir(&log_directory)?
        .filter_map(std::result::Result::ok)
        .map(|entry| entry.path())
        .find(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("nemo-") && name.ends_with(".log"))
        })
        .context("fichier journal quotidien absent dans .nemo/logs")?;
    // Sans option de verbosité, le fichier conserve le niveau WARN par défaut.
    // Les événements INFO de l'opération ne sont donc pas attendus ici.
    let default_log_contents = fs::read_to_string(&log_file)?;
    assert!(!default_log_contents.contains("démarrage de l'opération"));
    assert!(!default_log_contents.contains(" INFO operation"));
    assert!(!default_log_contents.contains(" DEBUG operation"));

    let json_info = nemo_binary()
        .args(["--vault"])
        .arg(&vault)
        .args(["--json", "--info", "backup", "--verify"])
        .env("XDG_CONFIG_HOME", &config_home)
        // Isolé du HOME réel : cache, état et notifications restent dans le test.
        .env("HOME", &config_home)
        .env("XDG_CACHE_HOME", config_home.join("cache"))
        .env("XDG_STATE_HOME", config_home.join("state"))
        .env("NEMO_NO_NOTIFY", "1")
        .env("XDG_DATA_HOME", config_home.join("data"))
        .env_remove("RUST_LOG")
        .env_remove("NEMO_LOG_DIR")
        .output()?;
    assert!(json_info.status.success(), "{}", String::from_utf8_lossy(&json_info.stderr));
    let _: Value = serde_json::from_slice(&json_info.stdout)?;
    assert!(!String::from_utf8_lossy(&json_info.stderr).contains(" INFO operation"));
    let json_info_log_contents = fs::read_to_string(&log_file)?;
    assert!(json_info_log_contents.contains("démarrage de l'opération"));

    let explicit_info = nemo_binary()
        .args(["--vault"])
        .arg(&vault)
        .args(["--info", "backup", "--verify"])
        .env("XDG_CONFIG_HOME", &config_home)
        // Isolé du HOME réel : cache, état et notifications restent dans le test.
        .env("HOME", &config_home)
        .env("XDG_CACHE_HOME", config_home.join("cache"))
        .env("XDG_STATE_HOME", config_home.join("state"))
        .env("NEMO_NO_NOTIFY", "1")
        .env("XDG_DATA_HOME", config_home.join("data"))
        .env_remove("RUST_LOG")
        .env_remove("NEMO_LOG_DIR")
        .output()?;
    assert!(explicit_info.status.success(), "{}", String::from_utf8_lossy(&explicit_info.stderr));
    assert!(String::from_utf8_lossy(&explicit_info.stdout).contains("Sauvegarde créée"));
    assert!(!String::from_utf8_lossy(&explicit_info.stderr).contains(" INFO operation"));
    let explicit_info_log_contents = fs::read_to_string(&log_file)?;
    assert!(explicit_info_log_contents.contains("démarrage de l'opération"));
    Ok(())
}

#[test]
fn doctor_reports_system_dependencies_before_vault_initialization() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let config_home = workspace.path().join("config");
    let data_home = workspace.path().join("data");

    // Le chemin par défaut n'existe pas : c'est le parcours réel d'une première
    // exécution après installation, avant `nemo setup` ou `nemo init`.
    let output = nemo_binary()
        .args(["--json", "doctor", "--full"])
        .env("XDG_CONFIG_HOME", &config_home)
        // Isolé du HOME réel : cache, état et notifications restent dans le test.
        .env("HOME", &config_home)
        .env("XDG_CACHE_HOME", config_home.join("cache"))
        .env("XDG_STATE_HOME", config_home.join("state"))
        .env("NEMO_NO_NOTIFY", "1")
        .env("XDG_DATA_HOME", &data_home)
        .env("XDG_CACHE_HOME", workspace.path().join("cache"))
        .env("HOME", workspace.path())
        .env("USERPROFILE", workspace.path())
        .env("APPDATA", &config_home)
        .env("LOCALAPPDATA", &data_home)
        .env("NEMO_LOG_DIR", workspace.path().join("logs"))
        .env_remove("RUST_LOG")
        .output()?;
    assert!(
        output.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let envelope: Value = serde_json::from_slice(&output.stdout)?;
    let report = envelope.get("data").context("doctor report data absent")?;
    let checks = report["checks"].as_array().context("doctor checks array absent")?;

    assert_eq!(
        report["full"].as_bool(),
        Some(true),
        "--full must remain effective without a vault"
    );
    assert!(
        checks
            .iter()
            .any(|check| { check["name"] == "vault" && check["status"] == "not_configured" }),
        "doctor must explain that the vault is not initialized: {report}"
    );
    assert!(
        checks.iter().any(|check| check["name"] == "ffmpeg"),
        "system dependency checks must run without a vault: {report}"
    );
    assert!(
        checks.iter().any(|check| check["name"] == "full_mode"),
        "--full informational check must be present without a vault: {report}"
    );
    assert!(
        !checks.iter().any(|check| check["name"] == "sqlite_integrity"),
        "vault-specific checks must be skipped when no vault exists: {report}"
    );
    assert!(!data_home.exists(), "doctor must not create a data directory or vault");

    // Un dossier de destination déjà créé mais sans configuration Nemo n'est
    // pas un vault invalide : il n'a simplement pas encore été initialisé.
    let empty_vault = workspace.path().join("empty-vault-directory");
    fs::create_dir_all(&empty_vault)?;
    let empty_output = nemo_binary()
        .args(["--vault"])
        .arg(&empty_vault)
        .args(["--json", "doctor"])
        .env("XDG_CONFIG_HOME", &config_home)
        // Isolé du HOME réel : cache, état et notifications restent dans le test.
        .env("HOME", &config_home)
        .env("XDG_CACHE_HOME", config_home.join("cache"))
        .env("XDG_STATE_HOME", config_home.join("state"))
        .env("NEMO_NO_NOTIFY", "1")
        .env("XDG_DATA_HOME", &data_home)
        .env("XDG_CACHE_HOME", workspace.path().join("cache"))
        .env("HOME", workspace.path())
        .env("USERPROFILE", workspace.path())
        .env("APPDATA", &config_home)
        .env("LOCALAPPDATA", &data_home)
        .env("NEMO_LOG_DIR", workspace.path().join("empty-vault-logs"))
        .env_remove("RUST_LOG")
        .output()?;
    assert!(empty_output.status.success(), "{}", String::from_utf8_lossy(&empty_output.stderr));
    let empty_envelope: Value = serde_json::from_slice(&empty_output.stdout)?;
    let empty_report = empty_envelope.get("data").context("empty vault report absent")?;
    assert!(empty_report["checks"].as_array().is_some_and(|checks| {
        checks.iter().any(|check| check["name"] == "vault" && check["status"] == "not_configured")
    }));
    assert!(!empty_vault.join("nemo-vault.toml").exists());
    assert!(!empty_vault.join(".nemo").exists());
    Ok(())
}

#[test]
fn doctor_reports_incomplete_vault_directories_as_errors() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let vault = workspace.path().join("incomplete-vault");
    let config_home = workspace.path().join("config");
    fs::create_dir_all(vault.join(".nemo"))?;

    let output = nemo_binary()
        .args(["--vault"])
        .arg(&vault)
        .args(["--json", "doctor"])
        .env("XDG_CONFIG_HOME", &config_home)
        // Isolé du HOME réel : cache, état et notifications restent dans le test.
        .env("HOME", &config_home)
        .env("XDG_CACHE_HOME", config_home.join("cache"))
        .env("XDG_STATE_HOME", config_home.join("state"))
        .env("NEMO_NO_NOTIFY", "1")
        .env("XDG_DATA_HOME", config_home.join("data"))
        .env("XDG_CACHE_HOME", workspace.path().join("cache"))
        .env("HOME", workspace.path())
        .env("USERPROFILE", workspace.path())
        .env("APPDATA", &config_home)
        .env("LOCALAPPDATA", config_home.join("data"))
        .env("NEMO_LOG_DIR", workspace.path().join("logs"))
        .env_remove("RUST_LOG")
        .output()?;

    assert!(!output.status.success(), "an incomplete vault must remain an error");
    let envelope: Value = serde_json::from_slice(&output.stdout)?;
    let report = envelope.get("data").context("doctor report data absent")?;
    let checks = report["checks"].as_array().context("doctor checks array absent")?;
    assert!(checks.iter().any(|check| {
        check["name"] == "vault"
            && check["status"] == "error"
            && check["detail"].as_str().is_some_and(|detail| detail.contains("vault incomplet"))
    }));
    assert!(
        checks.iter().any(|check| check["name"] == "ffmpeg"),
        "system dependency checks must continue after an incomplete vault: {report}"
    );
    Ok(())
}

#[test]
fn doctor_keeps_system_checks_when_vault_path_is_not_a_directory() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let vault_file = workspace.path().join("not-a-vault-directory");
    let config_home = workspace.path().join("config");
    fs::write(&vault_file, "not a directory")?;

    let output = nemo_binary()
        .args(["--vault"])
        .arg(&vault_file)
        .args(["--json", "doctor"])
        .env("XDG_CONFIG_HOME", &config_home)
        // Isolé du HOME réel : cache, état et notifications restent dans le test.
        .env("HOME", &config_home)
        .env("XDG_CACHE_HOME", config_home.join("cache"))
        .env("XDG_STATE_HOME", config_home.join("state"))
        .env("NEMO_NO_NOTIFY", "1")
        .env("XDG_DATA_HOME", config_home.join("data"))
        .env("XDG_CACHE_HOME", workspace.path().join("cache"))
        .env("HOME", workspace.path())
        .env("USERPROFILE", workspace.path())
        .env("APPDATA", &config_home)
        .env("LOCALAPPDATA", config_home.join("data"))
        .env("NEMO_LOG_DIR", workspace.path().join("logs"))
        .env_remove("RUST_LOG")
        .output()?;

    assert!(!output.status.success(), "a file cannot be used as a vault directory");
    let envelope: Value = serde_json::from_slice(&output.stdout)?;
    let report = envelope.get("data").context("doctor report data absent")?;
    let checks = report["checks"].as_array().context("doctor checks array absent")?;
    assert!(checks.iter().any(|check| {
        check["name"] == "vault"
            && check["status"] == "error"
            && check["detail"]
                .as_str()
                .is_some_and(|detail| detail.contains("n'est pas un dossier"))
    }));
    assert!(
        checks.iter().any(|check| check["name"] == "ffmpeg"),
        "system dependency checks must continue when the vault path is invalid: {report}"
    );
    Ok(())
}

#[test]
fn doctor_keeps_system_checks_when_an_existing_vault_is_invalid() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let vault = workspace.path().join("broken-vault");
    let config_home = workspace.path().join("config");
    fs::create_dir_all(&vault)?;
    fs::write(vault.join("nemo-vault.toml"), "schema_version = [invalid")?;

    let output = nemo_binary()
        .args(["--vault"])
        .arg(&vault)
        .args(["--json", "doctor"])
        .env("XDG_CONFIG_HOME", &config_home)
        // Isolé du HOME réel : cache, état et notifications restent dans le test.
        .env("HOME", &config_home)
        .env("XDG_CACHE_HOME", config_home.join("cache"))
        .env("XDG_STATE_HOME", config_home.join("state"))
        .env("NEMO_NO_NOTIFY", "1")
        .env("XDG_DATA_HOME", config_home.join("data"))
        .env("XDG_CACHE_HOME", workspace.path().join("cache"))
        .env("HOME", workspace.path())
        .env("USERPROFILE", workspace.path())
        .env("APPDATA", &config_home)
        .env("LOCALAPPDATA", config_home.join("data"))
        .env("NEMO_LOG_DIR", workspace.path().join("logs"))
        .env_remove("RUST_LOG")
        .output()?;

    assert!(!output.status.success(), "an existing invalid vault must remain an error");
    let envelope: Value = serde_json::from_slice(&output.stdout).with_context(|| {
        format!(
            "doctor must still emit its JSON report: {}",
            String::from_utf8_lossy(&output.stdout)
        )
    })?;
    let report = envelope.get("data").context("doctor report data absent")?;
    let checks = report["checks"].as_array().context("doctor checks array absent")?;

    assert!(
        checks.iter().any(|check| check["name"] == "vault" && check["status"] == "error"),
        "doctor must report the invalid vault: {report}"
    );
    assert!(
        checks.iter().any(|check| check["name"] == "ffmpeg"),
        "system dependency checks must continue after a vault error: {report}"
    );
    Ok(())
}

#[test]
fn cli_e2e_exports_a_course_and_imports_it_into_another_vault() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let source_vault = workspace.path().join("source");
    let target_vault = workspace.path().join("target");
    let config_home = workspace.path().join("config");
    let package = workspace.path().join("cours.nemo-pack");
    let text = workspace.path().join("support.txt");
    fs::write(&text, "Le present perfect associe have et le participe passé.")?;

    run_nemo(&source_vault, &config_home, string_args(&["init", "--timezone", "UTC"]))?;
    run_nemo(&source_vault, &config_home, string_args(&["year", "new", "2026-2027"]))?;
    let course = run_nemo(&source_vault, &config_home, string_args(&["course", "new", "Anglais"]))?;
    let course_id = required_string(&course, "id")?;
    let mut ingest = string_args(&["ingest", "add"]);
    ingest.push(text.as_os_str().to_owned());
    ingest.extend(string_args(&["--source", "professor_material", "--course", course_id]));
    run_nemo(&source_vault, &config_home, ingest)?;

    let mut export = string_args(&["export", "course", course_id, "--compression", "fast", "-o"]);
    export.push(package.as_os_str().to_owned());
    let exported = run_nemo(&source_vault, &config_home, export)?;
    assert_eq!(exported["records"]["course"], 1);
    assert_eq!(exported["records"]["material"], 1);

    run_nemo(&target_vault, &config_home, string_args(&["init", "--timezone", "UTC"]))?;
    run_nemo(&target_vault, &config_home, string_args(&["year", "new", "2025-2026"]))?;
    let mut verify = string_args(&["import", "verify"]);
    verify.push(package.as_os_str().to_owned());
    let verified = run_nemo(&target_vault, &config_home, verify)?;
    assert_eq!(verified["verified"], true);

    let mut dry_run = string_args(&["import"]);
    dry_run.push(package.as_os_str().to_owned());
    dry_run.extend(string_args(&["--into-year", "2025-2026", "--dry-run"]));
    let plan = run_nemo(&target_vault, &config_home, dry_run)?;
    assert_eq!(plan["state"], "planned");
    assert_eq!(plan["creates"]["course"], 1);
    let plan_id = required_string(&plan, "plan_id")?;

    let applied = run_nemo(
        &target_vault,
        &config_home,
        string_args(&["--yes", "import", "apply", &short_reference(plan_id)]),
    )?;
    assert_eq!(applied["files_written"], 2);
    let courses = run_nemo(
        &target_vault,
        &config_home,
        string_args(&["course", "list", "--year", "2025-2026"]),
    )?;
    assert!(courses.to_string().contains(course_id));
    let plans = run_nemo(&target_vault, &config_home, string_args(&["import", "list"]))?;
    assert_eq!(plans[0]["state"], "applied");
    let human_plans =
        run_nemo_human(&target_vault, &config_home, string_args(&["import", "list"]))?;
    assert!(human_plans.contains(&short_reference(plan_id)), "{human_plans}");
    assert!(!human_plans.contains(plan_id), "{human_plans}");

    // Package chiffré : phrase secrète sur l'entrée standard, code de contrôle vérifié.
    let encrypted = workspace.path().join("cours-chiffre.nemo-pack");
    let mut export = string_args(&[
        "export",
        "course",
        course_id,
        "--compression",
        "fast",
        "--passphrase-stdin",
        "-o",
    ]);
    export.push(encrypted.as_os_str().to_owned());
    let exported =
        run_nemo_with_input(&source_vault, &config_home, export, Some("phrase de test\n"))?;
    assert_eq!(exported["encrypted"], true);
    let code = required_string(&exported, "check_code")?;
    let mut inspect = string_args(&["import", "inspect"]);
    inspect.push(encrypted.as_os_str().to_owned());
    assert!(
        run_nemo(&target_vault, &config_home, inspect.clone()).is_err(),
        "phrase secrète exigée"
    );
    inspect.extend(string_args(&["--passphrase-stdin", "--expect", code]));
    let inspected =
        run_nemo_with_input(&target_vault, &config_home, inspect, Some("phrase de test\n"))?;
    assert_eq!(inspected["check_code_confirmed"], true);
    // Code collé depuis une messagerie : tirets insécables, espace de largeur nulle.
    let pasted = format!("{}\u{200b}", code.replace('-', "\u{2011}"));
    let mut inspect_pasted = string_args(&["import", "inspect"]);
    inspect_pasted.push(encrypted.as_os_str().to_owned());
    inspect_pasted.extend(string_args(&["--passphrase-stdin", "--expect", &pasted]));
    let inspected =
        run_nemo_with_input(&target_vault, &config_home, inspect_pasted, Some("phrase de test\n"))?;
    assert_eq!(inspected["check_code_confirmed"], true);
    let mut wrong = string_args(&["import", "verify"]);
    wrong.push(encrypted.as_os_str().to_owned());
    wrong.extend(string_args(&["--passphrase-stdin", "--expect", "0000-0000-0000-0000"]));
    assert!(
        run_nemo_with_input(&target_vault, &config_home, wrong, Some("phrase de test\n")).is_err()
    );
    Ok(())
}

/// Le contexte suit la dernière commande terminée avec succès sur un objet
/// désigné explicitement, quel que soit le contexte d'avant ; une résolution
/// implicite ou un échec ne le change pas.
#[test]
fn context_follows_the_last_successful_explicitly_targeted_command() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let vault = workspace.path().join("vault");
    let config_home = workspace.path().join("config");
    run_nemo(&vault, &config_home, string_args(&["init", "--timezone", "UTC"]))?;
    run_nemo(&vault, &config_home, string_args(&["year", "new", "2026-2027"]))?;

    // Deux cours, une séance et une ressource chacun (anglais / audit).
    let mut created = Vec::new();
    for (course_name, date) in [("Anglais", "2026-12-03"), ("Audit", "2026-12-05")] {
        let course = run_nemo(&vault, &config_home, string_args(&["course", "new", course_name]))?;
        let course_id = required_string(&course, "id")?.to_owned();
        let session = run_nemo(
            &vault,
            &config_home,
            string_args(&["session", "new", "--course", &course_id, "--date", date]),
        )?;
        let session_id = required_string(&session, "id")?.to_owned();
        let source = workspace.path().join(format!("{course_name}.txt"));
        fs::write(&source, format!("Support du cours {course_name}."))?;
        let mut ingest = string_args(&["ingest", "add"]);
        ingest.push(source.as_os_str().to_owned());
        ingest.extend(string_args(&["--source", "professor_material", "--session", &session_id]));
        let ingested = run_nemo(&vault, &config_home, ingest)?;
        let material_id = required_string(&ingested["material"], "id")?.to_owned();
        created.push((course_id, session_id, material_id));
    }
    let (english_course, english_session, english_material) = &created[0];
    let (_audit_course, audit_session, audit_material) = &created[1];
    let context = |vault: &Path| -> Result<Value> {
        Ok(run_nemo(vault, &config_home, string_args(&["context", "show"]))?["current_context"]
            .clone())
    };

    run_nemo(&vault, &config_home, string_args(&["context", "use", english_session]))?;
    assert_eq!(context(&vault)?["session_id"], english_session.as_str());

    // Une commande sur une ressource de l'autre cours bascule sur sa séance.
    run_nemo(&vault, &config_home, string_args(&["doc", "show", audit_material]))?;
    assert_eq!(context(&vault)?["session_id"], audit_session.as_str());

    // Une résolution implicite ne change rien.
    run_nemo(&vault, &config_home, string_args(&["doc", "list"]))?;
    assert_eq!(context(&vault)?["session_id"], audit_session.as_str());

    // Un échec ne change rien.
    assert!(
        run_nemo(&vault, &config_home, string_args(&["doc", "show", "ressource-inexistante"]))
            .is_err()
    );
    assert_eq!(context(&vault)?["session_id"], audit_session.as_str());

    // Un filtre de cours sélectionne le cours, sans séance arbitraire.
    run_nemo(&vault, &config_home, string_args(&["doc", "list", "--course", english_course]))?;
    let current = context(&vault)?;
    assert_eq!(current["course_id"], english_course.as_str());
    assert!(current["session_id"].is_null(), "{current}");

    // Une ressource liée à une seule séance sélectionne cette séance.
    run_nemo(&vault, &config_home, string_args(&["doc", "show", english_material]))?;
    assert_eq!(context(&vault)?["session_id"], english_session.as_str());

    // Désigner le cours de la séance courante garde cette séance.
    run_nemo(&vault, &config_home, string_args(&["doc", "list", "--course", english_course]))?;
    assert_eq!(context(&vault)?["session_id"], english_session.as_str());

    // Renommer par son nom sélectionne quand même le cours renommé.
    run_nemo(&vault, &config_home, string_args(&["context", "use", audit_session]))?;
    run_nemo(&vault, &config_home, string_args(&["course", "rename", "Anglais", "English"]))?;
    let current = context(&vault)?;
    assert_eq!(current["course_id"], english_course.as_str(), "{current}");

    // Sans --session, `doc unlink` prend la séance du contexte et ne le change pas ;
    // la ressource, liée à aucune séance ensuite, ne retire pas la séance courante.
    run_nemo(&vault, &config_home, string_args(&["context", "use", english_session]))?;
    run_nemo(&vault, &config_home, string_args(&["doc", "unlink", english_material]))?;
    assert_eq!(context(&vault)?["session_id"], english_session.as_str());
    run_nemo(&vault, &config_home, string_args(&["doc", "show", english_material]))?;
    assert_eq!(context(&vault)?["session_id"], english_session.as_str());
    Ok(())
}

/// `nemo context set` résout et vérifie toutes ses références avant d'écrire : une
/// référence en échec ou contradictoire ne change rien.
#[test]
fn context_set_checks_every_reference_before_changing_the_context() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let vault = workspace.path().join("vault");
    let config_home = workspace.path().join("config");
    run_nemo(&vault, &config_home, string_args(&["init", "--timezone", "UTC"]))?;
    run_nemo(&vault, &config_home, string_args(&["year", "new", "2025-2026"]))?;
    run_nemo(&vault, &config_home, string_args(&["year", "new", "2026-2027"]))?;
    run_nemo(
        &vault,
        &config_home,
        string_args(&["course", "new", "Algèbre", "--year", "2025-2026"]),
    )?;
    run_nemo(
        &vault,
        &config_home,
        string_args(&["course", "new", "CourseB", "--year", "2026-2027"]),
    )?;
    run_nemo(
        &vault,
        &config_home,
        string_args(&[
            "session",
            "new",
            "--course",
            "CourseB",
            "--date",
            "2026-12-03",
            "--title",
            "SB",
        ]),
    )?;
    let context = || -> Result<Value> {
        Ok(run_nemo(&vault, &config_home, string_args(&["context", "show"]))?["current_context"]
            .clone())
    };
    run_nemo(&vault, &config_home, string_args(&["context", "set", "--year", "2026-2027"]))?;
    let before = context()?;

    let failing: [&[&str]; 4] = [
        &["context", "set", "--year", "2025-2026", "--course", "introuvable"],
        &["context", "set", "--course", "SB"],
        &["context", "set", "--year", "2025-2026", "--course", "CourseB"],
        &["context", "set", "--course", "Algèbre", "--session", "SB"],
    ];
    for args in failing {
        let error = run_nemo_human(&vault, &config_home, string_args(args))
            .err()
            .context("la sélection doit être refusée")?;
        assert!(!error.to_string().is_empty());
        assert_eq!(context()?, before, "{args:?} a modifié le contexte");
    }

    run_nemo(
        &vault,
        &config_home,
        string_args(&[
            "context",
            "set",
            "--year",
            "2026-2027",
            "--course",
            "CourseB",
            "--session",
            "SB",
        ]),
    )?;
    let after = context()?;
    assert!(after["course_id"].is_string() && after["session_id"].is_string(), "{after}");
    Ok(())
}

/// Les relations se lisent (origine, type, cible), se retirent, comme les alias, et le
/// retrait d'une association reste possible dans un cours archivé.
#[test]
fn topic_relations_are_readable_and_removable_and_aliases_too() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let vault = workspace.path().join("vault");
    let config_home = workspace.path().join("config");
    run_nemo(&vault, &config_home, string_args(&["init", "--timezone", "UTC"]))?;
    run_nemo(&vault, &config_home, string_args(&["year", "new", "2025-2026"]))?;
    run_nemo(&vault, &config_home, string_args(&["course", "new", "Algèbre"]))?;
    run_nemo(
        &vault,
        &config_home,
        string_args(&[
            "session",
            "new",
            "--course",
            "Algèbre",
            "--date",
            "2026-01-05",
            "--title",
            "S1",
        ]),
    )?;
    run_nemo(&vault, &config_home, string_args(&["topics", "new", "Groupes", "--alias", "G"]))?;
    run_nemo(&vault, &config_home, string_args(&["topics", "new", "Anneaux"]))?;
    run_nemo(
        &vault,
        &config_home,
        string_args(&["topics", "relate", "Groupes", "Anneaux", "--kind", "prerequisite_of"]),
    )?;

    let table =
        run_nemo_human(&vault, &config_home, string_args(&["topics", "relations", "Groupes"]))?;
    for expected in ["Groupes", "est un prérequis de", "Anneaux", "manuelle"] {
        assert!(table.contains(expected), "{expected} absent de :\n{table}");
    }

    run_nemo(
        &vault,
        &config_home,
        string_args(&["topics", "unrelate", "Groupes", "Anneaux", "--kind", "prerequisite_of"]),
    )?;
    let relations =
        run_nemo(&vault, &config_home, string_args(&["topics", "relations", "Groupes"]))?;
    assert_eq!(relations.as_array().map(Vec::len), Some(0), "{relations}");
    assert!(
        run_nemo(
            &vault,
            &config_home,
            string_args(&["topics", "unrelate", "Groupes", "Anneaux", "--kind", "prerequisite_of"]),
        )
        .is_err()
    );

    let topic = run_nemo(
        &vault,
        &config_home,
        string_args(&["topics", "alias", "remove", "Groupes", "G"]),
    )?;
    assert_eq!(topic["aliases"].as_array().map(Vec::len), Some(0), "{topic}");

    run_nemo(
        &vault,
        &config_home,
        string_args(&["topics", "attach", "Groupes", "--session", "S1"]),
    )?;
    run_nemo(&vault, &config_home, string_args(&["course", "archive", "Algèbre"]))?;
    run_nemo(
        &vault,
        &config_home,
        string_args(&["topics", "detach", "Groupes", "--session", "S1"]),
    )?;
    Ok(())
}

#[test]
fn compare_commands_print_a_readable_table_and_keep_objects_in_json() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let vault = workspace.path().join("vault");
    let config_home = workspace.path().join("config");
    run_nemo(&vault, &config_home, string_args(&["init", "--timezone", "UTC"]))?;
    run_nemo(&vault, &config_home, string_args(&["year", "new", "2025-2026"]))?;
    run_nemo(&vault, &config_home, string_args(&["course", "new", "Algèbre"]))?;
    run_nemo(&vault, &config_home, string_args(&["topics", "new", "Groupes finis abéliens"]))?;
    run_nemo(
        &vault,
        &config_home,
        string_args(&["topics", "new", "Groupes finis abéliens commutatifs"]),
    )?;

    let table = run_nemo_human(&vault, &config_home, string_args(&["topics", "compare"]))?;
    for expected in ["Réf. A", "Réf. B", "Similarité", "75 %", "Groupes finis abéliens"] {
        assert!(table.contains(expected), "{expected} absent de :\n{table}");
    }
    assert!(!table.contains("left_id") && !table.contains("{\""), "{table}");

    let json = run_nemo(&vault, &config_home, string_args(&["topics", "compare"]))?;
    assert_eq!(json[0]["similarity_percent"], 75, "{json}");
    assert!(json[0]["left_label"].as_str().is_some_and(|label| label.starts_with("Groupes")));
    Ok(())
}

#[test]
fn commands_relying_on_the_context_announce_it_and_archiving_moves_it_up() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let vault = workspace.path().join("vault");
    let config_home = workspace.path().join("config");
    run_nemo(&vault, &config_home, string_args(&["init", "--timezone", "UTC"]))?;
    run_nemo(&vault, &config_home, string_args(&["year", "new", "2026-2027"]))?;
    let course = run_nemo(&vault, &config_home, string_args(&["course", "new", "Anglais"]))?;
    let course_id = required_string(&course, "id")?.to_owned();
    let session = run_nemo(
        &vault,
        &config_home,
        string_args(&["session", "new", "--course", &course_id, "--title", "Séance 1"]),
    )?;
    let session_id = required_string(&session, "id")?.to_owned();
    run_nemo(&vault, &config_home, string_args(&["context", "use", &course_id]))?;

    // `session list` sans filtre lit le cours courant : la ligne de contexte
    // l'annonce avec des noms lisibles.
    let (_stdout, stderr) =
        run_nemo_human_streams(&vault, &config_home, string_args(&["session", "list"]))?;
    assert!(stderr.contains("Contexte"), "{stderr}");
    assert!(stderr.contains("2026-2027 › Anglais"), "{stderr}");

    // Une référence explicite n'annonce pas le contexte.
    let (_stdout, stderr) = run_nemo_human_streams(
        &vault,
        &config_home,
        string_args(&["session", "list", "--course", &course_id]),
    )?;
    assert!(!stderr.contains("2026-2027 › Anglais"), "{stderr}");

    // Archiver la séance courante remonte le contexte à son cours, et le dit.
    run_nemo(&vault, &config_home, string_args(&["context", "use", &session_id]))?;
    let (_stdout, stderr) = run_nemo_human_streams(
        &vault,
        &config_home,
        string_args(&["session", "archive", &session_id]),
    )?;
    assert!(stderr.contains("Contexte mis à jour"), "{stderr}");
    let context = run_nemo(&vault, &config_home, string_args(&["context", "show"]))?;
    assert_eq!(context["current_context"]["course_id"], course_id.as_str());
    assert!(context["current_context"]["session_id"].is_null(), "{context}");
    Ok(())
}

#[test]
fn reference_commands_accept_a_list_and_report_each_item() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let vault = workspace.path().join("vault");
    let config_home = workspace.path().join("config");
    run_nemo(&vault, &config_home, string_args(&["init", "--timezone", "UTC"]))?;
    run_nemo(&vault, &config_home, string_args(&["year", "new", "2026-2027"]))?;
    let course = run_nemo(&vault, &config_home, string_args(&["course", "new", "Anglais"]))?;
    let course_id = required_string(&course, "id")?.to_owned();
    let mut sessions = Vec::new();
    for title in ["Séance 1", "Séance 2"] {
        let session = run_nemo(
            &vault,
            &config_home,
            string_args(&["session", "new", "--course", &course_id, "--title", title]),
        )?;
        sessions.push(required_string(&session, "id")?.to_owned());
    }
    let mut materials = Vec::new();
    for name in ["a", "b", "c"] {
        let source = workspace.path().join(format!("{name}.txt"));
        fs::write(&source, format!("Support {name}."))?;
        let mut ingest = string_args(&["ingest", "add"]);
        ingest.push(source.as_os_str().to_owned());
        ingest.extend(string_args(&["--source", "professor_material", "--session", &sessions[0]]));
        let ingested = run_nemo(&vault, &config_home, ingest)?;
        materials.push(required_string(&ingested["material"], "id")?.to_owned());
    }
    let (a, b, c) = (&materials[0], &materials[1], &materials[2]);

    // Un seul `doc link` pour trois ressources : un document JSON, un élément par
    // ressource ; la seule séance ciblée devient le contexte.
    let linked = run_nemo(
        &vault,
        &config_home,
        string_args(&["doc", "link", a, b, c, "--session", &sessions[1]]),
    )?;
    assert_eq!(linked["total"], 3, "{linked}");
    assert_eq!(linked["succeeded"], 3, "{linked}");
    assert_eq!(linked["items"][1]["reference"], b.as_str());
    assert_eq!(linked["items"][1]["status"], "succeeded");
    let context = run_nemo(&vault, &config_home, string_args(&["context", "show"]))?;
    assert_eq!(context["current_context"]["session_id"], sessions[1].as_str());

    // Une référence seule garde la sortie de la forme simple.
    let unlinked = run_nemo(
        &vault,
        &config_home,
        string_args(&["doc", "unlink", a, "--session", &sessions[1]]),
    )?;
    assert_eq!(unlinked["status"], "unlinked", "{unlinked}");

    // Un élément en échec n'arrête pas les suivants ; la commande échoue et le dit.
    let error = run_nemo(
        &vault,
        &config_home,
        string_args(&["--yes", "doc", "remove", b, "ressource-inexistante", c]),
    )
    .err()
    .context("un lot avec un élément en échec doit échouer")?;
    assert!(error.to_string().contains("1 sur 3 en échec"), "{error}");
    let listed = run_nemo(&vault, &config_home, string_args(&["doc", "list", "--all"]))?;
    let remaining = listed.to_string();
    assert!(!remaining.contains(b.as_str()) && !remaining.contains(c.as_str()), "{remaining}");
    assert!(remaining.contains(a.as_str()), "{remaining}");

    // Les doublons ne sont traités qu'une fois.
    let archived = run_nemo(
        &vault,
        &config_home,
        string_args(&["session", "archive", &sessions[0], &sessions[1], &sessions[0]]),
    )?;
    assert_eq!(archived["total"], 2, "{archived}");
    Ok(())
}

#[test]
fn the_local_engine_is_configurable_without_leaving_the_remote_default() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let vault = workspace.path().join("vault");
    let config_home = workspace.path().join("config");
    run_nemo(&vault, &config_home, string_args(&["init", "--timezone", "UTC"]))?;

    // Moteur par défaut local : il suit le moteur local choisi.
    let updated = run_nemo(
        &vault,
        &config_home,
        string_args(&["config", "asr", "local", "set-engine", "whisper.cpp"]),
    )?;
    assert_eq!(updated["local_engine"], "whisper.cpp", "{updated}");
    assert_eq!(updated["default_engine"], "whisper.cpp", "{updated}");
    let shown = run_nemo(&vault, &config_home, string_args(&["config", "asr", "local", "show"]))?;
    assert_eq!(shown["engine"], "whisper.cpp", "{shown}");

    // `remote` n'est pas un moteur local.
    assert!(
        run_nemo(
            &vault,
            &config_home,
            string_args(&["config", "asr", "local", "set-engine", "remote"]),
        )
        .is_err()
    );
    // La clé ne se règle pas par `config defaults set`.
    let refused = run_nemo(
        &vault,
        &config_home,
        string_args(&["config", "defaults", "set", "asr.local.engine", "faster-whisper"]),
    )
    .err()
    .context("asr.local.engine doit être refusée par config defaults")?;
    assert!(refused.to_string().contains("set-engine"), "{refused}");
    Ok(())
}

/// `course-profile set` dit tout de suite ce que deviendra le prompt du cours
/// avec le moteur et le set par défaut.
#[test]
fn a_course_prompt_says_whether_it_reaches_the_model() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let vault = workspace.path().join("vault");
    let config_home = workspace.path().join("config");
    run_nemo(&vault, &config_home, string_args(&["init", "--timezone", "UTC"]))?;
    run_nemo(&vault, &config_home, string_args(&["year", "new", "2026-2027"]))?;
    let course = run_nemo(&vault, &config_home, string_args(&["course", "new", "Réseaux"]))?;
    let course_id = required_string(&course, "id")?.to_owned();
    let set_prompt = |prompt: &str| -> Result<String> {
        let vault = vault.to_string_lossy();
        let output = run_nemo_raw(
            &config_home,
            &[
                "--vault",
                vault.as_ref(),
                "--json",
                "config",
                "asr",
                "course-profile",
                "set",
                &course_id,
                "--prompt",
                prompt,
            ],
        )?;
        if !output.status.success() {
            bail!("{}", String::from_utf8_lossy(&output.stderr));
        }
        Ok(String::from_utf8_lossy(&output.stderr).into_owned())
    };

    // faster-whisper et `standard` : la première fenêtre seulement.
    let note = set_prompt("Cours de réseaux")?;
    assert!(note.contains("30 premières secondes"), "{note}");
    assert!(!note.contains("Avertissement"), "{note}");

    // whisper.cpp et `standard` : le prompt reste sans effet, et c'est dit.
    run_nemo(
        &vault,
        &config_home,
        string_args(&["config", "asr", "local", "set-engine", "whisper.cpp"]),
    )?;
    let note = set_prompt("Cours de réseaux, routage")?;
    assert!(
        note.contains(
            "Avertissement : Le prompt et le lexique du cours ne sont pas transmis à whisper.cpp"
        ),
        "{note}"
    );
    assert!(note.contains("`standard`"), "{note}");
    Ok(())
}

#[test]
fn course_lifecycle_labels_and_documents_export_through_the_cli() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let vault = workspace.path().join("vault");
    let config_home = workspace.path().join("config");
    run_nemo(&vault, &config_home, string_args(&["init", "--timezone", "UTC"]))?;
    run_nemo(&vault, &config_home, string_args(&["year", "new", "2026-2027"]))?;
    let course = run_nemo(&vault, &config_home, string_args(&["course", "new", "Optique"]))?;
    let course_id = required_string(&course, "id")?.to_owned();
    let session = run_nemo(
        &vault,
        &config_home,
        string_args(&[
            "session",
            "new",
            "--course",
            &course_id,
            "--date",
            "2026-12-03",
            "--title",
            "Lentilles",
        ]),
    )?;
    let session_id = required_string(&session, "id")?.to_owned();
    let source = workspace.path().join("support.txt");
    fs::write(&source, "Les lentilles convergentes.")?;
    let mut ingest = string_args(&["ingest", "add"]);
    ingest.push(source.as_os_str().to_owned());
    ingest.extend(string_args(&["--source", "professor_material", "--session", &session_id]));
    run_nemo(&vault, &config_home, ingest)?;

    // Terminé : libellé lisible à l'écran, valeur stable en JSON.
    run_nemo(&vault, &config_home, string_args(&["course", "end", &course_id]))?;
    let human = run_nemo_human(&vault, &config_home, string_args(&["course", "list"]))?;
    assert!(human.contains("terminé"), "{human}");
    let listed = run_nemo(&vault, &config_home, string_args(&["course", "list"]))?;
    assert_eq!(listed[0]["status"], "ended", "{listed}");
    assert!(
        run_nemo(&vault, &config_home, string_args(&["session", "new", "--course", &course_id]))
            .is_err(),
        "aucune nouvelle séance dans un cours terminé"
    );

    // Séance archivée puis désarchivée, dans un cours remis en cours.
    run_nemo(&vault, &config_home, string_args(&["course", "reopen", &course_id]))?;
    run_nemo(&vault, &config_home, string_args(&["session", "archive", &session_id]))?;
    let restored =
        run_nemo(&vault, &config_home, string_args(&["session", "unarchive", &session_id]))?;
    assert_eq!(restored["status"], "sources_added", "{restored}");

    // Export des seuls documents, sous leur nom d'origine.
    let archive = workspace.path().join("optique.zip");
    let mut export = string_args(&["export", "course", &course_id, "--format", "zip", "--output"]);
    export.push(archive.as_os_str().to_owned());
    run_nemo(&vault, &config_home, export)?;
    let mut zip = zip::ZipArchive::new(fs::File::open(&archive)?)?;
    assert_eq!(zip.len(), 1);
    assert_eq!(zip.by_index(0)?.name()?, "2026-2027/Optique/2026-12-03 - Lentilles/support.txt");
    let mut encrypted =
        string_args(&["export", "course", &course_id, "--format", "zip", "--encrypt", "--output"]);
    encrypted.push(workspace.path().join("x.zip").into_os_string());
    assert!(run_nemo(&vault, &config_home, encrypted).is_err(), "--encrypt réservé au format pack");
    Ok(())
}

#[cfg(target_os = "linux")]
#[test]
fn provider_connections_share_a_target_and_keep_old_registries_readable() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let vault = workspace.path().join("vault");
    let config_home = workspace.path().join("config");
    let providers_file = config_home.join("nemo").join("ai").join("providers.toml");
    let nemo = |args: &[&str]| run_nemo(&vault, &config_home, string_args(args));

    nemo(&["config", "providers", "add", "solo", "--kind", "ollama", "--model", "solo-model"])?;
    let registry = fs::read_to_string(&providers_file)?;
    assert!(registry.contains("schema_version = 4"), "sans connexion, le registre reste v4");

    nemo(&[
        "config",
        "providers",
        "connections",
        "add",
        "local",
        "--kind",
        "ollama",
        "--base-url",
        "http://127.0.0.1:11500",
    ])?;
    nemo(&["config", "providers", "add", "qwen", "--connection", "local", "--model", "qwen-test"])?;
    nemo(&["config", "providers", "connections", "attach", "local", "solo"])?;
    assert!(fs::read_to_string(&providers_file)?.contains("schema_version = 5"));

    // Un service distant sans clé : la phrase d'aide dit où garder la clé.
    let remote =
        nemo(&["config", "providers", "connections", "add", "google", "--kind", "gemini"])?;
    assert_eq!(remote["status"], "connection_saved", "{remote}");
    let advice = remote["next_step_advice"].as_str().context("next_step_advice absent")?;
    assert!(advice.contains("variable") && !advice.contains("plutôt"), "{advice}");
    assert!(remote["retargeted_profiles"].is_array() && remote["credential_cleanup"].is_object());
    nemo(&["config", "providers", "connections", "remove", "google"])?;

    let listed = nemo(&["config", "providers", "connections", "list"])?;
    assert_eq!(listed["connections"][0]["connection"]["id"], "local");
    assert_eq!(listed["connections"][0]["profiles"], serde_json::json!(["solo", "qwen"]));

    // Les profils suivent la nouvelle adresse : sans session interactive, il faut --yes.
    let readdress = |yes: bool| {
        let mut args = if yes { vec!["--yes"] } else { Vec::new() };
        args.extend([
            "config",
            "providers",
            "connections",
            "add",
            "local",
            "--kind",
            "ollama",
            "--base-url",
            "http://127.0.0.1:11600",
        ]);
        nemo(&args)
    };
    let refused = readdress(false).err().context("--yes aurait dû être exigé")?.to_string();
    assert!(
        refused.contains("confirmation requise")
            && refused.contains("les profils `solo`, `qwen` la suivent"),
        "{refused}"
    );
    assert!(fs::read_to_string(&providers_file)?.contains("http://127.0.0.1:11500"));
    let moved = readdress(true)?;
    assert_eq!(moved["retargeted_profiles"], serde_json::json!(["solo", "qwen"]));
    let providers = nemo(&["config", "providers", "list"])?;
    for profile in providers["providers"].as_array().context("profils absents")? {
        assert_eq!(profile["base_url"], "http://127.0.0.1:11600");
        assert_eq!(profile["connection"], "local");
    }

    let in_use = nemo(&["config", "providers", "connections", "remove", "local"])
        .err()
        .context("une connexion utilisée ne se supprime pas")?
        .to_string();
    assert!(
        in_use.contains("`nemo config providers connections detach solo qwen`"),
        "le refus nomme la commande qui détache : {in_use}"
    );
    let retyped = nemo(&["config", "providers", "connections", "add", "local", "--kind", "openai"])
        .err()
        .context("le type d'une connexion utilisée ne change pas")?
        .to_string();
    assert!(retyped.contains("`nemo config providers connections detach solo qwen`"), "{retyped}");
    let unknown = nemo(&["config", "providers", "connections", "attach", "local", "nope"])
        .err()
        .context("un profil inconnu ne se rattache pas")?
        .to_string();
    assert!(unknown.contains("`nemo config providers list`"), "{unknown}");
    // Un profil nommé deux fois n'est détaché qu'une fois.
    nemo(&["config", "providers", "connections", "detach", "solo", "solo", "qwen"])?;
    nemo(&["config", "providers", "connections", "remove", "local"])?;
    let registry = fs::read_to_string(&providers_file)?;
    assert!(registry.contains("schema_version = 4"), "sans connexion, le registre revient en v4");
    assert!(registry.contains("http://127.0.0.1:11600"), "un profil détaché garde son adresse");
    Ok(())
}

/// Un profil dont le type n'exige aucune clé ne reçoit pas de conseil de variable
/// d'environnement, et un refresh qui ne lit rien rejoue la sélection d'origine.
#[cfg(target_os = "linux")]
#[test]
fn keyless_profiles_and_refresh_retry_use_the_right_words() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let vault = workspace.path().join("vault");
    let config_home = workspace.path().join("config");
    let nemo = |args: &[&str]| run_nemo(&vault, &config_home, string_args(args));
    for (id, port) in [("p1", "1"), ("p3", "1")] {
        let base_url = format!("http://127.0.0.1:{port}");
        nemo(&[
            "config",
            "providers",
            "add",
            id,
            "--kind",
            "ollama",
            "--base-url",
            &base_url,
            "--model",
            "m",
        ])?;
    }
    let status = run_nemo_human(
        &vault,
        &config_home,
        string_args(&["config", "providers", "credential-status", "p1"]),
    )?;
    assert!(status.contains("aucune clé requise pour ce type"), "{status}");
    assert!(!status.contains("--api-key-env"), "{status}");

    let failed =
        nemo(&["--yes", "config", "providers", "refresh", "--profile", "p1", "--profile", "p3"])
            .err()
            .context("aucun profil joignable")?
            .to_string();
    assert!(
        failed.contains("`nemo config providers refresh --profile p1 --profile p3`"),
        "{failed}"
    );
    assert!(failed.contains("`unreachable`"), "{failed}");
    Ok(())
}

/// `connections add` sur une connexion existante garde ce qu'il ne nomme pas ;
/// variable de clé et autorisation HTTP ne suivent pas vers une autre adresse.
#[cfg(target_os = "linux")]
#[test]
fn connections_add_keeps_omitted_fields_until_the_address_changes() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let vault = workspace.path().join("vault");
    let config_home = workspace.path().join("config");
    let add = |extra: &[&str]| {
        let mut args = vec![
            "config",
            "providers",
            "connections",
            "add",
            "relay",
            "--kind",
            "openai-compatible",
        ];
        args.extend_from_slice(extra);
        run_nemo(&vault, &config_home, string_args(&args))
    };

    add(&[
        "--base-url",
        "http://relay.home.arpa/v1",
        "--allow-insecure-http",
        "--api-key-env",
        "RELAY_KEY",
    ])?;
    let same = add(&[])?;
    assert_eq!(same["connection"]["base_url"], "http://relay.home.arpa/v1", "{same}");
    assert_eq!(same["connection"]["credential_env"], "RELAY_KEY", "{same}");
    assert_eq!(same["connection"]["allow_insecure_http"], true, "{same}");
    assert_eq!(same["dropped_target_settings"], Value::Null, "{same}");

    // Aucun profil ne la suit : pas de confirmation, mais rien n'est emporté.
    let moved = add(&["--base-url", "https://relay.example/v1"])?;
    assert_eq!(moved["connection"]["credential_env"], Value::Null, "{moved}");
    assert_ne!(moved["connection"]["allow_insecure_http"], true, "{moved}");
    assert_eq!(moved["dropped_target_settings"]["credential_env"], "RELAY_KEY", "{moved}");

    add(&["--api-key-env", "RELAY_KEY", "--allow-insecure-http"])?;
    let strict = add(&["--no-api-key-env", "--https-only"])?;
    assert_eq!(strict["connection"]["base_url"], "https://relay.example/v1", "{strict}");
    assert_eq!(strict["connection"]["credential_env"], Value::Null, "{strict}");
    assert_ne!(strict["connection"]["allow_insecure_http"], true, "{strict}");
    Ok(())
}

/// Sans aucun service de secrets (bus D-Bus introuvable), l'aperçu de
/// `remove-all-credentials` le dit et réussit, mais le retrait réel échoue : les
/// clés d'une session de bureau y restent peut-être, et les désinstalleurs
/// doivent s'arrêter avant de supprimer ce qui les nomme.
#[cfg(target_os = "linux")]
#[test]
fn remove_all_credentials_without_a_keyring_fails_closed() -> Result<()> {
    let config_home = tempfile::tempdir()?;
    let add = run_nemo_raw(
        config_home.path(),
        &["config", "providers", "add", "cloud", "--kind", "openai", "--model", "m"],
    )?;
    assert!(add.status.success(), "{}", String::from_utf8_lossy(&add.stderr));
    for (args, succeeds) in [
        (&["--json", "config", "providers", "remove-all-credentials", "--dry-run"][..], true),
        (
            &[
                "--json",
                "--yes",
                "--no-interactive",
                "config",
                "providers",
                "remove-all-credentials",
            ][..],
            false,
        ),
    ] {
        let output = run_nemo_raw(config_home.path(), args)?;
        assert_eq!(
            output.status.success(),
            succeeds,
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let envelope: Value = serde_json::from_slice(&output.stdout)?;
        assert_eq!(envelope["data"]["status"], "keyring_unavailable", "{envelope}");
        assert_eq!(envelope["data"]["removed"], serde_json::json!([]), "{envelope}");
    }
    Ok(())
}

/// Faux serveur Ollama : répond aux requêtes dans l'ordre donné, une par connexion.
#[cfg(target_os = "linux")]
fn spawn_fake_ollama(
    responses: Vec<String>,
) -> Result<(String, std::thread::JoinHandle<Vec<String>>)> {
    spawn_fake_server_with(responses.into_iter().map(|body| (200, body)).collect(), |_| {})
}

/// Serveur de test qui lance `before_reply(n)` avant de répondre à la requête `n` :
/// de quoi changer la configuration pendant qu'une commande attend le réseau.
/// Chaque réponse porte son statut HTTP.
#[cfg(target_os = "linux")]
fn spawn_fake_server_with(
    responses: Vec<(u16, String)>,
    mut before_reply: impl FnMut(usize) + Send + 'static,
) -> Result<(String, std::thread::JoinHandle<Vec<String>>)> {
    use std::io::{Read as _, Write as _};
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    let address = listener.local_addr()?;
    let handle = std::thread::spawn(move || {
        let mut requests = Vec::new();
        for (index, (status, body)) in responses.into_iter().enumerate() {
            let Ok((mut stream, _)) = listener.accept() else { break };
            let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(5)));
            let mut bytes = Vec::new();
            let mut buffer = [0_u8; 4096];
            loop {
                match stream.read(&mut buffer) {
                    Ok(0) | Err(_) => break,
                    Ok(read) => {
                        bytes.extend_from_slice(&buffer[..read]);
                        let text = String::from_utf8_lossy(&bytes);
                        let Some((head, rest)) = text.split_once("\r\n\r\n") else { continue };
                        let length = head
                            .lines()
                            .find_map(|line| {
                                let (name, value) = line.split_once(':')?;
                                name.eq_ignore_ascii_case("content-length")
                                    .then(|| value.trim().parse::<usize>().ok())
                                    .flatten()
                            })
                            .unwrap_or_default();
                        if rest.len() >= length {
                            break;
                        }
                    }
                }
            }
            requests.push(String::from_utf8_lossy(&bytes).into_owned());
            before_reply(index);
            let response = format!(
                "HTTP/1.1 {status} {}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                if status == 200 { "OK" } else { "Error" },
                body.len()
            );
            let _ = stream.write_all(response.as_bytes());
        }
        requests
    });
    Ok((format!("http://{address}"), handle))
}

/// Une liste qui annonce une suite sans dire où la lire est marquée incomplète,
/// avec sa raison, au lieu de passer pour complète.
#[cfg(target_os = "linux")]
#[test]
fn provider_models_marks_a_listing_announcing_more_as_incomplete() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let vault = workspace.path().join("vault");
    let config_home = workspace.path().join("config");
    let (base_url, server) = spawn_fake_ollama(vec![
        serde_json::json!({
            "data": [{ "id": "first.gguf" }, { "id": "second.gguf" }, { "id": "bad id" }],
            "has_more": true
        })
        .to_string(),
    ])?;
    let listed = run_nemo(
        &vault,
        &config_home,
        string_args(&[
            "config",
            "providers",
            "models",
            "--kind",
            "llama-cpp",
            "--base-url",
            &base_url,
        ]),
    )?;
    let requests = server.join().map_err(|_| anyhow::anyhow!("serveur de test interrompu"))?;
    assert_eq!(requests.len(), 1, "{requests:?}");
    assert_eq!(listed["total"], 2, "{listed}");
    assert_eq!(listed["truncated"], true, "{listed}");
    assert_eq!(listed["truncation"], "missing_cursor", "{listed}");
    assert_eq!(listed["ignored"], 1, "un identifiant qu'un profil refuserait est écarté");
    Ok(())
}

#[cfg(target_os = "linux")]
#[test]
fn provider_models_never_echoes_a_key_given_as_variable_name() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let config_home = workspace.path().join("config");
    let given = "ma-cle-collee-par-erreur-0123456789";
    let models = |variable: &str| {
        run_nemo_raw(
            &config_home,
            &[
                "--no-interactive",
                "config",
                "providers",
                "models",
                "--kind",
                "gemini",
                "--api-key-env",
                variable,
            ],
        )
    };
    let refused = models(given)?;
    assert!(!refused.status.success());
    let stderr = String::from_utf8_lossy(&refused.stderr);
    let stdout = String::from_utf8_lossy(&refused.stdout);
    assert!(stderr.contains("pas la clé elle-même"), "{stderr}");
    assert!(stderr.contains("--api-key-env GEMINI_API_KEY"), "{stderr}");
    assert!(!stderr.contains(given) && !stdout.contains(given), "{stderr}{stdout}");

    let missing = models("NEMO_E2E_KEY_NEVER_SET")?;
    assert!(!missing.status.success());
    let stderr = String::from_utf8_lossy(&missing.stderr);
    assert!(stderr.contains("`NEMO_E2E_KEY_NEVER_SET` est absente ou vide"), "{stderr}");
    Ok(())
}

#[cfg(target_os = "linux")]
#[test]
fn provider_models_lists_and_tests_a_local_server_without_saving_anything() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let vault = workspace.path().join("vault");
    let config_home = workspace.path().join("config");
    let nemo = |args: &[&str]| run_nemo(&vault, &config_home, string_args(args));

    let (base_url, server) = spawn_fake_ollama(vec![
        serde_json::json!({ "models": [{ "name": "qwen3:8b" }] }).to_string(),
        serde_json::json!({
            "capabilities": ["completion", "thinking"],
            "model_info": { "general.architecture": "qwen3", "qwen3.context_length": 40960 }
        })
        .to_string(),
        serde_json::json!({
            "model": "qwen3:8b",
            "message": { "role": "assistant", "content": "{\"ok\": true}" },
            "done": true,
            "done_reason": "stop",
            "prompt_eval_count": 30,
            "eval_count": 6
        })
        .to_string(),
    ])?;
    let listed =
        nemo(&["config", "providers", "models", "--kind", "ollama", "--base-url", &base_url])?;
    assert_eq!(listed["models"][0]["id"], "qwen3:8b");
    assert_eq!(listed["models"][0]["context_tokens"], 40960);
    assert_eq!(listed["models"][0]["capabilities"]["text_generation"], "stated");
    assert_eq!(listed["support"]["probe_cost"], "local_compute");

    // Serveur local : sans coût, le test n'exige pas --yes.
    let tested = nemo(&[
        "config",
        "providers",
        "test",
        "--kind",
        "ollama",
        "--base-url",
        &base_url,
        "--model",
        "qwen3:8b",
        "--capability",
        "text_generation",
        "--capability",
        "decision",
    ])?;
    let reports = tested["reports"].as_array().context("rapports absents")?;
    assert_eq!(reports.len(), 2, "decision partage le test de génération");
    assert!(reports.iter().all(|report| report["outcome"]["status"] == "available"));
    assert_eq!(tested["cost"]["requests"], 1);
    let requests = server.join().map_err(|_| anyhow::anyhow!("serveur interrompu"))?;
    assert_eq!(requests.len(), 3);
    assert!(requests[2].starts_with("POST /api/chat"));
    assert!(
        !config_home.join("nemo").join("ai").join("providers.toml").exists(),
        "lister et tester n'enregistrent rien"
    );

    // Un fournisseur payant exige --yes hors session interactive, sans rien envoyer.
    let refused = nemo(&[
        "config",
        "providers",
        "test",
        "--kind",
        "openai-compatible",
        "--base-url",
        "http://127.0.0.1:9",
        "--allow-insecure-http",
        "--model",
        "m",
    ]);
    let message = format!("{:#}", refused.err().context("le coût doit être confirmé")?);
    assert!(message.contains("--yes"), "{message}");
    Ok(())
}

#[cfg(target_os = "linux")]
#[test]
fn provider_refresh_fills_empty_values_keeps_manual_ones_and_removes_only_on_request() -> Result<()>
{
    let workspace = tempfile::tempdir()?;
    let vault = workspace.path().join("vault");
    let config_home = workspace.path().join("config");
    let providers_file = config_home.join("nemo").join("ai").join("providers.toml");
    let nemo = |args: &[&str]| run_nemo(&vault, &config_home, string_args(args));
    // Un service compatible OpenAI qui publie la fenêtre et la sortie de ses modèles.
    let list = |context: u32| {
        serde_json::json!({
            "object": "list",
            "data": [{
                "id": "qwen3-8b",
                "object": "model",
                "context_length": context,
                "top_provider": { "max_completion_tokens": 8192 }
            }]
        })
        .to_string()
    };
    let model_not_found = serde_json::json!({
        "error": { "code": "model_not_found", "message": "The model does not exist" }
    })
    .to_string();
    let (base_url, server) = spawn_fake_server_with(
        vec![
            (200, list(40960)),
            (200, list(65536)),
            (200, list(65536)),
            (200, list(65536)),
            (200, list(65536)),
            (404, model_not_found),
        ],
        |_| {},
    )?;
    let base_url = format!("{base_url}/v1");
    for (id, model) in [("qwen", "qwen3-8b"), ("old", "old-1b")] {
        nemo(&[
            "config",
            "providers",
            "add",
            id,
            "--kind",
            "openai-compatible",
            "--base-url",
            &base_url,
            "--model",
            model,
        ])?;
    }

    let filled =
        nemo(&["--yes", "config", "providers", "refresh", "--profile", "qwen", "--no-probe"])?;
    assert_eq!(filled["applied_updates"], serde_json::json!(["qwen"]), "{filled:#}");
    let registry = fs::read_to_string(&providers_file)?;
    assert!(registry.contains("max_context_tokens = 40960"), "{registry}");
    assert!(registry.contains("max_supported_output_tokens = 8192"), "{registry}");
    assert!(registry.contains("schema_version = 5"), "les valeurs notées exigent la v5");

    nemo(&["config", "providers", "set-context-limit", "qwen", "--tokens", "32768"])?;
    let kept =
        nemo(&["--yes", "config", "providers", "refresh", "--profile", "qwen", "--no-probe"])?;
    let profile = &kept["accounts"][0]["profiles"][0];
    assert_eq!(profile["updates"], serde_json::json!([]), "{kept:#}");
    assert_eq!(profile["manual"][0]["published"], 65536);
    assert!(fs::read_to_string(&providers_file)?.contains("max_context_tokens = 32768"));

    let flagged =
        nemo(&["--yes", "config", "providers", "refresh", "--profile", "old", "--no-probe"])?;
    assert_eq!(flagged["accounts"][0]["profiles"][0]["missing"], true);
    assert_eq!(flagged["accounts"][0]["profiles"][0]["missing_confirmed"], false);
    assert_eq!(flagged["retired"], serde_json::json!([]), "--yes seul ne retire aucun profil");
    // Sans test, la disparition n'est pas confirmée : --remove-missing ne retire rien.
    let kept = nemo(&[
        "config",
        "providers",
        "refresh",
        "--profile",
        "old",
        "--no-probe",
        "--remove-missing",
    ])?;
    assert_eq!(kept["retired"], serde_json::json!([]), "{kept:#}");
    let notes = kept["notes"].to_string();
    assert!(notes.contains("`old` conservé : disparition non confirmée"), "{notes}");
    assert!(notes.contains("nemo config providers remove old"), "{notes}");
    assert!(fs::read_to_string(&providers_file)?.contains("old-1b"));

    // Un test qui ne trouve plus le modèle confirme : le profil est retiré.
    let removed =
        nemo(&["--yes", "config", "providers", "refresh", "--profile", "old", "--remove-missing"])?;
    assert_eq!(removed["accounts"][0]["profiles"][0]["missing_confirmed"], true, "{removed:#}");
    assert_eq!(removed["retired"][0]["id"], "old", "{removed:#}");
    assert!(!fs::read_to_string(&providers_file)?.contains("old-1b"));
    let requests = server.join().map_err(|_| anyhow::anyhow!("serveur interrompu"))?;
    assert_eq!(requests.len(), 6);
    assert!(
        requests[..5].iter().all(|request| request.starts_with("GET /v1/models")),
        "--no-probe n'envoie aucun test"
    );
    assert!(requests[5].starts_with("POST /v1/chat/completions"), "{}", requests[5]);

    // Ollama publie la fenêtre d'entraînement, un maximum : la fenêtre d'un serveur
    // local dépend de sa mémoire, refresh ne l'écrit donc jamais.
    let (ollama_url, ollama) = spawn_fake_ollama(vec![
        serde_json::json!({ "models": [{ "name": "llama3.2:3b" }] }).to_string(),
        serde_json::json!({
            "capabilities": ["completion"],
            "model_info": { "general.architecture": "llama", "llama.context_length": 131072 }
        })
        .to_string(),
    ])?;
    nemo(&[
        "config",
        "providers",
        "add",
        "local",
        "--kind",
        "ollama",
        "--base-url",
        &ollama_url,
        "--model",
        "llama3.2:3b",
    ])?;
    let local =
        nemo(&["--yes", "config", "providers", "refresh", "--profile", "local", "--no-probe"])?;
    assert_eq!(local["accounts"][0]["profiles"][0]["updates"], serde_json::json!([]), "{local:#}");
    assert_eq!(local["applied_updates"], serde_json::json!([]));
    assert!(!fs::read_to_string(&providers_file)?.contains("131072"));
    assert_eq!(ollama.join().map_err(|_| anyhow::anyhow!("serveur interrompu"))?.len(), 2);
    Ok(())
}

#[cfg(target_os = "linux")]
#[test]
fn provider_refresh_leaves_alone_a_profile_changed_while_it_waited() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let vault = workspace.path().join("vault");
    let config_home = workspace.path().join("config");
    let providers_file = config_home.join("nemo").join("ai").join("providers.toml");
    let nemo = |args: &[&str]| run_nemo(&vault, &config_home, string_args(args));
    let listing = serde_json::json!({
        "object": "list",
        "data": [{ "id": "qwen3-8b", "object": "model", "context_length": 40960 }]
    })
    .to_string();
    // Pendant que refresh attend la liste, d'autres commandes changent deux profils
    // et en retirent un troisième.
    let (concurrent_vault, concurrent_home) = (vault.clone(), config_home.clone());
    let concurrent_error = std::sync::Arc::new(std::sync::Mutex::new(None::<String>));
    let reported = std::sync::Arc::clone(&concurrent_error);
    // Les tests confirment la disparition de `old` et `older` : sans changement
    // concurrent, --remove-missing les retirerait.
    let model_not_found = serde_json::json!({
        "error": { "code": "model_not_found", "message": "The model does not exist" }
    })
    .to_string();
    let answer = serde_json::json!({
        "id": "chatcmpl-1",
        "object": "chat.completion",
        "choices": [{
            "index": 0,
            "message": { "role": "assistant", "content": "{\"ok\": true}" },
            "finish_reason": "stop"
        }],
        "usage": { "prompt_tokens": 30, "completion_tokens": 6, "total_tokens": 36 }
    })
    .to_string();
    let responses =
        vec![(200, listing), (200, answer), (404, model_not_found.clone()), (404, model_not_found)];
    let (base_url, server) = spawn_fake_server_with(responses, move |index| {
        if index > 0 {
            return;
        }
        for args in [
            &["config", "providers", "set-context-limit", "qwen", "--tokens", "32768"][..],
            &["config", "providers", "set-context-limit", "old", "--tokens", "4096"],
            &["--yes", "config", "providers", "remove", "older"],
        ] {
            if let Err(error) = run_nemo(&concurrent_vault, &concurrent_home, string_args(args))
                && let Ok(mut slot) = reported.lock()
            {
                *slot = Some(format!("{args:?} : {error:#}"));
            }
        }
    })?;
    let base_url = format!("{base_url}/v1");
    for (id, model) in [("qwen", "qwen3-8b"), ("old", "old-1b"), ("older", "older-1b")] {
        nemo(&[
            "config",
            "providers",
            "add",
            id,
            "--kind",
            "openai-compatible",
            "--base-url",
            &base_url,
            "--model",
            model,
        ])?;
    }

    let refreshed = nemo(&[
        "--yes",
        "config",
        "providers",
        "refresh",
        "--remove-missing",
        "--profile",
        "qwen",
        "--profile",
        "old",
        "--profile",
        "older",
    ])?;
    let requests = server.join().map_err(|_| anyhow::anyhow!("serveur interrompu"))?;
    assert_eq!(requests.len(), 4, "une liste et trois tests");
    if let Ok(slot) = concurrent_error.lock()
        && let Some(error) = slot.as_ref()
    {
        bail!("commande concurrente en échec : {error}");
    }
    assert_eq!(refreshed["applied_updates"], serde_json::json!([]), "{refreshed:#}");
    assert_eq!(refreshed["retired"], serde_json::json!([]), "{refreshed:#}");
    assert_eq!(refreshed["failures"], serde_json::json!([]), "{refreshed:#}");
    let skipped: Vec<&str> = refreshed["skipped"]
        .as_array()
        .map(|skipped| skipped.iter().filter_map(|entry| entry["profile"].as_str()).collect())
        .unwrap_or_default();
    assert_eq!(skipped, ["qwen", "old", "older"], "{refreshed:#}");
    let confirmed = &refreshed["accounts"][0]["profiles"][1];
    assert_eq!(confirmed["missing_confirmed"], true, "{refreshed:#}");
    let message = refreshed["skipped"][0]["message"].as_str().unwrap_or_default();
    assert!(message.contains("modifié par une autre commande"), "{message}");
    assert!(message.contains("nemo config providers refresh --profile qwen"), "{message}");

    let registry = fs::read_to_string(&providers_file)?;
    assert!(registry.contains("max_context_tokens = 32768"), "{registry}");
    assert!(registry.contains("old-1b"), "un profil changé entre-temps n'est pas retiré");
    assert!(!registry.contains("older-1b"));
    Ok(())
}

#[cfg(target_os = "linux")]
#[test]
fn removing_a_profile_keeps_a_copy_of_the_registry() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let config_home = workspace.path().join("config");
    let backups = config_home.join("nemo").join("ai").join("backups");
    let nemo = |args: &[&str]| -> Result<Output> {
        let output = run_nemo_raw(&config_home, args)?;
        if !output.status.success() {
            bail!("{args:?} : {}", String::from_utf8_lossy(&output.stderr));
        }
        Ok(output)
    };
    nemo(&["config", "providers", "add", "local", "--kind", "ollama", "--model", "qwen3:8b"])?;
    assert!(!backups.exists(), "un ajout ne retire rien");

    let removed = nemo(&["--yes", "--no-interactive", "config", "providers", "remove", "local"])?;
    let stderr = String::from_utf8_lossy(&removed.stderr);
    assert!(stderr.contains("Copie du registre avant retrait :"), "{stderr}");
    let copies: Vec<PathBuf> = fs::read_dir(&backups)?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<std::io::Result<_>>()?;
    assert_eq!(copies.len(), 1, "{copies:?}");
    assert!(
        fs::read_to_string(&copies[0])?.contains("qwen3:8b"),
        "la copie garde le profil retiré"
    );
    Ok(())
}

#[test]
fn a_missing_transcribe_set_is_named_once() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let config_home = workspace.path().join("config");
    let output = run_nemo_raw(
        &config_home,
        &["config", "asr", "local", "transcribe-set", "set-default", "nope"],
    )?;
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(stderr.matches("`nope`").count(), 1, "{stderr}");
    assert!(stderr.contains("transcribe-set list"), "{stderr}");
    Ok(())
}

#[test]
fn verifying_a_model_never_downloaded_names_the_download_command() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let config_home = workspace.path().join("config");
    let output = run_nemo_raw(&config_home, &["deps", "asr-models", "verify", "small"])?;
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("n'est pas installé"), "{stderr}");
    assert!(stderr.contains("nemo deps asr-models download small"), "{stderr}");
    assert!(!stderr.contains("os error"), "{stderr}");
    Ok(())
}

/// Un dossier de modèle présent mais incomplet n'est ni « absent » ni
/// « installé » : la liste et la fiche disent « incomplet » et nomment la
/// sortie (retirer puis télécharger de nouveau).
#[test]
fn a_half_installed_model_is_reported_incomplete_with_its_repair() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let config_home = workspace.path().join("config");
    let run = |args: &[&str]| -> Result<(String, String)> {
        let output = run_nemo_raw(&config_home, args)?;
        Ok((
            String::from_utf8_lossy(&output.stdout).into_owned(),
            String::from_utf8_lossy(&output.stderr).into_owned(),
        ))
    };
    let (shown, _) =
        run(&["--json", "deps", "asr-models", "show", "base", "--engine", "faster-whisper"])?;
    let shown: Value = serde_json::from_str(&shown)?;
    assert_eq!(shown["data"]["integrity"], "missing", "{shown}");
    let path = PathBuf::from(required_string(&shown["data"], "path")?);
    run(&["config", "asr", "local", "set-model", "base"])?;
    fs::create_dir_all(&path)?;
    fs::write(path.join("config.json"), b"{}")?;
    fs::write(path.join("model.bin"), b"")?;

    let (listed, _) = run(&["deps", "asr-models", "list", "--engine", "faster-whisper"])?;
    let line = listed.lines().find(|line| line.contains("base")).context("ligne base")?;
    assert!(line.contains("incomplet"), "{listed}");
    let (shown, _) = run(&["deps", "asr-models", "show", "base", "--engine", "faster-whisper"])?;
    assert!(shown.contains("INCOMPLET"), "{shown}");
    assert!(shown.contains("nemo deps asr-models remove base --engine faster-whisper"), "{shown}");
    assert!(
        shown.contains("nemo deps asr-models download base --engine faster-whisper"),
        "{shown}"
    );
    // Les autres lecteurs disent la même chose : « incomplet », et retirer avant
    // de télécharger (le téléchargement refuse un dossier existant).
    let (overview, _) = run(&["deps", "list"])?;
    let line = overview.lines().find(|line| line.contains("base")).context("ligne base")?;
    assert!(line.contains("incomplet"), "{overview}");
    let (local, _) = run(&["config", "asr", "local", "show"])?;
    assert!(local.contains("incomplet"), "{local}");
    assert!(local.contains("nemo deps asr-models remove base"), "{local}");
    let (chosen, chosen_err) = run(&["config", "asr", "local", "set-model", "base"])?;
    let chosen = format!("{chosen}{chosen_err}");
    assert!(chosen.contains("incomplet"), "{chosen}");
    assert!(chosen.contains("nemo deps asr-models remove base"), "{chosen}");
    Ok(())
}

/// Le dossier des modèles remplacé par un lien symbolique est refusé en disant
/// comment s'en sortir, et `deps verify` le signale au lieu de répondre
/// « aucune ressource ».
#[cfg(unix)]
#[test]
fn a_symlinked_models_folder_is_refused_with_the_way_out() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let config_home = workspace.path().join("config");
    let output =
        run_nemo_raw(&config_home, &["--json", "deps", "asr-models", "show", "silero-vad"])?;
    let shown: Value = serde_json::from_slice(&output.stdout)?;
    let path = PathBuf::from(required_string(&shown["data"], "path")?);
    let root = path
        .ancestors()
        .find(|ancestor| ancestor.file_name().is_some_and(|name| name == "asr-models"))
        .context("racine des modèles")?
        .to_path_buf();
    let elsewhere = workspace.path().join("autre-disque");
    fs::create_dir_all(&elsewhere)?;
    fs::create_dir_all(root.parent().context("parent")?)?;
    std::os::unix::fs::symlink(&elsewhere, &root)?;

    for args in [
        vec!["deps", "asr-models", "list"],
        vec!["deps", "asr-models", "remove", "small", "--engine", "faster-whisper", "--yes"],
        vec!["deps", "verify"],
    ] {
        let output = run_nemo_raw(&config_home, &args)?;
        let text = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success(), "{args:?} : {text}");
        assert!(text.contains("monte le disque"), "{args:?} : {text}");
        assert!(!String::from_utf8_lossy(&output.stdout).contains("Aucune ressource"));
    }
    // Les lectures d'état disent aussi le refus, au lieu d'un « absent » qui renverrait
    // vers un téléchargement lui-même refusé.
    for args in [vec!["deps", "list"], vec!["config", "asr", "local", "show"], vec!["doctor"]] {
        let output = run_nemo_raw(&config_home, &args)?;
        let text = String::from_utf8_lossy(&output.stdout);
        assert!(text.contains("monte le disque"), "{args:?} : {text}");
        assert!(!text.contains("absent (par défaut)"), "{args:?} : {text}");
        assert!(
            !text.contains("télécharge-le avec `nemo deps asr-models download small`"),
            "{args:?} : {text}"
        );
    }
    Ok(())
}

/// `silero-vad` se gère comme un modèle : fiche, vérification hors ligne,
/// retrait ; le moteur est déduit, et il n'est jamais un modèle par défaut.
#[test]
fn the_whisper_cpp_vad_is_managed_by_deps_asr_models() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let config_home = workspace.path().join("config");
    let json = |args: &[&str]| -> Result<Value> {
        let output = run_nemo_raw(&config_home, args)?;
        if !output.status.success() {
            bail!("{args:?} : {}", String::from_utf8_lossy(&output.stderr));
        }
        Ok(serde_json::from_slice(&output.stdout)?)
    };
    let failure = |args: &[&str]| -> Result<String> {
        let output = run_nemo_raw(&config_home, args)?;
        if output.status.success() {
            bail!("{args:?} devait échouer");
        }
        Ok(String::from_utf8_lossy(&output.stderr).into_owned())
    };

    let shown = json(&["--json", "deps", "asr-models", "show", "silero-vad"])?;
    assert_eq!(shown["data"]["integrity"], "missing", "{shown}");
    assert_eq!(shown["data"]["artifact"]["engine"], "whisper.cpp");
    assert!(
        shown["data"]["required_by"]
            .as_array()
            .is_some_and(|sets| sets.iter().any(|set| set == "standard")),
        "{shown}"
    );
    let path = PathBuf::from(required_string(&shown["data"], "path")?);

    let listed = json(&["--json", "deps", "asr-models", "list", "--engine", "whisper.cpp"])?;
    assert_eq!(listed["data"]["auxiliary_artifacts"][0]["id"], "silero-vad", "{listed}");
    assert_eq!(listed["data"]["auxiliary_artifacts"][0]["state"], "missing");

    let wrong_engine =
        failure(&["deps", "asr-models", "show", "silero-vad", "--engine", "faster-whisper"])?;
    assert!(wrong_engine.contains("sert uniquement whisper.cpp"), "{wrong_engine}");
    let not_a_model = failure(&["config", "asr", "local", "set-model", "silero-vad"])?;
    assert!(not_a_model.contains("silero-vad"), "{not_a_model}");

    fs::create_dir_all(path.parent().context("dossier du VAD")?)?;
    fs::write(&path, b"pas un modele silero")?;
    let altered = failure(&["deps", "asr-models", "verify", "silero-vad"])?;
    assert!(altered.contains("silero-vad altéré"), "{altered}");

    let removed = json(&[
        "--json",
        "--yes",
        "--no-interactive",
        "deps",
        "asr-models",
        "remove",
        "silero-vad",
    ])?;
    assert_eq!(removed["data"]["status"], "removed", "{removed}");
    assert!(removed["data"]["warning"].as_str().is_some_and(|text| text.contains("silero-vad")));
    assert!(!path.exists());
    Ok(())
}

/// `deps verify` couvre tous les domaines : un magasin vide n'a rien à
/// signaler, et un VAD altéré (sans reçu) fait échouer la commande en nommant
/// la réparation, après avoir émis le rapport.
#[test]
fn deps_verify_covers_every_domain() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let config_home = workspace.path().join("config");

    let clean = run_nemo_raw(&config_home, &["--json", "deps", "verify"])?;
    assert!(clean.status.success(), "{}", String::from_utf8_lossy(&clean.stderr));
    let report: Value = serde_json::from_slice(&clean.stdout)?;
    assert_eq!(report["data"]["resources"], serde_json::json!([]), "{report}");
    for domain in ["tools", "asr_models", "voice_enhancement"] {
        assert_eq!(report["data"]["domains"][domain], serde_json::json!([]), "{report}");
    }
    assert_eq!(report["data"]["summary"]["damaged"], 0, "{report}");

    let shown =
        run_nemo_raw(&config_home, &["--json", "deps", "asr-models", "show", "silero-vad"])?;
    let shown: Value = serde_json::from_slice(&shown.stdout)?;
    let path = PathBuf::from(required_string(&shown["data"], "path")?);
    fs::create_dir_all(path.parent().context("dossier du VAD")?)?;
    fs::write(&path, b"pas un modele silero")?;

    let altered = run_nemo_raw(&config_home, &["--json", "deps", "verify"])?;
    assert!(!altered.status.success(), "un VAD altéré doit échouer");
    let stderr = String::from_utf8_lossy(&altered.stderr);
    assert!(stderr.contains("nemo deps asr-models download silero-vad"), "{stderr}");
    let report: Value = serde_json::from_slice(&altered.stdout)?;
    let rows = report["data"]["domains"]["asr_models"].as_array().context("domaine ASR")?;
    assert_eq!(rows.len(), 1, "{report}");
    assert_eq!(rows[0]["state"], "damaged", "{report}");
    assert_eq!(report["data"]["summary"]["damaged"], 1, "{report}");
    assert_eq!(report["data"]["domains"]["tools"], serde_json::json!([]), "{report}");
    Ok(())
}

/// Copie `legacy-threads-N` telle que la migration de Nemo 0.5 l'écrivait,
/// depuis le `standard` de cette version.
fn legacy_standard_copy(threads: i64) -> Result<String> {
    let mut set: toml::Table =
        toml::from_str(include_str!("../../nemo-asr/profiles/history/standard-0.5.toml"))?;
    set.insert("id".to_owned(), format!("legacy-threads-{threads}").into());
    set.insert("name".to_owned(), "Standard (migré)".into());
    set.insert(
        "description".to_owned(),
        format!(
            "Copie de `standard` créée lors de la migration de l'ancienne préférence transcription.threads={threads}."
        )
        .into(),
    );
    let execution = set
        .get_mut("common")
        .and_then(toml::Value::as_table_mut)
        .and_then(|common| common.get_mut("execution"))
        .and_then(toml::Value::as_table_mut)
        .context("common.execution absent du standard 0.5")?;
    execution.insert("threads".to_owned(), threads.into());
    Ok(toml::to_string(&set)?)
}

/// `transcribe-set validate` refuse le moteur distant, et un set inconnu est nommé
/// avec la commande qui liste les sets, sans erreur système en double.
#[test]
fn transcribe_set_commands_explain_unknown_sets_and_remote_engine() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let config_home = workspace.path().join("config");
    let base = ["config", "asr", "local", "transcribe-set"];
    let run = |tail: &[&str]| -> Result<String> {
        let args: Vec<&str> = base.iter().chain(tail).copied().collect();
        let output = run_nemo_raw(&config_home, &args)?;
        assert!(!output.status.success(), "{tail:?} aurait dû échouer");
        Ok(String::from_utf8_lossy(&output.stderr).into_owned())
    };
    let remote = run(&["validate", "standard", "--engine", "remote"])?;
    assert!(remote.contains("moteurs locaux"), "{remote}");
    for tail in [&["show", "nope"][..], &["set-default", "nope"], &["clone", "nope", "abc"]] {
        let stderr = run(tail)?;
        assert!(stderr.contains("`nope` introuvable"), "{stderr}");
        assert!(stderr.contains("`nemo config asr local transcribe-set list`"), "{stderr}");
        assert!(!stderr.contains("os error"), "{stderr}");
    }
    Ok(())
}

/// Un ancien profil technique qui n'est pas un fichier ne bloque aucune commande :
/// ni la lecture des préférences, ni `defaults reset <clé>`, ni une commande
/// ASR. Seules les commandes ASR mettent à niveau une copie intacte d'un ancien
/// `standard`.
#[test]
fn an_odd_legacy_set_never_blocks_a_command() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let config_home = workspace.path().join("config");
    let sets = config_home.join("nemo").join("transcribe-sets");
    let odd = sets.join("legacy-threads-4.toml");
    fs::create_dir_all(&odd)?;
    let untouched = sets.join("legacy-threads-8.toml");
    fs::write(&untouched, legacy_standard_copy(8)?)?;
    let original = fs::read(&untouched)?;
    // whisper.cpp par défaut, sans VAD installé : l'annonce dit ce qu'il manque.
    fs::write(
        config_home.join("nemo").join("defaults.toml"),
        "schema_version = 2\n\n[values]\n\"asr.default_engine\" = \"whisper.cpp\"\n",
    )?;
    let succeed = |args: &[&str]| -> Result<Value> {
        let output = run_nemo_raw(&config_home, args)?;
        if !output.status.success() {
            bail!("{args:?} : {}", String::from_utf8_lossy(&output.stderr));
        }
        Ok(serde_json::from_slice(&output.stdout)?)
    };

    succeed(&["--json", "config", "defaults", "show"])?;
    succeed(&["--json", "config", "defaults", "set", "quiz.count", "12"])?;
    succeed(&["--json", "config", "defaults", "reset", "quiz.count"])?;
    assert_eq!(fs::read(&untouched)?, original, "hors ASR, les sets ne sont jamais écrits");
    assert!(odd.is_dir());

    // La première commande ASR aligne la copie intacte et l'annonce.
    let shown = run_nemo_raw(&config_home, &["--json", "config", "asr", "show"])?;
    assert!(shown.status.success(), "{}", String::from_utf8_lossy(&shown.stderr));
    let stderr = String::from_utf8_lossy(&shown.stderr);
    assert_eq!(stderr.matches("aligné sur le `standard` actuel").count(), 1, "{stderr}");
    assert!(stderr.contains("nemo deps asr-models download silero-vad"), "{stderr}");
    assert_eq!(stderr.matches("`legacy-threads-4` laissé tel quel").count(), 1, "{stderr}");
    let shown: Value = serde_json::from_slice(&shown.stdout)?;
    let upgrades = &shown["data"]["legacy_set_upgrades"];
    assert_eq!(upgrades["upgraded"][0]["id"], "legacy-threads-8", "{shown}");
    assert_eq!(upgrades["upgraded"][0]["threads"], 8);
    assert_eq!(upgrades["skipped"][0]["id"], "legacy-threads-4");
    assert_ne!(fs::read(&untouched)?, original);
    assert_eq!(fs::read(sets.join("legacy-threads-8.toml.pre-standard-update.bak"))?, original);
    assert!(odd.is_dir(), "le set illisible reste tel quel");

    // Ensuite, seul le set resté tel quel est encore signalé, par doctor aussi.
    let again = succeed(&["--json", "config", "asr", "show"])?;
    assert_eq!(again["data"]["legacy_set_upgrades"]["upgraded"], serde_json::json!([]));
    let human = run_nemo_raw(&config_home, &["config", "asr", "show"])?;
    assert!(human.status.success(), "{}", String::from_utf8_lossy(&human.stderr));
    let stderr = String::from_utf8_lossy(&human.stderr);
    assert!(stderr.contains("Avertissement : Profil technique `legacy-threads-4` laissé tel quel"));
    let doctor = run_nemo_raw(&config_home, &["--json", "doctor"])?;
    let report: Value = serde_json::from_slice(&doctor.stdout)?;
    let checks = report["data"]["checks"].as_array().context("contrôles absents")?;
    let sets_check = checks
        .iter()
        .find(|check| check["name"] == "asr_transcribe_sets")
        .context("contrôle asr_transcribe_sets absent")?;
    assert_eq!(sets_check["status"], "warning", "{sets_check}");
    assert!(sets_check["detail"].as_str().is_some_and(|text| text.contains("legacy-threads-4")));
    let stderr = String::from_utf8_lossy(&doctor.stderr);
    assert!(!stderr.contains("laissé tel quel"), "doctor le dit par son contrôle : {stderr}");
    Ok(())
}

/// Clés d'un objet JSON, triées.
fn sorted_keys(value: &Value) -> Result<Vec<&str>> {
    let object = value.as_object().with_context(|| format!("objet attendu : {value}"))?;
    let mut keys: Vec<&str> = object.keys().map(String::as_str).collect();
    keys.sort_unstable();
    Ok(keys)
}

/// Enveloppe JSON d'une commande isolée, sans terminal ni réseau. Seul `data`
/// est le contrat pour les scripts ; `title`, `badge` et `sections` ne sont
/// vérifiés que par leur présence, jamais par leur contenu.
fn json_envelope(config_home: &Path, args: &[&str]) -> Result<Value> {
    let output = run_nemo_raw(config_home, args)?;
    if !output.status.success() {
        bail!("{args:?} : {}", String::from_utf8_lossy(&output.stderr));
    }
    let envelope: Value = serde_json::from_slice(&output.stdout)?;
    assert_eq!(sorted_keys(&envelope)?, ["badge", "data", "sections", "title"], "{args:?}");
    assert!(envelope["sections"].is_array(), "{envelope}");
    Ok(envelope)
}

/// Contrat `data` des commandes `deps` : clés exactes, pour qu'un changement
/// de forme soit un choix annoncé dans le CHANGELOG.
#[test]
fn json_data_contract_of_the_deps_commands() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let config_home = workspace.path().join("config");

    let list = json_envelope(&config_home, &["--json", "deps", "list"])?;
    assert_eq!(
        sorted_keys(&list["data"])?,
        ["asr_auxiliary_artifacts", "asr_models", "resources", "target", "voice_enhancement"],
        "{list}"
    );
    let resource = list["data"]["resources"].get(0).context("aucune ressource")?;
    assert_eq!(
        sorted_keys(resource)?,
        [
            "candidates",
            "decision",
            "feature",
            "id",
            "importance",
            "name",
            "required_by",
            "root",
            "state"
        ],
        "{resource}"
    );
    let model = list["data"]["asr_models"].get(0).context("aucun modèle ASR")?;
    assert_eq!(sorted_keys(model)?, ["default", "engine", "installed", "model"], "{model}");

    let verify = json_envelope(&config_home, &["--json", "deps", "verify"])?;
    assert_eq!(sorted_keys(&verify["data"])?, ["domains", "resources", "summary"], "{verify}");
    assert_eq!(
        sorted_keys(&verify["data"]["domains"])?,
        ["asr_models", "tools", "voice_enhancement"],
        "{verify}"
    );
    assert_eq!(
        sorted_keys(&verify["data"]["summary"])?,
        ["damaged", "intact", "warnings"],
        "{verify}"
    );

    let models = json_envelope(&config_home, &["--json", "deps", "asr-models", "list"])?;
    assert_eq!(
        sorted_keys(&models["data"])?,
        ["auxiliary_artifacts", "engine", "models"],
        "{models}"
    );
    let row = models["data"]["models"].get(0).context("aucun modèle")?;
    assert_eq!(
        sorted_keys(row)?,
        [
            "default",
            "engine",
            "format",
            "installed",
            "license",
            "model",
            "path",
            "qualification",
            "quantization",
            "repository",
            "repository_url"
        ],
        "{row}"
    );

    let enhancers = json_envelope(&config_home, &["--json", "deps", "voice-enhancement", "list"])?;
    assert_eq!(sorted_keys(&enhancers["data"])?, ["voice_enhancement"], "{enhancers}");
    let rows =
        enhancers["data"]["voice_enhancement"].as_array().context("liste des débruiteurs")?;
    assert_eq!(rows.len(), 2, "{enhancers}");
    for row in rows {
        assert_eq!(
            sorted_keys(row)?,
            ["detail", "directory", "method", "pinned", "source", "state"],
            "{row}"
        );
        // La valeur de `method` est celle que la CLI accepte en argument.
        let method = row["method"].as_str().context("method")?;
        let attempt = run_nemo_raw(
            &config_home,
            &["--no-interactive", "deps", "voice-enhancement", "remove", method],
        )?;
        let stderr = String::from_utf8_lossy(&attempt.stderr);
        assert!(!stderr.contains("invalid value"), "{method} : {stderr}");
    }
    Ok(())
}

/// Contrat `data` de `nemo config audio show`.
#[test]
fn json_data_contract_of_config_audio_show() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let config_home = workspace.path().join("config");
    let shown = json_envelope(&config_home, &["--json", "config", "audio", "show"])?;
    assert_eq!(sorted_keys(&shown["data"])?, ["profile", "voice_enhancement"], "{shown}");
    let enhancement = &shown["data"]["voice_enhancement"];
    assert_eq!(sorted_keys(enhancement)?, ["deep_filter", "default", "rnnoise"], "{shown}");
    assert_eq!(
        sorted_keys(&enhancement["deep_filter"])?,
        ["attenuation_limit_db", "post_filter", "resources"],
        "{shown}"
    );
    assert_eq!(
        sorted_keys(&enhancement["rnnoise"])?,
        ["mix_percent", "model", "resources"],
        "{shown}"
    );
    Ok(())
}

/// Chemins d'écriture de `nemo config audio` : chaque sous-commande écrit sa
/// clé `audio.*`, une valeur hors plage n'écrit rien, `defaults set` renvoie
/// vers `config audio`.
#[test]
fn config_audio_writes_its_keys_and_defaults_set_refuses_them() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let config_home = workspace.path().join("config");
    let empty_path = workspace.path().join("empty-path");
    fs::create_dir_all(&empty_path)?;
    let defaults = config_home.join("nemo/defaults.toml");
    let read = || fs::read_to_string(&defaults).unwrap_or_default();
    let run = |args: &[&str]| -> Result<Output> {
        let mut command = nemo_command(&config_home, args);
        command.env("PATH", &empty_path);
        command.output().context("lancement du binaire Nemo")
    };

    let output = run(&["--json", "config", "audio", "set-profile", "speech"])?;
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    assert!(read().contains("\"audio.profile\" = \"speech\""), "{}", read());

    let output = run(&["--json", "config", "audio", "voice-enhancement", "set", "deep-filter"])?;
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let envelope: Value = serde_json::from_slice(&output.stdout)?;
    let warning = envelope["data"]["warning"].as_str().context("avertissement attendu")?;
    assert!(warning.contains("ressources du débruiteur non prêtes"), "{warning}");
    assert!(read().contains("\"audio.voice_enhancement\" = \"deep-filter\""), "{}", read());

    let output =
        run(&["--json", "config", "audio", "voice-enhancement", "rnnoise", "--mix-percent", "40"])?;
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    assert!(read().contains("\"audio.rnnoise.mix_percent\" = \"40\""), "{}", read());

    let output = run(&[
        "--json",
        "config",
        "audio",
        "voice-enhancement",
        "deep-filter",
        "--post-filter",
        "false",
        "--attenuation-limit-db",
        "30",
    ])?;
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let written = read();
    assert!(written.contains("\"audio.deep_filter.post_filter\" = \"false\""), "{written}");
    assert!(written.contains("\"audio.deep_filter.attenuation_limit_db\" = \"30\""), "{written}");

    // Valeurs hors plage : refusées, fichier inchangé.
    let invalid: [&[&str]; 3] = [
        &["config", "audio", "voice-enhancement", "rnnoise", "--mix-percent", "0"],
        &["config", "audio", "voice-enhancement", "deep-filter", "--attenuation-limit-db", "101"],
        &["config", "audio", "set-profile", "inconnu"],
    ];
    for args in invalid {
        let before = read();
        let output = run(args)?;
        assert!(!output.status.success(), "{args:?}");
        assert_eq!(read(), before, "{args:?}");
    }

    // `defaults set` ne touche pas aux clés audio et nomme la bonne commande.
    let before = read();
    let output = run(&["config", "defaults", "set", "audio.profile", "minimal"])?;
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("nemo config audio set-profile"), "{stderr}");
    assert_eq!(read(), before);
    Ok(())
}

/// Un réglage à 1 s'écrit au singulier dans `config defaults show`.
#[test]
fn config_defaults_show_agrees_counted_nouns_with_their_value() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let config_home = workspace.path().join("config");
    for (key, value) in [
        ("question_generation.max_questions", "1"),
        ("quiz.count", "1"),
        ("quiz.repeat_after_days", "1"),
    ] {
        let output = run_nemo_raw(&config_home, &["config", "defaults", "set", key, value])?;
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    }
    let output = run_nemo_raw(&config_home, &["config", "defaults", "show"])?;
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("au plus 1 question candidate par génération"), "{stdout}");
    assert!(stdout.contains("Quiz : 1 question · répétition après 1 jour"), "{stdout}");
    assert!(!stdout.contains("1 questions") && !stdout.contains("jour(s)"), "{stdout}");

    let output = run_nemo_raw(&config_home, &["config", "defaults", "set", "quiz.count", "10"])?;
    assert!(output.status.success());
    let output = run_nemo_raw(&config_home, &["config", "defaults", "show"])?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("Quiz : 10 questions · répétition après 1 jour"), "{stdout}");
    Ok(())
}

/// La liste des hésitations retirées des transcriptions n'est pas dans le code : elle se lit,
/// s'allonge, se raccourcit, se vide et se rétablit par `config defaults`.
#[test]
fn the_hesitation_list_is_editable_through_config_defaults() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let config_home = workspace.path().join("config");
    let key = "transcript.hesitations";
    let shipped = "euh,heu,hum,hmm,mmh,uh,erm";
    let run = |args: &[&str]| -> Result<Value> {
        let mut all = vec!["--json"];
        all.extend_from_slice(args);
        let output = run_nemo_raw(&config_home, &all)?;
        if !output.status.success() {
            bail!("{args:?} : {}", String::from_utf8_lossy(&output.stderr));
        }
        Ok(serde_json::from_slice(&output.stdout)?)
    };
    let effective = || -> Result<String> {
        let shown = run(&["config", "defaults", "show"])?;
        Ok(required_string(&shown["data"]["effective"], key)?.to_owned())
    };
    assert_eq!(effective()?, shipped);
    // Elle figure dans le catalogue des clés réglables.
    let listed = run(&["config", "defaults", "list"])?;
    let entry = listed["data"]
        .as_array()
        .and_then(|rows| rows.iter().find(|row| row["key"] == key))
        .context("clé absente de la liste")?;
    assert_eq!(entry["type"], "liste de mots", "{entry}");

    let added = run(&["config", "defaults", "add", key, "Ben", "euh", "bah,ouais"])?;
    assert_eq!(added["data"]["status"], "saved", "{added}");
    assert_eq!(added["data"]["changed"], serde_json::json!(["ben", "bah", "ouais"]), "{added}");
    assert_eq!(added["data"]["unchanged"], serde_json::json!(["euh"]), "{added}");
    assert_eq!(effective()?, format!("{shipped},ben,bah,ouais"));

    let removed = run(&["config", "defaults", "remove", key, "hum", "inconnu"])?;
    assert_eq!(removed["data"]["changed"], serde_json::json!(["hum"]), "{removed}");
    assert_eq!(removed["data"]["unchanged"], serde_json::json!(["inconnu"]), "{removed}");
    let unchanged = run(&["config", "defaults", "remove", key, "inconnu"])?;
    assert_eq!(unchanged["data"]["status"], "unchanged", "{unchanged}");

    // Un mot invalide est nommé et rien n'est enregistré.
    let output = run_nemo_raw(&config_home, &["config", "defaults", "add", key, "a1b"])?;
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("`a1b`"), "{stderr}");
    let output = run_nemo_raw(&config_home, &["config", "defaults", "set", key, "euh,,hum"])?;
    assert!(!output.status.success());
    // Une clé qui n'est pas une liste est refusée avec la bonne commande.
    let output = run_nemo_raw(&config_home, &["config", "defaults", "add", "quiz.count", "3"])?;
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("n'est pas une liste"));

    // Liste vide : le filtre est désactivé, et c'est dit.
    let emptied = run_nemo_raw(&config_home, &["config", "defaults", "set", key, ""])?;
    let said = String::from_utf8_lossy(&emptied.stdout);
    assert!(
        said.contains("`transcript.hesitations` est vide : aucune hésitation n'est retirée."),
        "{said}"
    );
    assert_eq!(effective()?, "");
    let listed = run_nemo_raw(&config_home, &["config", "defaults", "show"])?;
    let listed = String::from_utf8_lossy(&listed.stdout);
    assert!(listed.contains("transcript.hesitations = (vide)"), "{listed}");
    let human = run_nemo_raw(&config_home, &["config", "defaults", "show"])?;
    let stdout = String::from_utf8_lossy(&human.stdout);
    assert!(stdout.contains("Hésitations retirées des transcriptions : aucune"), "{stdout}");

    // `reset` rétablit la liste livrée.
    run(&["config", "defaults", "reset", key])?;
    assert_eq!(effective()?, shipped);
    let human = run_nemo_raw(&config_home, &["config", "defaults", "show"])?;
    let stdout = String::from_utf8_lossy(&human.stdout);
    assert!(stdout.contains("Hésitations retirées des transcriptions : euh, heu, hum"), "{stdout}");
    Ok(())
}

/// Les erreurs d'arguments que clap écrit lui-même sont en français jusque dans les
/// messages des analyseurs de nombres et les valeurs refusées.
#[test]
fn argument_errors_are_french_for_values_numbers_and_negatives() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let config_home = workspace.path().join("config");
    for (args, expected) in [
        (vec!["build", "--format", "zzz"], "valeur invalide 'zzz' pour '--format <FORMAT>'"),
        (
            vec!["config", "providers", "set-retry", "p", "--max-attempts", "abc"],
            "ce n'est pas un nombre entier",
        ),
        (
            vec!["config", "providers", "set-retry", "p", "--max-attempts", ""],
            "la valeur est vide, un nombre entier est attendu",
        ),
        (
            vec!["config", "providers", "set-retry", "p", "--max-attempts", "99999999999999999999"],
            "le nombre est trop grand",
        ),
        (
            vec!["config", "providers", "set-retry", "p", "--max-attempts", "-1"],
            "les valeurs négatives ne sont pas admises",
        ),
    ] {
        let output = run_nemo_raw(&config_home, &args)?;
        assert!(!output.status.success(), "{args:?}");
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(text.contains(expected), "{args:?} : {text}");
        for english in ["invalid value", "invalid digit", "too large", "empty string", "tip:"] {
            assert!(!text.contains(english), "{args:?} : {text}");
        }
    }
    Ok(())
}

#[test]
fn a_missing_backup_names_the_listing_command_and_no_system_text() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let config_home = workspace.path().join("config");
    let output = run_nemo_raw(&config_home, &["restore", "absente", "--to", "ailleurs"])?;
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("`absente` n'est ni un dossier de sauvegarde"), "{stderr}");
    assert!(stderr.contains("nemo backup list"), "{stderr}");
    assert!(!stderr.contains("os error") && !stderr.contains("No such file"), "{stderr}");
    Ok(())
}

#[test]
fn json_progress_events_on_stderr_are_ndjson_without_null_identifiers() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let vault = workspace.path().join("vault");
    let config_home = workspace.path().join("config");
    run_nemo(&vault, &config_home, string_args(&["init", "--timezone", "UTC"]))?;
    let output = isolated_nemo_command(&config_home)
        .arg("--vault")
        .arg(&vault)
        .args(["backup", "--json"])
        .output()?;
    assert!(output.status.success());
    let stderr = String::from_utf8(output.stderr)?;
    let mut events = 0;
    for line in stderr.lines().filter(|line| !line.trim().is_empty()) {
        let document: Value = serde_json::from_str(line)
            .with_context(|| format!("ligne de stderr qui n'est pas un document JSON : {line}"))?;
        if document["data"]["event"] == "progress" {
            events += 1;
            for absent in ["ai_operation_id", "run_id"] {
                assert!(document["data"].get(absent).is_none(), "{absent} écrit null : {line}");
            }
        }
    }
    assert!(events >= 2, "événements de progression attendus : {stderr}");
    Ok(())
}

#[test]
fn decimal_settings_and_options_accept_the_decimal_comma() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let config_home = workspace.path().join("config");
    let json = run_nemo_raw(
        &config_home,
        &["--json", "config", "defaults", "set", "digest.temperature", "0,5"],
    )?;
    assert!(json.status.success(), "{}", String::from_utf8_lossy(&json.stderr));
    let document: Value = serde_json::from_slice(&json.stdout)?;
    assert_eq!(document["data"]["value"], "0.5");
    let human =
        run_nemo_raw(&config_home, &["config", "defaults", "set", "digest.temperature", "1e0"])?;
    let text = String::from_utf8_lossy(&human.stdout);
    assert!(text.contains("Réglage `digest.temperature` : 1."), "{text}");
    let refused =
        run_nemo_raw(&config_home, &["config", "defaults", "set", "digest.temperature", "3,5"])?;
    assert!(!refused.status.success());
    let message = String::from_utf8_lossy(&refused.stderr);
    assert!(message.contains("virgule ou point décimal"), "{message}");

    let option = run_nemo_raw(
        &config_home,
        &[
            "config",
            "providers",
            "add",
            "p",
            "--kind",
            "openai-compatible",
            "--model",
            "m",
            "--base-url",
            "http://127.0.0.1:9",
            "--temperature",
            "abc",
        ],
    )?;
    assert!(!option.status.success());
    let message = String::from_utf8_lossy(&option.stderr);
    assert!(message.contains("--temperature attend un nombre de 0 à 2"), "{message}");
    assert!(!message.contains("invalid float literal"), "{message}");
    Ok(())
}

/// `config defaults show` écrit les décimaux avec la virgule dans la liste des réglages et le
/// niveau de détail en français, comme le reste de la ligne qui les résume.
#[test]
fn config_defaults_show_writes_decimals_and_detail_levels_in_french() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let config_home = workspace.path().join("config");
    // Sans aucun réglage, la valeur livrée (suivie de « (profil) ») garde aussi la virgule.
    let fresh = run_nemo_raw(&config_home, &["config", "defaults", "show"])?;
    assert!(fresh.status.success(), "{}", String::from_utf8_lossy(&fresh.stderr));
    let fresh = String::from_utf8_lossy(&fresh.stdout);
    assert!(fresh.contains("température 0,2 (profil)"), "{fresh}");
    assert!(!fresh.contains("0.2"), "{fresh}");
    let set =
        run_nemo_raw(&config_home, &["config", "defaults", "set", "digest.temperature", "0.6"])?;
    assert!(set.status.success(), "{}", String::from_utf8_lossy(&set.stderr));
    let output = run_nemo_raw(&config_home, &["config", "defaults", "show"])?;
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("digest.temperature = 0,6"), "{stdout}");
    assert!(stdout.contains("Digest : détail détaillé"), "{stdout}");
    assert!(!stdout.contains("0.6") && !stdout.contains("detailed"), "{stdout}");

    let json = run_nemo_raw(&config_home, &["--json", "config", "defaults", "show"])?;
    let json = String::from_utf8_lossy(&json.stdout);
    assert!(json.contains("\"0.6\"") && !json.contains("0,6"), "{json}");
    Ok(())
}

/// Référence courte d'un UUID : ses 4 premiers et ses 12 derniers caractères hexadécimaux.
fn short_reference(id: &str) -> String {
    let simple = id.replace('-', "");
    format!("{}{}", &simple[..4], &simple[20..])
}

/// Lance Nemo sans terminal et rend sa sortie brute, succès ou échec.
fn run_nemo_raw(config_home: &Path, args: &[&str]) -> Result<Output> {
    nemo_command(config_home, args).output().context("lancement du binaire Nemo")
}

/// Commande Nemo isolée : configuration, caches et trousseau propres au test.
fn nemo_command(config_home: &Path, args: &[&str]) -> Command {
    let mut command = isolated_nemo_command(config_home);
    command.args(args);
    command
}

/// RNNoise n'est « installé » que si le FFmpeg de la machine a le filtre
/// `arnndn` : sans lui, la liste annonce `unusable`, pas `missing`.
#[cfg(unix)]
#[test]
fn voice_enhancement_list_reports_rnnoise_unusable_when_ffmpeg_lacks_arnndn() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let bin = workspace.path().join("bin");
    fs::create_dir_all(&bin)?;
    write_executable(&bin.join("ffmpeg"), "#!/bin/sh\necho ' TS afftdn A->A Denoise.'\n")?;
    let output = nemo_command(workspace.path(), &["--json", "deps", "voice-enhancement", "list"])
        .env("PATH", &bin)
        .output()?;
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let envelope: Value = serde_json::from_slice(&output.stdout)?;
    let statuses = envelope["data"]["voice_enhancement"]
        .as_array()
        .context("voice_enhancement array absent")?;
    let rnnoise = statuses
        .iter()
        .find(|status| status["method"] == "rnnoise")
        .context("rnnoise status absent")?;
    assert_eq!(rnnoise["state"], "unusable", "{rnnoise}");
    assert!(rnnoise["detail"].as_str().is_some_and(|detail| detail.contains("arnndn")));
    Ok(())
}

/// Publie un exécutable de test par renommage, une fois écrit et rendu exécutable :
/// un fichier encore ouvert en écriture pourrait être hérité par un autre test qui
/// lance un processus, et son exécution échouerait alors avec ETXTBSY.
#[cfg(unix)]
fn write_executable(path: &Path, body: &str) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let staging = path.with_extension("staging");
    fs::write(&staging, body)?;
    fs::set_permissions(&staging, fs::Permissions::from_mode(0o755))?;
    fs::rename(&staging, path)?;
    Ok(())
}

/// Dossier `PATH` isolé avec un FFmpeg factice et un `deep-filter` du système.
#[cfg(unix)]
fn path_with_system_deep_filter(workspace: &Path) -> Result<PathBuf> {
    let bin = workspace.join("bin");
    fs::create_dir_all(&bin)?;
    for (name, body) in [
        ("ffmpeg", "#!/bin/sh\necho ' TS afftdn A->A Denoise.'\n"),
        ("deep-filter", "#!/bin/sh\necho 'deep_filter 0.5.6'\n"),
    ] {
        write_executable(&bin.join(name), body)?;
    }
    Ok(bin)
}

/// Un `deep-filter` du système n'est ni téléchargé ni déclaré « déjà installé » :
/// l'installation répond `system_provided` (code 0), sans réseau, et `list` le
/// présente comme non épinglé.
#[cfg(unix)]
#[test]
fn installing_deep_filter_with_a_system_binary_reports_system_provided() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let bin = path_with_system_deep_filter(workspace.path())?;
    let output = nemo_command(
        workspace.path(),
        &["--json", "deps", "voice-enhancement", "install", "deep-filter"],
    )
    .env("PATH", &bin)
    .output()?;
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let envelope: Value = serde_json::from_slice(&output.stdout)?;
    assert_eq!(envelope["data"]["method"], "deep-filter", "{envelope}");
    assert_eq!(envelope["data"]["status"], "system_provided", "{envelope}");
    assert_eq!(envelope["data"]["origin"], "system");
    assert_eq!(envelope["data"]["pinned"], false);

    let human = nemo_command(
        workspace.path(),
        &["--no-interactive", "deps", "voice-enhancement", "install", "deep-filter"],
    )
    .env("PATH", &bin)
    .output()?;
    assert!(human.status.success(), "{}", String::from_utf8_lossy(&human.stderr));
    let text = String::from_utf8_lossy(&human.stdout);
    assert!(text.contains("nemo deps voice-enhancement install deep-filter --managed"), "{text}");

    let list = nemo_command(workspace.path(), &["--json", "deps", "voice-enhancement", "list"])
        .env("PATH", &bin)
        .output()?;
    assert!(list.status.success(), "{}", String::from_utf8_lossy(&list.stderr));
    let envelope: Value = serde_json::from_slice(&list.stdout)?;
    let statuses = envelope["data"]["voice_enhancement"]
        .as_array()
        .context("voice_enhancement array absent")?;
    let deep_filter = statuses
        .iter()
        .find(|status| status["method"] == "deep-filter")
        .context("deep-filter status absent")?;
    assert_eq!(deep_filter["state"], "installed", "{deep_filter}");
    assert_eq!(deep_filter["pinned"], false);
    assert!(
        deep_filter["source"].as_str().is_some_and(|source| source.contains("non épinglé")),
        "{deep_filter}"
    );
    Ok(())
}

/// `--managed` ne concerne que deep-filter : RNNoise est toujours épinglé.
#[test]
fn managed_install_is_refused_for_rnnoise() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let output = nemo_command(
        workspace.path(),
        &["deps", "voice-enhancement", "install", "rnnoise", "--managed"],
    )
    .output()?;
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("--managed") && stderr.contains("deep-filter"), "{stderr}");
    Ok(())
}

/// Sans fournisseur résolu, `config defaults show` annonce le délai que recevrait
/// un nouveau profil (`ai.generation`), pas celui de l'ancien bloc `llm`.
#[test]
fn defaults_show_reads_the_ai_generation_block_not_the_legacy_llm_block() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let shipped = fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../config/defaults.json"),
    )?;
    let mut value: Value = serde_json::from_str(&shipped)?;
    value["llm"]["generation"]["timeout_seconds"] = serde_json::json!(240);
    value["ai"]["generation"]["timeout_seconds"] = serde_json::json!(90);
    let defaults_path = workspace.path().join("defaults.json");
    fs::write(&defaults_path, value.to_string())?;

    let output = nemo_command(workspace.path(), &["--json", "config", "defaults", "show"])
        .env("NEMO_DEFAULTS_PATH", &defaults_path)
        .output()
        .context("lancement du binaire Nemo")?;
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let shown: Value = serde_json::from_slice(&output.stdout)?;
    assert_eq!(shown["data"]["effective"]["digest.timeout_seconds"], "90 (profil)");
    Ok(())
}

/// `config defaults show` donne le délai effectif de « Plus tard » : livré, puis réglé.
#[test]
fn defaults_show_gives_the_effective_postpone_delay() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let vault = workspace.path().join("vault");
    let config_home = workspace.path().join("config");
    let shown = run_nemo(&vault, &config_home, string_args(&["config", "defaults", "show"]))?;
    assert_eq!(shown["effective"]["onboarding.postpone_hours"], "24", "{shown}");
    run_nemo(
        &vault,
        &config_home,
        string_args(&["config", "defaults", "set", "onboarding.postpone_hours", "72"]),
    )?;
    let shown = run_nemo(&vault, &config_home, string_args(&["config", "defaults", "show"]))?;
    assert_eq!(shown["effective"]["onboarding.postpone_hours"], "72", "{shown}");
    assert_eq!(shown["configured"]["onboarding.postpone_hours"], "72", "{shown}");
    // Hors bornes (1 à 720 h) : refusé, et la valeur enregistrée ne bouge pas.
    for invalid in ["0", "721"] {
        let refused = run_nemo(
            &vault,
            &config_home,
            string_args(&["config", "defaults", "set", "onboarding.postpone_hours", invalid]),
        );
        assert!(refused.is_err(), "{invalid} h aurait dû être refusé : {refused:?}");
    }
    let shown = run_nemo(&vault, &config_home, string_args(&["config", "defaults", "show"]))?;
    assert_eq!(shown["configured"]["onboarding.postpone_hours"], "72", "{shown}");
    Ok(())
}

#[test]
fn guide_lists_its_pages_and_reads_one_page_without_a_terminal() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let vault = workspace.path().join("vault");
    let config_home = workspace.path().join("config");

    let guide = run_nemo(&vault, &config_home, string_args(&["guide"]))?;
    let pages = guide["pages"].as_array().context("pages du guide absentes")?;
    let ids: Vec<&str> = pages.iter().filter_map(|page| page["id"].as_str()).collect();
    assert_eq!(ids, ["bienvenue", "vault", "organisation", "fonctions", "quotidien", "aide"]);
    assert!(pages.iter().all(|page| page["blocks"].as_array().is_some_and(|b| !b.is_empty())));

    let one = run_nemo(&vault, &config_home, string_args(&["guide", "aide"]))?;
    assert_eq!(one["pages"].as_array().map(Vec::len), Some(1), "{one}");

    let page = run_nemo_human(&vault, &config_home, string_args(&["guide", "quotidien"]))?;
    assert!(page.contains("Les commandes du quotidien"), "{page}");
    assert!(page.contains("nemo today"), "{page}");
    assert!(!page.contains("Le vault : ton dossier Nemo"), "une seule page demandée : {page}");

    let unknown = run_nemo_raw(&config_home, &["guide", "inconnue"])?;
    assert!(!unknown.status.success());
    let error = String::from_utf8_lossy(&unknown.stderr);
    assert!(error.contains("page de guide inconnue"), "{error}");
    assert!(error.contains("quotidien"), "la liste des pages guide la correction : {error}");
    assert!(!config_home.join("nemo").join("onboarding.toml").exists());
    Ok(())
}

// keyring: none (Ollama n'a pas de clé : aucun accès au trousseau)
#[test]
fn setup_without_a_terminal_honours_the_requested_section() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let config_home = workspace.path().join("config");
    let vault = workspace.path().join("vault");
    let vault_arg = vault.to_string_lossy().into_owned();

    // `--section ai` sans fournisseur : refus qui nomme la commande, aucun vault créé.
    let missing = run_nemo_raw(
        &config_home,
        &["--vault", &vault_arg, "--no-interactive", "setup", "--section", "ai"],
    )?;
    assert!(!missing.status.success());
    let error = String::from_utf8_lossy(&missing.stderr);
    assert!(error.contains("nemo setup --section ai --provider"), "{error}");
    assert!(!vault.exists(), "la section ia ne crée pas de vault");

    // `--section ai --provider` configure le fournisseur sans toucher au vault.
    let configured = run_nemo_raw(
        &config_home,
        &[
            "--vault",
            &vault_arg,
            "--no-interactive",
            "--json",
            "setup",
            "--section",
            "ai",
            "--provider",
            "ollama",
            "--model",
            "llama3.2:3b",
        ],
    )?;
    assert!(configured.status.success(), "{}", String::from_utf8_lossy(&configured.stderr));
    assert!(!vault.exists(), "la section ia ne crée pas de vault");
    let listed = run_nemo_raw(&config_home, &["--json", "config", "providers", "list"])?;
    assert!(String::from_utf8_lossy(&listed.stdout).contains("ollama-main"));

    // `--section vault` crée le vault et ne demande ni ne touche aucun fournisseur.
    let other_config = workspace.path().join("config2");
    let created = run_nemo_raw(
        &other_config,
        &["--vault", &vault_arg, "--no-interactive", "--json", "setup", "--section", "vault"],
    )?;
    assert!(created.status.success(), "{}", String::from_utf8_lossy(&created.stderr));
    assert!(vault.join(".nemo").exists());
    assert!(!other_config.join("nemo").join("providers.toml").exists());

    // `--provider` avec la seule section vault : refus.
    let conflict = run_nemo_raw(
        &other_config,
        &[
            "--vault",
            &vault_arg,
            "--no-interactive",
            "setup",
            "--section",
            "vault",
            "--provider",
            "ollama",
            "--model",
            "x",
        ],
    )?;
    assert!(!conflict.status.success());
    Ok(())
}

#[test]
fn onboarding_and_guided_sections_refuse_to_run_without_a_terminal() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let config_home = workspace.path().join("config");

    let onboarding = run_nemo_raw(&config_home, &["onboarding"])?;
    assert!(!onboarding.status.success());
    let error = String::from_utf8_lossy(&onboarding.stderr);
    assert!(error.contains("nemo guide"), "l'erreur indique la voie sans terminal : {error}");

    let section =
        run_nemo_raw(&config_home, &["--no-interactive", "setup", "--section", "transcription"])?;
    assert!(!section.status.success());
    let error = String::from_utf8_lossy(&section.stderr);
    assert!(error.contains("nemo config asr engine set"), "{error}");

    // Sans terminal, une commande ordinaire ne propose pas l'accueil et n'écrit aucun état.
    let ordinary = run_nemo_raw(&config_home, &["config", "asr", "show"])?;
    assert!(ordinary.status.success(), "{}", String::from_utf8_lossy(&ordinary.stderr));
    assert!(!config_home.join("nemo").join("onboarding.toml").exists());
    Ok(())
}

// Seul Linux isole le trousseau (bus D-Bus introuvable) : ailleurs, doctor lirait
// le trousseau réel de la machine et une vraie clé `provider:gem` fausserait le test.
#[cfg(target_os = "linux")]
#[test]
fn doctor_reports_provider_gaps_without_contacting_them() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let config_home = workspace.path().join("config");
    let empty = run_nemo_raw(&config_home, &["--json", "doctor"])?;
    let empty: Value = serde_json::from_slice(&empty.stdout).context("rapport doctor JSON")?;
    let checks = empty["data"]["checks"].as_array().context("contrôles absents")?;
    assert!(checks.iter().any(|check| {
        check["name"] == "ai_providers"
            && check["status"] == "not_configured"
            && check["detail"]
                .as_str()
                .is_some_and(|detail| detail.contains("nemo setup --section ai"))
    }));

    for args in [
        &[
            "config",
            "providers",
            "add",
            "local",
            "--kind",
            "ollama",
            "--model",
            "llama3.2:3b",
            "--max-context-tokens",
            "8192",
            "--max-supported-output-tokens",
            "2048",
            "--default",
        ][..],
        &[
            "config",
            "providers",
            "add",
            "gem",
            "--kind",
            "gemini",
            "--model",
            "gemini-model",
            "--api-key-env",
            "NEMO_E2E_ABSENT_KEY",
        ][..],
        &["config", "providers", "add", "claude", "--kind", "anthropic", "--model", "claude-model"]
            [..],
    ] {
        let added = run_nemo_raw(&config_home, args)?;
        assert!(added.status.success(), "{}", String::from_utf8_lossy(&added.stderr));
    }
    let report = run_nemo_raw(&config_home, &["--json", "doctor"])?;
    let report: Value = serde_json::from_slice(&report.stdout).context("rapport doctor JSON")?;
    let checks = report["data"]["checks"].as_array().context("contrôles absents")?;
    let find = |name: &str| {
        checks
            .iter()
            .find(|check| check["name"] == name)
            .with_context(|| format!("contrôle {name} absent : {checks:?}"))
    };
    assert_eq!(find("ai_profile_local")?["status"], "ok");
    let gem = find("ai_profile_gem")?;
    assert_eq!(gem["status"], "warning");
    let detail = required_string(gem, "detail")?;
    // Le trousseau est injoignable (bus D-Bus introuvable) : la cause est dite en
    // français et la clé passe par la variable déclarée, pas par le trousseau.
    assert!(detail.contains("trousseau système inaccessible"), "{detail}");
    assert!(!detail.contains("No default store"), "{detail}");
    assert!(detail.contains(r#"export NEMO_E2E_ABSENT_KEY="…""#), "{detail}");
    assert!(!detail.contains("set-credential gem"), "{detail}");
    assert!(detail.contains("refresh --profile gem --no-probe"), "{detail}");
    let claude = required_string(find("ai_profile_claude")?, "detail")?;
    assert!(claude.contains("--api-key-env ANTHROPIC_API_KEY"), "{claude}");

    let status = run_nemo_raw(
        &config_home,
        &["--json", "config", "providers", "credential-status", "claude"],
    )?;
    let status: Value = serde_json::from_slice(&status.stdout).context("état de la clé JSON")?;
    assert_eq!(status["data"]["keyring_failure"], "unavailable", "{status}");
    let error = status["data"]["keyring_error"].as_str().unwrap_or_default();
    assert!(error.contains("trousseau système inaccessible"), "{status}");
    let human =
        run_nemo_raw(&config_home, &["config", "providers", "credential-status", "claude"])?;
    let human = String::from_utf8_lossy(&human.stdout);
    assert!(human.contains("--api-key-env ANTHROPIC_API_KEY"), "{human}");

    // Le trousseau est vérifié avant la saisie : la clé n'est pas demandée pour
    // rien, et l'erreur nomme la variable qui la remplace.
    let refused = run_nemo_raw(&config_home, &["config", "providers", "set-credential", "claude"])?;
    assert!(!refused.status.success());
    let stderr = String::from_utf8_lossy(&refused.stderr);
    assert!(stderr.contains("trousseau système inaccessible"), "{stderr}");
    assert!(stderr.contains("--api-key-env ANTHROPIC_API_KEY"), "{stderr}");
    // Le masquage des secrets laisse le conseil lisible.
    assert!(stderr.contains(r#"(`export ANTHROPIC_API_KEY="…"`)"#), "{stderr}");
    assert!(!stderr.contains("saisie masquée"), "{stderr}");
    assert!(!stderr.contains("réessaie"), "{stderr}");

    // La découverte des modèles échoue avant tout appel réseau, avec la même aide.
    let models =
        run_nemo_raw(&config_home, &["config", "providers", "models", "--profile", "claude"])?;
    assert!(!models.status.success());
    let stderr = String::from_utf8_lossy(&models.stderr);
    assert!(stderr.contains("trousseau système inaccessible"), "{stderr}");
    assert!(stderr.contains(r#"(`export ANTHROPIC_API_KEY="…"`)"#), "{stderr}");
    let defaults = required_string(find("ai_defaults")?, "detail")?;
    assert!(defaults.contains("text_generation → local"), "{defaults}");
    Ok(())
}

/// Des commandes lancées en même temps qui modifient chacune le registre ne
/// perdent aucun changement : chacune repart de ce que les autres ont écrit.
#[cfg(target_os = "linux")]
#[test]
fn concurrent_provider_commands_keep_every_profile() -> Result<()> {
    let config_home = tempfile::tempdir()?;
    let ids: Vec<String> = (0..6).map(|index| format!("local-{index}")).collect();
    let children = ids
        .iter()
        .map(|id| {
            nemo_command(
                config_home.path(),
                &["config", "providers", "add", id, "--kind", "ollama", "--model", "qwen-test"],
            )
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .context("lancement d'un ajout concurrent")
        })
        .collect::<Result<Vec<_>>>()?;
    // Chaque échec dit quelle commande a échoué et pourquoi : un verrou tenu trop
    // longtemps (`réessaie dans un instant`) se distingue ainsi d'un profil perdu.
    for (id, child) in ids.iter().zip(children) {
        let output = child.wait_with_output()?;
        assert!(
            output.status.success(),
            "`providers add {id}` a échoué ({}) : {}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        );
    }
    let listed = run_nemo_raw(config_home.path(), &["--json", "config", "providers", "list"])?;
    assert!(listed.status.success(), "{}", String::from_utf8_lossy(&listed.stderr));
    let listed = String::from_utf8_lossy(&listed.stdout);
    for id in &ids {
        assert!(listed.contains(&format!("\"{id}\"")), "{id} perdu : {listed}");
    }
    Ok(())
}

/// `providers add` sur la même cible garde tarification, mode de sortie et
/// valeurs rafraîchies ; un autre modèle les remet à zéro et le dit.
#[cfg(target_os = "linux")]
#[test]
fn provider_add_keeps_model_values_until_the_target_changes() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let vault = workspace.path().join("vault");
    let config_home = workspace.path().join("config");
    let providers_file = config_home.join("nemo").join("ai").join("providers.toml");
    fs::create_dir_all(providers_file.parent().context("dossier du registre")?)?;
    fs::write(
        &providers_file,
        r#"schema_version = 1

[providers]
schema_version = 5

[[providers.providers]]
id = "cloud"
kind = "openai"
model = "gpt-a"
timeout_seconds = 300
structured_output_mode = "json_object"
max_context_tokens = 128000
max_supported_output_tokens = 16000

[providers.providers.pricing]
version = "2026-12"
currency = "EUR"
input_per_million = 1.0
output_per_million = 2.0

[providers.providers.discovered]
max_context_tokens = 128000
refreshed_at = "2026-12-01T00:00:00Z"
"#,
    )?;
    let nemo = |args: &[&str]| run_nemo(&vault, &config_home, string_args(args));
    let add = |model: &str| {
        nemo(&["config", "providers", "add", "cloud", "--kind", "openai", "--model", model])
    };

    let same = add("gpt-a")?;
    assert_eq!(same["target_change"], Value::Null, "{same}");
    let profile = &same["registry"]["providers"][0];
    assert_eq!(profile["structured_output_mode"], "json_object", "{profile}");
    assert_eq!(profile["pricing"]["currency"], "EUR", "{profile}");
    assert_eq!(profile["discovered"]["max_context_tokens"], 128000, "{profile}");
    assert_eq!(profile["max_context_tokens"], 128000, "{profile}");

    let moved = add("gpt-b")?;
    let reset = &moved["target_change"]["reset"];
    for value in
        ["context_window", "output_limit", "refreshed_values", "pricing", "structured_output_mode"]
    {
        assert!(
            reset.as_array().is_some_and(|reset| reset.contains(&Value::from(value))),
            "{value} : {moved}"
        );
    }
    let profile = &moved["registry"]["providers"][0];
    assert_eq!(profile["pricing"], Value::Null, "{profile}");
    assert_eq!(profile["max_context_tokens"], Value::Null, "{profile}");
    assert_eq!(profile["timeout_seconds"], 300, "le délai est un choix de l'utilisateur");

    // Un autre type garde aussi le délai, sans option pour le changer.
    let other_kind = nemo(&[
        "config",
        "providers",
        "add",
        "cloud",
        "--kind",
        "openai-compatible",
        "--base-url",
        "https://compatible.example/v1",
        "--model",
        "gpt-b",
    ])?;
    assert_eq!(other_kind["registry"]["providers"][0]["timeout_seconds"], 300, "{other_kind}");
    Ok(())
}

/// Variable de clé et autorisation HTTP restent tant que l'adresse ne change
/// pas, ne suivent jamais vers une autre et se retirent par option explicite.
#[cfg(target_os = "linux")]
#[test]
fn provider_add_keeps_key_variable_and_http_trust_only_for_the_same_address() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let vault = workspace.path().join("vault");
    let config_home = workspace.path().join("config");
    let add = |extra: &[&str]| {
        let mut args = vec![
            "config",
            "providers",
            "add",
            "local",
            "--kind",
            "openai-compatible",
            "--model",
            "m",
        ];
        args.extend_from_slice(extra);
        run_nemo(&vault, &config_home, string_args(&args))
    };

    add(&[
        "--base-url",
        "http://llm.home.arpa/v1",
        "--allow-insecure-http",
        "--api-key-env",
        "LLM_KEY",
    ])?;
    let same = add(&[])?;
    let profile = &same["registry"]["providers"][0];
    assert_eq!(profile["credential_env"], "LLM_KEY", "{profile}");
    assert_eq!(profile["allow_insecure_http"], true, "{profile}");
    assert_eq!(same["dropped_target_settings"], Value::Null, "{same}");

    let moved = add(&["--base-url", "https://llm.example/v1"])?;
    let profile = &moved["registry"]["providers"][0];
    assert_eq!(profile["credential_env"], Value::Null, "{profile}");
    assert_ne!(profile["allow_insecure_http"], true, "{profile}");
    let dropped = &moved["dropped_target_settings"];
    assert_eq!(dropped["credential_env"], "LLM_KEY", "{moved}");
    assert_eq!(dropped["allow_insecure_http"], true, "{moved}");

    // Même adresse : les options explicites retirent variable et autorisation.
    add(&["--api-key-env", "LLM_KEY", "--allow-insecure-http"])?;
    let strict = add(&["--no-api-key-env", "--https-only"])?;
    let profile = &strict["registry"]["providers"][0];
    assert_eq!(profile["credential_env"], Value::Null, "{profile}");
    assert_ne!(profile["allow_insecure_http"], true, "{profile}");
    assert_eq!(strict["dropped_target_settings"], Value::Null, "{strict}");

    // Revenir vers HTTP distant redemande une autorisation explicite.
    let back = run_nemo_raw(
        &config_home,
        &[
            "config",
            "providers",
            "add",
            "local",
            "--kind",
            "openai-compatible",
            "--model",
            "m",
            "--base-url",
            "http://llm.home.arpa/v1",
        ],
    )?;
    assert_eq!(back.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&back.stderr);
    assert!(stderr.contains("--allow-insecure-http"), "{stderr}");
    Ok(())
}

/// Le refus d'HTTP en clair nomme ce que la commande qui échoue accepte :
/// `setup` n'a pas `--allow-insecure-http`, `connections add` l'a.
#[cfg(target_os = "linux")]
#[test]
fn the_http_refusal_names_what_the_failing_command_accepts() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let vault = workspace.path().join("vault");
    let config_home = workspace.path().join("config");
    let vault_arg = vault.to_string_lossy().into_owned();

    let setup = run_nemo_raw(
        &config_home,
        &[
            "setup",
            "--vault",
            &vault_arg,
            "--provider",
            "openai-compatible",
            "--model",
            "m",
            "--base-url",
            "http://llm.home.arpa/v1",
        ],
    )?;
    assert_eq!(setup.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&setup.stderr);
    assert!(stderr.contains("nemo config providers connections add"), "{stderr}");
    assert!(!stderr.contains("ajoute `--allow-insecure-http`"), "{stderr}");
    assert!(!vault.exists(), "aucun vault n'est créé : {stderr}");

    let connection = run_nemo_raw(
        &config_home,
        &[
            "config",
            "providers",
            "connections",
            "add",
            "relay",
            "--kind",
            "openai-compatible",
            "--base-url",
            "http://llm.home.arpa/v1",
        ],
    )?;
    assert_eq!(connection.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&connection.stderr);
    assert!(stderr.contains("ajoute `--allow-insecure-http` à cette commande"), "{stderr}");
    Ok(())
}

/// Un rafraîchissement qui n'a rien pu lire ne se présente pas comme « à jour » :
/// le bilan le dit, le statut JSON est `incomplete` et la commande échoue.
#[cfg(target_os = "linux")]
#[test]
fn provider_refresh_that_reads_nothing_is_not_reported_as_up_to_date() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let config_home = workspace.path().join("config");
    let nemo = |args: &[&str]| run_nemo_raw(&config_home, args);
    let added = nemo(&[
        "config",
        "providers",
        "add",
        "local",
        "--kind",
        "ollama",
        "--base-url",
        "http://127.0.0.1:1",
        "--model",
        "m",
    ])?;
    assert!(added.status.success(), "{}", String::from_utf8_lossy(&added.stderr));

    // Serveur injoignable.
    let human = nemo(&["config", "providers", "refresh", "--no-probe"])?;
    let stdout = String::from_utf8_lossy(&human.stdout);
    let stderr = String::from_utf8_lossy(&human.stderr);
    assert_eq!(human.status.code(), Some(2), "{stdout}{stderr}");
    assert!(stdout.contains("aucun profil interrogé"), "{stdout}");
    assert!(!stdout.contains("à jour"), "{stdout}");
    assert!(stderr.contains("`nemo config providers refresh --no-probe`"), "{stderr}");
    let json = nemo(&["--json", "config", "providers", "refresh", "--no-probe"])?;
    assert_eq!(json.status.code(), Some(2));
    let envelope: Value = serde_json::from_slice(&json.stdout)?;
    assert_eq!(envelope["data"]["status"], "incomplete", "{envelope}");

    // Clé introuvable (trousseau injoignable, aucune variable d'environnement).
    let added =
        nemo(&["config", "providers", "add", "cloud", "--kind", "openai", "--model", "gpt-x"])?;
    assert!(added.status.success(), "{}", String::from_utf8_lossy(&added.stderr));
    let advice = String::from_utf8_lossy(&added.stdout);
    // OpenAI ne publie aucune limite : `refresh` ne les lirait pas, seule la déclaration les donne.
    assert!(!advice.contains("providers refresh"), "{advice}");
    assert!(advice.contains("nemo config providers set-model-limits cloud"), "{advice}");
    let keyless =
        nemo(&["--json", "config", "providers", "refresh", "--profile", "cloud", "--no-probe"])?;
    assert_eq!(keyless.status.code(), Some(2), "{}", String::from_utf8_lossy(&keyless.stderr));
    let envelope: Value = serde_json::from_slice(&keyless.stdout)?;
    assert_eq!(envelope["data"]["status"], "incomplete", "{envelope}");
    assert_eq!(envelope["data"]["unreachable"][0]["profile"], "cloud", "{envelope}");
    Ok(())
}

/// Un compte dont la liste des modèles répond 401 ne reçoit aucun test : le
/// serveur ne voit que la lecture de la liste, jamais un POST de sondage.
#[cfg(target_os = "linux")]
#[test]
fn provider_refresh_sends_no_probe_to_an_account_the_server_refuses() -> Result<()> {
    use std::io::{Read as _, Write as _};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};

    let workspace = tempfile::tempdir()?;
    let config_home = workspace.path().join("config");
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    listener.set_nonblocking(true)?;
    let base_url = format!("http://{}/v1", listener.local_addr()?);
    let stop = Arc::new(AtomicBool::new(false));
    let seen = Arc::new(Mutex::new(Vec::<String>::new()));
    let server = {
        let (stop, seen) = (Arc::clone(&stop), Arc::clone(&seen));
        std::thread::spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                let Ok((mut stream, _)) = listener.accept() else {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                    continue;
                };
                let _ = stream.set_nonblocking(false);
                let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(2)));
                let mut buffer = [0_u8; 8192];
                let read = stream.read(&mut buffer).unwrap_or(0);
                let text = String::from_utf8_lossy(&buffer[..read]);
                if let (Some(line), Ok(mut seen)) = (text.lines().next(), seen.lock()) {
                    seen.push(line.to_owned());
                }
                let body = r#"{"error":{"message":"invalid key"}}"#;
                let response = format!(
                    "HTTP/1.1 401 Unauthorized\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(response.as_bytes());
            }
        })
    };
    let nemo = |args: &[&str]| {
        nemo_command(&config_home, args).env("NEMO_E2E_REFUSED_KEY", "sk-refused").output()
    };
    let added = nemo(&[
        "config",
        "providers",
        "add",
        "refused",
        "--kind",
        "openai-compatible",
        "--base-url",
        &base_url,
        "--model",
        "m",
        "--api-key-env",
        "NEMO_E2E_REFUSED_KEY",
    ])?;
    assert!(added.status.success(), "{}", String::from_utf8_lossy(&added.stderr));

    let refresh = nemo(&["--json", "--no-interactive", "config", "providers", "refresh", "--yes"])?;
    stop.store(true, Ordering::Relaxed);
    server.join().map_err(|_| anyhow::anyhow!("serveur interrompu"))?;
    let requests = seen.lock().map_err(|_| anyhow::anyhow!("journal du serveur"))?.clone();
    assert!(requests.iter().any(|line| line.starts_with("GET /v1/models")), "{requests:?}");
    assert!(!requests.iter().any(|line| line.starts_with("POST")), "{requests:?}");
    let envelope: Value = serde_json::from_slice(&refresh.stdout)?;
    assert_eq!(envelope["data"]["status"], "incomplete", "{envelope}");
    assert!(envelope["data"]["accounts"][0]["listing_error"].is_string(), "{envelope}");
    assert!(
        envelope["data"]["accounts"][0]["profiles"][0]["probes"]
            .as_array()
            .is_none_or(|probes| probes.is_empty()),
        "{envelope}"
    );
    Ok(())
}

/// Un rafraîchissement dont une partie des profils seulement a pu être lue le
/// signale (badge « lecture incomplète », statut `incomplete`) sans échouer.
#[cfg(target_os = "linux")]
#[test]
fn provider_refresh_that_reads_only_some_profiles_is_reported_as_incomplete() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let config_home = workspace.path().join("config");
    let nemo = |args: &[&str]| run_nemo_raw(&config_home, args);
    let listing = serde_json::json!({
        "object": "list",
        "data": [{ "id": "m", "object": "model" }]
    })
    .to_string();
    let (base_url, server) = spawn_fake_ollama(vec![listing.clone(), listing])?;
    let base_url = format!("{base_url}/v1");
    for (id, kind, url) in [
        ("reachable", "openai-compatible", base_url.as_str()),
        ("down", "ollama", "http://127.0.0.1:1"),
    ] {
        let added = nemo(&[
            "config",
            "providers",
            "add",
            id,
            "--kind",
            kind,
            "--base-url",
            url,
            "--model",
            "m",
        ])?;
        assert!(added.status.success(), "{}", String::from_utf8_lossy(&added.stderr));
    }

    let human = nemo(&["config", "providers", "refresh", "--no-probe"])?;
    let stdout = String::from_utf8_lossy(&human.stdout);
    let stderr = String::from_utf8_lossy(&human.stderr);
    assert_eq!(human.status.code(), Some(0), "{stdout}{stderr}");
    assert!(stdout.contains("lecture incomplète"), "{stdout}");
    assert!(!stdout.contains("à jour"), "{stdout}");

    let json = nemo(&["--json", "config", "providers", "refresh", "--no-probe"])?;
    assert_eq!(json.status.code(), Some(0), "{}", String::from_utf8_lossy(&json.stderr));
    let envelope: Value = serde_json::from_slice(&json.stdout)?;
    assert_eq!(envelope["data"]["status"], "incomplete", "{envelope}");
    assert!(envelope["data"]["accounts"][0]["listing_error"].is_null(), "{envelope}");
    assert!(envelope["data"]["accounts"][1]["listing_error"].is_string(), "{envelope}");
    server.join().map_err(|_| anyhow::anyhow!("serveur interrompu"))?;
    Ok(())
}

/// Retirer une connexion dont la clé ne peut pas quitter le trousseau le dit, et
/// nomme la commande qui la retire.
#[cfg(target_os = "linux")]
#[test]
fn connection_remove_names_the_command_when_the_key_stays_in_the_keyring() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let config_home = workspace.path().join("config");
    let nemo = |args: &[&str]| run_nemo_raw(&config_home, args);
    let added = nemo(&[
        "config",
        "providers",
        "connections",
        "add",
        "relay",
        "--kind",
        "ollama",
        "--base-url",
        "http://127.0.0.1:11500",
    ])?;
    assert!(added.status.success(), "{}", String::from_utf8_lossy(&added.stderr));
    let removed = nemo(&["--json", "config", "providers", "connections", "remove", "relay"])?;
    assert!(removed.status.success(), "{}", String::from_utf8_lossy(&removed.stderr));
    let stderr = String::from_utf8_lossy(&removed.stderr);
    let command = "nemo config providers connections remove-credential relay";
    assert!(stderr.contains("n'a pas été retirée du trousseau"), "{stderr}");
    assert!(stderr.contains(command), "{stderr}");
    let envelope: Value = serde_json::from_slice(&removed.stdout)?;
    assert_eq!(envelope["data"]["next_step"], command, "{envelope}");
    Ok(())
}

/// Sans profil déclarant la capacité, l'erreur nomme la capacité et la commande
/// qui ajoute un profil, et `engine set remote` nomme le profil de transcription.
#[cfg(target_os = "linux")]
#[test]
fn a_missing_capability_names_the_command_that_declares_a_profile() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let config_home = workspace.path().join("config");
    let output = run_nemo_raw(&config_home, &["config", "asr", "engine", "set", "remote"])?;
    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!stderr.contains("introuvable"), "{stderr}");
    assert!(stderr.contains("la capacité `transcription`"), "{stderr}");
    assert!(stderr.contains("nemo config providers add"), "{stderr}");
    assert!(
        stderr.contains("--kind gemini --model <modèle> --capability transcription"),
        "{stderr}"
    );
    assert!(stderr.contains("nemo config asr remote set-provider"), "{stderr}");
    assert!(!stderr.contains("--capability <capacité>"), "{stderr}");
    Ok(())
}

/// Retirer le seul profil de transcription alors que le moteur par défaut est
/// `remote` le dit tout de suite, avec les commandes qui y remédient.
#[cfg(target_os = "linux")]
#[test]
fn removing_the_only_transcription_profile_warns_that_remote_is_unresolved() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let config_home = workspace.path().join("config");
    let nemo = |args: &[&str]| run_nemo_raw(&config_home, args);
    let added = nemo(&[
        "config",
        "providers",
        "add",
        "gem-a",
        "--kind",
        "gemini",
        "--model",
        "gemini-test",
        "--capability",
        "transcription",
    ])?;
    assert!(added.status.success(), "{}", String::from_utf8_lossy(&added.stderr));
    let engine = nemo(&["config", "asr", "engine", "set", "remote"])?;
    assert!(engine.status.success(), "{}", String::from_utf8_lossy(&engine.stderr));
    let removed = nemo(&["config", "providers", "remove", "gem-a", "--yes"])?;
    let stdout = String::from_utf8_lossy(&removed.stdout);
    assert!(removed.status.success(), "{stdout}{}", String::from_utf8_lossy(&removed.stderr));
    assert!(stdout.contains("nemo config asr remote set-provider <id>"), "{stdout}");
    assert!(stdout.contains("nemo config asr engine set <moteur>"), "{stdout}");
    Ok(())
}

/// Retirer la capacité de transcription du seul profil qui la sert le dit ; un
/// changement sans rapport, ou fait quand le moteur n'était déjà plus servi, se tait.
#[cfg(target_os = "linux")]
#[test]
fn dropping_the_transcription_capability_warns_once_that_remote_is_unresolved() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let config_home = workspace.path().join("config");
    let nemo = |args: &[&str]| -> Result<String> {
        let output = run_nemo_raw(&config_home, args)?;
        if !output.status.success() {
            bail!("{args:?} : {}", String::from_utf8_lossy(&output.stderr));
        }
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    };
    nemo(&[
        "config",
        "providers",
        "add",
        "gem-a",
        "--kind",
        "gemini",
        "--model",
        "gemini-test",
        "--capability",
        "transcription",
    ])?;
    nemo(&["config", "providers", "add", "loc", "--kind", "ollama", "--model", "qwen3:8b"])?;
    nemo(&["config", "asr", "engine", "set", "remote"])?;
    let note = "nemo config asr remote set-provider <id>";

    // Un profil qui ne sert pas la transcription : rien à signaler.
    let unrelated =
        nemo(&["config", "providers", "set-capabilities", "loc", "--capability", "decision"])?;
    assert!(!unrelated.contains(note), "{unrelated}");

    // Le profil qui la sert la perd : le moteur distant n'est plus servi.
    let dropped = nemo(&[
        "config",
        "providers",
        "set-capabilities",
        "gem-a",
        "--capability",
        "text_generation",
    ])?;
    assert!(dropped.contains(note), "{dropped}");
    assert!(dropped.contains("nemo config asr engine set <moteur>"), "{dropped}");

    // Déjà non servi avant ce changement : pas de note répétée.
    let again = nemo(&[
        "config",
        "providers",
        "set-capabilities",
        "loc",
        "--capability",
        "text_generation",
    ])?;
    assert!(!again.contains(note), "{again}");
    Ok(())
}

/// Un `refresh` qui retire le seul profil de transcription le dit, sur la sortie d'erreur.
#[cfg(target_os = "linux")]
#[test]
fn a_refresh_retiring_the_only_transcription_profile_warns_that_remote_is_unresolved() -> Result<()>
{
    let workspace = tempfile::tempdir()?;
    let config_home = workspace.path().join("config");
    let listing = serde_json::json!({ "models": [{ "name": "models/autre-modele" }] }).to_string();
    let missing = serde_json::json!({
        "error": { "code": "model_not_found", "message": "The model does not exist" }
    })
    .to_string();
    let (base_url, server) = spawn_fake_server_with(
        vec![(200, listing), (404, missing.clone()), (404, missing)],
        |_| {},
    )?;
    let nemo = |args: &[&str]| -> Result<Output> {
        let output =
            nemo_command(&config_home, args).env("NEMO_TEST_GEMINI_KEY", "cle-de-test").output()?;
        if !output.status.success() {
            bail!("{args:?} : {}", String::from_utf8_lossy(&output.stderr));
        }
        Ok(output)
    };
    nemo(&[
        "config",
        "providers",
        "add",
        "gem-a",
        "--kind",
        "gemini",
        "--base-url",
        &base_url,
        "--model",
        "gemini-test",
        "--capability",
        "transcription",
        "--api-key-env",
        "NEMO_TEST_GEMINI_KEY",
    ])?;
    nemo(&["config", "asr", "engine", "set", "remote"])?;
    let refreshed = nemo(&[
        "--yes",
        "config",
        "providers",
        "refresh",
        "--remove-missing",
        "--profile",
        "gem-a",
    ])?;
    // Le serveur attend peut-être encore une requête : on ne l'attend pas.
    drop(server);
    let stderr = String::from_utf8_lossy(&refreshed.stderr);
    let stdout = String::from_utf8_lossy(&refreshed.stdout);
    assert!(stderr.contains("nemo config asr remote set-provider <id>"), "{stdout}\n{stderr}");
    Ok(())
}

/// Sans trousseau joignable, changer l'adresse d'un profil reste silencieux : aucun
/// avertissement et l'état dit « trousseau indisponible ». Une clé rangée depuis une
/// autre session pourrait s'y trouver : l'ancienne adresse reste donc notée, pour que
/// cette clé ne parte jamais vers la nouvelle (le mode privé du registre est vérifié
/// dans nemo-ai).
// Seul Linux coupe le trousseau (bus D-Bus introuvable) : ailleurs, celui de la
// machine répondrait et l'état ne serait pas « indisponible ».
#[cfg(target_os = "linux")]
#[test]
fn retargeting_without_a_keyring_stays_quiet_and_keeps_the_old_binding() -> Result<()> {
    let config_home = tempfile::tempdir()?;
    for url in ["https://a.example/v1", "https://b.example/v1"] {
        let args = [
            "config",
            "providers",
            "add",
            "cloud",
            "--kind",
            "openai-compatible",
            "--base-url",
            url,
            "--model",
            "m",
        ];
        let output = run_nemo_raw(config_home.path(), &args)?;
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{stderr}");
        assert!(!stderr.contains("Avertissement"), "{stderr}");
    }
    // Le trousseau ne répond pas : on ne sait pas s'il garde une clé, la liaison
    // à l'ancienne adresse est conservée.
    let ledger = config_home.path().join("nemo").join("ai").join("credential-bindings.toml");
    let ledger = fs::read_to_string(&ledger)?;
    assert!(ledger.contains("a.example") && !ledger.contains("b.example"), "{ledger}");

    let status = run_nemo_raw(
        config_home.path(),
        &["--json", "config", "providers", "credential-status", "cloud"],
    )?;
    assert!(status.status.success(), "{}", String::from_utf8_lossy(&status.stderr));
    let envelope: Value = serde_json::from_slice(&status.stdout)?;
    assert_eq!(envelope["data"]["keyring"], "unavailable", "{envelope}");

    let rebind = run_nemo_raw(
        config_home.path(),
        &["--yes", "config", "providers", "rebind-credential", "cloud"],
    )?;
    assert_eq!(rebind.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&rebind.stderr);
    assert!(
        stderr
            .contains("la clé du profil `cloud` n'a pas été liée : trousseau système inaccessible"),
        "{stderr}"
    );
    Ok(())
}

/// Lire le registre (doctor, liste, état d'une clé) ne le réécrit pas : un
/// ancien registre reste tel quel, et lisible par la version qui l'a écrit.
#[cfg(target_os = "linux")]
#[test]
fn reading_commands_leave_an_old_provider_registry_untouched() -> Result<()> {
    let legacy = "schema_version = 1\ndefault_provider = \"old\"\n\n[[providers]]\nid = \"old\"\nkind = \"ollama\"\nmodel = \"qwen-test\"\nmax_output_tokens = 4096\n";
    let current = "schema_version = 1\n\n[providers]\nschema_version = 3\n\n[[providers.providers]]\nid = \"old\"\nkind = \"ollama\"\nmodel = \"qwen-test\"\ncapabilities = [\"text_generation\"]\n\n[providers.default_providers]\ntext_generation = \"old\"\n";
    for (relative, content) in [("providers.toml", legacy), ("ai/providers.toml", current)] {
        let config_home = tempfile::tempdir()?;
        let nemo = config_home.path().join("nemo");
        let path = nemo.join(relative);
        fs::create_dir_all(path.parent().context("dossier du registre")?)?;
        fs::write(&path, content)?;
        let modified = fs::metadata(&path)?.modified()?;
        for args in [
            &["--json", "doctor"][..],
            &["config", "providers", "list"][..],
            &["config", "providers", "credential-status", "old"][..],
        ] {
            let output = run_nemo_raw(config_home.path(), args)?;
            assert!(
                output.status.success(),
                "{args:?} : {}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
        assert_eq!(fs::read_to_string(&path)?, content, "{relative}");
        assert_eq!(fs::metadata(&path)?.modified()?, modified, "{relative}");
        if relative == "providers.toml" {
            assert!(!nemo.join("ai").join("providers.toml").exists());
        }
    }
    Ok(())
}

#[test]
fn a_corrupt_defaults_file_is_named_and_repaired_by_a_full_reset() -> Result<()> {
    let config_home = tempfile::tempdir()?;
    let defaults = config_home.path().join("nemo").join("defaults.toml");
    fs::create_dir_all(defaults.parent().context("dossier de configuration")?)?;
    let corrupt = "schema_version = 2\n[values\n\"quiz.count\" = \"5\"\n";
    fs::write(&defaults, corrupt)?;

    // Une commande qui a besoin des préférences échoue sur une seule ligne qui
    // nomme le fichier et la réparation.
    let failed = run_nemo_raw(config_home.path(), &["year", "list"])?;
    assert_eq!(failed.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&failed.stderr);
    assert_eq!(stderr.matches("illisible").count(), 1, "{stderr}");
    assert!(stderr.contains(&defaults.display().to_string()), "{stderr}");
    assert!(stderr.contains("nemo config defaults reset"), "{stderr}");
    assert!(!stderr.contains("migration ASR"), "{stderr}");

    // L'aide et la liste des clés restent disponibles.
    assert!(run_nemo_raw(config_home.path(), &["--help"])?.status.success());
    assert!(run_nemo_raw(config_home.path(), &["config", "defaults", "list"])?.status.success());

    // Le reset complet répare et garde une copie de l'ancien fichier.
    let reset = run_nemo_raw(config_home.path(), &["--json", "config", "defaults", "reset"])?;
    assert!(reset.status.success(), "{}", String::from_utf8_lossy(&reset.stderr));
    let envelope: Value = serde_json::from_slice(&reset.stdout)?;
    let backup = PathBuf::from(required_string(&envelope["data"], "backup")?);
    assert_eq!(fs::read_to_string(&backup)?, corrupt);
    assert!(run_nemo_raw(config_home.path(), &["config", "defaults", "show"])?.status.success());
    Ok(())
}

#[test]
fn doctor_reports_a_corrupt_defaults_file_as_a_check_and_runs_the_others() -> Result<()> {
    let config_home = tempfile::tempdir()?;
    let defaults = config_home.path().join("nemo").join("defaults.toml");
    fs::create_dir_all(defaults.parent().context("dossier de configuration")?)?;
    fs::write(&defaults, "schema_version = 2\n[values\n")?;

    // Le diagnostic échoue, mais rend un rapport complet au lieu de s'arrêter.
    let doctor = run_nemo_raw(config_home.path(), &["--json", "doctor"])?;
    assert!(!doctor.status.success());
    let envelope: Value = serde_json::from_slice(&doctor.stdout)?;
    let checks = envelope["data"]["checks"].as_array().context("contrôles absents")?;
    let check = |name: &str| checks.iter().find(|check| check["name"] == name);
    let user_defaults = check("user_defaults").context("contrôle user_defaults absent")?;
    assert_eq!(user_defaults["status"], "error");
    let detail = required_string(user_defaults, "detail")?;
    assert!(detail.contains(&defaults.display().to_string()), "{detail}");
    assert!(detail.contains("nemo config defaults reset"), "{detail}");
    // Le vault, dont le chemin vient de ce fichier, ne répète pas l'erreur.
    let vault = check("vault_configuration").context("contrôle du vault absent")?;
    assert_eq!(vault["status"], "warning");
    assert!(!required_string(vault, "detail")?.contains("illisible ("), "{vault}");
    assert!(!String::from_utf8_lossy(&doctor.stderr).contains("migration des profils"));
    // Les autres sources restent diagnostiquées, avec les valeurs livrées.
    assert!(check("asr_engine").is_none(), "{checks:?}");
    assert!(check("asr_default_model").is_some(), "{checks:?}");
    assert!(check("asr_transcribe_set").is_some(), "{checks:?}");
    assert!(checks.len() > 3, "{checks:?}");
    Ok(())
}

#[test]
fn nemo_pdf_only_redirects_its_theme_commands() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let config_home = workspace.path().join("config");
    let missing_vault = workspace.path().join("absent");
    let missing_vault = missing_vault.to_string_lossy();
    for (old, expected, refused) in [
        (&["pdf", "theme", "list"][..], "`nemo config pdf theme list`", ""),
        (&["pdf", "extract", "cours.pdf"][..], "`nemo extract`", "config pdf extract"),
        (&["pdf", "build"][..], "`nemo build`", "config pdf build"),
    ] {
        let mut arguments = vec!["--vault", missing_vault.as_ref()];
        arguments.extend(old);
        let output = run_nemo_raw(&config_home, &arguments)?;
        assert!(!output.status.success(), "{old:?}");
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(error.contains(expected), "{error}");
        if !refused.is_empty() {
            assert!(!error.contains(refused), "{error}");
        }
    }
    Ok(())
}

#[test]
fn an_old_command_form_names_its_replacement_without_touching_anything() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let config_home = workspace.path().join("config");
    let missing_vault = workspace.path().join("absent");
    let missing_vault = missing_vault.to_string_lossy();

    for (old, replacement) in [
        (&["deps", "install", "typst"][..], "`nemo deps tools install typst`"),
        (
            &["course", "transcription-profile-set", "c1", "--language", "en"][..],
            "`nemo config asr course-profile set c1 --language en`",
        ),
        (
            &["config", "asr", "local", "model", "set-default", "small"][..],
            "`nemo config asr local set-model small`",
        ),
    ] {
        let mut arguments = vec!["--vault", missing_vault.as_ref()];
        arguments.extend(old);
        let output = run_nemo_raw(&config_home, &arguments)?;
        assert!(!output.status.success(), "{old:?}");
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(error.contains("a été déplacée"), "{error}");
        assert!(error.contains(replacement), "{error}");
    }
    // Ni migration, ni journal, ni vault : l'ancienne forme n'a aucun effet.
    assert!(!config_home.exists());
    assert!(!workspace.path().join("absent").exists());
    Ok(())
}

#[test]
fn init_on_an_existing_vault_and_ingest_of_a_missing_file_name_their_fix() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let vault = workspace.path().join("vault");
    let config_home = workspace.path().join("config");
    run_nemo_human(&vault, &config_home, string_args(&["init"]))?;

    let error = run_nemo_human(&vault, &config_home, string_args(&["init"]))
        .err()
        .context("a second init must fail")?
        .to_string();
    assert!(error.contains("nemo setup --vault"), "{error}");
    assert!(error.contains("nemo config defaults set vault.path"), "{error}");

    let missing = workspace.path().join("none.wav");
    let mut args = string_args(&["ingest", "add"]);
    args.push(missing.as_os_str().to_owned());
    args.extend(string_args(&["--source", "professor_lecture"]));
    let error = run_nemo_human(&vault, &config_home, args)
        .err()
        .context("a missing file must fail")?
        .to_string();
    assert!(error.contains("le fichier à importer est introuvable"), "{error}");
    assert!(!error.contains("os error"), "{error}");
    Ok(())
}

/// Journaux, thèmes PDF : tous suivent `XDG_*` sur toutes les plateformes, comme les
/// désinstalleurs les cherchent. Sous Linux, `directories` honore déjà `XDG_*` : ce test
/// ne protège donc que macOS et Windows ; les tests unitaires de `pdf_themes` et de
/// `update::cache_path` comparent les chemins à ceux de `nemo-config` sur toutes les
/// plateformes.
#[test]
fn logs_and_pdf_themes_follow_the_xdg_directories() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let config_home = workspace.path().join("config");
    let output =
        nemo_command(&config_home, &["config", "pdf", "theme", "init", "mon-theme"]).output()?;
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    assert!(config_home.join("nemo/pdf/themes/mon-theme").exists());
    assert!(config_home.join("data/nemo/logs").is_dir());
    Ok(())
}

/// Une entrée ignorée dont le nom n'est pas de l'UTF-8 ne fait paniquer ni la sortie
/// texte ni la sortie JSON de `config pdf theme list`.
#[cfg(target_os = "linux")]
#[test]
fn pdf_theme_list_survives_a_non_utf8_ignored_entry() -> Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let workspace = tempfile::tempdir()?;
    let config_home = workspace.path().join("config");
    let output =
        nemo_command(&config_home, &["config", "pdf", "theme", "init", "mon-theme"]).output()?;
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let themes = config_home.join("nemo/pdf/themes");
    fs::create_dir(themes.join(std::ffi::OsStr::from_bytes(b"mauvais-\xff")))?;
    let plain = nemo_command(&config_home, &["config", "pdf", "theme", "list"]).output()?;
    assert!(plain.status.success(), "{}", String::from_utf8_lossy(&plain.stderr));
    assert!(String::from_utf8_lossy(&plain.stdout).contains("mon-theme"));
    let json =
        nemo_command(&config_home, &["--json", "config", "pdf", "theme", "list"]).output()?;
    assert!(json.status.success(), "{}", String::from_utf8_lossy(&json.stderr));
    let value: Value = serde_json::from_slice(&json.stdout)?;
    let value = &value["data"];
    assert_eq!(value["themes"][0], "mon-theme", "{value}");
    assert_eq!(value["ignored"].as_array().map(Vec::len), Some(1), "{value}");
    Ok(())
}

#[cfg(target_os = "linux")]
#[test]
fn provider_request_accounting_prints_a_sentence_and_not_the_registry() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let vault = workspace.path().join("vault");
    let config_home = workspace.path().join("config");
    let nemo = |args: &[&str]| run_nemo(&vault, &config_home, string_args(args));
    nemo(&["config", "providers", "add", "p1", "--kind", "ollama", "--model", "m"])?;
    let shown = run_nemo_human(
        &vault,
        &config_home,
        string_args(&[
            "config",
            "providers",
            "set-request-accounting",
            "p1",
            "--fixed-overhead-tokens",
            "10",
            "--no-interactive",
        ]),
    )?;
    assert!(shown.contains("ENREGISTRÉ"), "{shown}");
    assert!(shown.contains("`p1`"), "{shown}");
    assert!(!shown.contains("registry."), "{shown}");
    assert!(shown.lines().count() < 20, "{shown}");
    Ok(())
}

/// `ai usage --operation` accepte la même référence courte que `ai show` et refuse
/// une référence inconnue au lieu de rendre un rapport vide.
#[test]
fn ai_usage_resolves_a_short_operation_reference_like_ai_show() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let vault = workspace.path().join("vault");
    let config_home = workspace.path().join("config");
    run_nemo(&vault, &config_home, string_args(&["init", "--timezone", "UTC"]))?;
    let operation_id = "01a298c1-6d14-7632-a276-d53e4205cc11";
    let run_directory = vault.join("ai").join("runs").join(operation_id);
    fs::create_dir_all(&run_directory)?;
    fs::write(
        run_directory.join("run.json"),
        serde_json::to_vec(&serde_json::json!({
            "schema_version": 1,
            "operation_id": operation_id,
            "operation_type": "digest",
            "semantic_version": "1",
            "input_fingerprint": "f",
            "state": "completed",
            "executions": 1,
            "created_at": "2026-12-22T10:00:00Z",
            "updated_at": "2026-12-22T10:00:00Z",
        }))?,
    )?;
    // Deux appels pour l'opération, un pour une autre : un filtre mal résolu ou non
    // transmis ne donnerait pas deux requêtes.
    let store = nemo_ai::AiUsageStore::open(
        config_home.join("data").join("nemo").join("ai").join("usage.sqlite3"),
    )?;
    for id in [operation_id, operation_id, "01ffffff-0000-7000-8000-000000000000"] {
        store.record(&nemo_ai::AiUsageEvent {
            occurred_at: chrono::Utc::now(),
            operation_id: Some(id.to_owned()),
            operation_type: "digest".to_owned(),
            capability: "text_generation".to_owned(),
            provider_profile_id: "p".to_owned(),
            provider_kind: "ollama".to_owned(),
            model: "m".to_owned(),
            status: "succeeded".to_owned(),
            estimated_input_tokens: 10,
            reported_input_tokens: None,
            reported_output_tokens: None,
            reported_total_tokens: None,
            duration_ms: 1,
            retry_count: 0,
            record_kind: nemo_ai::AiUsageRecordKind::LogicalCall,
            stage: None,
            unit_id: None,
            attempt_number: None,
            failure_code: None,
            quota_wait_ms: 0,
            finish_reason: None,
            cost: None,
            currency: None,
            pricing_version: None,
            reserved_output_tokens: None,
            input_audio_bytes: None,
            input_audio_ms: None,
        })?;
    }
    drop(store);
    let full =
        run_nemo(&vault, &config_home, string_args(&["ai", "usage", "--operation", operation_id]))?;
    let by_prefix =
        run_nemo(&vault, &config_home, string_args(&["ai", "usage", "--operation", "01a2"]))?;
    assert_eq!(full, by_prefix);
    assert_eq!(full.pointer("/total/request_count"), Some(&serde_json::json!(2)), "{full}");
    let vault_arg = vault.display().to_string();
    let unknown =
        run_nemo_raw(&config_home, &["--vault", &vault_arg, "ai", "usage", "--operation", "ffff"])?;
    assert!(!unknown.status.success());
    let stderr = String::from_utf8_lossy(&unknown.stderr);
    assert!(stderr.contains("opération IA") && stderr.contains("ffff"), "{stderr}");
    Ok(())
}

/// Une sortie humaine de configuration ne montre ni clé interne (`snake_case`,
/// chemin pointé) ni dump du registre : des phrases, pas un tableau Champ/Valeur.
#[cfg(target_os = "linux")]
fn assert_plain_outcome(shown: &str) {
    assert!(!shown.contains("registry."), "{shown}");
    assert!(!shown.contains("Champ"), "{shown}");
    for line in shown.lines() {
        let first = line.trim_start_matches(['│', '|', ' ']).split(['│', '|']).next().unwrap_or("");
        let first = first.trim();
        let internal = !first.contains(' ') && (first.contains('_') || first.contains('.'));
        assert!(!internal, "clé interne `{first}` dans la sortie :\n{shown}");
    }
}

#[cfg(target_os = "linux")]
#[test]
fn provider_set_commands_print_sentences_and_not_the_registry() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let vault = workspace.path().join("vault");
    let config_home = workspace.path().join("config");
    let nemo = |args: &[&str]| run_nemo(&vault, &config_home, string_args(args));
    nemo(&["config", "providers", "add", "p1", "--kind", "ollama", "--model", "m"])?;
    nemo(&["config", "providers", "add", "p2", "--kind", "ollama", "--model", "m"])?;
    let commands: [&[&str]; 6] = [
        &["set-fallbacks", "p1", "--fallback", "p2"],
        &["set-model-limits", "p1", "--max-context-tokens", "16384"],
        &["set-tokenizer", "p1", "--uncertainty-percent", "7"],
        &["set-budget-ratios", "p1", "--context-overhead-divisor", "10"],
        &["set-runtime", "p1", "--rpm", "30"],
        &["set-retry", "p1", "--max-attempts", "3"],
    ];
    for command in commands {
        let mut args = vec!["config", "providers"];
        args.extend(command);
        args.push("--no-interactive");
        let shown = run_nemo_human(&vault, &config_home, string_args(&args))?;
        assert!(shown.contains("ENREGISTRÉ"), "{command:?} : {shown}");
        assert!(shown.contains("`p1`"), "{command:?} : {shown}");
        assert_plain_outcome(&shown);
        assert!(shown.lines().count() < 20, "{command:?} : {shown}");
    }
    Ok(())
}

#[cfg(target_os = "linux")]
#[test]
fn asr_defaults_and_provider_default_commands_print_sentences() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let vault = workspace.path().join("vault");
    let config_home = workspace.path().join("config");
    let human = |args: &[&str]| -> Result<String> {
        let mut args = args.to_vec();
        args.push("--no-interactive");
        run_nemo_human(&vault, &config_home, string_args(&args))
    };
    run_nemo(
        &vault,
        &config_home,
        string_args(&["config", "providers", "add", "p1", "--kind", "ollama", "--model", "m"]),
    )?;
    let commands: [(&[&str], &str); 13] = [
        (&["config", "asr", "set-language", "fr"], "Langue de transcription : fr."),
        (&["config", "asr", "local", "set-timeout", "900"], "900 s"),
        (&["config", "asr", "local", "set-whisper-cpp-program", "whisper-cli"], "`whisper-cli`"),
        (
            &["config", "asr", "local", "transcribe-set", "clone", "standard", "mon-set"],
            "`mon-set`",
        ),
        (&["config", "asr", "local", "transcribe-set", "validate", "mon-set"], "VALIDE"),
        (&["config", "asr", "local", "transcribe-set", "set-default", "mon-set"], "`mon-set`"),
        (&["config", "defaults", "set", "update.check", "false"], "`update.check`"),
        (&["config", "providers", "defaults", "set", "text-generation", "p1"], "`p1`"),
        (&["config", "providers", "defaults", "clear", "text-generation"], "`p1`"),
        (&["config", "defaults", "reset", "update.check"], "`update.check`"),
        (
            &["config", "asr", "engine", "set", "faster-whisper"],
            "Moteur par défaut : faster-whisper",
        ),
        (&["config", "asr", "local", "set-model", "small"], "Modèle par défaut : small"),
        (&["config", "asr", "local", "set-engine", "whisper.cpp"], "Moteur local : whisper.cpp"),
    ];
    for (command, expected) in commands {
        let shown = human(command)?;
        assert!(shown.contains(expected), "{command:?} : {shown}");
        assert_plain_outcome(&shown);
        assert!(!shown.contains("status"), "{command:?} : {shown}");
        assert!(shown.lines().count() < 20, "{command:?} : {shown}");
    }
    Ok(())
}

/// Une destination d'export refusée est signalée avant toute saisie de phrase
/// secrète, avec le chemin et l'option qui règle le problème.
/// Tous les fichiers réguliers sous `root`, sans suivre de lien.
fn walk_files(root: &Path) -> Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(directory) = pending.pop() {
        for entry in fs::read_dir(&directory)? {
            let entry = entry?;
            let kind = entry.file_type()?;
            if kind.is_dir() {
                pending.push(entry.path());
            } else if kind.is_file() {
                files.push(entry.path());
            }
        }
    }
    Ok(files)
}

#[test]
fn leftovers_of_a_killed_command_are_swept_by_the_next_command_and_reported_by_doctor() -> Result<()>
{
    let workspace = tempfile::tempdir()?;
    let vault = workspace.path().join("vault");
    let config_home = workspace.path().join("config");
    let text = workspace.path().join("support.txt");
    fs::write(&text, "Le present perfect associe have et le participe passé.")?;
    run_nemo(&vault, &config_home, string_args(&["init", "--timezone", "UTC"]))?;
    run_nemo(&vault, &config_home, string_args(&["year", "new", "2026-2027"]))?;
    let course = run_nemo(&vault, &config_home, string_args(&["course", "new", "Anglais"]))?;
    let course_id = required_string(&course, "id")?.to_owned();
    let mut ingest = string_args(&["ingest", "add"]);
    ingest.push(text.as_os_str().to_owned());
    ingest.extend(string_args(&["--source", "professor_material", "--course", &course_id]));
    run_nemo(&vault, &config_home, ingest)?;

    // Ce qu'un `kill -9` laisse : les auteurs n'existent plus, leurs verrous sont libres.
    let long_ago = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
    let age = |path: &Path| -> Result<()> {
        fs::OpenOptions::new().write(true).open(path)?.set_modified(long_ago)?;
        Ok(())
    };
    let material = walk_files(&vault.join("academic-years"))?
        .into_iter()
        .find(|path| {
            path.file_name().is_some_and(|name| name.to_string_lossy().starts_with("original"))
        })
        .context("original importé")?;
    let copy_leftover =
        material.with_file_name(".nemo-copy-0198aabbccddeeff0011223344556604.partial");
    fs::write(&copy_leftover, vec![9_u8; 4096])?;
    age(&copy_leftover)?;
    let upload_leftover = vault.join(".nemo/work/upload/0198-dead");
    fs::create_dir_all(upload_leftover.join("received"))?;
    fs::write(upload_leftover.join("lock"), b"")?;
    fs::write(upload_leftover.join("received/partiel.bin"), vec![1_u8; 5000])?;

    let doctor = run_nemo(&vault, &config_home, string_args(&["doctor"]))?;

    assert!(!copy_leftover.exists(), "le partiel d'une copie tuée est retiré");
    assert!(!upload_leftover.exists(), "le dossier d'une réception tuée est retiré");
    let check = doctor["checks"]
        .as_array()
        .and_then(|checks| checks.iter().find(|check| check["name"] == "crash_leftovers"))
        .context("contrôle crash_leftovers")?;
    assert_eq!(check["status"], "ok");
    let detail = check["detail"].as_str().unwrap_or_default();
    assert!(detail.contains("2 reste(s) d'un arrêt brutal retiré(s)"), "{detail}");
    assert!(detail.contains("8,8 Kio"), "{detail}");
    let again = run_nemo(&vault, &config_home, string_args(&["doctor"]))?;
    let detail = again["checks"]
        .as_array()
        .and_then(|checks| checks.iter().find(|check| check["name"] == "crash_leftovers"))
        .and_then(|check| check["detail"].as_str())
        .context("contrôle crash_leftovers")?
        .to_owned();
    assert!(detail.contains("aucun reste"), "{detail}");

    // Un export tué laisse son partiel dans le dossier de sortie : le prochain export l'y retire.
    let out = workspace.path().join("out");
    fs::create_dir(&out)?;
    let export_leftover = out.join(".nemo-pack-0198aabbccddeeff0011223344556605.partial");
    fs::write(&export_leftover, vec![3_u8; 4096])?;
    age(&export_leftover)?;
    let package = out.join("m.nemo-pack");
    let mut export = string_args(&["export", "course", &course_id, "--compression", "fast", "-o"]);
    export.push(package.as_os_str().to_owned());
    run_nemo(&vault, &config_home, export)?;
    assert!(package.exists());
    assert!(
        !export_leftover.exists(),
        "le partiel d'un export tué est retiré par l'export suivant"
    );
    Ok(())
}

#[cfg(unix)]
#[test]
fn clean_previews_crash_leftovers_and_requires_yes_to_remove_them() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let config_home = workspace.path().join("config");
    let vault = vault_with_content(workspace.path(), &config_home)?;
    let leftover = vault.join(".nemo/work/upload/0198-clean-preview");
    fs::create_dir_all(&leftover)?;
    let lock = leftover.join("lock");
    fs::write(&lock, b"")?;
    fs::File::open(&lock)?
        .set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(3600))?;

    let preview = run_nemo(&vault, &config_home, string_args(&["clean", "--level", "0"]))?;
    assert_eq!(preview["applied"], false);
    assert_eq!(preview["eligible"], 1);
    assert!(leftover.exists(), "un aperçu ne retire rien");

    let applied = run_nemo(&vault, &config_home, string_args(&["--yes", "clean", "--level", "0"]))?;
    assert_eq!(applied["applied"], true);
    assert_eq!(applied["eligible"], 1);
    assert!(!leftover.exists(), "--yes applique le balayage");
    Ok(())
}

#[test]
fn backup_retention_previews_removal_and_keeps_the_latest_verified_snapshot() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let config_home = workspace.path().join("config");
    let vault = vault_with_content(workspace.path(), &config_home)?;
    let first = run_nemo(&vault, &config_home, string_args(&["backup"]))?;
    let second = run_nemo(&vault, &config_home, string_args(&["backup"]))?;
    let first_id = required_string(&first["backup"], "backup_id")?.to_owned();
    let second_id = required_string(&second["backup"], "backup_id")?.to_owned();

    let preview = run_nemo(&vault, &config_home, string_args(&["backup", "prune", "--keep", "1"]))?;
    assert_eq!(preview["removed"].as_array().map(Vec::len), Some(0));
    assert_eq!(preview["candidates"].as_array().map(Vec::len), Some(1));
    assert!(vault.join(".nemo/backups").join(&first_id).is_dir());
    assert!(vault.join(".nemo/backups").join(&second_id).is_dir());

    let applied =
        run_nemo(&vault, &config_home, string_args(&["--yes", "backup", "prune", "--keep", "1"]))?;
    assert_eq!(applied["removed"].as_array().map(Vec::len), Some(1));
    let retained = required_string(&applied, "retained_verified")?;
    assert!(vault.join(".nemo/backups").join(retained).is_dir());
    assert!(
        vault.join(".nemo/backups").join(&first_id).exists()
            || vault.join(".nemo/backups").join(&second_id).exists()
    );
    Ok(())
}

/// Un `kill -9` pendant une écriture atomique, un appel IA, une copie de ressource ou une
/// compilation laisse des restes que la commande suivante retire, que `nemo doctor` compte,
/// et qui ne bloquent plus `nemo backup`.
#[cfg(unix)]
#[test]
fn every_kind_of_leftover_of_a_killed_command_is_swept_reported_and_never_blocks_a_backup()
-> Result<()> {
    let workspace = tempfile::tempdir()?;
    let config_home = workspace.path().join("config");
    let vault = vault_with_content(workspace.path(), &config_home)?;
    let long_ago = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
    let age = |path: &Path| -> Result<()> {
        fs::File::open(path)?.set_modified(long_ago)?;
        Ok(())
    };
    let plant = |path: &Path, bytes: usize| -> Result<()> {
        fs::create_dir_all(path.parent().context("dossier parent")?)?;
        fs::write(path, vec![7_u8; bytes])?;
        age(path)
    };
    let original = walk_files(&vault.join("academic-years"))?
        .into_iter()
        .find(|path| {
            path.file_name().is_some_and(|name| name.to_string_lossy().starts_with("original"))
        })
        .context("original importé")?;
    let materials = original.parent().and_then(Path::parent).context("dossier des ressources")?;

    // Écriture atomique tuée dans la configuration (forme actuelle) et dans le vault (forme de la 0.5.2).
    let config_leftover =
        config_home.join("nemo").join(".nemo-write-0198aabbccddeeff0011223344556611.partial");
    plant(&config_leftover, 100)?;
    let legacy_leftover =
        vault.join("ai").join(".providers.toml.4242.01a2a31c76697293ac75281c8c1ade0f.partial");
    plant(&legacy_leftover, 100)?;
    // Appel IA tué avant sa publication : groupe de staging sans propriétaire.
    let staging = vault.join("ai/operation-staging/0198-dead");
    plant(&staging.join("lock"), 0)?;
    plant(&staging.join("operation/operation.json"), 50)?;
    // Copie de ressource tuée : le partiel est parti, le dossier vide reste.
    let empty_material = materials.join("0198aabb-ccdd-7eef-8011-223344556677");
    fs::create_dir_all(&empty_material)?;
    age(&empty_material)?;
    // Compilation PDF tuée : groupe de travail de l'utilisateur.
    let build = config_home.join("data/nemo/work/build/0198-dead");
    plant(&build.join("lock"), 0)?;
    plant(&build.join("document.pdf"), 1000)?;

    let doctor = run_nemo(&vault, &config_home, string_args(&["doctor"]))?;

    for gone in [&config_leftover, &legacy_leftover, &staging, &empty_material, &build] {
        assert!(!gone.exists(), "{} doit être retiré", gone.display());
    }
    let detail = doctor["checks"]
        .as_array()
        .and_then(|checks| checks.iter().find(|check| check["name"] == "crash_leftovers"))
        .and_then(|check| check["detail"].as_str())
        .context("contrôle crash_leftovers")?
        .to_owned();
    assert!(detail.contains("5 reste(s) d'un arrêt brutal retiré(s)"), "{detail}");

    // Le reste d'une écriture tuée ne bloque plus la sauvegarde.
    plant(&legacy_leftover, 100)?;
    run_nemo(&vault, &config_home, string_args(&["backup"]))?;
    assert!(!legacy_leftover.exists());
    Ok(())
}

/// Le parcours de tout le vault n'a pas lieu à chaque commande : une commande ordinaire le
/// saute tant que le dernier est récent, la sauvegarde et `nemo doctor` le font toujours, et
/// une commande ordinaire le refait quand le repère est ancien.
#[cfg(unix)]
#[test]
fn the_whole_vault_walk_runs_at_most_once_per_interval_but_backup_and_doctor_always_sweep()
-> Result<()> {
    let workspace = tempfile::tempdir()?;
    let config_home = workspace.path().join("config");
    let vault = vault_with_content(workspace.path(), &config_home)?;
    let age = |path: &Path, seconds: u64| -> Result<()> {
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(seconds);
        fs::File::open(path)?.set_modified(old)?;
        Ok(())
    };
    let plant = |name: &str| -> Result<PathBuf> {
        let path = vault.join("ai").join(name);
        fs::create_dir_all(path.parent().context("dossier parent")?)?;
        fs::write(&path, b"reste")?;
        age(&path, 3600)?;
        Ok(path)
    };
    let list = |config_home: &Path| run_nemo(&vault, config_home, string_args(&["year", "list"]));
    // Le premier parcours a eu lieu à l'ouverture précédente : le repère est frais.
    list(&config_home)?;
    let stamp = vault.join(".nemo/work/sweep-stamp");
    assert!(stamp.is_file(), "le repère du dernier parcours complet est écrit");

    let skipped = plant(".nemo-write-0198aabbccddeeff0011223344556621.partial")?;
    list(&config_home)?;
    assert!(skipped.exists(), "un repère frais : une commande ordinaire ne parcourt pas le vault");

    run_nemo(&vault, &config_home, string_args(&["backup"]))?;
    assert!(!skipped.exists(), "la sauvegarde balaie toujours en entier avant de copier");

    let due = plant(".nemo-write-0198aabbccddeeff0011223344556622.partial")?;
    age(&stamp, 3600)?;
    list(&config_home)?;
    assert!(!due.exists(), "un repère ancien : la commande ordinaire parcourt de nouveau");

    let by_doctor = plant(".nemo-write-0198aabbccddeeff0011223344556623.partial")?;
    run_nemo(&vault, &config_home, string_args(&["doctor"]))?;
    assert!(!by_doctor.exists(), "doctor balaie toujours en entier");
    Ok(())
}

#[test]
fn export_refuses_an_existing_or_unreachable_destination_with_an_actionable_message() -> Result<()>
{
    let workspace = tempfile::tempdir()?;
    let vault = workspace.path().join("vault");
    let config_home = workspace.path().join("config");
    run_nemo(&vault, &config_home, string_args(&["init", "--timezone", "UTC"]))?;
    run_nemo(&vault, &config_home, string_args(&["year", "new", "2026-2027"]))?;
    let course = run_nemo(&vault, &config_home, string_args(&["course", "new", "Anglais"]))?;
    let course_id = required_string(&course, "id")?;
    let vault_arg = vault.to_string_lossy().into_owned();
    let existing = workspace.path().join("deja.nemo-pack");
    fs::write(&existing, "déjà là")?;
    let existing_arg = existing.to_string_lossy().into_owned();
    let missing = workspace.path().join("nodir").join("x.nemo-pack");
    let missing_arg = missing.to_string_lossy().into_owned();

    let refused = run_nemo_raw(
        &config_home,
        &["--vault", &vault_arg, "export", "course", course_id, "-o", &existing_arg],
    )?;
    assert_eq!(refused.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&refused.stderr);
    assert!(stderr.contains("existe déjà") && stderr.contains("--force"), "{stderr}");
    assert!(!stderr.contains("conflit") && !stderr.contains("package invalide"), "{stderr}");
    assert!(!stderr.contains("Démarrage"), "{stderr}");
    assert_eq!(fs::read_to_string(&existing)?, "déjà là");

    let missing_directory = run_nemo_raw(
        &config_home,
        &["--vault", &vault_arg, "export", "course", course_id, "-o", &missing_arg],
    )?;
    assert_eq!(missing_directory.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&missing_directory.stderr);
    assert!(stderr.contains("nodir") && stderr.contains("n'existe pas"), "{stderr}");
    assert!(!stderr.contains("fichier absent"), "{stderr}");

    // Dossier passé à --output : le fichier déjà présent est détecté avant la saisie de la
    // phrase secrète (en non interactif, --encrypt échouerait sinon sur la saisie).
    let folder = workspace.path().join("sortie");
    fs::create_dir(&folder)?;
    let packed = folder.join("anglais.nemo-pack");
    fs::write(&packed, "déjà là")?;
    let folder_arg = folder.to_string_lossy().into_owned();
    let in_folder = run_nemo_raw(
        &config_home,
        &["--vault", &vault_arg, "export", "course", course_id, "--encrypt", "-o", &folder_arg],
    )?;
    assert_eq!(in_folder.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&in_folder.stderr);
    assert!(stderr.contains("existe déjà") && stderr.contains("--force"), "{stderr}");
    assert!(!stderr.contains("saisie masquée"), "{stderr}");
    assert_eq!(fs::read_to_string(&packed)?, "déjà là");
    Ok(())
}

/// Texte français déterministe d'environ `bytes` octets, pour un cours que les
/// budgets d'un modèle à petite fenêtre découpent en centaines d'appels.
#[cfg(target_os = "linux")]
fn generated_course_text(seed: u64, bytes: usize) -> String {
    const SYLLABLES: [&str; 12] =
        ["ma", "ti", "ro", "ne", "ca", "lu", "vi", "so", "de", "pa", "ri", "mon"];
    let mut state = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
    let mut text = String::with_capacity(bytes + 64);
    while text.len() < bytes {
        for index in 0..9 {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            let pick = usize::try_from(state >> 33).unwrap_or(0);
            text.push_str(SYLLABLES[pick % 12]);
            text.push_str(SYLLABLES[(pick / 12) % 12]);
            text.push(if index == 8 { '.' } else { ' ' });
        }
        text.push(' ');
    }
    text
}

/// Cours d'une séance avec un fournisseur qui refuse toute requête (HTTP 400,
/// jamais rejouée) : de quoi vérifier que chaque commande IA affiche le conseil
/// de reprise de sa propre commande quand la génération échoue.
#[cfg(target_os = "linux")]
fn a_session_with_a_provider_that_rejects_requests(
    workspace: &Path,
) -> Result<(PathBuf, PathBuf, String)> {
    let vault = workspace.join("vault");
    let config_home = workspace.join("config");
    let rejection = serde_json::json!({"error": {"message": "context length exceeded"}});
    let (base_url, _server) =
        spawn_fake_server_with(vec![(400, rejection.to_string()); 12], |_| {})?;
    let nemo = |args: &[&str]| run_nemo(&vault, &config_home, string_args(args));
    nemo(&["setup", "--timezone", "UTC"])?;
    nemo(&[
        "config",
        "providers",
        "add",
        "rejecting",
        "--kind",
        "openai-compatible",
        "--base-url",
        &format!("{base_url}/v1"),
        "--model",
        "petit-modele",
        "--max-context-tokens",
        "32768",
        "--max-supported-output-tokens",
        "4096",
        "--default",
    ])?;
    nemo(&["year", "new", "2026-2027"])?;
    let course = nemo(&["course", "new", "Conseil"])?;
    let course_id = required_string(&course, "id")?.to_owned();
    let session = nemo(&["session", "new", "--course", &course_id, "--date", "2026-11-18"])?;
    let session_id = required_string(&session, "id")?.to_owned();
    let source = workspace.join("support.txt");
    fs::write(&source, generated_course_text(7, 3_000))?;
    let mut ingest = string_args(&["ingest", "add"]);
    ingest.push(source.as_os_str().to_owned());
    ingest.extend(string_args(&["--source", "professor_material", "--session", &session_id]));
    run_nemo(&vault, &config_home, ingest)?;
    nemo(&["digest", "prepare", &session_id])?;
    Ok((vault, config_home, session_id))
}

#[cfg(target_os = "linux")]
fn failure_advice_on_stderr(
    vault: &Path,
    config_home: &Path,
    args: &[&str],
    expected_resume: &str,
) -> Result<String> {
    let mut command_args = vec!["--vault", vault.to_str().context("chemin")?];
    command_args.extend_from_slice(args);
    let output = run_nemo_raw(config_home, &command_args)?;
    assert!(!output.status.success(), "{}", String::from_utf8_lossy(&output.stdout));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("Génération interrompue par le fournisseur"), "{stderr}");
    assert!(stderr.contains("`rejecting`") && stderr.contains("HTTP 400"), "{stderr}");
    assert!(stderr.contains(expected_resume), "{expected_resume} absent de : {stderr}");
    Ok(stderr.into_owned())
}

#[cfg(target_os = "linux")]
#[test]
fn a_failed_digest_run_and_resume_and_topic_suggestions_each_advise_their_own_command() -> Result<()>
{
    let workspace = tempfile::tempdir()?;
    let (vault, config_home, session_id) =
        a_session_with_a_provider_that_rejects_requests(workspace.path())?;

    failure_advice_on_stderr(
        &vault,
        &config_home,
        &["digest", "run", &session_id],
        "Relance `nemo digest run` :",
    )?;
    let runs = run_nemo(&vault, &config_home, string_args(&["digest", "runs", "list"]))?;
    let run_reference = runs[0]["run_reference"]
        .as_str()
        .with_context(|| format!("run en échec absent : {runs}"))?
        .to_owned();
    // Une reprise crée un nouveau run : le conseil nomme celui qu'il faut reprendre
    // maintenant, jamais un emplacement `<run>`.
    let stderr = failure_advice_on_stderr(
        &vault,
        &config_home,
        &["digest", "resume", &run_reference],
        "Relance `nemo digest resume ",
    )?;
    let runs = run_nemo(&vault, &config_home, string_args(&["digest", "runs", "list"]))?;
    let newest = runs[0]["run_reference"].as_str().context("run le plus récent absent")?;
    assert!(stderr.contains(&format!("`nemo digest resume {newest}`")), "{newest} : {stderr}");
    assert!(!stderr.contains("<run>"), "{stderr}");
    failure_advice_on_stderr(
        &vault,
        &config_home,
        &["topics", "suggest", &session_id],
        &format!("Relance `nemo topics suggest {session_id}`"),
    )?;
    Ok(())
}

#[cfg(target_os = "linux")]
#[test]
fn jobs_retry_on_a_failed_digest_refuses_and_leaves_the_run_resumable() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let (vault, config_home, session_id) =
        a_session_with_a_provider_that_rejects_requests(workspace.path())?;
    failure_advice_on_stderr(
        &vault,
        &config_home,
        &["digest", "run", &session_id],
        "Relance `nemo digest run` :",
    )?;
    let runs = run_nemo(&vault, &config_home, string_args(&["digest", "runs", "list"]))?;
    let run_reference = runs[0]["run_reference"].as_str().context("run absent")?.to_owned();
    let job_reference = runs[0]["job_reference"].as_str().context("job absent")?.to_owned();

    let output = run_nemo_raw(
        &config_home,
        &["--vault", vault.to_str().context("chemin")?, "jobs", "retry", &job_reference],
    )?;
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("nemo digest resume"), "{stderr}");

    // Le job n'a pas changé d'état : le run reste reprenable.
    let runs = run_nemo(&vault, &config_home, string_args(&["digest", "runs", "list"]))?;
    assert_eq!(runs[0]["job_state"].as_str(), Some("failed"), "{runs}");
    assert_eq!(runs[0]["can_resume"].as_bool(), Some(true), "{runs}");
    let output = run_nemo_raw(
        &config_home,
        &["--vault", vault.to_str().context("chemin")?, "digest", "resume", &run_reference],
    )?;
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!stderr.contains("n'est pas reprenable"), "{stderr}");
    Ok(())
}

#[cfg(target_os = "linux")]
#[test]
fn a_failed_compact_run_advises_its_own_exact_command() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let (vault, config_home, session_id) =
        a_session_with_a_provider_that_rejects_requests(workspace.path())?;
    let stderr = failure_advice_on_stderr(
        &vault,
        &config_home,
        &["compact", "run", "--mode", "nettoyage", &session_id],
        &format!("Relance `nemo compact run --mode nettoyage {session_id}`"),
    )?;
    assert!(!stderr.contains("<séance>") && !stderr.contains("--detail-level"), "{stderr}");
    Ok(())
}

#[cfg(target_os = "linux")]
#[test]
fn compacting_a_session_without_extracts_explains_why_and_promises_nothing() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let vault = workspace.path().join("vault");
    let config_home = workspace.path().join("config");
    let (base_url, _server) = spawn_fake_server_with(Vec::new(), |_| {})?;
    let nemo = |args: &[&str]| run_nemo(&vault, &config_home, string_args(args));
    nemo(&["setup", "--timezone", "UTC"])?;
    nemo(&[
        "config",
        "providers",
        "add",
        "local",
        "--kind",
        "openai-compatible",
        "--base-url",
        &format!("{base_url}/v1"),
        "--model",
        "petit-modele",
        "--max-context-tokens",
        "32768",
        "--max-supported-output-tokens",
        "4096",
        "--default",
    ])?;
    nemo(&["year", "new", "2026-2027"])?;
    let course = nemo(&["course", "new", "Vide"])?;
    let course_id = required_string(&course, "id")?.to_owned();
    let session = nemo(&["session", "new", "--course", &course_id, "--date", "2026-11-18"])?;
    let session_id = required_string(&session, "id")?.to_owned();
    let output = run_nemo_raw(
        &config_home,
        &[
            "--vault",
            vault.to_str().context("chemin")?,
            "compact",
            "run",
            "--mode",
            "condensation",
            &session_id,
        ],
    )?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{stdout}{}", String::from_utf8_lossy(&output.stderr));
    assert!(stdout.contains("aucune ressource exploitable"), "{stdout}");
    assert!(stdout.contains("nemo doc link") && stdout.contains("nemo transcribe"), "{stdout}");
    assert!(
        !stdout.contains("utilisera ces compactions") && !stdout.contains("Taille"),
        "{stdout}"
    );
    Ok(())
}

/// La variable d'identifiant d'un profil, même sans suffixe de clé usuel, est
/// déclarée au démarrage : un outil lancé avant tout appel IA ne l'hérite pas.
#[cfg(unix)]
#[test]
fn a_custom_credential_variable_is_not_inherited_by_a_tool_launched_before_any_ai_call()
-> Result<()> {
    let workspace = tempfile::tempdir()?;
    let vault = workspace.path().join("vault");
    let config_home = workspace.path().join("config");
    let bin = workspace.path().join("bin");
    fs::create_dir_all(&bin)?;
    let seen = workspace.path().join("seen-names.txt");
    write_executable(
        &bin.join("pdftotext"),
        &format!(
            "#!/bin/sh\n/usr/bin/env | while IFS= read -r line; do echo \"${{line%%=*}}\"; done > '{}'\nprintf 'Texte de la page.\\n\\f'\n",
            seen.display()
        ),
    )?;
    let run = |args: &[&str]| -> Result<Value> {
        let mut command = nemo_command(&config_home, &[]);
        let output = command
            .env("PATH", &bin)
            .env("NEMO_E2E_CUSTOM_LOGIN", "valeur-factice")
            .env("NEMO_E2E_ORDINARY", "ordinaire")
            .arg("--vault")
            .arg(&vault)
            .arg("--json")
            .args(args)
            .output()?;
        if !output.status.success() {
            bail!("commande échouée : {}", String::from_utf8_lossy(&output.stderr));
        }
        let envelope: Value = serde_json::from_slice(&output.stdout)?;
        envelope.get("data").cloned().context("sortie JSON sans données métier")
    };
    run(&["setup", "--timezone", "UTC"])?;
    run(&[
        "config",
        "providers",
        "add",
        "custom",
        "--kind",
        "openai-compatible",
        "--base-url",
        "http://127.0.0.1:9/v1",
        "--allow-insecure-http",
        "--model",
        "m",
        "--max-context-tokens",
        "32768",
        "--max-supported-output-tokens",
        "4096",
        "--api-key-env",
        "NEMO_E2E_CUSTOM_LOGIN",
    ])?;
    run(&["year", "new", "2026-2027"])?;
    let course = run(&["course", "new", "Outils"])?;
    let course_id = required_string(&course, "id")?.to_owned();
    let session = run(&["session", "new", "--course", &course_id, "--date", "2026-11-18"])?;
    let session_id = required_string(&session, "id")?.to_owned();
    let pdf = workspace.path().join("cours.pdf");
    fs::write(&pdf, b"%PDF-1.4\n%%EOF\n")?;
    let pdf_arg = pdf.to_string_lossy().into_owned();
    let ingested = run(&[
        "ingest",
        "add",
        &pdf_arg,
        "--source",
        "professor_material",
        "--session",
        &session_id,
    ])?;
    let pdf_id = required_string(&ingested["material"], "id")?.to_owned();
    run(&["extract", &pdf_id, "--no-ocr"])?;

    let names = fs::read_to_string(&seen).context("l'outil factice n'a pas été lancé")?;
    let names: Vec<&str> = names.lines().collect();
    assert!(names.contains(&"NEMO_E2E_ORDINARY"), "une variable ordinaire doit passer");
    assert!(
        !names.contains(&"NEMO_E2E_CUSTOM_LOGIN"),
        "la variable d'identifiant du profil ne doit pas atteindre l'outil"
    );
    Ok(())
}

/// Résultats de `providers add` et `providers set-context-limit` : champs JSON et
/// texte (titre, pastille), dont la valeur ramenée à une fenêtre plus petite.
#[cfg(target_os = "linux")]
#[test]
fn providers_add_and_set_context_limit_report_their_outcome() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let vault = workspace.path().join("vault");
    let config_home = workspace.path().join("config");
    let nemo = |args: &[&str]| run_nemo(&vault, &config_home, string_args(args));

    let added = nemo(&[
        "config",
        "providers",
        "add",
        "qwen",
        "--kind",
        "openai-compatible",
        "--base-url",
        "http://127.0.0.1:9/v1",
        "--model",
        "qwen-test",
        "--max-context-tokens",
        "65536",
        "--max-supported-output-tokens",
        "16384",
    ])?;
    assert_eq!(added["status"], "saved", "{added}");
    let profiles = added["registry"]["providers"].as_array().context("profils absents")?;
    assert!(profiles.iter().any(|profile| profile["id"] == "qwen"), "{added}");

    let same = nemo(&["config", "providers", "set-context-limit", "qwen", "--tokens", "131072"])?;
    assert_eq!(same["status"], "context_limit_saved", "{same}");
    assert_eq!(same["profile"], "qwen");
    assert_eq!(same["max_context_tokens"], 131_072);
    assert_eq!(same["large_context_confirmed"], false);
    assert_eq!(same["lowered"], serde_json::json!([]), "{same}");

    let lowered = nemo(&["config", "providers", "set-context-limit", "qwen", "--tokens", "8192"])?;
    assert_eq!(lowered["max_context_tokens"], 8192);
    let lowered_values = lowered["lowered"].as_array().context("lowered absent")?;
    assert!(
        lowered_values.iter().any(|label| label.as_str().is_some_and(|l| l.contains("sortie"))),
        "{lowered}"
    );

    let text = run_nemo_raw(
        &config_home,
        &[
            "--vault",
            vault.to_str().context("chemin")?,
            "config",
            "providers",
            "set-context-limit",
            "qwen",
            "--tokens",
            "4096",
        ],
    )?;
    assert!(text.status.success(), "{}", String::from_utf8_lossy(&text.stderr));
    let stdout = String::from_utf8_lossy(&text.stdout);
    assert!(stdout.contains("Limite de contexte enregistrée"), "{stdout}");
    assert!(stdout.contains("ENREGISTRÉ"), "{stdout}");
    Ok(())
}

/// `providers set-pricing` déclare le tarif (virgule décimale acceptée), le profil le garde,
/// `--clear` le retire, et une devise ou un prix refusés sont dits en français.
#[cfg(target_os = "linux")]
#[test]
fn providers_set_pricing_declares_and_clears_the_price() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let vault = workspace.path().join("vault");
    let config_home = workspace.path().join("config");
    let nemo = |args: &[&str]| run_nemo(&vault, &config_home, string_args(args));
    nemo(&[
        "config",
        "providers",
        "add",
        "qwen",
        "--kind",
        "openai-compatible",
        "--base-url",
        "http://127.0.0.1:9/v1",
        "--model",
        "qwen-test",
        "--max-context-tokens",
        "65536",
        "--max-supported-output-tokens",
        "16384",
    ])?;
    let priced = nemo(&[
        "config",
        "providers",
        "set-pricing",
        "qwen",
        "--currency",
        "eur",
        "--input-per-million",
        "0,15",
        "--output-per-million",
        "0.6",
        "--pricing-version",
        "2026-12",
    ])?;
    assert_eq!(priced["status"], "pricing_saved", "{priced}");
    assert_eq!(priced["pricing"]["currency"], "EUR");
    assert_eq!(priced["pricing"]["input_per_million"], 0.15);
    assert_eq!(priced["pricing"]["output_per_million"], 0.6);
    let listed = nemo(&["config", "providers", "inspect", "qwen"])?;
    assert!(listed.to_string().contains("2026-12"), "{listed}");

    let refused = run_nemo_raw(
        &config_home,
        &[
            "--vault",
            vault.to_str().context("chemin")?,
            "config",
            "providers",
            "set-pricing",
            "qwen",
            "--currency",
            "EUR",
            "--input-per-million=-1",
            "--output-per-million",
            "1",
        ],
    )?;
    assert!(!refused.status.success());
    let stderr = String::from_utf8_lossy(&refused.stderr);
    assert!(stderr.contains("--input-per-million"), "{stderr}");

    let text = run_nemo_raw(
        &config_home,
        &[
            "--vault",
            vault.to_str().context("chemin")?,
            "config",
            "providers",
            "set-pricing",
            "qwen",
            "--clear",
        ],
    )?;
    assert!(text.status.success(), "{}", String::from_utf8_lossy(&text.stderr));
    let stdout = String::from_utf8_lossy(&text.stdout);
    assert!(stdout.contains("Tarif enregistré") && stdout.contains("retiré"), "{stdout}");
    let after = nemo(&["config", "providers", "inspect", "qwen"])?;
    assert!(after["pricing"].is_null() || after.get("pricing").is_none(), "{after}");
    Ok(())
}

/// Séance prête pour une commande IA, face à un fournisseur qui accepte la
/// requête sans jamais répondre : la commande attend le réseau jusqu'au signal.
#[cfg(target_os = "linux")]
struct SilentProviderSession {
    vault: PathBuf,
    config_home: PathBuf,
    session_id: String,
    accepted: std::sync::mpsc::Receiver<()>,
    release: std::sync::mpsc::Sender<()>,
    server: std::thread::JoinHandle<()>,
}

#[cfg(target_os = "linux")]
fn a_session_with_a_silent_provider(workspace: &Path) -> Result<SilentProviderSession> {
    a_session_with_a_provider_answering_then_silent(workspace, Vec::new())
}

/// Réponse scriptée d'un fournisseur de test : reçoit le contexte JSON de la
/// requête (`CONTEXTE_JSON`) et rend la sortie du modèle.
#[cfg(target_os = "linux")]
type ScriptedAnswer = fn(&serde_json::Value) -> serde_json::Value;

/// Contexte JSON que Nemo place dans le message utilisateur d'une requête.
#[cfg(target_os = "linux")]
fn request_context(body: &str) -> serde_json::Value {
    let text = serde_json::from_str::<serde_json::Value>(body)
        .ok()
        .and_then(|value| {
            value["messages"].as_array().map(|messages| {
                messages
                    .iter()
                    .filter_map(|message| message["content"].as_str())
                    .collect::<Vec<_>>()
                    .join("\n")
            })
        })
        .unwrap_or_default();
    text.split_once("CONTEXTE_JSON\n")
        .and_then(|(_, rest)| rest.split_once("\nFIN_CONTEXTE_JSON"))
        .and_then(|(context, _)| serde_json::from_str(context).ok())
        // Les unités Map et Reduce envoient leur contexte JSON seul, sans marqueurs.
        .or_else(|| {
            let body: serde_json::Value = serde_json::from_str(body).ok()?;
            let last = body["messages"].as_array()?.last()?["content"].as_str()?.to_owned();
            serde_json::from_str(&last).ok()
        })
        .unwrap_or(serde_json::Value::Null)
}

/// Comme `a_session_with_a_silent_provider`, mais le fournisseur répond d'abord
/// aux premières requêtes selon `script`, puis devient muet.
#[cfg(target_os = "linux")]
fn a_session_with_a_provider_answering_then_silent(
    workspace: &Path,
    script: Vec<ScriptedAnswer>,
) -> Result<SilentProviderSession> {
    use std::io::{Read as _, Write as _};
    let vault = workspace.join("vault");
    let config_home = workspace.join("config");
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    let base_url = format!("http://{}", listener.local_addr()?);
    let (accepted_tx, accepted) = std::sync::mpsc::channel::<()>();
    let (release, release_rx) = std::sync::mpsc::channel::<()>();
    // Chaque connexion est acceptée, signalée puis gardée muette jusqu'à la fin de
    // la séance : une commande relancée (reprise) retrouve un fournisseur silencieux.
    listener.set_nonblocking(true)?;
    let server = std::thread::spawn(move || {
        let started = std::time::Instant::now();
        let mut held = Vec::new();
        let mut script = script.into_iter();
        while started.elapsed() < std::time::Duration::from_secs(120) {
            if matches!(release_rx.try_recv(), Err(std::sync::mpsc::TryRecvError::Disconnected)) {
                return;
            }
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let _ = stream.set_nonblocking(false);
                    let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(5)));
                    let mut bytes = Vec::new();
                    let mut buffer = [0_u8; 4096];
                    while let Ok(read) = stream.read(&mut buffer) {
                        if read == 0 {
                            break;
                        }
                        bytes.extend_from_slice(&buffer[..read]);
                        let text = String::from_utf8_lossy(&bytes);
                        let Some((head, rest)) = text.split_once("\r\n\r\n") else { continue };
                        let length = head
                            .lines()
                            .find_map(|line| {
                                let (name, value) = line.split_once(':')?;
                                name.eq_ignore_ascii_case("content-length")
                                    .then(|| value.trim().parse::<usize>().ok())
                                    .flatten()
                            })
                            .unwrap_or_default();
                        if rest.len() >= length {
                            break;
                        }
                    }
                    if let Some(answer) = script.next() {
                        let text = String::from_utf8_lossy(&bytes).into_owned();
                        let body_text = text.split_once("\r\n\r\n").map_or("", |(_, rest)| rest);
                        let output = answer(&request_context(body_text));
                        let body = serde_json::json!({
                            "choices": [{
                                "message": { "content": output.to_string() },
                                "finish_reason": "stop"
                            }],
                            "usage": { "prompt_tokens": 100, "completion_tokens": 50 }
                        })
                        .to_string();
                        let response = format!(
                            "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                            body.len()
                        );
                        let _ = stream.write_all(response.as_bytes());
                        continue;
                    }
                    let _ = accepted_tx.send(());
                    held.push(stream);
                }
                Err(_) => std::thread::sleep(std::time::Duration::from_millis(20)),
            }
        }
    });
    let nemo = |args: &[&str]| run_nemo(&vault, &config_home, string_args(args));
    nemo(&["setup", "--timezone", "UTC"])?;
    nemo(&[
        "config",
        "providers",
        "add",
        "silent",
        "--kind",
        "openai-compatible",
        "--base-url",
        &format!("{base_url}/v1"),
        "--model",
        "petit-modele",
        "--max-context-tokens",
        "32768",
        "--max-supported-output-tokens",
        "4096",
        "--default",
    ])?;
    nemo(&["year", "new", "2026-2027"])?;
    let course = nemo(&["course", "new", "Interruption"])?;
    let course_id = required_string(&course, "id")?.to_owned();
    let session = nemo(&["session", "new", "--course", &course_id, "--date", "2026-11-18"])?;
    let session_id = required_string(&session, "id")?.to_owned();
    let source = workspace.join("support.txt");
    fs::write(&source, generated_course_text(11, 3_000))?;
    let mut ingest = string_args(&["ingest", "add"]);
    ingest.push(source.as_os_str().to_owned());
    ingest.extend(string_args(&["--source", "professor_material", "--session", &session_id]));
    run_nemo(&vault, &config_home, ingest)?;
    Ok(SilentProviderSession { vault, config_home, session_id, accepted, release, server })
}

#[cfg(target_os = "linux")]
impl SilentProviderSession {
    /// Lance la commande, attend qu'elle ait atteint le fournisseur, lui envoie
    /// `signals` SIGINT d'affilée et rend sa sortie une fois le processus terminé,
    /// en bornant l'attente : un second Ctrl+C ignoré ferait échouer le test.
    fn interrupt(&self, args: &[&str], signals: u32) -> Result<Output> {
        let vault_arg = self.vault.to_str().context("chemin")?;
        let mut command_args = vec!["--vault", vault_arg];
        command_args.extend_from_slice(args);
        let mut child = nemo_command(&self.config_home, &command_args)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()?;
        let reached = self.accepted.recv_timeout(std::time::Duration::from_secs(60));
        if reached.is_err() {
            child.kill()?;
            let output = child.wait_with_output()?;
            bail!(
                "la commande n'a jamais atteint le fournisseur : {}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
        }
        for _ in 0..signals {
            let signal = Command::new("kill").args(["-INT", &child.id().to_string()]).status()?;
            assert!(signal.success());
        }
        let started = std::time::Instant::now();
        loop {
            if child.try_wait()?.is_some() {
                break;
            }
            if started.elapsed() > std::time::Duration::from_secs(30) {
                child.kill()?;
                bail!("la commande ne s'est pas arrêtée après {signals} Ctrl+C");
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        Ok(child.wait_with_output()?)
    }

    fn finish(self) -> Result<()> {
        drop(self.release);
        self.server.join().map_err(|_| anyhow::anyhow!("serveur de test en panne"))
    }
}

/// Ctrl+C pendant `compact run` : code 130, conseil de reprise exact, aucune
/// erreur affichée, et la reprise (même commande) repart sur une base saine.
#[cfg(target_os = "linux")]
#[test]
fn ctrl_c_during_compact_run_exits_130_and_advises_the_exact_resume_command() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let session = a_session_with_a_silent_provider(workspace.path())?;
    let session_id = session.session_id.clone();
    let output = session.interrupt(&["compact", "run", "--mode", "nettoyage", &session_id], 1)?;
    session.finish()?;

    assert_eq!(output.status.code(), Some(130), "{}", String::from_utf8_lossy(&output.stderr));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("Compaction interrompue"), "{stderr}");
    assert!(
        stderr.contains(&format!("`nemo compact run --mode nettoyage {session_id}`")),
        "{stderr}"
    );
    assert!(!stderr.contains("erreur:") && !stderr.contains("<séance>"), "{stderr}");
    Ok(())
}

/// Premier extrait paginé du contexte : seules les preuves paginées ou horodatées
/// servent à générer des questions.
#[cfg(target_os = "linux")]
fn paged_chunk(context: &serde_json::Value) -> &serde_json::Value {
    context["chunks"]
        .as_array()
        .and_then(|chunks| {
            chunks.iter().find(|chunk| {
                chunk["source_format"] == "pdf_page" || chunk["page_number"].is_number()
            })
        })
        .unwrap_or(&serde_json::Value::Null)
}

/// Réponses du fournisseur pour bâtir un digest approuvé : le digest, les
/// questions des sources (aucune), puis les suggestions de topics.
#[cfg(target_os = "linux")]
fn scripted_digest_answer(context: &serde_json::Value) -> serde_json::Value {
    let chunk = paged_chunk(context);
    let quote: String = chunk["content"].as_str().unwrap_or_default().chars().take(24).collect();
    serde_json::json!({
        "schema_version": 3,
        "items": [{
            "id": "notion-cle",
            "kind": "definition",
            "subtype": null,
            "content": "Une notion tirée du support.",
            "review_state": "needs_review",
            "topic_ids": [],
            "evidence": [{ "chunk_id": chunk["chunk_id"], "quote_or_excerpt": quote }],
            "latex": null,
            "explanation": null,
            "purposes": ["understand"],
            "importance": "essential",
            "presentation": { "compact": null, "detailed": null },
            "origin": { "type": "source_extracted", "derived_from_item_ids": [], "instruction_ref": null }
        }]
    })
}

#[cfg(target_os = "linux")]
fn scripted_no_source_questions(_: &serde_json::Value) -> serde_json::Value {
    serde_json::json!({ "schema_version": 1, "questions": [] })
}

#[cfg(target_os = "linux")]
fn scripted_topic_suggestion(context: &serde_json::Value) -> serde_json::Value {
    let chunk = paged_chunk(context);
    let quote: String = chunk["content"].as_str().unwrap_or_default().chars().take(24).collect();
    serde_json::json!({
        "schema_version": 1,
        "suggestions": [{
            "topic_id": null,
            "new_topic_label": "Notion clé",
            "confidence": 0.8,
            "reason": "Le support traite de cette notion.",
            "evidence": [{
                "resource_id": chunk["resource_id"],
                "session_id": context["session_id"],
                "page_number": chunk["page_number"],
                "quote_or_excerpt": quote
            }]
        }]
    })
}

#[cfg(target_os = "linux")]
fn scripted_empty_topic_suggestion(_: &serde_json::Value) -> serde_json::Value {
    serde_json::json!({ "schema_version": 1, "suggestions": [] })
}

/// Le prompt autorise « aucune suggestion » : `topics suggest` aboutit alors avec un message
/// clair (et une sortie JSON à zéro suggestion) au lieu d'un échec « entre 1 et 100 ».
#[cfg(target_os = "linux")]
#[test]
fn topics_suggest_accepts_an_empty_answer_and_says_so() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let session = a_session_with_a_provider_answering_then_silent(
        workspace.path(),
        vec![scripted_digest_answer, scripted_no_source_questions, scripted_empty_topic_suggestion],
    )?;
    let nemo = |args: &[&str]| run_nemo(&session.vault, &session.config_home, string_args(args));
    let session_id = session.session_id.clone();
    nemo(&[
        "config",
        "providers",
        "set-model-limits",
        "silent",
        "--max-context-tokens",
        "131072",
        "--max-output-capacity-tokens",
        "16384",
    ])?;
    let bin = workspace.path().join("poppler");
    fs::create_dir_all(&bin)?;
    write_executable(
        &bin.join("pdftotext"),
        "#!/bin/sh\nprintf 'La fragmentation horizontale repartit les lignes entre sites.\\n\\f'\n",
    )?;
    let pdf = workspace.path().join("cours.pdf");
    fs::write(&pdf, b"%PDF-1.4\n%%EOF\n")?;
    let mut ingest = string_args(&["ingest", "add"]);
    ingest.push(pdf.as_os_str().to_owned());
    ingest.extend(string_args(&["--source", "professor_material", "--session", &session_id]));
    let ingested = nemo_with_path(&session, &bin, ingest)?;
    let pdf_id = required_string(&ingested["material"], "id")?.to_owned();
    nemo_with_path(&session, &bin, string_args(&["extract", &pdf_id, "--no-ocr"]))?;
    nemo(&["digest", "prepare", &session_id])?;
    let digest = nemo(&["digest", "run", &session_id])?;
    let run_reference = required_string(&digest, "run_reference")?.to_owned();
    nemo(&["review", &run_reference, "approve", "notion-cle"])?;
    let suggested = nemo(&["topics", "suggest", &session_id])?;
    assert_eq!(suggested["suggestion_count"], 0, "{suggested}");
    assert_eq!(suggested["suggestions"].as_array().map(Vec::len), Some(0), "{suggested}");
    session.finish()?;
    Ok(())
}

#[cfg(target_os = "linux")]
fn scripted_digest_with_an_unknown_chunk(context: &serde_json::Value) -> serde_json::Value {
    let mut answer = scripted_digest_answer(context);
    answer["items"][0]["evidence"][0]["chunk_id"] = serde_json::json!("chunk-inexistant");
    answer
}

#[cfg(target_os = "linux")]
fn scripted_topic_suggestions_with_a_hallucinated_topic(
    context: &serde_json::Value,
) -> serde_json::Value {
    let mut answer = scripted_topic_suggestion(context);
    let mut invalid = answer["suggestions"][0].clone();
    invalid["topic_id"] = serde_json::json!("01a2a33f-d1d3-7364-8a3d-133568bff3b0");
    invalid["new_topic_label"] = serde_json::Value::Null;
    if let Some(suggestions) = answer["suggestions"].as_array_mut() {
        suggestions.insert(0, invalid);
    }
    answer
}

/// Séance d'un petit PDF (faux `pdftotext`) et d'un fournisseur qui répond selon `script`.
#[cfg(target_os = "linux")]
fn a_session_with_a_small_pdf(
    workspace: &Path,
    script: Vec<ScriptedAnswer>,
) -> Result<(SilentProviderSession, PathBuf)> {
    let session = a_session_with_a_provider_answering_then_silent(workspace, script)?;
    let nemo = |args: &[&str]| run_nemo(&session.vault, &session.config_home, string_args(args));
    nemo(&[
        "config",
        "providers",
        "set-model-limits",
        "silent",
        "--max-context-tokens",
        "131072",
        "--max-output-capacity-tokens",
        "16384",
    ])?;
    let bin = workspace.join("poppler");
    fs::create_dir_all(&bin)?;
    write_executable(
        &bin.join("pdftotext"),
        "#!/bin/sh\nprintf 'La fragmentation horizontale repartit les lignes entre sites.\\n\\f'\n",
    )?;
    let pdf = workspace.join("cours.pdf");
    fs::write(&pdf, b"%PDF-1.4\n%%EOF\n")?;
    let mut ingest = string_args(&["ingest", "add"]);
    ingest.push(pdf.as_os_str().to_owned());
    ingest.extend(string_args(&[
        "--source",
        "professor_material",
        "--session",
        &session.session_id,
    ]));
    let ingested = nemo_with_path(&session, &bin, ingest)?;
    let pdf_id = required_string(&ingested["material"], "id")?.to_owned();
    nemo_with_path(&session, &bin, string_args(&["extract", &pdf_id, "--no-ocr"]))?;
    nemo(&["digest", "prepare", &session.session_id])?;
    Ok((session, bin))
}

/// Un résultat que le contrat refuse (citation d'un chunk inexistant) n'est pas une panne du
/// fournisseur : Nemo dit que rien d'invalide n'est conservé et quelle commande relancer.
#[cfg(target_os = "linux")]
#[test]
fn a_refused_digest_result_names_the_command_to_relaunch() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let (session, bin) =
        a_session_with_a_small_pdf(workspace.path(), vec![scripted_digest_with_an_unknown_chunk])?;
    let output = nemo_command(&session.config_home, &[])
        .env("PATH", &bin)
        .arg("--vault")
        .arg(&session.vault)
        .args(["digest", "run", &session.session_id])
        .output()?;
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("Résultat du modèle refusé"), "{stderr}");
    assert!(stderr.contains("rien d'invalide n'est conservé"), "{stderr}");
    assert!(stderr.contains("Relance `nemo digest run`"), "{stderr}");
    assert!(!stderr.contains("interrompue par le fournisseur"), "{stderr}");
    session.finish()?;
    Ok(())
}

/// Une suggestion invalide (topic inventé) est écartée avec son motif ; la valide est gardée
/// et le motif est dit à l'écran.
#[cfg(target_os = "linux")]
#[test]
fn topics_suggest_drops_an_invalid_suggestion_and_keeps_the_valid_one() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let (session, bin) = a_session_with_a_small_pdf(
        workspace.path(),
        vec![
            scripted_digest_answer,
            scripted_no_source_questions,
            scripted_topic_suggestions_with_a_hallucinated_topic,
        ],
    )?;
    let nemo = |args: &[&str]| run_nemo(&session.vault, &session.config_home, string_args(args));
    let digest = nemo(&["digest", "run", &session.session_id])?;
    let run_reference = required_string(&digest, "run_reference")?.to_owned();
    nemo(&["review", &run_reference, "approve", "notion-cle"])?;
    let suggested = nemo(&["topics", "suggest", &session.session_id])?;
    assert_eq!(suggested["suggestion_count"], 1, "{suggested}");
    let dropped = suggested["dropped_reasons"].as_array().context("motifs absents")?;
    assert_eq!(dropped.len(), 1, "{suggested}");
    assert!(
        dropped[0].as_str().is_some_and(|reason| reason.contains("hors du cours")),
        "{suggested}"
    );
    let _ = bin;
    session.finish()?;
    Ok(())
}

/// Une séance sans extrait : chaque flux nomme les commandes qui y remédient, et `digest
/// prepare` n'annonce pas un plan qui échouerait.
#[cfg(target_os = "linux")]
#[test]
fn an_empty_packet_names_the_commands_that_fix_it_in_every_flow() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let session = a_session_with_a_silent_provider(workspace.path())?;
    let nemo = |args: &[&str]| run_nemo(&session.vault, &session.config_home, string_args(args));
    let empty = nemo(&["session", "new", "--title", "Vide"])?;
    let empty_id = required_string(&empty, "id")?.to_owned();
    let raw = |args: &[&str]| -> Result<(bool, String, String)> {
        let mut command_args = vec!["--vault", session.vault.to_str().context("chemin")?];
        command_args.extend_from_slice(args);
        let output = run_nemo_raw(&session.config_home, &command_args)?;
        Ok((
            output.status.success(),
            String::from_utf8_lossy(&output.stdout).into_owned(),
            String::from_utf8_lossy(&output.stderr).into_owned(),
        ))
    };
    let (ok, stdout, _) = raw(&["digest", "prepare", &empty_id])?;
    assert!(ok, "{stdout}");
    assert!(!stdout.contains("Plan de génération"), "{stdout}");
    assert!(stdout.contains("`nemo doc link`") && stdout.contains("`nemo transcribe`"), "{stdout}");
    for args in [
        vec!["digest", "plan", empty_id.as_str()],
        vec!["digest", "estimate", empty_id.as_str()],
        vec!["digest", "run", empty_id.as_str(), "--yes"],
        vec!["topics", "suggest", empty_id.as_str(), "--yes"],
    ] {
        let (ok, _, stderr) = raw(&args)?;
        assert!(!ok, "{args:?}");
        assert!(
            stderr.contains("`nemo doc link`") && stderr.contains("`nemo transcribe`"),
            "{args:?} : {stderr}"
        );
        assert!(stderr.contains("aucun appel IA n'a été effectué"), "{args:?} : {stderr}");
    }
    session.finish()?;
    Ok(())
}

/// Lance une commande avec un `PATH` réduit à `bin`, pour de faux outils externes.
#[cfg(target_os = "linux")]
fn nemo_with_path(
    session: &SilentProviderSession,
    bin: &Path,
    args: Vec<OsString>,
) -> Result<Value> {
    let mut command = nemo_command(&session.config_home, &[]);
    let output = command
        .env("PATH", bin)
        .arg("--vault")
        .arg(&session.vault)
        .arg("--json")
        .args(args)
        .output()?;
    if !output.status.success() {
        bail!("commande échouée : {}", String::from_utf8_lossy(&output.stderr));
    }
    let envelope: Value = serde_json::from_slice(&output.stdout)?;
    envelope.get("data").cloned().context("sortie JSON sans données métier")
}

/// Ctrl+C pendant `questions generate` : code 130, conseil de reprise exact, aucune
/// erreur affichée ; le run approuvé reste intact et la commande, relancée, repart.
#[cfg(target_os = "linux")]
#[test]
fn ctrl_c_during_questions_generate_exits_130_and_advises_the_exact_command() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let session = a_session_with_a_provider_answering_then_silent(
        workspace.path(),
        vec![scripted_digest_answer, scripted_no_source_questions, scripted_topic_suggestion],
    )?;
    let nemo = |args: &[&str]| run_nemo(&session.vault, &session.config_home, string_args(args));
    let session_id = session.session_id.clone();
    // Fenêtre large : un digest en une passe, donc une seule réponse scriptée.
    nemo(&[
        "config",
        "providers",
        "set-model-limits",
        "silent",
        "--max-context-tokens",
        "131072",
        "--max-output-capacity-tokens",
        "16384",
    ])?;
    // Un PDF paginé, lu par de faux outils Poppler : aucun outil réel n'est requis.
    let bin = workspace.path().join("poppler");
    fs::create_dir_all(&bin)?;
    write_executable(
        &bin.join("pdftotext"),
        "#!/bin/sh\nprintf 'La fragmentation horizontale repartit les lignes entre sites.\\n\\f'\n",
    )?;
    let pdf = workspace.path().join("cours.pdf");
    fs::write(&pdf, b"%PDF-1.4\n%%EOF\n")?;
    let mut ingest = string_args(&["ingest", "add"]);
    ingest.push(pdf.as_os_str().to_owned());
    ingest.extend(string_args(&["--source", "professor_material", "--session", &session_id]));
    let ingested = nemo_with_path(&session, &bin, ingest)?;
    let pdf_id = required_string(&ingested["material"], "id")?.to_owned();
    nemo_with_path(&session, &bin, string_args(&["extract", &pdf_id, "--no-ocr"]))?;
    nemo(&["digest", "prepare", &session_id])?;
    let digest = nemo(&["digest", "run", &session_id])?;
    let run_reference = required_string(&digest, "run_reference")?.to_owned();
    nemo(&["review", &run_reference, "approve", "notion-cle"])?;
    let suggested = nemo(&["topics", "suggest", &session_id])?;
    let suggestion = suggested["suggestions"][0]["id"]
        .as_str()
        .or_else(|| suggested["suggestions"][0]["suggestion"]["id"].as_str())
        .with_context(|| format!("suggestion absente : {suggested}"))?
        .to_owned();
    nemo(&["topics", "accept", &suggestion])?;

    let output = session.interrupt(&["questions", "generate", "--run", &run_reference], 1)?;
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(130), "{stderr}");
    assert!(
        stderr.contains(&format!("`nemo questions generate --run {run_reference}`")),
        "{stderr}"
    );
    assert!(!stderr.contains("erreur:") && !stderr.contains("<run>"), "{stderr}");
    // Rien de cassé : aucune question n'a été créée, et la commande annoncée,
    // relancée, repart sur le même run (nouvel arrêt propre, même conseil).
    let drafts = nemo(&["questions", "list", "--state", "draft"])?;
    assert_eq!(drafts.as_array().map(Vec::len), Some(0), "{drafts}");
    let again = session.interrupt(&["questions", "generate", "--run", &run_reference], 1)?;
    let again_stderr = String::from_utf8_lossy(&again.stderr);
    assert_eq!(again.status.code(), Some(130), "{again_stderr}");
    assert!(again_stderr.contains(&format!("--run {run_reference}`")), "{again_stderr}");
    session.finish()?;
    Ok(())
}

/// Ctrl+C pendant `digest run` puis `topics suggest` : code 130, conseil de
/// reprise affiché en entier avant la sortie du processus.
#[cfg(target_os = "linux")]
#[test]
fn ctrl_c_during_digest_run_and_topic_suggestions_exits_130_with_the_resume_advice() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let session = a_session_with_a_silent_provider(workspace.path())?;
    let session_id = session.session_id.clone();
    run_nemo(
        &session.vault,
        &session.config_home,
        string_args(&["digest", "prepare", &session_id]),
    )?;
    let output = session.interrupt(&["digest", "run", &session_id], 1)?;

    assert_eq!(output.status.code(), Some(130), "{}", String::from_utf8_lossy(&output.stderr));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("Reprends avec `nemo digest resume "), "{stderr}");
    assert!(!stderr.contains("erreur:") && !stderr.contains("<run>"), "{stderr}");
    // Un arrêt confirmé range le run : il n'est plus « en cours » et reste reprenable.
    let runs =
        run_nemo(&session.vault, &session.config_home, string_args(&["digest", "runs", "list"]))?;
    assert_eq!(runs[0]["can_resume"], true, "{runs}");
    assert_ne!(runs[0]["run_state"], "running", "{runs}");
    session.finish()?;

    let workspace = tempfile::tempdir()?;
    let session = a_session_with_a_silent_provider(workspace.path())?;
    let session_id = session.session_id.clone();
    let output = session.interrupt(&["topics", "suggest", &session_id], 1)?;
    session.finish()?;
    assert_eq!(output.status.code(), Some(130), "{}", String::from_utf8_lossy(&output.stderr));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains(&format!("`nemo topics suggest {session_id}`")), "{stderr}");
    Ok(())
}

/// Double Ctrl+C d'affilée pendant `digest run` : le second signal ne perturbe pas
/// l'arrêt (code d'interruption, run reprenable, aucune erreur affichée). Ce test
/// ne prouve PAS le chemin d'arrêt forcé : l'annulation coopérative aboutit dès le
/// premier signal. Le forçage lui-même est couvert par les tests de `nemo-shutdown`
/// (`second_interrupt_forces_only_while_confirming_or_draining`) et par les avis
/// de `cli/shutdown.rs` ; faire bloquer l'arrêt de bout en bout reste un test manuel.
#[cfg(target_os = "linux")]
#[test]
fn a_second_ctrl_c_during_digest_run_does_not_disturb_the_stop_and_leaves_a_resumable_run()
-> Result<()> {
    let workspace = tempfile::tempdir()?;
    let session = a_session_with_a_silent_provider(workspace.path())?;
    let session_id = session.session_id.clone();
    run_nemo(
        &session.vault,
        &session.config_home,
        string_args(&["digest", "prepare", &session_id]),
    )?;
    let output = session.interrupt(&["digest", "run", &session_id], 2)?;
    assert_eq!(output.status.code(), Some(130), "{}", String::from_utf8_lossy(&output.stderr));
    let runs =
        run_nemo(&session.vault, &session.config_home, string_args(&["digest", "runs", "list"]))?;
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!stderr.contains("erreur:"), "{stderr}");
    // Selon la course entre les deux signaux, le run peut rester « en cours » :
    // la reprise le reconnaît (travail interrompu) et doit rester proposée.
    assert_eq!(runs[0]["can_resume"], true, "{runs}");
    session.finish()?;
    Ok(())
}

/// Deux arrêts successifs (`digest run` puis `digest resume`, chacun interrompu) :
/// les deux sortent en 130 sans erreur, et le conseil du second nomme la
/// tentative la plus récente, celle que `digest runs list` annonce reprenable.
#[cfg(target_os = "linux")]
#[test]
fn two_successive_stops_leave_a_resumable_run_and_advise_the_newest_attempt() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let session = a_session_with_a_silent_provider(workspace.path())?;
    let session_id = session.session_id.clone();
    run_nemo(
        &session.vault,
        &session.config_home,
        string_args(&["digest", "prepare", &session_id]),
    )?;
    let first = session.interrupt(&["digest", "run", &session_id], 1)?;
    assert_eq!(first.status.code(), Some(130), "{}", String::from_utf8_lossy(&first.stderr));

    let listed =
        run_nemo(&session.vault, &session.config_home, string_args(&["digest", "runs", "list"]))?;
    let interrupted = required_string(&listed[0], "run_reference")?.to_owned();
    let second = session.interrupt(&["digest", "resume", &interrupted, "--yes"], 1)?;
    let stderr = String::from_utf8_lossy(&second.stderr);
    assert_eq!(second.status.code(), Some(130), "{stderr}");
    assert!(!stderr.contains("erreur:") && !stderr.contains("<run>"), "{stderr}");
    let runs =
        run_nemo(&session.vault, &session.config_home, string_args(&["digest", "runs", "list"]))?;
    assert_eq!(runs[0]["can_resume"], true, "{runs}");
    let newest = required_string(&runs[0], "run_reference")?.to_owned();
    assert!(stderr.contains(&format!("`nemo digest resume {newest}`")), "{newest}: {stderr}");
    session.finish()?;
    Ok(())
}

#[cfg(target_os = "linux")]
#[test]
fn a_digest_of_hundreds_of_calls_asks_for_consent_and_refuses_without_a_terminal() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let vault = workspace.path().join("vault");
    let config_home = workspace.path().join("config");
    run_nemo(
        &vault,
        &config_home,
        string_args(&[
            "setup",
            "--timezone",
            "UTC",
            "--provider",
            "ollama",
            "--model",
            "petit-modele",
            "--default-provider",
        ]),
    )?;
    run_nemo(
        &vault,
        &config_home,
        string_args(&[
            "config",
            "providers",
            "set-model-limits",
            "ollama-main",
            "--max-context-tokens",
            "24576",
            "--max-output-capacity-tokens",
            "4096",
        ]),
    )?;
    run_nemo(&vault, &config_home, string_args(&["year", "new", "2026-2027"]))?;
    let course = run_nemo(&vault, &config_home, string_args(&["course", "new", "Charge"]))?;
    let course_id = required_string(&course, "id")?;
    let session = run_nemo(
        &vault,
        &config_home,
        string_args(&["session", "new", "--course", course_id, "--date", "2026-11-18"]),
    )?;
    let session_id = required_string(&session, "id")?;
    for index in 0..2_u64 {
        let source = workspace.path().join(format!("support-{index}.txt"));
        fs::write(&source, generated_course_text(index + 1, 34_000))?;
        let mut ingest = string_args(&["ingest", "add"]);
        ingest.push(source.as_os_str().to_owned());
        ingest.extend(string_args(&["--source", "professor_material", "--session", session_id]));
        run_nemo(&vault, &config_home, ingest)?;
    }

    run_nemo(&vault, &config_home, string_args(&["digest", "prepare", session_id]))?;
    // Le plan mesure la charge sans appel et la range dans le niveau d'accord.
    let plan = run_nemo(&vault, &config_home, string_args(&["digest", "plan", session_id]))?;
    assert_eq!(plan["assessment"]["level"], "confirmation_required", "{plan}");
    assert!(plan["workload"]["total_calls"].as_u64().is_some_and(|calls| calls >= 200), "{plan}");
    assert!(!plan["source_questions_plan"].is_null(), "{plan}");

    // Sans terminal ni `--yes`, le digest ne part pas : code 2, aucune requête.
    let refused = run_nemo_raw(
        &config_home,
        &["--vault", vault.to_str().context("chemin")?, "--json", "digest", "run", session_id],
    )?;
    assert_eq!(refused.status.code(), Some(2), "{}", String::from_utf8_lossy(&refused.stderr));
    let stderr = String::from_utf8_lossy(&refused.stderr);
    assert!(stderr.contains("très volumineux"), "{stderr}");
    assert!(stderr.contains("--yes"), "{stderr}");
    assert!(refused.stdout.is_empty(), "{}", String::from_utf8_lossy(&refused.stdout));
    let runs = run_nemo(&vault, &config_home, string_args(&["digest", "runs", "list"]))?;
    assert!(runs.to_string().contains("[]") || runs["runs"].as_array().is_some_and(Vec::is_empty));

    // Désactiver le seuil d'accord ne laisse que l'avertissement, lisible dans le plan.
    for key in ["workload.confirm_calls", "workload.confirm_amplification"] {
        run_nemo(&vault, &config_home, string_args(&["config", "defaults", "set", key, "0"]))?;
    }
    let (human, _) =
        run_nemo_human_streams(&vault, &config_home, string_args(&["digest", "plan", session_id]))?;
    assert!(human.contains("VOLUMINEUX"), "{human}");
    assert!(!human.contains("ACCORD REQUIS"), "{human}");
    let warned = run_nemo(&vault, &config_home, string_args(&["digest", "plan", session_id]))?;
    assert_eq!(warned["assessment"]["level"], "warning", "{warned}");

    // Un seuil d'accord sous son seuil d'avertissement est refusé à l'écriture, pas
    // seulement à l'usage, et rien n'est enregistré.
    let refused = run_nemo_raw(
        &config_home,
        &[
            "--vault",
            vault.to_str().context("chemin")?,
            "config",
            "defaults",
            "set",
            "workload.confirm_calls",
            "10",
        ],
    )?;
    assert!(!refused.status.success());
    let stderr = String::from_utf8_lossy(&refused.stderr);
    assert!(stderr.contains("workload.warn_calls"), "{stderr}");
    let still = run_nemo(&vault, &config_home, string_args(&["digest", "plan", session_id]))?;
    assert_eq!(still["assessment"]["level"], "warning", "{still}");

    // Le reset d'un seuil est contrôlé comme un `set` : retrouver la valeur livrée de
    // `warn_calls` au-dessus d'un `confirm_calls` explicite est refusé.
    for (key, value) in [("workload.warn_calls", "5"), ("workload.confirm_calls", "30")] {
        run_nemo(&vault, &config_home, string_args(&["config", "defaults", "set", key, value]))?;
    }
    let refused = run_nemo_raw(
        &config_home,
        &[
            "--vault",
            vault.to_str().context("chemin")?,
            "config",
            "defaults",
            "reset",
            "workload.warn_calls",
        ],
    )?;
    assert!(!refused.status.success());
    let stderr = String::from_utf8_lossy(&refused.stderr);
    assert!(stderr.contains("workload.confirm_calls"), "{stderr}");
    Ok(())
}

/// Les états de la configuration ASR et de `deps asr-models` se lisent en français :
/// aucune table générique « Champ / Valeur » ni clé JSON brute dans le texte, le
/// document complet restant dans `--json`.
#[test]
fn asr_configuration_states_are_readable_french_without_raw_json_keys() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let vault = workspace.path().join("vault");
    let config_home = workspace.path().join("config");
    let raw_keys = [
        "default_engine",
        "default_model",
        "default_transcribe_set",
        "language_detection",
        "model_cache_directory",
        "timeout_seconds",
        "segment_seconds",
        "whisper_cpp_program",
        "transcribe_set",
        "provider_profile",
        "mix_percent",
        "attenuation_limit_db",
        "post_filter",
        "ctranslate2_directory",
        "download_ready",
        "Champ",
        "engines[",
    ];
    let commands: [&[&str]; 8] = [
        &["config", "asr", "show"],
        &["config", "asr", "local", "show"],
        &["config", "asr", "remote", "show"],
        &["config", "asr", "engine", "show"],
        &["deps", "asr-models", "show", "small"],
        &["deps", "asr-models", "show", "silero-vad"],
        &["config", "audio", "voice-enhancement", "rnnoise"],
        &["config", "audio", "voice-enhancement", "deep-filter"],
    ];
    for command in commands {
        let human = run_nemo_human(&vault, &config_home, string_args(command))?;
        for key in raw_keys {
            assert!(
                !human.contains(key),
                "`{}` affiche la clé brute `{key}` :\n{human}",
                command.join(" ")
            );
        }
        let document = run_nemo(&vault, &config_home, string_args(command))?;
        assert!(document.is_object(), "{command:?} : {document}");
    }
    // Le document `--json` garde ses clés.
    let local = run_nemo(&vault, &config_home, string_args(&["config", "asr", "local", "show"]))?;
    assert!(local.get("default_model").is_some(), "{local}");
    Ok(())
}

/// Avec un profil IA configuré, des valeurs par défaut invalides donnent le
/// message « Configuration invalide » et le code 1, jamais une panique.
#[cfg(target_os = "linux")]
#[test]
fn invalid_shipped_defaults_report_a_message_even_with_a_provider_profile() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let vault = workspace.path().join("vault");
    let config_home = workspace.path().join("config");
    run_nemo(
        &vault,
        &config_home,
        string_args(&["config", "providers", "add", "loc", "--kind", "ollama", "--model", "m"]),
    )?;
    let bad = workspace.path().join("bad_defaults.json");
    fs::write(&bad, "{")?;
    for args in [&["year", "list"][..], &["--help"][..]] {
        let output = nemo_command(&config_home, args).env("NEMO_DEFAULTS_PATH", &bad).output()?;
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(1), "{args:?} : {stderr}");
        assert!(stderr.contains("Configuration invalide"), "{stderr}");
        assert!(!stderr.contains("panicked"), "{stderr}");
    }
    Ok(())
}

/// Une fenêtre `--days` hors du calendrier est refusée par un message, sans panique.
#[test]
fn ai_usage_refuses_an_unrepresentable_days_window() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let output =
        nemo_command(workspace.path(), &["ai", "usage", "--days", "4000000000"]).output()?;
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(2), "{stderr}");
    assert!(stderr.contains("--days 4000000000"), "{stderr}");
    assert!(!stderr.contains("panicked"), "{stderr}");
    Ok(())
}

/// Une limite d'exécution au-delà de ce que TOML sait écrire est refusée, et le
/// fichier des fournisseurs reste lisible.
#[cfg(target_os = "linux")]
#[test]
fn set_runtime_refuses_limits_toml_cannot_store() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let config_home = workspace.path().join("config");
    let nemo = |args: &[&str]| run_nemo_raw(&config_home, args);
    assert!(
        nemo(&["config", "providers", "add", "fk", "--kind", "ollama", "--model", "m"])?
            .status
            .success()
    );
    for option in ["--tpm", "--cooldown-max-seconds"] {
        let refused =
            nemo(&["config", "providers", "set-runtime", "fk", option, "18446744073709551615"])?;
        assert!(!refused.status.success(), "{option}");
    }
    let listed = nemo(&["config", "providers", "list"])?;
    assert!(listed.status.success(), "{}", String::from_utf8_lossy(&listed.stderr));
    Ok(())
}

/// Lance Nemo sur un coffre et rend le texte d'erreur d'une commande qui échoue.
fn nemo_error_text(vault: &Path, config_home: &Path, args: &[&str]) -> Result<String> {
    let mut full = vec!["--vault", vault.to_str().context("chemin du coffre non UTF-8")?];
    full.extend_from_slice(args);
    let output = run_nemo_raw(config_home, &full)?;
    assert!(!output.status.success(), "la commande aurait dû échouer : {args:?}");
    Ok(String::from_utf8_lossy(&output.stderr).into_owned())
}

#[test]
fn build_on_a_session_without_digest_names_the_session_and_the_command_to_run() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let vault = workspace.path().join("vault");
    let config_home = workspace.path().join("config");
    run_nemo(&vault, &config_home, string_args(&["init", "--timezone", "UTC"]))?;
    run_nemo(&vault, &config_home, string_args(&["year", "new", "2026-2027"]))?;
    let course = run_nemo(&vault, &config_home, string_args(&["course", "new", "Optique"]))?;
    let course_id = required_string(&course, "id")?.to_owned();
    let session = run_nemo(
        &vault,
        &config_home,
        string_args(&[
            "session",
            "new",
            "--course",
            &course_id,
            "--date",
            "2026-12-03",
            "--title",
            "Lentilles",
        ]),
    )?;
    let session_id = required_string(&session, "id")?.to_owned();
    for args in [
        vec!["build", "--no-interactive", "--yes", &session_id],
        vec!["build", "list-elements", &session_id],
    ] {
        let text = nemo_error_text(&vault, &config_home, &args)?;
        assert!(text.contains("Lentilles"), "{text}");
        assert!(text.contains("`nemo digest run`"), "{text}");
        assert!(!text.contains(&session_id), "{text}");
        assert!(!text.contains("run digest introuvable"), "{text}");
    }
    Ok(())
}

/// Lance Nemo en mode humain et rend le code de sortie, la sortie standard et la sortie d'erreur.
fn run_nemo_raw_human(
    vault: &Path,
    config_home: &Path,
    args: &[&str],
) -> Result<(Option<i32>, String, String)> {
    let output = isolated_nemo_command(config_home)
        .arg("--vault")
        .arg(vault)
        .args(args)
        .output()
        .context("lancement du binaire Nemo")?;
    Ok((
        output.status.code(),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    ))
}

/// Vault initialisé qui contient un cours et un document : il « a du contenu ».
fn vault_with_content(workspace: &Path, config_home: &Path) -> Result<PathBuf> {
    let vault = workspace.join("vault");
    run_nemo(&vault, config_home, string_args(&["init", "--timezone", "UTC"]))?;
    run_nemo(&vault, config_home, string_args(&["year", "new", "2026-2027"]))?;
    run_nemo(&vault, config_home, string_args(&["course", "new", "Chimie"]))?;
    let source = workspace.join("note.txt");
    fs::write(&source, "Une note de cours sur la chimie organique.")?;
    let mut args = string_args(&["ingest", "add"]);
    args.push(source.as_os_str().to_owned());
    args.extend(string_args(&["--source", "professor_material"]));
    run_nemo(&vault, config_home, args)?;
    Ok(vault)
}

/// Éléments sous `root` accessibles au groupe ou aux autres comptes.
#[cfg(unix)]
fn exposed_entries(root: &Path) -> Result<Vec<String>> {
    use std::os::unix::fs::PermissionsExt;
    let mut exposed = Vec::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(path) = pending.pop() {
        let metadata = fs::symlink_metadata(&path)?;
        if metadata.file_type().is_symlink() {
            continue;
        }
        let mode = metadata.permissions().mode() & 0o777;
        if mode & 0o077 != 0 {
            exposed.push(format!("{:o} {}", mode, path.display()));
        }
        if metadata.is_dir() {
            for entry in fs::read_dir(&path)? {
                pending.push(entry?.path());
            }
        }
    }
    Ok(exposed)
}

#[cfg(unix)]
#[test]
fn everything_nemo_creates_in_the_vault_and_in_backups_is_private_and_doctor_flags_old_vaults()
-> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let workspace = tempfile::tempdir()?;
    let config_home = workspace.path().join("config");
    let vault = vault_with_content(workspace.path(), &config_home)?;
    let (code, _stdout, stderr) = run_nemo_raw_human(&vault, &config_home, &["backup"])?;
    assert_eq!(code, Some(0), "{stderr}");

    // La racine du vault est créée par Nemo : tout, racine comprise, est privé.
    assert_eq!(exposed_entries(&vault)?, Vec::<String>::new());

    let privacy_check = |vault: &Path| -> Result<Value> {
        let report = run_nemo(vault, &config_home, string_args(&["doctor", "--json"]))?;
        report["checks"]
            .as_array()
            .and_then(|checks| checks.iter().find(|check| check["name"] == "vault_privacy"))
            .cloned()
            .context("contrôle vault_privacy absent")
    };
    let check = privacy_check(&vault)?;
    assert_eq!(check["status"], "ok", "{check}");

    // Un vault créé par une version qui suivait l'umask est signalé, sans être modifié.
    let original = vault.join("nemo-vault.toml");
    fs::set_permissions(&original, fs::Permissions::from_mode(0o644))?;
    fs::set_permissions(vault.join("academic-years"), fs::Permissions::from_mode(0o755))?;
    let check = privacy_check(&vault)?;
    assert_eq!(check["status"], "warning", "{check}");
    let detail = check["detail"].as_str().context("détail absent")?;
    assert!(detail.contains("lisibles par d'autres comptes"), "{detail}");
    assert!(detail.contains("chmod -R go-rwx"), "{detail}");
    assert_eq!(fs::metadata(&original)?.permissions().mode() & 0o777, 0o644);
    Ok(())
}

#[test]
fn a_vault_whose_database_vanished_is_refused_and_never_recreated_empty() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let config_home = workspace.path().join("config");
    let vault = vault_with_content(workspace.path(), &config_home)?;
    let nemo_directory = vault.join(".nemo");
    for suffix in ["", "-wal", "-shm"] {
        let _ = fs::remove_file(nemo_directory.join(format!("state.sqlite3{suffix}")));
    }

    for args in [&["year", "list"][..], &["course", "list"][..]] {
        let (code, stdout, stderr) = run_nemo_raw_human(&vault, &config_home, args)?;
        assert_eq!(code, Some(2), "{stdout}{stderr}");
        assert!(stderr.contains("introuvable"), "{stderr}");
        assert!(stderr.contains("nemo backup list"), "{stderr}");
        assert!(stderr.contains("nemo restore"), "{stderr}");
        assert!(!stderr.contains("nemo init"), "{stderr}");
        assert!(!stdout.contains("Aucune année"), "{stdout}");
    }
    assert!(
        !nemo_directory.join("state.sqlite3").exists(),
        "la base manquante ne doit pas être recréée"
    );

    // Un fichier vide n'est pas une base non plus.
    fs::write(nemo_directory.join("state.sqlite3"), b"")?;
    let (code, _stdout, stderr) = run_nemo_raw_human(&vault, &config_home, &["year", "list"])?;
    assert_eq!(code, Some(2), "{stderr}");
    assert!(stderr.contains("` est vide alors"), "{stderr}");
    assert_eq!(fs::metadata(nemo_directory.join("state.sqlite3"))?.len(), 0);

    // `nemo doctor` rend l'état visible au lieu d'afficher « tout va bien ».
    let (_code, stdout, _stderr) = run_nemo_raw_human(&vault, &config_home, &["doctor"])?;
    // La table replie le détail selon la largeur du terminal et la longueur du
    // chemin temporaire : ne pas supposer que cette phrase reste sur une ligne.
    assert!(stdout.contains("est vide"), "{stdout}");
    assert!(stdout.contains("alors que le vault"), "{stdout}");
    assert!(stdout.contains("contient des données"), "{stdout}");
    Ok(())
}

#[cfg(unix)]
#[test]
fn doctor_names_a_symlinked_original_instead_of_calling_it_missing() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let config_home = workspace.path().join("config");
    let vault = vault_with_content(workspace.path(), &config_home)?;
    let original = walkdir_find(&vault, "original.txt")?;
    fs::remove_file(&original)?;
    std::os::unix::fs::symlink(workspace.path().join("absent"), &original)?;
    let doctor = run_nemo(&vault, &config_home, string_args(&["doctor"]))?;
    let detail = doctor["checks"]
        .as_array()
        .and_then(|checks| checks.iter().find(|check| check["name"] == "material_originals"))
        .and_then(|check| check["detail"].as_str())
        .ok_or_else(|| anyhow::anyhow!("contrôle des originaux absent : {doctor}"))?;
    assert!(detail.contains("lien symbolique"), "{detail}");
    assert!(!detail.contains("sans original"), "{detail}");
    Ok(())
}

#[test]
fn doctor_backup_and_help_speak_french_with_one_format_for_dates_and_sizes() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let config_home = workspace.path().join("config");
    let vault = vault_with_content(workspace.path(), &config_home)?;

    // Doctor : libellés français, identifiants techniques réservés à --json.
    let human = run_nemo_human(&vault, &config_home, string_args(&["doctor"]))?;
    for label in ["Écriture dans le vault", "Espace disque", "Intégrité de la base"] {
        assert!(human.contains(label), "{label} absent :\n{human}");
    }
    for technical in ["vault_writable", "disk_space", "sqlite_integrity", "PRAGMA"] {
        assert!(!human.contains(technical), "{technical} affiché :\n{human}");
    }
    let json = run_nemo(&vault, &config_home, string_args(&["doctor"]))?;
    assert!(
        json["checks"]
            .as_array()
            .is_some_and(|checks| { checks.iter().any(|check| check["name"] == "vault_writable") })
    );
    assert!(!human.contains(" octets disponibles"), "{human}");

    // Sauvegardes : date à la minute et taille lisible, comme les autres listes.
    run_nemo(&vault, &config_home, string_args(&["backup"]))?;
    let backups = run_nemo_human(&vault, &config_home, string_args(&["backup", "list"]))?;
    assert!(backups.contains(" UTC"), "{backups}");
    assert!(!backups.contains("+00:00"), "{backups}");
    assert!(backups.contains("Taille") && !backups.contains("Octets"), "{backups}");
    assert!(backups.contains(" Kio") || backups.contains(" Mio"), "{backups}");

    // Aide clap : titres et indicateurs en français.
    let output = run_nemo_raw(&config_home, &["year", "--help"])?;
    let help = String::from_utf8_lossy(&output.stdout);
    for expected in ["Utilisation : nemo year", "Commandes :", "Options :", "Affiche l'aide"] {
        assert!(help.contains(expected), "{expected} absent :\n{help}");
    }
    for english in ["Usage:", "Commands:", "Print help", "Print this message"] {
        assert!(!help.contains(english), "{english} présent :\n{help}");
    }
    let output = run_nemo_raw(&config_home, &["help", "year"])?;
    assert!(String::from_utf8_lossy(&output.stdout).contains("Utilisation : nemo year"));
    Ok(())
}

#[test]
fn ingest_next_steps_keep_the_other_resources_under_their_own_heading() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let config_home = workspace.path().join("config");
    let vault = workspace.path().join("vault");
    run_nemo(&vault, &config_home, string_args(&["init", "--timezone", "UTC"]))?;
    run_nemo(&vault, &config_home, string_args(&["year", "new", "2026-2027"]))?;
    run_nemo(&vault, &config_home, string_args(&["course", "new", "Chimie"]))?;
    run_nemo(&vault, &config_home, string_args(&["session", "new"]))?;
    let mut last = String::new();
    for (index, name) in ["premier.pdf", "second.pdf"].iter().enumerate() {
        let source = workspace.path().join(name);
        fs::write(&source, format!("%PDF-1.4\n% contenu {index}\n"))?;
        let source_text = source.to_string_lossy().into_owned();
        let (code, stdout, stderr) = run_nemo_raw_human(
            &vault,
            &config_home,
            &["ingest", "add", &source_text, "--source", "professor_material"],
        )?;
        assert_eq!(code, Some(0), "{stdout}{stderr}");
        last = stdout;
    }
    let next = last.find("Étape suivante").ok_or_else(|| anyhow::anyhow!("{last}"))?;
    let digest =
        last.find("Préparer le contexte de digest").ok_or_else(|| anyhow::anyhow!("{last}"))?;
    let others =
        last.find("Autres ressources de la séance").ok_or_else(|| anyhow::anyhow!("{last}"))?;
    assert!(next < digest && digest < others, "{last}");
    assert!(last[others..].contains("Extraire « premier.pdf »"), "{last}");
    assert!(!last[next..others].contains("premier.pdf"), "{last}");
    Ok(())
}

#[test]
fn a_vanished_original_is_explained_by_open_and_a_modified_one_by_doctor_full() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let config_home = workspace.path().join("config");
    let vault = vault_with_content(workspace.path(), &config_home)?;
    let original = walkdir_find(&vault, "original.txt")?;
    let listing = run_nemo(&vault, &config_home, string_args(&["doc", "list"]))?;
    let reference = required_string(&listing[0], "id")?[..16].to_owned();

    // Original modifié à la main : `doctor --full` le dit et nomme `nemo doc refresh`.
    let saved = fs::read(&original)?;
    fs::write(&original, b"Une note modifiee a la main.")?;
    let doctor = run_nemo(&vault, &config_home, string_args(&["doctor", "--full"]))?;
    let detail = doctor["checks"]
        .as_array()
        .and_then(|checks| checks.iter().find(|check| check["name"] == "vault_originals"))
        .and_then(|check| check["detail"].as_str())
        .ok_or_else(|| anyhow::anyhow!("contrôle des empreintes absent : {doctor}"))?;
    assert!(detail.contains("modifié(s) depuis l'import"), "{detail}");
    assert!(detail.contains("nemo doc refresh"), "{detail}");
    fs::write(&original, saved)?;

    // Original supprimé : `doc open` ne rend plus une erreur système brute.
    fs::remove_file(&original)?;
    let (code, stdout, stderr) =
        run_nemo_raw_human(&vault, &config_home, &["doc", "open", &reference])?;
    assert_eq!(code, Some(2), "{stdout}{stderr}");
    assert!(stderr.contains("est absent du vault"), "{stderr}");
    assert!(stderr.contains("nemo backup list"), "{stderr}");
    assert!(!stderr.contains("os error"), "{stderr}");
    Ok(())
}

#[test]
fn a_document_whose_original_vanished_can_be_removed_and_the_vault_still_backs_up() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let config_home = workspace.path().join("config");
    let vault = vault_with_content(workspace.path(), &config_home)?;
    let original = walkdir_find(&vault, "original.txt")?;
    fs::remove_file(&original)?;

    // Le diagnostic nomme la commande qui répare.
    let doctor = run_nemo(&vault, &config_home, string_args(&["doctor"]))?;
    let detail = doctor["checks"]
        .as_array()
        .and_then(|checks| checks.iter().find(|check| check["name"] == "material_originals"))
        .and_then(|check| check["detail"].as_str())
        .ok_or_else(|| anyhow::anyhow!("contrôle des originaux absent : {doctor}"))?;
    assert!(detail.contains("sans original") && detail.contains("nemo doc remove"), "{detail}");

    // La sauvegarde, sa vérification et la restauration réussissent en avertissant.
    let (code, stdout, stderr) = run_nemo_raw_human(&vault, &config_home, &["backup"])?;
    assert_eq!(code, Some(0), "{stdout}{stderr}");
    assert!(stdout.contains("n'avaient déjà plus leur original"), "{stdout}");
    assert!(stdout.contains("`nemo doctor` donne la référence"), "{stdout}");
    let backup_id = fs::read_dir(vault.join(".nemo/backups"))?
        .next()
        .ok_or_else(|| anyhow::anyhow!("aucune sauvegarde créée"))??
        .file_name()
        .to_string_lossy()
        .into_owned();
    let (code, stdout, stderr) =
        run_nemo_raw_human(&vault, &config_home, &["backup", "verify", &backup_id[..8]])?;
    assert_eq!(code, Some(0), "{stdout}{stderr}");
    assert!(stdout.contains("n'avaient déjà plus leur original"), "{stdout}");
    let target = workspace.path().join("restaure");
    let target_text = target.to_string_lossy().into_owned();
    let (code, stdout, stderr) = run_nemo_raw_human(
        &vault,
        &config_home,
        &["restore", &short_reference(&backup_id), "--to", &target_text],
    )?;
    assert_eq!(code, Some(0), "{stdout}{stderr}");

    // Le retrait fonctionne malgré l'original absent.
    let listing = run_nemo(&vault, &config_home, string_args(&["doc", "list"]))?;
    let id = required_string(&listing[0], "id")?.to_owned();
    let (code, stdout, stderr) =
        run_nemo_raw_human(&vault, &config_home, &["--yes", "doc", "remove", &id])?;
    assert_eq!(code, Some(0), "{stdout}{stderr}");
    let listing = run_nemo(&vault, &config_home, string_args(&["doc", "list"]))?;
    assert_eq!(listing.as_array().map(Vec::len), Some(0));
    Ok(())
}

fn walkdir_find(root: &Path, name: &str) -> Result<PathBuf> {
    let mut pending = vec![root.to_path_buf()];
    while let Some(directory) = pending.pop() {
        for entry in fs::read_dir(&directory)? {
            let path = entry?.path();
            if path.is_dir() {
                pending.push(path);
            } else if path.file_name().is_some_and(|value| value == name) {
                return Ok(path);
            }
        }
    }
    Err(anyhow::anyhow!("fichier `{name}` introuvable"))
}

#[test]
fn the_backup_catalogue_and_restore_work_while_the_database_is_missing_or_damaged() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let config_home = workspace.path().join("config");
    let vault = vault_with_content(workspace.path(), &config_home)?;
    let (code, _stdout, stderr) = run_nemo_raw_human(&vault, &config_home, &["backup"])?;
    assert_eq!(code, Some(0), "{stderr}");
    let backup_id = fs::read_dir(vault.join(".nemo/backups"))?
        .next()
        .ok_or_else(|| anyhow::anyhow!("aucune sauvegarde créée"))??
        .file_name()
        .to_string_lossy()
        .into_owned();
    for suffix in ["", "-wal", "-shm"] {
        let _ = fs::remove_file(vault.join(format!(".nemo/state.sqlite3{suffix}")));
    }

    for damage in [None, Some(&b""[..]), Some(&b"pas une base SQLite, du texte en plus"[..])] {
        if let Some(content) = damage {
            fs::write(vault.join(".nemo/state.sqlite3"), content)?;
        }
        let (code, stdout, stderr) = run_nemo_raw_human(&vault, &config_home, &["backup", "list"])?;
        assert_eq!(code, Some(0), "{stdout}{stderr}");
        assert!(stdout.contains(&short_reference(&backup_id)), "{stdout}");
        let (code, stdout, stderr) = run_nemo_raw_human(
            &vault,
            &config_home,
            &["backup", "verify", &short_reference(&backup_id)],
        )?;
        assert_eq!(code, Some(0), "{stdout}{stderr}");
    }

    // La référence affichée par `backup list` suffit à restaurer.
    let target = workspace.path().join("restaure");
    let target_text = target.to_string_lossy().into_owned();
    let (code, stdout, stderr) = run_nemo_raw_human(
        &vault,
        &config_home,
        &["restore", &short_reference(&backup_id), "--to", &target_text],
    )?;
    assert_eq!(code, Some(0), "{stdout}{stderr}");
    assert!(target.join("nemo-vault.toml").exists());
    Ok(())
}

#[test]
fn a_damaged_database_names_its_cause_and_never_advises_init() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let config_home = workspace.path().join("config");
    let vault = vault_with_content(workspace.path(), &config_home)?;
    for suffix in ["-wal", "-shm"] {
        let _ = fs::remove_file(vault.join(format!(".nemo/state.sqlite3{suffix}")));
    }
    fs::write(
        vault.join(".nemo/state.sqlite3"),
        "du texte qui n'est pas une base SQLite".repeat(8),
    )?;

    let (code, _stdout, stderr) = run_nemo_raw_human(&vault, &config_home, &["year", "list"])?;
    assert_eq!(code, Some(2), "{stderr}");
    assert!(stderr.contains("illisible ou endommagée"), "{stderr}");
    assert!(stderr.contains("nemo restore"), "{stderr}");
    assert!(!stderr.contains("nemo init"), "{stderr}");
    assert!(!stderr.contains("not a database"), "{stderr}");
    assert!(!stderr.contains("Error code"), "{stderr}");

    // Un dossier qui n'est pas un vault garde, lui, le conseil d'initialisation.
    let empty = workspace.path().join("nothing");
    fs::create_dir_all(&empty)?;
    let (_code, _stdout, stderr) = run_nemo_raw_human(&empty, &config_home, &["year", "list"])?;
    assert!(stderr.contains("nemo init"), "{stderr}");
    Ok(())
}

#[test]
fn duplicate_years_and_courses_say_what_to_change() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let config_home = workspace.path().join("config");
    let vault = vault_with_content(workspace.path(), &config_home)?;

    let (code, _stdout, stderr) =
        run_nemo_raw_human(&vault, &config_home, &["year", "new", "2026-2027"])?;
    assert_eq!(code, Some(2), "{stderr}");
    assert!(stderr.contains("`2026-2027` existe déjà"), "{stderr}");
    assert!(stderr.contains("nemo year list"), "{stderr}");
    assert!(!stderr.contains("UNIQUE"), "{stderr}");

    let (code, _stdout, stderr) =
        run_nemo_raw_human(&vault, &config_home, &["course", "new", "chimie"])?;
    assert_eq!(code, Some(2), "{stderr}");
    assert!(stderr.contains("`Chimie`"), "{stderr}");
    assert!(
        stderr.contains("nemo course list") && stderr.contains("nemo course rename"),
        "{stderr}"
    );
    assert!(!stderr.contains("UNIQUE"), "{stderr}");

    run_nemo(&vault, &config_home, string_args(&["course", "new", "Physique"]))?;
    let (code, _stdout, stderr) =
        run_nemo_raw_human(&vault, &config_home, &["course", "rename", "Physique", "CHIMIE"])?;
    assert_eq!(code, Some(2), "{stderr}");
    assert!(!stderr.contains("UNIQUE"), "{stderr}");
    Ok(())
}

#[test]
fn restore_refuses_a_destination_inside_a_vault_and_backup_never_publishes_a_partial_folder()
-> Result<()> {
    let workspace = tempfile::tempdir()?;
    let config_home = workspace.path().join("config");
    let vault = vault_with_content(workspace.path(), &config_home)?;
    let backup = run_nemo(&vault, &config_home, string_args(&["backup"]))?;
    let backup_path = PathBuf::from(required_string(&backup["backup"], "path")?);

    let inside = vault.join("sub");
    let (code, _stdout, stderr) = run_nemo_raw_human(
        &vault,
        &config_home,
        &["restore", &backup_path.to_string_lossy(), "--to", &inside.to_string_lossy()],
    )?;
    assert_eq!(code, Some(2), "{stderr}");
    assert!(stderr.contains("se trouve dans le vault"), "{stderr}");
    assert!(!inside.exists(), "aucun vault imbriqué ne doit être créé");

    // Un dossier provisoire abandonné est signalé, puis retiré par la sauvegarde suivante.
    let partial = vault.join(".nemo/backups/.partial-0194aaaa-aaaa-7aaa-8aaa-aaaaaaaaaaaa");
    fs::create_dir_all(partial.join("payload"))?;
    fs::write(partial.join("payload/fichier"), "reste")?;
    // Le verrou de la commande disparue est libre : plus personne n'écrit ce dossier.
    let partial_lock =
        vault.join(".nemo/backups/.partial-0194aaaa-aaaa-7aaa-8aaa-aaaaaaaaaaaa.lock");
    fs::write(&partial_lock, "")?;
    let (_code, stdout, _stderr) = run_nemo_raw_human(&vault, &config_home, &["backup", "list"])?;
    assert!(stdout.contains("interrompue"), "{stdout}");
    assert!(stdout.contains("nemo backup"), "{stdout}");
    run_nemo(&vault, &config_home, string_args(&["backup"]))?;
    assert!(!partial.exists(), "la sauvegarde suivante retire le dossier provisoire abandonné");
    assert!(!partial_lock.exists());

    // Une ancienne sauvegarde sans manifest dit quoi faire, sans répéter la cause.
    let legacy = vault.join(".nemo/backups/0194bbbb-bbbb-7bbb-8bbb-bbbbbbbbbbbb");
    fs::create_dir_all(legacy.join("payload"))?;
    let (_code, stdout, _stderr) = run_nemo_raw_human(&vault, &config_home, &["backup", "list"])?;
    assert!(stdout.contains("manifest.json absent"), "{stdout}");
    assert!(stdout.contains("supprime le dossier"), "{stdout}");
    assert!(!stdout.contains("(os error 2): No such"), "{stdout}");
    Ok(())
}

#[test]
fn quiz_answer_is_refused_where_it_would_be_ignored() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let vault = workspace.path().join("vault");
    let config_home = workspace.path().join("config");
    run_nemo(&vault, &config_home, string_args(&["init", "--timezone", "UTC"]))?;

    let vault_arg = vault.to_string_lossy().into_owned();
    for subcommand in [&["web"][..], &["sessions"], &["show", "x"]] {
        // Placée après la sous-commande, l'option n'existe plus (clap la refuse).
        let mut after = vec!["--vault", vault_arg.as_str(), "quiz"];
        after.extend_from_slice(subcommand);
        after.extend(["--answer", "a"]);
        let output = run_nemo_raw(&config_home, &after)?;
        assert!(!output.status.success(), "quiz {subcommand:?} --answer doit être refusé");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("--answer"), "{stderr}");

        // Placée avant, elle est acceptée par clap : Nemo la refuse avant tout démarrage.
        let mut before = vec!["--vault", vault_arg.as_str(), "quiz", "--answer", "a"];
        before.extend_from_slice(subcommand);
        let output = run_nemo_raw(&config_home, &before)?;
        assert!(!output.status.success(), "quiz --answer a {subcommand:?} doit être refusé");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("--answer ne s'utilise que pour répondre"), "{stderr}");
        // Le navigateur n'est évoqué que pour `quiz web`.
        assert_eq!(stderr.contains("navigateur"), subcommand == ["web"], "{stderr}");
    }

    // Rien n'a été créé : le refus précède le démarrage de la session.
    let sessions = run_nemo(&vault, &config_home, string_args(&["quiz", "sessions"]))?;
    assert_eq!(sessions.as_array().map(Vec::len), Some(0), "{sessions}");

    // `resume` garde son --answer (l'aide de `quiz web` ne le montre plus).
    let help = run_nemo_raw(&config_home, &["quiz", "web", "--help"])?;
    assert!(!String::from_utf8_lossy(&help.stdout).contains("--answer"));
    let help = run_nemo_raw(&config_home, &["quiz", "resume", "--help"])?;
    assert!(String::from_utf8_lossy(&help.stdout).contains("--answer"));
    Ok(())
}

/// Le tunnel est un programme tiers exposé au réseau : les clés d'API de
/// l'environnement ne lui sont pas transmises.
#[cfg(unix)]
#[test]
fn the_upload_tunnel_program_does_not_see_api_keys() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let vault = workspace.path().join("vault");
    let config_home = workspace.path().join("config");
    run_nemo(&vault, &config_home, string_args(&["init", "--timezone", "UTC"]))?;

    let bin = workspace.path().join("bin");
    fs::create_dir_all(&bin)?;
    let log = workspace.path().join("tunnel-env.log");
    write_executable(
        &bin.join("cloudflared"),
        &format!(
            "#!/bin/sh\nprintf 'ENVSEEN OPENAI_API_KEY=%s\\n' \"${{OPENAI_API_KEY-absent}}\" > '{}'\necho 'https://calm.trycloudflare.com' >&2\nexec sleep 20\n",
            log.display()
        ),
    )?;
    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_else(|_| "/usr/bin:/bin".to_owned())
    );
    let mut child = isolated_nemo_command(&config_home)
        .env("PATH", path)
        .env("OPENAI_API_KEY", "FAKE-OPENAI-9")
        .args(["--vault"])
        .arg(&vault)
        .args([
            "--no-interactive",
            "ingest",
            "add",
            "--upload",
            "--upload-tunnel",
            "--source",
            "other",
        ])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .context("lancement du binaire Nemo")?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    let mut seen = String::new();
    while std::time::Instant::now() < deadline {
        seen = fs::read_to_string(&log).unwrap_or_default();
        if seen.ends_with('\n') {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let _ = child.kill();
    let _ = child.wait();
    assert_eq!(seen.trim(), "ENVSEEN OPENAI_API_KEY=absent");
    Ok(())
}

/// Après un arrêt demandé, l'envoi ne laisse pas le processus sortir avant d'avoir
/// dit qu'aucun fichier n'est arrivé et quelle commande relancer.
#[cfg(unix)]
#[test]
fn an_interrupted_upload_says_nothing_was_received_and_exits_130() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let vault = workspace.path().join("vault");
    let config_home = workspace.path().join("config");
    run_nemo(&vault, &config_home, string_args(&["init", "--timezone", "UTC"]))?;

    let bin = workspace.path().join("bin");
    fs::create_dir_all(&bin)?;
    let ready = workspace.path().join("tunnel-ready");
    write_executable(
        &bin.join("cloudflared"),
        &format!(
            "#!/bin/sh\necho started > '{}'\necho 'https://calm.trycloudflare.com' >&2\nexec sleep 20\n",
            ready.display()
        ),
    )?;
    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_else(|_| "/usr/bin:/bin".to_owned())
    );
    let child = isolated_nemo_command(&config_home)
        .env("PATH", path)
        .args(["--vault"])
        .arg(&vault)
        .args([
            "--no-interactive",
            "ingest",
            "add",
            "--upload",
            "--upload-tunnel",
            "--source",
            "other",
        ])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .context("lancement du binaire Nemo")?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while !ready.exists() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    // Laisse le serveur afficher son adresse avant l'interruption.
    std::thread::sleep(std::time::Duration::from_millis(1500));
    let signalled = Command::new("kill").args(["-INT", &child.id().to_string()]).status()?;
    assert!(signalled.success());
    let output = child.wait_with_output().context("attente du binaire Nemo")?;
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(130), "{stderr}");
    assert!(stderr.contains("aucun fichier n'a été reçu"), "{stderr}");
    assert!(stderr.contains("nemo ingest add --upload --source <type>"), "{stderr}");
    Ok(())
}

#[test]
fn non_latin_courses_coexist_and_an_ambiguous_context_names_its_fix() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let vault = workspace.path().join("vault");
    let config_home = workspace.path().join("config");
    run_nemo(&vault, &config_home, string_args(&["init", "--timezone", "UTC"]))?;
    run_nemo(&vault, &config_home, string_args(&["year", "new", "2030"]))?;
    run_nemo(&vault, &config_home, string_args(&["year", "use", "2030"]))?;
    for name in ["日本語", "中文", "C++", "C#"] {
        run_nemo(&vault, &config_home, string_args(&["course", "new", name, "--year", "2030"]))?;
    }
    // Un libellé qui ne diffère que par la casse est refusé, sans message SQLite.
    run_nemo(&vault, &config_home, string_args(&["year", "new", "Qq"]))?;
    let error = run_nemo(&vault, &config_home, string_args(&["year", "new", "qq"]))
        .err()
        .map(|error| error.to_string())
        .unwrap_or_default();
    assert!(error.contains("existe déjà") && !error.contains("UNIQUE"), "{error}");
    run_nemo(&vault, &config_home, string_args(&["year", "use", "2030"]))?;
    run_nemo(&vault, &config_home, string_args(&["context", "clear"]))?;
    // Quatre cours dans l'année et aucun contexte : l'erreur liste les candidats et dit quoi faire.
    let error = run_nemo(&vault, &config_home, string_args(&["stats"]))
        .err()
        .map(|error| error.to_string())
        .unwrap_or_default();
    assert!(error.contains("référence ambiguë `cours courant`"), "{error}");
    assert!(error.contains("\n  - 日本語 ("), "{error}");
    assert!(
        error.contains("nemo context use <cours>") && !error.contains("passe `--course"),
        "{error}"
    );
    assert!(!error.contains("[\""), "{error}");
    Ok(())
}

/// Chaque refus nomme une commande qui existe et répare : séance ambiguë, profil inconnu,
/// cours archivé, fichier de découpage en jetons absent, lexique absent, vault absent.
#[cfg(target_os = "linux")]
#[test]
fn refusals_name_a_repair_command_that_exists_and_no_system_text() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let vault = workspace.path().join("vault");
    let config_home = workspace.path().join("config");
    let nemo = |args: &[&str]| run_nemo(&vault, &config_home, string_args(args));
    let fails = |args: &[&str]| -> Result<String> {
        let (code, _stdout, stderr) = run_nemo_raw_human(&vault, &config_home, args)?;
        assert_ne!(code, Some(0), "{args:?} aurait dû échouer");
        Ok(stderr)
    };
    nemo(&["init", "--timezone", "UTC"])?;
    nemo(&["year", "new", "2030"])?;
    nemo(&["year", "use", "2030"])?;
    let course = nemo(&["course", "new", "Maths", "--year", "2030"])?;
    let course_id = required_string(&course, "id")?.to_owned();
    for (title, date) in [("S1", "2030-01-01"), ("S2", "2030-01-02")] {
        nemo(&["session", "new", "--course", &course_id, "--title", title, "--date", date])?;
    }
    nemo(&["context", "clear"])?;

    // Séance ambiguë : le conseil ne propose pas une option que ces commandes n'ont pas.
    let ambiguous = fails(&["compact", "show"])?;
    assert!(ambiguous.contains("nemo context use <séance>"), "{ambiguous}");
    assert!(!ambiguous.contains("passe `--session"), "{ambiguous}");
    let session_ref = ambiguous
        .lines()
        .find_map(|line| line.strip_prefix("  - ").map(|rest| rest.split_whitespace().next()))
        .flatten()
        .context("candidat attendu")?
        .to_owned();
    let (_code, _out, err) =
        run_nemo_raw_human(&vault, &config_home, &["compact", "show", &session_ref])?;
    assert!(!err.contains("argument inattendu"), "{err}");

    // Profil inconnu : un seul message, qui nomme la liste des profils.
    for args in [
        vec!["config", "providers", "inspect", "zz"],
        vec!["config", "providers", "remove-credential", "zz"],
        vec!["ai", "cooldowns", "clear", "zz"],
        vec!["config", "providers", "set-pricing", "zz", "--clear"],
    ] {
        let message = fails(&args)?;
        assert!(message.contains("profil fournisseur `zz` introuvable"), "{args:?} : {message}");
        assert!(message.contains("`nemo config providers list`"), "{args:?} : {message}");
        assert!(!message.contains("configuration IA invalide"), "{args:?} : {message}");
        assert!(!message.contains("trousseau"), "{args:?} : {message}");
    }

    // Fichier de découpage en jetons absent : refusé à l'enregistrement.
    nemo(&["config", "providers", "add", "loc", "--kind", "ollama", "--model", "m"])?;
    let hash = "a".repeat(64);
    let message = fails(&[
        "config",
        "providers",
        "set-tokenizer",
        "loc",
        "--backend",
        "hugging-face",
        "--tokenizer-file",
        "absent.json",
        "--sha256",
        &hash,
    ])?;
    assert!(message.contains("n'existe pas"), "{message}");
    assert!(
        message.contains("`nemo config providers set-tokenizer loc --backend provider-estimate`"),
        "{message}"
    );
    assert!(!message.contains("os error"), "{message}");

    // Lexique absent : une phrase française qui dit ce qu'attend l'option.
    let message = fails(&["config", "asr", "course-profile", "set", "--lexicon", "absent.txt"])?;
    assert!(message.contains("n'existe pas") && message.contains("--lexicon"), "{message}");
    assert!(!message.contains("os error"), "{message}");

    // Cours archivé : chaque refus nomme la commande qui rouvre le cours.
    let source = workspace.path().join("source.txt");
    fs::write(&source, "contenu")?;
    let source = source.to_string_lossy().into_owned();
    nemo(&["doc", "add", &source, "--source", "other", "--course", "Maths"])?;
    nemo(&["course", "archive", "Maths"])?;
    for args in [
        vec!["digest", "prepare", &session_ref],
        vec!["doc", "link", "source.txt", "--session", &session_ref],
        vec!["ingest", "add", &source, "--source", "other", "--course", "Maths"],
        vec!["doc", "add", &source, "--source", "other", "--course", "Maths"],
    ] {
        let message = fails(&args)?;
        assert!(message.contains("archivé"), "{args:?} : {message}");
        assert!(message.contains("nemo course reopen "), "{args:?} : {message}");
    }

    // Vault absent : la cause est en français.
    let missing = workspace.path().join("absent");
    let (_code, _out, err) = run_nemo_raw_human(&missing, &config_home, &["today"])?;
    assert!(err.contains("nemo init --vault"), "{err}");
    assert!(!err.contains("os error") && !err.contains("No such file"), "{err}");
    Ok(())
}

#[test]
fn names_match_without_case_or_accents_and_index_rebuild_names_a_missing_original() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let vault = workspace.path().join("vault");
    let config_home = workspace.path().join("config");
    run_nemo(&vault, &config_home, string_args(&["init", "--timezone", "UTC"]))?;
    run_nemo(&vault, &config_home, string_args(&["year", "new", "2026-2027"]))?;
    let course = run_nemo(&vault, &config_home, string_args(&["course", "new", "Économie"]))?;
    let course_id = required_string(&course, "id")?;
    let shown = run_nemo(&vault, &config_home, string_args(&["course", "show", "ÉCONOMIE"]))?;
    assert_eq!(required_string(&shown["course"], "id")?, course_id);
    let shown = run_nemo(&vault, &config_home, string_args(&["course", "show", "economie"]))?;
    assert_eq!(required_string(&shown["course"], "id")?, course_id);

    let kept = workspace.path().join("cœur.txt");
    fs::write(&kept, "Le cœur de l'œuvre.")?;
    let lost = workspace.path().join("notes.txt");
    fs::write(&lost, "Texte à perdre.")?;
    for path in [&kept, &lost] {
        let mut args = string_args(&["ingest", "add"]);
        args.push(path.as_os_str().to_owned());
        args.extend(string_args(&["--source", "personal_note", "--course", course_id]));
        run_nemo(&vault, &config_home, args)?;
    }
    let found =
        run_nemo(&vault, &config_home, string_args(&["search", "coeur", "--type", "content"]))?;
    assert_eq!(found["total"], 1);

    let mut removed = false;
    for entry in walk(&vault)? {
        let is_original =
            entry.file_name().is_some_and(|name| name.to_string_lossy().starts_with("original"));
        if is_original
            && fs::read_to_string(&entry).is_ok_and(|text| text.contains("Texte à perdre"))
        {
            fs::remove_file(&entry)?;
            removed = true;
        }
    }
    assert!(removed, "original de notes.txt introuvable");
    let rebuilt = run_nemo(&vault, &config_home, string_args(&["index", "rebuild"]))?;
    assert_eq!(rebuilt["status"], "rebuilt_with_gaps");
    assert_eq!(rebuilt["unindexed"][0], "notes.txt (original absent)");
    let found =
        run_nemo(&vault, &config_home, string_args(&["search", "oeuvre", "--type", "content"]))?;
    assert_eq!(found["total"], 1);
    Ok(())
}

fn walk(root: &Path) -> Result<Vec<std::path::PathBuf>> {
    let mut files = Vec::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(directory) = pending.pop() {
        for entry in fs::read_dir(&directory)? {
            let path = entry?.path();
            if path.is_dir() { pending.push(path) } else { files.push(path) }
        }
    }
    Ok(files)
}

#[test]
fn search_options_name_themselves_and_unindexed_text_is_reported() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let vault = workspace.path().join("vault");
    let config_home = workspace.path().join("config");
    run_nemo(&vault, &config_home, string_args(&["init", "--timezone", "UTC"]))?;
    run_nemo(&vault, &config_home, string_args(&["year", "new", "2026-2027"]))?;
    let course = run_nemo(&vault, &config_home, string_args(&["course", "new", "Algèbre"]))?;
    let course_id = required_string(&course, "id")?.to_owned();

    for (arguments, option) in [
        (vec!["search", "algebre", "--use", "0"], "--use"),
        (vec!["search", "algebre", "--limit", "0"], "--limit"),
        (vec!["search", "algebre", "--page", "0"], "--page"),
    ] {
        let error = nemo_error_text(&vault, &config_home, &arguments)?;
        assert!(
            error.contains(option) && error.contains("à partir de 1")
                || error.contains("entre 1 et 100"),
            "{arguments:?}: {error}"
        );
    }
    let table = run_nemo_human(
        &vault,
        &config_home,
        string_args(&["search", "algebre", "--type", "course"]),
    )?;
    assert!(table.contains("en cours") && !table.contains("active"), "{table}");
    let long = "a".repeat(100);
    let error = nemo_error_text(&vault, &config_home, &["search", &long, "--type", "course"])?;
    assert!(error.contains("64 caractères"), "{error}");

    let latin1 = workspace.path().join("theoreme.txt");
    fs::write(&latin1, b"Le th\xe9or\xe8me de Pythagore")?;
    let mut args = string_args(&["ingest", "add"]);
    args.push(latin1.as_os_str().to_owned());
    args.extend(string_args(&["--source", "personal_note", "--course", &course_id]));
    let imported = run_nemo(&vault, &config_home, args)?;
    let warning = required_string(&imported, "text_index_warning")?;
    assert!(warning.contains("UTF-8"), "{warning}");
    let rebuilt = run_nemo(&vault, &config_home, string_args(&["index", "rebuild"]))?;
    assert_eq!(rebuilt["text_not_indexed"].as_array().map(Vec::len), Some(1));
    let human = run_nemo_human(&vault, &config_home, string_args(&["index", "rebuild"]))?;
    assert!(!human.contains("PARTIEL") && !human.contains("INCOMPLET"), "{human}");
    assert!(human.contains("indexés que par leur nom"), "{human}");
    Ok(())
}

/// Un éditeur Windows ajoute une marque d'ordre des octets au lexique ; un titre ne
/// tient jamais sur deux lignes.
#[test]
fn lexicon_files_ignore_byte_order_marks_and_titles_stay_on_one_line() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let vault = workspace.path().join("vault");
    let config_home = workspace.path().join("config");
    run_nemo(&vault, &config_home, string_args(&["init", "--timezone", "UTC"]))?;
    run_nemo(&vault, &config_home, string_args(&["year", "new", "2026-2027"]))?;
    let course = run_nemo(&vault, &config_home, string_args(&["course", "new", "Réseaux"]))?;
    let course_id = required_string(&course, "id")?.to_owned();

    let lexicon = workspace.path().join("lex.txt");
    fs::write(&lexicon, "\u{feff}OSPF\r\nVoIP\r\n\u{200b}ospf\r\n")?;
    let mut args = string_args(&["config", "asr", "course-profile", "set", &course_id]);
    args.push(OsString::from("--lexicon"));
    args.push(lexicon.as_os_str().to_owned());
    let profile = run_nemo(&vault, &config_home, args)?;
    assert!(profile.to_string().contains("\"OSPF\""), "{profile}");
    assert!(!profile.to_string().contains("feff"), "{profile}");
    assert!(!profile.to_string().contains("200b"), "{profile}");

    let refused = run_nemo(
        &vault,
        &config_home,
        string_args(&["session", "new", "--course", &course_id, "--title", "a\nb"]),
    );
    assert!(refused.is_err_and(|error| error.to_string().contains("titre de la séance")));
    Ok(())
}

/// Une configuration de coffre qui n'est pas de l'UTF-8 est expliquée en
/// français avec la commande qui sort de l'impasse.
#[test]
fn a_vault_config_that_is_not_utf8_is_explained_in_french_with_the_way_out() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let vault = workspace.path().join("vault");
    let config_home = workspace.path().join("config");
    run_nemo(&vault, &config_home, string_args(&["init", "--timezone", "UTC"]))?;
    fs::write(vault.join("nemo-vault.toml"), [0xff_u8, 0xfe])?;

    let error = run_nemo(&vault, &config_home, string_args(&["year", "list"]))
        .err()
        .context("refus attendu")?
        .to_string();
    assert!(error.contains("nemo-vault.toml illisible"), "{error}");
    assert!(error.contains("n'est pas du texte UTF-8"), "{error}");
    assert!(error.contains("nemo backup list") && error.contains("nemo restore"), "{error}");
    assert!(!error.contains("stream did not contain valid UTF-8"), "{error}");
    Ok(())
}

/// Les refus de saisie parlent français, nomment ce qui était attendu et les
/// avertissements d'une commande réussie arrivent sur stderr.
#[test]
fn input_refusals_and_warnings_are_in_plain_french() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let vault = workspace.path().join("vault");
    let config_home = workspace.path().join("config");
    let nemo = |arguments: &[&str]| run_nemo(&vault, &config_home, string_args(arguments));
    let refusal = |arguments: &[&str]| -> Result<String> {
        match run_nemo(&vault, &config_home, string_args(arguments)) {
            Ok(value) => bail!("refus attendu pour {arguments:?}, obtenu : {value}"),
            Err(error) => Ok(error.to_string()),
        }
    };
    nemo(&["init", "--timezone", "UTC"])?;

    // Fuseau : la valeur refusée et un exemple, sans accuser le vault.
    let message = refusal(&["year", "new", "X1", "--timezone", "europe/paris"])?;
    assert!(message.contains("`europe/paris`") && message.contains("Europe/Paris"), "{message}");
    assert!(!message.contains("configuration du vault"), "{message}");

    nemo(&["year", "new", "2025-2026", "--start", "2025-09-01", "--end", "2026-06-30"])?;
    nemo(&["course", "new", "Algèbre"])?;
    nemo(&["topics", "new", "Groupes"])?;
    nemo(&["topics", "new", "Anneaux"])?;

    // Dates : format attendu, jour inexistant ; relation : valeurs possibles.
    let message = refusal(&["session", "new", "--date", "22/12/2026"])?;
    assert!(message.contains("AAAA-MM-JJ") && message.contains("2026-12-22"), "{message}");
    assert!(!message.contains("input contains invalid characters"), "{message}");
    let message = refusal(&["session", "new", "--date", "2025-02-29"])?;
    assert!(message.contains("n'existe pas au calendrier"), "{message}");
    let message = refusal(&["topics", "relate", "Groupes", "Anneaux", "--kind", "PartOf"])?;
    assert!(message.contains("part_of") && message.contains("contrasts_with"), "{message}");

    // Séance hors de l'année, puis doublon : créées, avec un avertissement sur stderr.
    let (_, stderr) = run_nemo_human_streams(
        &vault,
        &config_home,
        string_args(&["session", "new", "--date", "2030-01-01", "--title", "Futur"]),
    )?;
    assert!(stderr.contains("sort de l'année") && stderr.contains("2025-09-01"), "{stderr}");
    let (_, stderr) = run_nemo_human_streams(
        &vault,
        &config_home,
        string_args(&["session", "new", "--date", "2030-01-01", "--title", "Futur"]),
    )?;
    assert!(stderr.contains("existe déjà") && stderr.contains("nemo session rename"), "{stderr}");

    // Détacher une notion non rattachée : noms, pas d'identifiants.
    nemo(&["session", "new", "--date", "2026-01-05", "--title", "Rentrée"])?;
    let message = refusal(&["topics", "detach", "Groupes", "--session", "Rentrée"])?;
    assert!(message.contains("« Groupes »") && message.contains("« Rentrée »"), "{message}");
    assert!(message.contains("rien à retirer"), "{message}");

    // Plafond d'alias : renommer nomme l'alias retiré, en texte comme en JSON.
    let mut arguments = vec!["topics".to_owned(), "new".to_owned(), "Corps".to_owned()];
    for index in 0..32 {
        arguments.push("--alias".to_owned());
        arguments.push(format!("alias-{index:02}"));
    }
    let arguments = arguments.iter().map(String::as_str).collect::<Vec<_>>();
    nemo(&arguments)?;
    let (_, stderr) = run_nemo_human_streams(
        &vault,
        &config_home,
        string_args(&["topics", "rename", "Corps", "Corps finis"]),
    )?;
    assert!(
        stderr.contains("« alias-00 »") && stderr.contains("nemo topics alias add"),
        "{stderr}"
    );
    let output = isolated_nemo_command(&config_home)
        .arg("--vault")
        .arg(&vault)
        .arg("--json")
        .args(["topics", "rename", "Corps finis", "Corps commutatifs"])
        .output()?;
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    assert!(serde_json::from_slice::<Value>(&output.stdout).is_ok());
    assert!(String::from_utf8_lossy(&output.stderr).contains("« alias-02 »"));
    Ok(())
}

/// Une séance jamais préparée : `digest plan`, `digest estimate` et `digest run` disent
/// de lancer `digest prepare` (avec la référence de la séance), sans erreur système brute.
#[cfg(target_os = "linux")]
#[test]
fn digest_on_a_never_prepared_session_names_digest_prepare() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let session = a_session_with_a_silent_provider(workspace.path())?;
    let session_id = session.session_id.clone();
    for args in [
        vec!["digest", "plan", session_id.as_str()],
        vec!["digest", "estimate", session_id.as_str()],
        vec!["digest", "run", session_id.as_str(), "--yes"],
    ] {
        let (code, _, stderr) = run_nemo_raw_human(&session.vault, &session.config_home, &args)?;
        assert_eq!(code, Some(2), "{args:?} : {stderr}");
        assert!(stderr.contains("aucun paquet digest préparé"), "{args:?} : {stderr}");
        assert!(stderr.contains("`nemo digest prepare <séance>`"), "{args:?} : {stderr}");
        assert!(!stderr.contains("os error") && !stderr.contains("persistance"), "{stderr}");
    }
    session.finish()?;
    Ok(())
}

#[test]
fn question_limits_out_of_range_are_refused_by_the_option_itself() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let vault = workspace.path().join("vault");
    let config_home = workspace.path().join("config");
    for (args, max) in [
        (vec!["questions", "compare", "--limit", "0"], "2000"),
        (vec!["questions", "compare", "--limit", "2001"], "2000"),
        (vec!["questions", "list", "--limit", "0"], "500"),
        (vec!["questions", "list", "--limit", "501"], "500"),
    ] {
        let (code, _, stderr) = run_nemo_raw_human(&vault, &config_home, &args)?;
        assert_eq!(code, Some(2), "{args:?} : {stderr}");
        assert!(
            stderr.contains(&format!("--limit doit être un entier compris entre 1 et {max}")),
            "{args:?} : {stderr}"
        );
        assert!(!stderr.contains("conflit"), "{args:?} : {stderr}");
    }
    Ok(())
}

/// `extract --output` contrôle le fichier de sortie avant l'extraction : un fichier déjà
/// présent ou un dossier absent est refusé tout de suite, sans job ni OCR perdu.
#[test]
fn extract_output_is_checked_before_the_extraction_starts() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let vault = workspace.path().join("vault");
    let config_home = workspace.path().join("config");
    let run = |args: &[&str]| run_nemo(&vault, &config_home, string_args(args));
    run(&["init", "--timezone", "UTC"])?;
    run(&["year", "new", "2026-2027"])?;
    run(&["course", "new", "Outils"])?;
    let pdf = workspace.path().join("cours.pdf");
    fs::write(&pdf, b"%PDF-1.4\n%%EOF\n")?;
    let pdf_arg = pdf.to_string_lossy().into_owned();
    let ingested =
        run(&["ingest", "add", &pdf_arg, "--source", "professor_material", "--course", "Outils"])?;
    let pdf_id = required_string(&ingested["material"], "id")?.to_owned();

    let existing = workspace.path().join("sortie.txt");
    fs::write(&existing, b"deja la")?;
    let vault_arg = vault.to_string_lossy().into_owned();
    let existing_arg = existing.to_string_lossy().into_owned();
    let refused = run_nemo_raw(
        &config_home,
        &["--vault", &vault_arg, "extract", &pdf_id, "--no-ocr", "--output", &existing_arg],
    )?;
    let stderr = String::from_utf8_lossy(&refused.stderr);
    assert!(!refused.status.success(), "{stderr}");
    assert!(stderr.contains("existe déjà") && stderr.contains("--output"), "{stderr}");
    assert_eq!(fs::read(&existing)?, b"deja la");

    let missing = workspace.path().join("absent").join("sortie.txt");
    let missing_arg = missing.to_string_lossy().into_owned();
    let refused = run_nemo_raw(
        &config_home,
        &["--vault", &vault_arg, "extract", &pdf_id, "--no-ocr", "--output", &missing_arg],
    )?;
    let stderr = String::from_utf8_lossy(&refused.stderr);
    assert!(!refused.status.success(), "{stderr}");
    assert!(stderr.contains("n'existe pas"), "{stderr}");

    let jobs = run(&["jobs", "list"])?;
    let listed = jobs["jobs"].as_array().map_or(0, Vec::len);
    assert_eq!(listed, 0, "aucun job ne doit avoir été créé : {jobs}");
    Ok(())
}

/// Importer un lien symbolique ou un dossier dit ce qui est refusé et comment continuer.
#[cfg(unix)]
#[test]
fn ingesting_a_link_or_a_directory_names_the_cause_and_the_way_out() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let vault = workspace.path().join("vault");
    let config_home = workspace.path().join("config");
    let run = |args: &[&str]| run_nemo(&vault, &config_home, string_args(args));
    run(&["init", "--timezone", "UTC"])?;
    run(&["year", "new", "2026-2027"])?;
    run(&["course", "new", "Maths"])?;
    let target = workspace.path().join("cible.txt");
    fs::write(&target, b"notes")?;
    let link = workspace.path().join("lien.txt");
    std::os::unix::fs::symlink(&target, &link)?;
    let directory = workspace.path().join("dossier");
    fs::create_dir(&directory)?;
    let vault_arg = vault.to_string_lossy().into_owned();
    for (source, expected) in [(&link, "lien symbolique"), (&directory, "est un dossier")] {
        let source = source.to_string_lossy().into_owned();
        let refused = run_nemo_raw(
            &config_home,
            &[
                "--vault", &vault_arg, "ingest", "add", &source, "--source", "other", "--course",
                "Maths",
            ],
        )?;
        let stderr = String::from_utf8_lossy(&refused.stderr);
        assert!(!refused.status.success(), "{stderr}");
        assert!(stderr.contains(expected), "{stderr}");
        assert!(!stderr.contains("relatif"), "{stderr}");
    }
    Ok(())
}

/// Un PDF protégé, un scan sans OCR, un audio illisible et une liaison absente : chaque
/// message nomme la ressource et la commande qui permet de continuer ; `doc list
/// --session` sans valeur ne laisse pas de message parasite sur le contexte.
#[cfg(unix)]
#[test]
fn unreadable_resources_and_missing_links_are_explained_with_a_way_out() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let vault = workspace.path().join("vault");
    let config_home = workspace.path().join("config");
    let bin = workspace.path().join("bin");
    fs::create_dir_all(&bin)?;
    write_executable(
        &bin.join("pdftotext"),
        "#!/bin/sh\nfor a in \"$@\"; do\n[ -f \"$a\" ] || continue\nwhile read -r l; do\nif [ \"$l\" = '%scan' ]; then printf '\\n\\f\\n\\f'; exit 0; fi\ndone < \"$a\"\ndone\necho 'Command Line Error: Incorrect password' >&2\nexit 1\n",
    )?;
    write_executable(
        &bin.join("ffprobe"),
        "#!/bin/sh\necho \"[wav @ 0x557ecb3105c0] no 'data' tag found\" >&2\necho 'Invalid data found when processing input' >&2\nexit 1\n",
    )?;
    let run = |args: &[&str]| -> Result<(bool, String, String)> {
        let output = isolated_nemo_command(&config_home)
            .env("PATH", &bin)
            .arg("--vault")
            .arg(&vault)
            .args(args)
            .output()
            .context("lancement du binaire Nemo")?;
        Ok((
            output.status.success(),
            String::from_utf8_lossy(&output.stdout).into_owned(),
            String::from_utf8_lossy(&output.stderr).into_owned(),
        ))
    };
    let json = |args: &[&str]| -> Result<Value> {
        let mut all = vec!["--json"];
        all.extend_from_slice(args);
        let output = isolated_nemo_command(&config_home)
            .env("PATH", &bin)
            .arg("--vault")
            .arg(&vault)
            .args(&all)
            .output()?;
        if !output.status.success() {
            bail!("{}", String::from_utf8_lossy(&output.stderr));
        }
        let envelope: Value = serde_json::from_slice(&output.stdout)?;
        envelope.get("data").cloned().context("données absentes")
    };
    json(&["init", "--timezone", "UTC"])?;
    json(&["year", "new", "2026-2027"])?;
    let course = json(&["course", "new", "Outils"])?;
    let course_id = required_string(&course, "id")?.to_owned();
    let session = json(&["session", "new", "--course", &course_id, "--date", "2026-11-18"])?;
    let session_id = required_string(&session, "id")?.to_owned();

    let ingest = |name: &str, bytes: &[u8]| -> Result<String> {
        let path = workspace.path().join(name);
        fs::write(&path, bytes)?;
        let path = path.to_string_lossy().into_owned();
        let added = json(&[
            "ingest",
            "add",
            &path,
            "--source",
            "professor_material",
            "--session",
            &session_id,
        ])?;
        Ok(required_string(&added["material"], "id")?.to_owned())
    };
    let locked = ingest("verrouille.pdf", b"%PDF-1.4\n%%EOF\n")?;

    // PDF protégé : la préparation nomme le fichier et propose deux issues.
    let (ok, _, stderr) = run(&["digest", "prepare", &session_id, "--no-ocr"])?;
    assert!(!ok, "{stderr}");
    assert!(stderr.contains("`verrouille.pdf`"), "{stderr}");
    assert!(stderr.contains("protégé par un mot de passe"), "{stderr}");
    assert!(stderr.contains("--exclude "), "{stderr}");
    assert!(stderr.contains("`nemo doc unlink "), "{stderr}");
    assert!(!stderr.contains("Command Line Error"), "{stderr}");

    // Un document déjà délié ne l'est pas deux fois : le message nomme document et séance.
    let (ok, _, _) = run(&["doc", "unlink", &locked, "--session", &session_id])?;
    assert!(ok);
    let (ok, _, stderr) = run(&["doc", "unlink", &locked, "--session", &session_id])?;
    assert!(!ok);
    assert!(stderr.contains("`verrouille.pdf` n'est pas lié à la séance"), "{stderr}");
    assert!(stderr.contains("`nemo doc show "), "{stderr}");

    // Scan sans OCR : l'extraction conseille --ocr.
    let scan = ingest("scan.pdf", b"%PDF-1.4\n%scan\n%%EOF\n")?;
    let (ok, stdout, stderr) = run(&["extract", &scan, "--no-ocr"])?;
    assert!(ok, "{stderr}");
    assert!(stdout.contains("`nemo extract ") && stdout.contains(" --ocr`"), "{stdout}");
    let _ = &scan;

    // Audio illisible : message français, sans erreur brute ni chemin du vault.
    let wav = {
        let mut bytes = b"RIFF\x24\x00\x00\x00WAVEfmt ".to_vec();
        bytes.extend_from_slice(&[
            16, 0, 0, 0, 1, 0, 1, 0, 0x80, 0x3e, 0, 0, 0, 0x7d, 0, 0, 2, 0, 16, 0,
        ]);
        bytes
    };
    let audio = ingest("cassee.wav", &wav)?;
    let (ok, _, stderr) = run(&["audio", "inspect", &audio])?;
    assert!(!ok, "{stderr}");
    assert!(stderr.contains("`cassee.wav` n'est pas un audio lisible"), "{stderr}");
    assert!(stderr.contains("`nemo doc remove "), "{stderr}");
    let _ = &audio;
    assert!(!stderr.contains("0x557e") && !stderr.contains("materials/"), "{stderr}");

    // `doc list --session` sans valeur : aucun message parasite sur le contexte.
    let (ok, _, stderr) = run(&["doc", "list", "--session"])?;
    assert!(ok, "{stderr}");
    assert!(!stderr.contains("Contexte non mis à jour"), "{stderr}");
    let (ok, _, stderr) = run(&["doc", "list", "--course"])?;
    assert!(ok, "{stderr}");
    assert!(!stderr.contains("Contexte non mis à jour"), "{stderr}");
    Ok(())
}

/// `doc list` dit sur quoi il porte, `doc refresh` sort d'un original modifié à la
/// main, et un numéro de page hors limites est dit trop grand.
#[test]
fn doc_list_names_its_scope_and_doc_refresh_accepts_a_hand_edited_original() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let config_home = workspace.path().join("config");
    let vault = vault_with_content(workspace.path(), &config_home)?;
    let session = run_nemo(
        &vault,
        &config_home,
        string_args(&["session", "new", "--course", "Chimie", "--date", "2026-12-03"]),
    )?;
    let session_id = required_string(&session, "id")?.to_owned();
    run_nemo(&vault, &config_home, string_args(&["context", "use", &session_id]))?;

    // La séance courante n'a aucun document : le titre le dit et `--all` est nommé.
    let (code, stdout, stderr) = run_nemo_raw_human(&vault, &config_home, &["doc", "list"])?;
    assert_eq!(code, Some(0), "{stdout}{stderr}");
    assert!(stdout.contains("Documents de la séance"), "{stdout}");
    assert!(!stdout.contains("Documents du vault"), "{stdout}");
    assert!(stdout.contains("`nemo doc list --all`"), "{stdout}");
    let (_, stdout, _) = run_nemo_raw_human(&vault, &config_home, &["doc", "list", "--all"])?;
    assert!(stdout.contains("Documents du vault") && stdout.contains("note.txt"), "{stdout}");

    // Un original modifié bloque le retrait ; le message nomme `doc refresh` et la sauvegarde.
    let listing = run_nemo(&vault, &config_home, string_args(&["doc", "list", "--all"]))?;
    let id = required_string(&listing[0], "id")?.to_owned();
    let original = walkdir_find(&vault, "original.txt")?;
    fs::write(
        &original,
        "Une note de cours sur la chimie organique, corrigée à la main : estérification.",
    )?;
    let (code, _, stderr) =
        run_nemo_raw_human(&vault, &config_home, &["--yes", "doc", "remove", &id])?;
    assert_ne!(code, Some(0), "{stderr}");
    assert!(stderr.contains("a changé depuis son import"), "{stderr}");
    assert!(stderr.contains("`nemo doc refresh "), "{stderr}");
    assert!(stderr.contains("`nemo backup list`"), "{stderr}");
    assert!(!stderr.contains("paquet digest"), "{stderr}");

    // Sans confirmation en mode non interactif, rien n'est enregistré.
    let (code, _, stderr) =
        run_nemo_raw_human(&vault, &config_home, &["--no-interactive", "doc", "refresh", &id])?;
    assert_ne!(code, Some(0), "{stderr}");
    assert!(stderr.contains("--yes"), "{stderr}");

    let (code, stdout, stderr) =
        run_nemo_raw_human(&vault, &config_home, &["--yes", "doc", "refresh", &id])?;
    assert_eq!(code, Some(0), "{stdout}{stderr}");
    assert!(stdout.contains("Original actualisé"), "{stdout}");
    let after = run_nemo(&vault, &config_home, string_args(&["doc", "list", "--all"]))?;
    assert_ne!(after[0]["sha256"], listing[0]["sha256"], "{after}");
    // Le texte actuel est cherchable.
    let found = run_nemo(&vault, &config_home, string_args(&["search", "estérification"]))?;
    assert!(found.to_string().contains("note.txt"), "{found}");

    // Une seconde actualisation ne change rien ; le retrait fonctionne de nouveau.
    let (code, stdout, stderr) =
        run_nemo_raw_human(&vault, &config_home, &["--yes", "doc", "refresh", &id])?;
    assert_eq!(code, Some(0), "{stdout}{stderr}");
    assert!(stdout.contains("déjà à jour"), "{stdout}");
    let (code, stdout, stderr) =
        run_nemo_raw_human(&vault, &config_home, &["--yes", "doc", "remove", &id])?;
    assert_eq!(code, Some(0), "{stdout}{stderr}");

    // Un numéro de page hors limites n'est pas présenté comme une liste invalide.
    let (code, _, stderr) = run_nemo_raw_human(
        &vault,
        &config_home,
        &["ingest", "add", "note.txt", "--source", "personal_note", "--pages", "99999999999"],
    )?;
    assert_ne!(code, Some(0), "{stderr}");
    assert!(stderr.contains("trop grand (maximum 4294967295)"), "{stderr}");
    Ok(())
}

/// Un identifiant complet (8-4-4-4-12 hexadécimaux) traîne dans le texte.
fn contains_full_uuid(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.windows(36).any(|window| {
        window.iter().enumerate().all(|(index, byte)| match index {
            8 | 13 | 18 | 23 => *byte == b'-',
            _ => byte.is_ascii_hexdigit(),
        })
    })
}

/// Aucune sortie humaine ne retombe sur le tableau générique « Champ / Valeur » : ni clé
/// technique pointée, ni identifiant complet, ni état anglais, ni clé coupée.
fn assert_french_card(command: &str, text: &str) {
    for banned in [
        "Champ",
        "[0]",
        "created_at",
        "course id",
        "original name",
        "stored path",
        "initialized",
        "unlinked",
        "archived",
        "approved",
        "pending",
        "succeeded",
        "queued",
    ] {
        assert!(!text.contains(banned), "`{command}` affiche `{banned}` :\n{text}");
    }
    assert!(!contains_full_uuid(text), "`{command}` affiche un identifiant complet :\n{text}");
    assert!(!text.contains("| Valeur"), "`{command}` : tableau générique :\n{text}");
}

#[test]
fn human_outputs_are_french_cards_and_json_keeps_the_technical_documents() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let config_home = workspace.path().join("config");
    let vault = workspace.path().join("vault");
    let init = run_nemo_human(&vault, &config_home, string_args(&["init", "--timezone", "UTC"]))?;
    assert_french_card("init", &init);
    assert!(init.contains("Vault initialisé"), "{init}");
    run_nemo(&vault, &config_home, string_args(&["year", "new", "2026-2027"]))?;
    run_nemo(&vault, &config_home, string_args(&["course", "new", "Chimie"]))?;
    let source = workspace.path().join("note.txt");
    fs::write(&source, "Une note de cours sur la chimie organique.")?;
    let add = |source: &Path| -> Vec<OsString> {
        let mut args = string_args(&["ingest", "add"]);
        args.push(source.as_os_str().to_owned());
        args.extend(string_args(&["--source", "personal_note"]));
        args
    };
    let first = run_nemo_human(&vault, &config_home, add(&source))?;
    assert_french_card("ingest add", &first);
    assert!(first.contains("Ressource importée"), "{first}");
    // La carte nomme le cours, comme `doc show`, au lieu de sa référence courte.
    let course_line = first.lines().find(|line| line.contains("Cours")).unwrap_or_default();
    assert!(course_line.contains("Chimie"), "{first}");
    // Le même contenu sous un autre nom : l'utilisateur est prévenu, rien n'est copié.
    let copy = workspace.path().join("copie.txt");
    fs::copy(&source, &copy)?;
    let second = run_nemo_human(&vault, &config_home, add(&copy))?;
    assert_french_card("ingest add (déjà présent)", &second);
    assert!(second.contains("Ressource déjà importée"), "{second}");
    assert!(second.contains("existait déjà sous le nom « note.txt »"), "{second}");
    assert!(second.contains("rien n'a été copié"), "{second}");

    for args in [
        vec!["doc", "show", "note.txt"],
        vec!["today"],
        vec!["context", "clear"],
        vec!["context", "use", "Chimie"],
        vec!["config", "show"],
        vec!["topics", "new", "Réaction", "--alias", "réactions"],
        vec!["topics", "list"],
        vec!["topics", "new", "Oxydation", "--parent", "Réaction"],
        vec!["topics", "relate", "Réaction", "Oxydation", "--kind", "part_of"],
        vec!["topics", "alias", "remove", "Réaction", "réactions"],
        vec!["topics", "attach", "Réaction", "--material", "note.txt"],
        vec!["jobs", "list"],
        vec!["audio", "list"],
        vec!["index", "rebuild"],
    ] {
        let text = run_nemo_human(&vault, &config_home, string_args(&args))?;
        assert_french_card(&args.join(" "), &text);
    }

    let shown = run_nemo_human(&vault, &config_home, string_args(&["doc", "show", "note.txt"]))?;
    for expected in ["Nom ", "Provenance", "note personnelle", "Empreinte SHA-256", "aucune séance"]
    {
        assert!(shown.contains(expected), "{expected} absent de :\n{shown}");
    }
    assert_eq!(shown.matches("Référence").count(), 1, "{shown}");
    assert!(!shown.contains("original.txt"), "chemin interne affiché :\n{shown}");
    let topics = run_nemo_human(&vault, &config_home, string_args(&["topics", "list"]))?;
    assert!(topics.contains("Réaction") && topics.contains("approuvée"), "{topics}");

    // `--json` garde le document technique.
    let document = run_nemo(&vault, &config_home, string_args(&["doc", "show", "note.txt"]))?;
    assert!(document.get("original_name").is_some() && document.get("sha256").is_some());
    let topic = run_nemo(&vault, &config_home, string_args(&["topics", "list"]))?;
    assert_eq!(topic[0]["review_state"], "approved", "{topic}");
    Ok(())
}

/// « Récentes » : les dernières séances déjà tenues ; une séance datée dans le futur ne
/// reste pas en tête.
#[test]
fn today_lists_recent_sessions_without_the_future_ones() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let config_home = workspace.path().join("config");
    let vault = vault_with_content(workspace.path(), &config_home)?;
    run_nemo(
        &vault,
        &config_home,
        string_args(&["session", "new", "--date", "2020-01-02", "--title", "Passée"]),
    )?;
    run_nemo(
        &vault,
        &config_home,
        string_args(&["session", "new", "--date", "2099-01-01", "--title", "Future"]),
    )?;
    let text = run_nemo_human(&vault, &config_home, string_args(&["today"]))?;
    assert_french_card("today", &text);
    assert!(text.contains("Séances récentes") && text.contains("Passée"), "{text}");
    let recent = run_nemo(&vault, &config_home, string_args(&["today"]))?;
    let titles = recent["recent_sessions"]
        .as_array()
        .context("recent_sessions absent")?
        .iter()
        .filter_map(|session| session["title"].as_str())
        .collect::<Vec<_>>();
    assert_eq!(titles, vec!["Passée"], "{recent}");
    Ok(())
}

#[test]
fn question_examples_print_copyable_json_blocks_in_human_mode() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let config_home = workspace.path().join("config");
    let vault = workspace.path().join("vault");
    for command in [["questions", "new", "--example"], ["questions", "revise", "--example"]] {
        let text = run_nemo_human(&vault, &config_home, string_args(&command))?;
        assert!(!text.contains("Champ") && !text.contains("[0]"), "{text}");
        assert!(text.contains("\"question_type\": \"single_choice\""), "{text}");
        assert!(text.contains("\"quote_or_excerpt\""), "clé coupée :\n{text}");
        // Chaque bloc JSON est copiable tel quel : il se relit comme un document.
        let start = text.find("{\n").context("bloc JSON absent")?;
        let end = text[start..].find("\n}\n").context("fin de bloc absente")? + start + 2;
        let block: Value = serde_json::from_str(&text[start..end])?;
        assert_eq!(block["question_type"], "single_choice");
    }
    let document = run_nemo(&vault, &config_home, string_args(&["questions", "new", "--example"]))?;
    assert!(document["examples"].is_array(), "{document}");
    Ok(())
}

#[test]
fn a_missing_model_is_reported_without_a_generic_conflict_prefix() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let config_home = workspace.path().join("config");
    let vault = vault_with_content(workspace.path(), &config_home)?;
    let mut wav = b"RIFF".to_vec();
    wav.extend_from_slice(&(36_u32 + 3_200).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&[16, 0, 0, 0, 1, 0, 1, 0, 0x80, 0x3e, 0, 0, 0, 0x7d, 0, 0, 2, 0, 16, 0]);
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&3_200_u32.to_le_bytes());
    wav.extend(std::iter::repeat_n(0_u8, 3_200));
    let source = workspace.path().join("b.wav");
    fs::write(&source, &wav)?;
    let mut args = string_args(&["ingest", "add"]);
    args.push(source.as_os_str().to_owned());
    args.extend(string_args(&["--source", "professor_lecture"]));
    run_nemo(&vault, &config_home, args)?;
    let listed = run_nemo(&vault, &config_home, string_args(&["audio", "list"]))?;
    let reference =
        listed[0]["material"]["id"].as_str().context("référence audio")?.replace('-', "");
    let short = format!("{}{}", &reference[..4], &reference[20..32]);
    let error = nemo_error_text(
        &vault,
        &config_home,
        &["transcribe", short.as_str(), "--language", "zzzzzz"],
    )?;
    assert!(!error.contains("conflit"), "faux conflit :\n{error}");
    assert!(error.contains("nemo deps asr-models download"), "{error}");
    Ok(())
}

#[test]
fn a_missing_reference_names_the_listing_command_and_invalid_arguments_are_not_conflicts()
-> Result<()> {
    let workspace = tempfile::tempdir()?;
    let config_home = workspace.path().join("config");
    let vault = vault_with_content(workspace.path(), &config_home)?;
    for (args, listing) in [
        (vec!["year", "show", "zz"], "nemo year list"),
        (vec!["course", "show", "zz"], "nemo course list"),
        (vec!["session", "show", "zz"], "nemo session list"),
        (vec!["doc", "show", "zz"], "nemo doc list"),
        (vec!["topics", "rename", "zz", "y"], "nemo topics list"),
        (vec!["questions", "show", "zz"], "nemo questions list"),
        (vec!["audio", "show", "note.wav"], "nemo audio list"),
        (vec!["context", "use", "Zzz"], "nemo course list"),
        (vec!["jobs", "show", "zz"], "nemo jobs list"),
        (vec!["digest", "runs", "show", " "], "nemo digest runs list"),
    ] {
        let text = nemo_error_text(&vault, &config_home, &args)?;
        assert!(text.contains(listing), "`{}` ne cite pas `{listing}` :\n{text}", args.join(" "));
    }
    let not_a_package = workspace.path().join("note.txt");
    let not_a_package = not_a_package.to_string_lossy().into_owned();
    for (args, text) in [
        (vec!["jobs", "show", "zz"], "référence de job invalide"),
        (vec!["ai", "show", "zz"], "référence d'opération IA invalide"),
        (vec!["extract", "note.txt"], "l'extraction PDF exige une ressource PDF"),
        (vec!["import", "verify", not_a_package.as_str()], "package invalide"),
    ] {
        let error = nemo_error_text(&vault, &config_home, &args)?;
        assert!(error.contains(text), "{error}");
        assert!(!error.contains("conflit :"), "faux conflit :\n{error}");
    }
    let dates = nemo_error_text(
        &vault,
        &config_home,
        &["year", "new", "Zed", "--start", "2026-05-01", "--end", "2026-01-01"],
    )?;
    assert!(dates.contains("--start") && dates.contains("--end"), "{dates}");
    let empty = nemo_error_text(&vault, &config_home, &["year", "rename", "2026-2027", ""])?;
    assert!(empty.contains("libellé de l'année invalide"), "{empty}");
    assert!(!empty.contains("champ invalide `label`"), "{empty}");
    Ok(())
}

/// `audio show` d'une ressource existante liste ses traitements sans buter sur la borne
/// des jobs récents, en mode humain comme en `--json`.
#[test]
fn audio_show_works_on_an_imported_audio_with_and_without_json() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let config_home = workspace.path().join("config");
    let vault = vault_with_content(workspace.path(), &config_home)?;
    let mut wav = b"RIFF".to_vec();
    wav.extend_from_slice(&(36_u32 + 3_200).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&[16, 0, 0, 0, 1, 0, 1, 0, 0x80, 0x3e, 0, 0, 0, 0x7d, 0, 0, 2, 0, 16, 0]);
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&3_200_u32.to_le_bytes());
    wav.extend(std::iter::repeat_n(0_u8, 3_200));
    let source = workspace.path().join("a.wav");
    fs::write(&source, &wav)?;
    let mut args = string_args(&["ingest", "add"]);
    args.push(source.as_os_str().to_owned());
    args.extend(string_args(&["--source", "professor_lecture"]));
    run_nemo(&vault, &config_home, args)?;
    let listed = run_nemo(&vault, &config_home, string_args(&["audio", "list"]))?;
    let reference = listed[0]["material"]["id"].as_str().context("référence audio")?.to_owned();
    let reference = reference.replace('-', "");
    let short = format!("{}{}", &reference[..4], &reference[20..32]);
    let text = run_nemo_human(&vault, &config_home, string_args(&["audio", "show", &short]))?;
    assert!(text.contains("Ressource audio"), "{text}");
    let json = run_nemo(&vault, &config_home, string_args(&["audio", "show", &short]))?;
    assert!(json.get("material_id").is_some(), "{json}");
    Ok(())
}

#[test]
fn the_question_review_screen_shows_the_statement_options_and_evidence_in_french() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let config_home = workspace.path().join("config");
    let vault = vault_with_content(workspace.path(), &config_home)?;
    let topic = run_nemo(&vault, &config_home, string_args(&["topics", "new", "Réaction"]))?;
    let topic_id = required_string(&topic, "id")?.to_owned();
    let docs = run_nemo(&vault, &config_home, string_args(&["doc", "list"]))?;
    let material_id = required_string(&docs[0], "id")?.to_owned();
    let input = workspace.path().join("question.json");
    fs::write(
        &input,
        serde_json::json!({
            "question_type": "single_choice",
            "prompt": "Quel type de réaction transfère des électrons ?",
            "options": [
                {"key": "a", "text": "Oxydoréduction", "is_correct": true},
                {"key": "b", "text": "Hydratation", "is_correct": false}
            ],
            "explanation": "Un électron change de propriétaire.",
            "topic_ids": [topic_id],
            "evidence": [{"material_id": material_id, "start_ms": 0, "end_ms": 1500,
                          "quote_or_excerpt": "électrons"}]
        })
        .to_string(),
    )?;
    let mut args = string_args(&["questions", "new", "--input"]);
    args.push(input.as_os_str().to_owned());
    run_nemo(&vault, &config_home, args)?;
    let screen =
        run_nemo_human(&vault, &config_home, string_args(&["iter", "start", "questions"]))?;
    for expected in
        ["Énoncé", "Oxydoréduction", "Bonne réponse", "Explication", "Preuves", "choix unique"]
    {
        assert!(screen.contains(expected), "{expected} absent de :\n{screen}");
    }
    for banned in
        ["is_correct", "correct option ids", "question version id", "version state", "Champ"]
    {
        assert!(!screen.contains(banned), "{banned} dans :\n{screen}");
    }
    assert!(!contains_full_uuid(&screen), "{screen}");
    Ok(())
}

#[test]
fn ai_list_refuses_a_limit_outside_its_range_and_names_the_option() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let vault = workspace.path().join("vault");
    let config_home = workspace.path().join("config");
    run_nemo(&vault, &config_home, string_args(&["init", "--timezone", "UTC"]))?;
    for limit in ["0", "101", "18446744073709551615"] {
        let error = run_nemo(&vault, &config_home, string_args(&["ai", "list", "--limit", limit]))
            .err()
            .context("une limite hors plage doit être refusée")?;
        let text = error.to_string();
        assert!(text.contains("entre 1 et 100") && text.contains("--limit"), "{limit} : {text}");
    }
    run_nemo(&vault, &config_home, string_args(&["ai", "list", "--limit", "100"]))?;
    Ok(())
}

#[test]
fn names_fold_one_way_and_search_finds_ligatures_and_words_cut_by_invisible_characters()
-> Result<()> {
    let workspace = tempfile::tempdir()?;
    let vault = workspace.path().join("vault");
    let config_home = workspace.path().join("config");
    run_nemo(&vault, &config_home, string_args(&["init", "--timezone", "UTC"]))?;
    run_nemo(&vault, &config_home, string_args(&["year", "new", "Année"]))?;
    // Un nom qui se replie comme un autre (accents, ligature, pleine chasse, invisible) est refusé.
    run_nemo(&vault, &config_home, string_args(&["course", "new", "Straße"]))?;
    for name in ["Strasse", "STRASSE", "ſtrasse", "Stra\u{ad}ße"] {
        assert!(
            run_nemo(&vault, &config_home, string_args(&["course", "new", name])).is_err(),
            "{name:?} aurait dû être refusé"
        );
    }
    let course = run_nemo(&vault, &config_home, string_args(&["course", "new", "ﬂux"]))?;
    assert_eq!(required_string(&course, "slug")?, "flux", "{course}");
    let course = run_nemo(&vault, &config_home, string_args(&["course", "new", "Tiếng Việt"]))?;
    assert_eq!(required_string(&course, "slug")?, "tieng-viet", "{course}");
    // Un caractère invisible ne se glisse pas dans un nom.
    assert!(
        run_nemo(&vault, &config_home, string_args(&["course", "new", "Cours\u{3164}X"])).is_err()
    );
    assert!(run_nemo(&vault, &config_home, string_args(&["year", "new", "Annee"])).is_err());

    let note = workspace.path().join("notes.txt");
    fs::write(&note, "Deﬁnition du ﬂux. dé\u{ad}ﬁnition. théo\u{200b}rème.")?;
    let mut ingest = string_args(&["ingest", "add"]);
    ingest.push(note.as_os_str().to_owned());
    ingest.extend(string_args(&["--source", "personal_note", "--course", "flux"]));
    run_nemo(&vault, &config_home, ingest)?;
    run_nemo(&vault, &config_home, string_args(&["index", "rebuild"]))?;
    for query in ["definition", "flux", "theoreme", "théorème"] {
        let found =
            run_nemo(&vault, &config_home, string_args(&["search", query, "--type", "content"]))?;
        assert!(found.to_string().contains("notes.txt"), "{query} : {found}");
    }
    Ok(())
}

#[test]
fn ai_cooldowns_read_in_french_without_internal_states() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let config_home = workspace.path().join("config");
    let listed = run_nemo_raw(&config_home, &["ai", "cooldowns"])?;
    assert!(listed.status.success());
    let listed = String::from_utf8_lossy(&listed.stdout);
    assert!(listed.contains("Pauses IA"), "{listed}");
    assert!(listed.contains("Aucune pause IA active"), "{listed}");
    let cleared = run_nemo_raw(&config_home, &["ai", "cooldowns", "clear", "--all"])?;
    assert!(cleared.status.success());
    let cleared = String::from_utf8_lossy(&cleared.stdout);
    for banned in ["Cleared", "Profile", "cooldowns_cleared", "État :"] {
        assert!(!cleared.contains(banned), "{banned} dans :\n{cleared}");
    }
    assert!(cleared.contains("Aucune pause IA active pour tous les profils"), "{cleared}");
    // Le document `--json` garde ses champs.
    let json = run_nemo_raw(&config_home, &["--json", "ai", "cooldowns", "clear", "--all"])?;
    let json: Value = serde_json::from_slice(&json.stdout)?;
    assert_eq!(json["data"]["status"], "cooldowns_cleared", "{json}");
    assert_eq!(json["data"]["cleared"], 0, "{json}");
    Ok(())
}

#[test]
fn help_has_no_developer_note_and_similar_command_hints_are_french() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let config_home = workspace.path().join("config");
    let help = run_nemo_raw(&config_home, &["search", "--help"])?;
    let help = String::from_utf8_lossy(&help.stdout);
    assert!(help.contains("--use"), "{help}");
    assert!(!help.contains("Some(None)"), "{help}");
    let wrong = run_nemo_raw(&config_home, &["stat"])?;
    assert!(!wrong.status.success());
    let stderr = String::from_utf8_lossy(&wrong.stderr);
    assert!(!stderr.contains("some similar"), "{stderr}");
    assert!(stderr.contains("des sous-commandes proches existent"), "{stderr}");
    Ok(())
}

#[test]
fn technical_profiles_are_never_called_transcribe_sets_in_the_interface() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let config_home = workspace.path().join("config");
    let listed = run_nemo_raw(&config_home, &["config", "asr", "local", "transcribe-set", "list"])?;
    assert!(listed.status.success(), "{}", String::from_utf8_lossy(&listed.stderr));
    let listed = String::from_utf8_lossy(&listed.stdout);
    assert!(listed.contains("Profils techniques"), "{listed}");
    assert!(!listed.contains("Transcribe Set"), "{listed}");
    Ok(())
}

/// Colonnes qu'occupe une ligne : deux par caractère large.
fn display_columns(line: &str) -> usize {
    line.chars().map(|character| if u32::from(character) >= 0x1100 { 2 } else { 1 }).sum()
}

#[test]
fn tables_stay_aligned_when_a_course_name_is_not_latin() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let vault = workspace.path().join("vault");
    let config_home = workspace.path().join("config");
    run_nemo(&vault, &config_home, string_args(&["init", "--timezone", "UTC"]))?;
    run_nemo(&vault, &config_home, string_args(&["year", "new", "2026-2027"]))?;
    run_nemo(&vault, &config_home, string_args(&["course", "new", "数学入門 日本語のコース"]))?;
    run_nemo(&vault, &config_home, string_args(&["course", "new", "Analyse"]))?;
    let listed = run_nemo_human(&vault, &config_home, string_args(&["course", "list"]))?;
    let table: Vec<&str> = listed.lines().filter(|line| line.starts_with(['|', '+'])).collect();
    assert!(table.len() >= 6, "{listed}");
    let widths: Vec<usize> = table.iter().map(|line| display_columns(line)).collect();
    assert!(widths.iter().all(|width| *width == widths[0]), "{widths:?}\n{listed}");
    Ok(())
}

/// Réponse à n'importe quelle étape d'un digest Map/Reduce. Map : un élément cité exactement et
/// un second dont la citation n'est pas dans la source. Reduce : reprend tous les éléments de
/// ses fragments. Sinon : aucune question des sources.
#[cfg(target_os = "linux")]
fn scripted_map_reduce_stage(context: &serde_json::Value) -> serde_json::Value {
    if let Some(fragments) = context["fragments"].as_array() {
        let items: Vec<&serde_json::Value> = fragments
            .iter()
            .flat_map(|fragment| fragment["items"].as_array().into_iter().flatten())
            .collect();
        return serde_json::json!({
            "schema_version": 2,
            "fragment_id": context["reduce_unit"]["fragment_id"],
            "work_unit_id": context["reduce_unit"]["work_unit_id"],
            "input_chunk_ids": context["reduce_unit"]["expected_input_chunk_ids"],
            "items": items,
        });
    }
    if context["input_chunks"].is_null() {
        return scripted_no_source_questions(context);
    }
    let chunk = &context["input_chunks"][0];
    let unit = context["work_unit"]["work_unit_id"].as_str().unwrap_or_default();
    let text = chunk["segments"][0]["text"].as_str().unwrap_or_default();
    let quote: String = text.chars().take(24).collect();
    let item = |id: &str, content: &str, quote: &str| {
        serde_json::json!({
            "id": format!("{id}-{unit}"), "kind": "definition", "subtype": null,
            "content": content, "topic_ids": [],
            "evidence": [{ "chunk_id": chunk["chunk_id"], "quote_or_excerpt": quote }],
            "latex": null, "explanation": null, "purposes": ["understand"],
            "importance": "essential", "presentation": { "compact": null, "detailed": null },
            "origin": { "type": "source_extracted", "derived_from_item_ids": [], "instruction_ref": null }
        })
    };
    serde_json::json!({
        "schema_version": 2,
        "fragment_id": context["work_unit"]["expected_fragment_id"],
        "work_unit_id": context["work_unit"]["work_unit_id"],
        "input_chunk_ids": context["work_unit"]["expected_input_chunk_ids"],
        "items": [
            item("bonne", "Une notion confirmée par la source.", &quote),
            item("inventee", "Une notion que la source ne contient pas.", "citation introuvable ailleurs"),
        ]
    })
}

/// Un élément Map dont la citation n'est pas dans la source est écarté sans perdre le reste du
/// digest, et `digest run` dit lequel et pourquoi (écran, JSON et manifeste).
#[cfg(target_os = "linux")]
#[test]
fn digest_run_names_the_items_a_map_unit_dropped() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let session = a_session_with_a_provider_answering_then_silent(
        workspace.path(),
        vec![scripted_map_reduce_stage; 60],
    )?;
    let nemo = |args: &[&str]| run_nemo(&session.vault, &session.config_home, string_args(args));
    nemo(&[
        "config",
        "providers",
        "set-model-limits",
        "silent",
        "--max-context-tokens",
        "26000",
        "--max-output-capacity-tokens",
        "4096",
    ])?;
    nemo(&["digest", "prepare", &session.session_id])?;
    let plan = nemo(&["digest", "plan", &session.session_id])?;
    let digest = nemo(&["digest", "run", &session.session_id])?;
    let kept = digest["item_count"].as_u64().unwrap_or_default();
    let dropped = digest["digest_items_dropped"].as_array().context("motifs absents")?;
    assert!(kept > 0, "{plan} {digest}");
    assert_eq!(dropped.len() as u64, kept, "une notion inventée écartée par unité : {digest}");
    let cause = dropped[0].as_str().unwrap_or_default();
    assert!(cause.contains("Une notion que la source ne contient pas"), "{cause}");
    assert!(cause.contains("citation ne se retrouve pas exactement"), "{cause}");
    let manifest = fs::read_to_string(
        session.vault.join(digest["manifest_path"].as_str().context("manifeste")?),
    )?;
    assert!(manifest.contains("digest_items_dropped"), "{manifest}");

    // Le run terminé est réutilisé sans appel IA : l'écran nomme encore ce qui manque.
    let screen = run_nemo_human(
        &session.vault,
        &session.config_home,
        string_args(&["digest", "run", &session.session_id]),
    )?;
    assert!(screen.contains("car la source ne les confirme pas"), "{screen}");
    assert!(screen.contains("Une notion que la source ne contient pas"), "{screen}");
    session.finish()?;
    Ok(())
}
