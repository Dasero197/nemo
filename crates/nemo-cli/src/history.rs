//! Commande `nemo history` : historique Git du vault, avec politique de versionnement.
use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    process::{Command, ExitCode, Output, Stdio},
};

use anyhow::{Context, Result, bail};
use clap::{Args, Subcommand};
use serde_json::{Value, json};

mod commands;
mod git;
mod parse;
mod policy;

use commands::*;
use git::*;
use parse::*;
use policy::*;

pub(crate) use git::run_git_history;
#[cfg(test)]
#[cfg(all(test, unix))]
pub(crate) use git::run_git_history_with_binary;

#[derive(Debug, Args)]
pub(crate) struct HistoryArgs {
    #[command(subcommand)]
    pub(crate) command: Option<HistoryCommand>,
    #[arg(last = true, allow_hyphen_values = true, value_name = "GIT_ARGUMENTS")]
    pub(crate) git_args: Vec<std::ffi::OsString>,
}

#[derive(Debug, Subcommand)]
pub(crate) enum HistoryCommand {
    /// Affiche l'état du dépôt du vault.
    Status,
    /// Liste les derniers jalons Git.
    Log {
        /// Nombre d'entrées à afficher (1 à 100).
        #[arg(long, default_value_t = nemo_config::defaults().cli.history_log_limit, value_parser = clap::value_parser!(u8).range(1..=100))]
        limit: u8,
    },
    /// Affiche les différences depuis REF, ou depuis le dernier commit.
    Diff {
        /// Révision Git de comparaison ; absente, HEAD
        reference: Option<String>,
    },
    /// Crée un commit des seuls artefacts versionnables autorisés.
    Checkpoint {
        /// Message du commit ; par défaut, un message daté est généré.
        #[arg(long)]
        message: Option<String>,
    },
    /// Envoie les commits vers l'upstream configuré après aperçu et confirmation.
    Sync,
    /// Copie un artefact versionné vers une nouvelle destination, sans écrasement.
    Restore {
        /// Révision Git contenant l'artefact
        reference: String,
        /// Chemin de l'artefact versionné, relatif à la racine du vault
        path: String,
        /// Fichier de destination hors du vault ; il ne doit pas exister
        #[arg(long = "to")]
        destination: PathBuf,
    },
}

pub(crate) fn run(
    vault_root: &Path,
    command: HistoryCommand,
    json_output: bool,
    no_interactive: bool,
    yes: bool,
) -> Result<ExitCode> {
    ensure_repository(vault_root)?;
    match command {
        HistoryCommand::Status => status(vault_root, json_output),
        HistoryCommand::Log { limit } => log(vault_root, usize::from(limit), json_output),
        HistoryCommand::Diff { reference } => diff(vault_root, reference.as_deref(), json_output),
        HistoryCommand::Checkpoint { message } => {
            checkpoint(vault_root, message.as_deref(), json_output, no_interactive, yes)
        }
        HistoryCommand::Sync => sync(vault_root, json_output, no_interactive, yes),
        HistoryCommand::Restore { reference, path, destination } => {
            restore(vault_root, &reference, &path, &destination, json_output)
        }
    }
}

fn render_captured_stderr(output: &Output) -> Result<()> {
    if !output.stderr.is_empty() {
        let stderr = io::stderr();
        crate::cli::output::render_paragraph_to(
            &mut stderr.lock(),
            &String::from_utf8_lossy(&output.stderr),
            false,
            crate::cli::output::stderr_color(),
        )?;
    }
    Ok(())
}

fn render_captured_stdout(output: &Output) -> Result<()> {
    if !output.stdout.is_empty() {
        let stdout = io::stdout();
        crate::cli::output::render_paragraph_to(
            &mut stdout.lock(),
            &String::from_utf8_lossy(&output.stdout),
            false,
            crate::cli::output::stdout_color(),
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::{fs, path::Path, process::Command};

    use anyhow::Result;

    use super::{
        checkpoint, diff, is_versionable_path, log, parse_log, parse_status, restore, sync,
    };

    fn init_repo(root: &Path) -> Result<()> {
        fs::create_dir_all(root)?;
        run_git(root, ["init", "--quiet", "--initial-branch=main"])?;
        run_git(root, ["config", "user.name", "Nemo Test"])?;
        run_git(root, ["config", "user.email", "nemo-test@example.invalid"])?;
        run_git(root, ["config", "commit.gpgsign", "false"])?;
        Ok(())
    }

    fn run_git<I, S>(root: &Path, args: I) -> Result<String>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<std::ffi::OsStr>,
    {
        let output = Command::new("git").args(args).current_dir(root).output()?;
        anyhow::ensure!(
            output.status.success(),
            "git test command failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    }

    #[test]
    fn versioning_allowlist_excludes_private_or_binary_vault_paths() {
        assert!(is_versionable_path(
            "academic-years/2026-2027/courses/c1/sessions/s1/notes/digest-r1.md"
        ));
        assert!(is_versionable_path(
            "academic-years/2026-2027/courses/c1/materials/m1/metadata.json"
        ));
        assert!(is_versionable_path("prompts/digest-v2.md"));
        assert!(is_versionable_path("nemo-vault.toml"));
        assert!(is_versionable_path(".gitignore"));
        assert!(!is_versionable_path(".nemo/state.sqlite3"));
        assert!(!is_versionable_path(
            "academic-years/2026-2027/courses/c1/materials/m1/original.pdf"
        ));
        assert!(!is_versionable_path(
            "academic-years/2026-2027/courses/c1/sessions/s1/notes/../../.env"
        ));
        assert!(!is_versionable_path(
            "academic-years/2026-2027/courses/c1/sessions/s1/notes/readme.exe"
        ));
        assert!(!is_versionable_path("secrets/API_KEY.txt"));
    }

    #[test]
    fn parses_status_entries_and_log_records() -> Result<()> {
        let status = parse_status(b"## main\0 M notes.md\0?? new.txt\0")?;
        assert_eq!(status.len(), 3);
        assert_eq!(status[0]["branch_header"], true);
        assert_eq!(status[1]["worktree"], "M");
        assert_eq!(status[2]["path"], "new.txt");

        let two =
            parse_log(b"full1\0abc\x002026-11-17\0first\0\nfull2\0def\x002026-11-16\0second\0\n")?;
        assert_eq!(two.len(), 2);
        assert_eq!(two[1]["commit"], "full2");
        assert_eq!(two[1]["subject"], "second");
        let commits = parse_log(b"full\0abc\x002026-11-17\0message\0")?;
        assert_eq!(commits.len(), 1);
        assert_eq!(commits[0]["short"], "abc");
        assert_eq!(commits[0]["subject"], "message");
        let empty_subject = parse_log(b"full\0abc\x002026-11-17\0\0\n")?;
        assert_eq!(empty_subject.len(), 1);
        assert_eq!(empty_subject[0]["subject"], "");
        Ok(())
    }

    #[test]
    fn checkpoint_commits_only_allowlisted_text_files() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let vault = directory.path().join("vault");
        init_repo(&vault)?;
        fs::write(vault.join(".gitignore"), ".nemo/\n")?;
        fs::write(vault.join("nemo-vault.toml"), "timezone = \"UTC\"\n")?;
        let note = vault.join("academic-years/2026-2027/courses/c1/sessions/s1/notes/digest.md");
        fs::create_dir_all(note.parent().ok_or_else(|| anyhow::anyhow!("notes parent missing"))?)?;
        fs::write(&note, "# Approved notes\n")?;
        fs::create_dir_all(vault.join(".nemo"))?;
        fs::write(vault.join(".nemo/state.sqlite3"), b"database")?;
        let media = vault.join("academic-years/2026-2027/courses/c1/materials/m1/original.pdf");
        fs::create_dir_all(media.parent().ok_or_else(|| anyhow::anyhow!("media parent missing"))?)?;
        fs::write(&media, b"%PDF-1.7")?;

        let _ = checkpoint(&vault, Some("approved notes"), false, true, true)?;
        let tracked = run_git(&vault, ["ls-tree", "-r", "--name-only", "HEAD"])?;
        assert!(
            tracked.contains("academic-years/2026-2027/courses/c1/sessions/s1/notes/digest.md")
        );
        assert!(tracked.contains("nemo-vault.toml"));
        assert!(!tracked.contains(".nemo/state.sqlite3"));
        assert!(!tracked.contains("original.pdf"));
        Ok(())
    }

    #[test]
    fn checkpoint_records_deletions_of_allowlisted_artifacts() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let vault = directory.path().join("vault");
        init_repo(&vault)?;
        let relative = "academic-years/2026-2027/courses/c1/sessions/s1/notes/digest.md";
        let note = vault.join(relative);
        fs::create_dir_all(note.parent().ok_or_else(|| anyhow::anyhow!("notes parent missing"))?)?;
        fs::write(&note, "# Notes\n")?;
        run_git(&vault, ["add", "--", relative])?;
        run_git(&vault, ["commit", "-m", "notes"])?;
        fs::remove_file(note)?;

        let _ = checkpoint(&vault, Some("remove notes"), false, true, true)?;
        let tracked = run_git(&vault, ["ls-tree", "-r", "--name-only", "HEAD"])?;
        assert!(!tracked.lines().any(|path| path == relative));
        Ok(())
    }

    #[test]
    fn parses_actual_git_log_output() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let vault = directory.path().join("vault");
        init_repo(&vault)?;
        fs::write(vault.join("nemo-vault.toml"), "timezone = \"UTC\"\n")?;
        run_git(&vault, ["add", "--", "nemo-vault.toml"])?;
        run_git(&vault, ["commit", "-m", "first checkpoint"])?;
        let output =
            run_git(&vault, ["log", "-1", "--date=short", "--format=%H%x00%h%x00%ad%x00%s%x00"])?;
        let commits = parse_log(output.as_bytes())?;
        assert_eq!(commits.len(), 1);
        assert_eq!(commits[0]["subject"], "first checkpoint");
        Ok(())
    }

    #[test]
    fn restore_copies_an_artifact_outside_the_vault_without_overwriting() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let vault = directory.path().join("vault");
        init_repo(&vault)?;
        let relative = "academic-years/2026-2027/courses/c1/sessions/s1/notes/digest.md";
        let note = vault.join(relative);
        fs::create_dir_all(note.parent().ok_or_else(|| anyhow::anyhow!("notes parent missing"))?)?;
        fs::write(&note, "# Version one\n")?;
        run_git(&vault, ["add", "--", relative])?;
        run_git(&vault, ["commit", "-m", "notes"])?;
        fs::write(&note, "# Working copy\n")?;

        let destination = directory.path().join("restored.md");
        let _ = restore(&vault, "HEAD", relative, &destination, false)?;
        assert_eq!(fs::read_to_string(&destination)?, "# Version one\n");
        assert!(restore(&vault, "HEAD", relative, &destination, false).is_err());
        Ok(())
    }

    #[test]
    fn sync_pushes_only_after_the_configured_upstream_preview() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let vault = directory.path().join("vault");
        let remote = directory.path().join("remote.git");
        let remote_text = remote.to_string_lossy().into_owned();
        init_repo(&vault)?;
        run_git(directory.path(), ["init", "--bare", "--quiet", &remote_text])?;
        fs::write(vault.join("nemo-vault.toml"), "timezone = \"UTC\"\n")?;
        run_git(&vault, ["add", "--", "nemo-vault.toml"])?;
        run_git(&vault, ["commit", "-m", "initial"])?;
        run_git(&vault, ["remote", "add", "origin", &remote_text])?;
        run_git(&vault, ["push", "--set-upstream", "origin", "main"])?;
        let note = vault.join("academic-years/2026-2027/courses/c1/sessions/s1/notes/note.md");
        fs::create_dir_all(note.parent().ok_or_else(|| anyhow::anyhow!("notes parent missing"))?)?;
        fs::write(&note, "notes\n")?;
        run_git(
            &vault,
            ["add", "--", "academic-years/2026-2027/courses/c1/sessions/s1/notes/note.md"],
        )?;
        run_git(&vault, ["commit", "-m", "notes"])?;

        let _ = sync(&vault, false, true, true)?;
        let remote_log =
            run_git(directory.path(), ["--git-dir", &remote_text, "log", "--format=%s", "main"])?;
        assert!(remote_log.lines().any(|line| line == "notes"));
        Ok(())
    }

    fn notes_file(vault: &Path) -> Result<&'static str> {
        let relative = "academic-years/2026-2027/courses/c1/sessions/s1/notes/digest.md";
        let note = vault.join(relative);
        fs::create_dir_all(note.parent().ok_or_else(|| anyhow::anyhow!("notes parent missing"))?)?;
        fs::write(&note, "# Notes\n")?;
        Ok(relative)
    }

    #[test]
    fn checkpoint_without_identity_stages_nothing_and_names_the_setting() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let vault = directory.path().join("vault");
        init_repo(&vault)?;
        // Une identité vide en local l'emporte sur toute configuration globale.
        run_git(&vault, ["config", "user.name", ""])?;
        run_git(&vault, ["config", "user.email", ""])?;
        notes_file(&vault)?;

        let error = checkpoint(&vault, Some("x"), false, true, true)
            .err()
            .ok_or_else(|| anyhow::anyhow!("le checkpoint aurait dû échouer"))?;
        let text = format!("{error:#}");
        assert!(text.contains("nemo history -- config user.name"), "{text}");
        assert!(run_git(&vault, ["diff", "--cached", "--name-only"])?.is_empty());
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn a_failed_commit_leaves_the_index_as_it_was() -> Result<()> {
        use std::os::unix::fs::PermissionsExt;
        let directory = tempfile::tempdir()?;
        let vault = directory.path().join("vault");
        init_repo(&vault)?;
        let hook = vault.join(".git/hooks/pre-commit");
        fs::create_dir_all(hook.parent().ok_or_else(|| anyhow::anyhow!("hooks parent"))?)?;
        fs::write(&hook, "#!/bin/sh\nexit 1\n")?;
        fs::set_permissions(&hook, fs::Permissions::from_mode(0o755))?;
        notes_file(&vault)?;

        assert!(checkpoint(&vault, Some("x"), false, true, true).is_err());
        assert!(run_git(&vault, ["diff", "--cached", "--name-only"])?.is_empty());
        // Le hook retiré, le checkpoint suivant n'est plus refusé pour un index modifié.
        fs::remove_file(&hook)?;
        let _ = checkpoint(&vault, Some("x"), false, true, true)?;
        assert!(run_git(&vault, ["log", "--format=%s"])?.contains('x'));
        Ok(())
    }

    #[test]
    fn empty_repository_and_unknown_revisions_name_the_command_that_helps() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let vault = directory.path().join("vault");
        init_repo(&vault)?;
        // Un dépôt sans checkpoint a un historique vide, pas une erreur Git.
        let _ = log(&vault, 10, true)?;
        let error = diff(&vault, None, true)
            .err()
            .ok_or_else(|| anyhow::anyhow!("diff aurait dû échouer"))?;
        assert!(error.to_string().contains("`nemo history checkpoint`"), "{error}");
        let error = sync(&vault, true, true, true)
            .err()
            .ok_or_else(|| anyhow::anyhow!("sync aurait dû échouer"))?;
        assert!(error.to_string().contains("`nemo history checkpoint`"), "{error}");

        let relative = notes_file(&vault)?;
        let _ = checkpoint(&vault, Some("notes"), false, true, true)?;
        let error = sync(&vault, true, true, true)
            .err()
            .ok_or_else(|| anyhow::anyhow!("sync aurait dû échouer"))?;
        assert!(error.to_string().contains("nemo history -- remote add origin"), "{error}");
        let error = diff(&vault, Some("NOPE"), true)
            .err()
            .ok_or_else(|| anyhow::anyhow!("diff aurait dû échouer"))?;
        assert!(error.to_string().contains("`nemo history log`"), "{error}");
        let destination = directory.path().join("restored.md");
        let error = restore(&vault, "NOPE", relative, &destination, false)
            .err()
            .ok_or_else(|| anyhow::anyhow!("restore aurait dû échouer"))?;
        assert!(error.to_string().contains("`nemo history log`"), "{error}");
        let error = restore(&vault, "HEAD", "nemo-vault.toml", &destination, false)
            .err()
            .ok_or_else(|| anyhow::anyhow!("restore aurait dû échouer"))?;
        assert!(error.to_string().contains("ls-tree"), "{error}");
        Ok(())
    }
}
