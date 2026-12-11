use std::{
    fs,
    io::{self, IsTerminal, Write},
    path::{Path, PathBuf},
    process::{Command, ExitCode, Output, Stdio},
};

use anyhow::{Context, Result, bail};
use clap::{Args, Subcommand};
use serde_json::{Value, json};

const MAX_VERSIONED_FILE_BYTES: u64 = 4 * 1024 * 1024;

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

fn status(vault_root: &Path, json_output: bool) -> Result<ExitCode> {
    let output = git(vault_root, ["status", "--short", "--branch"], "lecture de l'état Git")?;
    let text = output_text(&output.stdout);
    if json_output {
        let porcelain = git(
            vault_root,
            ["status", "--porcelain=v1", "--branch", "-z", "--no-renames"],
            "lecture des changements Git",
        )?;
        let entries = parse_status(&porcelain.stdout)?
            .into_iter()
            .filter(|entry| entry["branch_header"] != true)
            .collect::<Vec<_>>();
        let branch = output_text(&porcelain.stdout)
            .split('\0')
            .next()
            .unwrap_or_default()
            .strip_prefix("## ")
            .unwrap_or_default()
            .to_owned();
        emit_history_json(
            "État du dépôt Git",
            &json!({
                "branch": branch,
                "clean": entries.is_empty(),
                "changes": entries,
            }),
        )?;
    } else if text.trim().is_empty() {
        crate::nemo_println!("Dépôt propre.");
    } else {
        crate::nemo_print!("{text}");
    }
    Ok(ExitCode::SUCCESS)
}

fn log(vault_root: &Path, limit: usize, json_output: bool) -> Result<ExitCode> {
    let output = git(
        vault_root,
        ["log", &format!("-{limit}"), "--date=short", "--format=%H%x00%h%x00%ad%x00%s%x00"],
        "lecture de l'historique Git",
    )?;
    let commits = parse_log(&output.stdout)?;
    if json_output {
        emit_history_json("Historique Git", &commits)?;
    } else if commits.is_empty() {
        crate::nemo_println!("Aucun checkpoint dans l'historique.");
    } else {
        crate::nemo_println!("{:<10}  {:<10}  MESSAGE", "RÉVISION", "DATE");
        for commit in commits {
            crate::nemo_println!(
                "{:<10}  {:<10}  {}",
                commit["short"].as_str().unwrap_or_default(),
                commit["date"].as_str().unwrap_or_default(),
                commit["subject"].as_str().unwrap_or_default()
            );
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn diff(vault_root: &Path, reference: Option<&str>, json_output: bool) -> Result<ExitCode> {
    let mut args = vec!["diff", "--no-ext-diff", "--no-color"];
    if let Some(reference) = reference {
        if reference.starts_with('-') {
            bail!("REF ne peut pas commencer par `-`");
        }
        args.push(reference);
    } else {
        args.push("HEAD");
    }
    args.push("--");
    let output = git(vault_root, args, "lecture des différences Git")?;
    let text = output_text(&output.stdout);
    if json_output {
        emit_history_json(
            "Différences Git",
            &json!({
                "reference": reference.unwrap_or("HEAD"),
                "diff": text,
            }),
        )?;
    } else if text.is_empty() {
        crate::nemo_println!("Aucune différence.");
    } else {
        crate::nemo_print!("{text}");
    }
    Ok(ExitCode::SUCCESS)
}

fn checkpoint(
    vault_root: &Path,
    message: Option<&str>,
    json_output: bool,
    no_interactive: bool,
    yes: bool,
) -> Result<ExitCode> {
    let status = git(
        vault_root,
        ["status", "--porcelain=v1", "-z", "--untracked-files=all", "--no-renames"],
        "inspection des changements avant checkpoint",
    )?;
    let entries = parse_status(&status.stdout)?;
    let staged = entries
        .iter()
        .filter(|entry| entry["index"].as_str().is_some_and(|value| value != " " && value != "?"))
        .collect::<Vec<_>>();
    if !staged.is_empty() {
        bail!(
            "l'index Git contient déjà des changements ; crée ou annule ces changements manuellement avant `nemo history checkpoint`"
        );
    }

    let mut candidates = Vec::new();
    let mut excluded = Vec::new();
    for entry in &entries {
        let path = entry["path"].as_str().unwrap_or_default();
        let is_deletion = entry["worktree"].as_str() == Some("D");
        if !is_versionable_path(path)
            || (!is_deletion && !is_text_file_candidate(vault_root, path)?)
        {
            excluded.push(path.to_owned());
            continue;
        }
        candidates.push(path.to_owned());
    }
    if candidates.is_empty() {
        if json_output {
            emit_history_json(
                "Checkpoint non créé",
                &json!({
                    "status": "no_candidates",
                    "versionable": [],
                    "excluded": excluded,
                }),
            )?;
        } else {
            crate::nemo_println!("Aucun changement versionnable éligible au checkpoint.");
            emit_excluded(&excluded)?;
        }
        return Ok(ExitCode::SUCCESS);
    }

    let commit_message =
        message.filter(|value| !value.trim().is_empty()).map(str::to_owned).unwrap_or_else(|| {
            format!("checkpoint: {}", chrono::Utc::now().format("%Y-%m-%d %H:%M UTC"))
        });
    if json_output && !yes {
        emit_history_json(
            "Confirmation du checkpoint requise",
            &json!({
                "status": "confirmation_required",
                "message": commit_message,
                "versionable": candidates,
                "excluded": excluded,
            }),
        )?;
        return Ok(ExitCode::SUCCESS);
    }
    if !json_output {
        crate::nemo_println!("Checkpoint candidat : {commit_message}");
        for path in &candidates {
            crate::nemo_println!("  {path}");
        }
        emit_excluded(&excluded)?;
    }
    if !yes && !can_confirm(no_interactive) {
        if !json_output {
            crate::nemo_println!(
                "Aucune action exécutée : relance avec `--yes` pour confirmer sans terminal."
            );
        }
        return Ok(ExitCode::SUCCESS);
    }
    if !confirm("Créer ce checkpoint ?", yes)? {
        if json_output {
            emit_history_json(
                "Checkpoint annulé",
                &json!({
                    "status": "cancelled",
                    "versionable": candidates,
                    "excluded": excluded,
                }),
            )?;
        } else {
            crate::nemo_println!("Checkpoint annulé.");
        }
        return Ok(ExitCode::SUCCESS);
    }

    let mut add_args = vec!["add", "--"];
    add_args.extend(candidates.iter().map(String::as_str));
    git(vault_root, add_args, "ajout des artefacts versionnables à l'index")?;
    git(vault_root, ["diff", "--cached", "--check"], "vérification du checkpoint")?;
    git(vault_root, ["commit", "-m", &commit_message], "création du checkpoint Git")?;
    if json_output {
        emit_history_json(
            "Checkpoint créé",
            &json!({
                "status": "committed",
                "message": commit_message,
                "versionable": candidates,
                "excluded": excluded,
            }),
        )?;
    } else {
        crate::nemo_println!("Checkpoint créé : {commit_message}");
        emit_excluded(&excluded)?;
    }
    Ok(ExitCode::SUCCESS)
}

fn sync(vault_root: &Path, json_output: bool, no_interactive: bool, yes: bool) -> Result<ExitCode> {
    let branch_output =
        git(vault_root, ["branch", "--show-current"], "détection de la branche courante")?;
    let branch = output_text(&branch_output.stdout).trim().to_owned();
    if branch.is_empty() {
        bail!("`nemo history sync` exige une branche courante, pas un HEAD détaché");
    }
    let remote_output = git(
        vault_root,
        ["config", "--get", &format!("branch.{branch}.remote")],
        "détection du remote configuré",
    )?;
    let remote = output_text(&remote_output.stdout).trim().to_owned();
    if remote.is_empty() || remote == "." {
        bail!("aucun remote upstream n'est configuré pour `{branch}`");
    }
    let upstream = Command::new("git")
        .args(["rev-parse", "--symbolic-full-name", "--verify", "HEAD@{upstream}"])
        .current_dir(vault_root)
        .output()
        .context("impossible de détecter la branche upstream")?;
    if !upstream.status.success() {
        bail!(
            "aucune branche upstream n'est configurée ; configure-la avec `nemo history -- push --set-upstream {remote} {branch}`"
        );
    }
    let upstream = output_text(&upstream.stdout).trim().to_owned();
    let remote_prefix = format!("refs/remotes/{remote}/");
    if upstream.is_empty()
        || !(upstream.starts_with(&remote_prefix) || upstream.starts_with(&format!("{remote}/")))
    {
        bail!(
            "l'upstream Git de la branche `{branch}` n'est pas valide ou ne correspond pas au remote `{remote}`"
        );
    }
    let upstream_display = upstream.strip_prefix("refs/remotes/").unwrap_or(&upstream).to_owned();

    git(vault_root, ["fetch", "--quiet", &remote], "actualisation des références du remote")?;
    let count_output = git(
        vault_root,
        ["rev-list", "--count", &format!("{upstream}..HEAD")],
        "calcul des commits à synchroniser",
    )?;
    let ahead_count = output_text(&count_output.stdout)
        .trim()
        .parse::<usize>()
        .context("Git a renvoyé un nombre de commits invalide")?;
    let log_output = git(
        vault_root,
        [
            "log",
            "--max-count=100",
            "--date=short",
            "--format=%H%x00%h%x00%ad%x00%s%x00",
            &format!("{upstream}..HEAD"),
        ],
        "prévisualisation des commits à synchroniser",
    )?;
    let commits = parse_log(&log_output.stdout)?;
    if ahead_count == 0 {
        if json_output {
            emit_history_json(
                "Synchronisation Git",
                &json!({
                    "status": "up_to_date",
                    "remote": remote,
                    "upstream": upstream_display,
                    "commits": [],
                }),
            )?;
        } else {
            crate::nemo_println!("Déjà synchronisé avec {upstream_display}.");
        }
        return Ok(ExitCode::SUCCESS);
    }
    if json_output && !yes {
        emit_history_json(
            "Confirmation de synchronisation requise",
            &json!({
                "status": "confirmation_required",
                "remote": remote,
                "upstream": upstream_display,
                "ahead_count": ahead_count,
                "commits": commits,
                "truncated": ahead_count > commits.len(),
            }),
        )?;
        return Ok(ExitCode::SUCCESS);
    }
    if !json_output {
        emit_sync_preview(&remote, &upstream_display, &commits, ahead_count)?;
    }
    if !yes && !can_confirm(no_interactive) {
        if !json_output {
            crate::nemo_println!(
                "Aucune action exécutée : relance avec `--yes` pour synchroniser sans terminal."
            );
        }
        return Ok(ExitCode::SUCCESS);
    }
    if !confirm("Pousser ces commits ?", yes)? {
        if json_output {
            emit_history_json(
                "Synchronisation annulée",
                &json!({
                    "status": "cancelled",
                    "remote": remote,
                    "upstream": upstream_display,
                    "ahead_count": ahead_count,
                    "commits": commits,
                }),
            )?;
        } else {
            crate::nemo_println!("Synchronisation annulée.");
        }
        return Ok(ExitCode::SUCCESS);
    }
    let push = Command::new("git")
        .arg("push")
        .current_dir(vault_root)
        .stdin(Stdio::inherit())
        .output()
        .context("impossible de lancer `git push`")?;
    if !push.status.success() {
        render_captured_stderr(&push)?;
        bail!("`git push` a échoué avec le code {}", push.status.code().unwrap_or(1));
    }
    if json_output {
        emit_history_json(
            "Synchronisation terminée",
            &json!({
                "status": "pushed",
                "remote": remote,
                "upstream": upstream_display,
                "ahead_count": ahead_count,
                "commits": commits,
                "output": output_text(&push.stdout),
                "stderr": output_text(&push.stderr),
            }),
        )?;
    } else {
        render_captured_stdout(&push)?;
        render_captured_stderr(&push)?;
        crate::nemo_println!("Synchronisation terminée vers {upstream_display}.");
    }
    Ok(ExitCode::SUCCESS)
}

fn restore(
    vault_root: &Path,
    reference: &str,
    versioned_path: &str,
    destination: &Path,
    json_output: bool,
) -> Result<ExitCode> {
    if !is_versionable_path(versioned_path) {
        bail!("ce chemin n'appartient pas aux artefacts autorisés pour la restauration");
    }
    if reference.starts_with('-') {
        bail!("REF ne peut pas commencer par `-`");
    }
    let commit = git(
        vault_root,
        ["rev-parse", "--verify", "--end-of-options", &format!("{reference}^{{commit}}")],
        "validation de la révision Git",
    )?;
    let commit = output_text(&commit.stdout).trim().to_owned();
    let object = format!("{commit}:{versioned_path}");
    let content = git_bytes(vault_root, ["show", &object], "lecture de l'artefact versionné")?;
    if content.len() as u64 > MAX_VERSIONED_FILE_BYTES || content.contains(&0) {
        bail!("l'artefact est binaire ou dépasse la limite de taille autorisée");
    }
    std::str::from_utf8(&content).context("l'artefact n'est pas un fichier texte UTF-8")?;

    let parent = destination
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let parent = fs::canonicalize(parent)
        .with_context(|| format!("répertoire destination introuvable : {}", parent.display()))?;
    if parent.starts_with(vault_root) {
        bail!("la restauration Git doit copier l'artefact hors du vault");
    }
    let filename = destination.file_name().context("la destination doit désigner un fichier")?;
    let destination = parent.join(filename);
    match fs::symlink_metadata(&destination) {
        Ok(_) => {
            bail!("la destination existe déjà et ne sera pas écrasée : {}", destination.display())
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(error).with_context(|| format!("inspection de {}", destination.display()));
        }
    }
    let mut temporary = tempfile::NamedTempFile::new_in(&parent)
        .with_context(|| format!("création du fichier temporaire dans {}", parent.display()))?;
    temporary.write_all(&content).context("écriture de l'artefact restauré")?;
    temporary.as_file().sync_all().context("synchronisation de l'artefact restauré")?;
    temporary
        .persist_noclobber(&destination)
        .map_err(|error| error.error)
        .with_context(|| format!("publication sans écrasement vers {}", destination.display()))?;

    if json_output {
        emit_history_json(
            "Artefact restauré",
            &json!({
                "status": "restored",
                "reference": commit,
                "source": versioned_path,
                "destination": destination,
                "bytes": content.len(),
            }),
        )?;
    } else {
        crate::nemo_println!("Artefact restauré sans écrasement : {}", destination.display());
    }
    Ok(ExitCode::SUCCESS)
}

fn emit_history_json<T: serde::Serialize + ?Sized>(title: &str, value: &T) -> Result<()> {
    crate::cli::output::emit_data(true, title, value)
}

fn ensure_repository(vault_root: &Path) -> Result<()> {
    let output = Command::new("git")
        .args(["rev-parse", "--show-toplevel"])
        .current_dir(vault_root)
        .output()
        .context("impossible de lancer Git pour détecter le dépôt")?;
    if !output.status.success() {
        bail!(
            "le vault n'est pas la racine d'un dépôt Git ; initialise-le avec `nemo history -- init`"
        );
    }
    let top = fs::canonicalize(output_text(&output.stdout).trim())
        .context("résolution de la racine du dépôt Git")?;
    let vault = fs::canonicalize(vault_root).context("résolution de la racine du vault")?;
    if top != vault {
        bail!(
            "le vault doit être la racine de son propre dépôt Git (racine détectée : {}) ; initialise-le avec `nemo history -- init`",
            top.display()
        );
    }
    Ok(())
}

fn git<I, S>(vault_root: &Path, args: I, action: &str) -> Result<Output>
where
    I: IntoIterator<Item = S>,
    S: AsRef<std::ffi::OsStr>,
{
    let output = Command::new("git")
        .args(args)
        .current_dir(vault_root)
        .output()
        .with_context(|| format!("impossible de lancer Git pour {action}"))?;
    if !output.status.success() {
        render_captured_stderr(&output)?;
        bail!("Git a échoué pendant {action} (code {})", output.status.code().unwrap_or(1));
    }
    Ok(output)
}

fn git_bytes<I, S>(vault_root: &Path, args: I, action: &str) -> Result<Vec<u8>>
where
    I: IntoIterator<Item = S>,
    S: AsRef<std::ffi::OsStr>,
{
    Ok(git(vault_root, args, action)?.stdout)
}

fn parse_status(bytes: &[u8]) -> Result<Vec<Value>> {
    let mut entries = Vec::new();
    for record in bytes.split(|byte| *byte == 0).filter(|record| !record.is_empty()) {
        let record = std::str::from_utf8(record).context("Git a renvoyé un chemin non UTF-8")?;
        if let Some(branch) = record.strip_prefix("## ") {
            entries.push(
                json!({"index": " ", "worktree": " ", "path": branch, "branch_header": true}),
            );
            continue;
        }
        if record.len() < 4 || record.as_bytes()[2] != b' ' {
            bail!("format inattendu de `git status --porcelain`");
        }
        let index = &record[0..1];
        let worktree = &record[1..2];
        let path = &record[3..];
        if path.chars().any(char::is_control) {
            bail!("Git a renvoyé un chemin contenant des caractères de contrôle");
        }
        entries.push(json!({
            "index": index,
            "worktree": worktree,
            "path": path,
            "branch_header": false,
        }));
    }
    Ok(entries)
}

fn parse_log(bytes: &[u8]) -> Result<Vec<Value>> {
    let mut raw_fields = bytes.split(|byte| *byte == 0).collect::<Vec<_>>();
    if raw_fields.last().is_some_and(|field| field.is_empty()) {
        raw_fields.pop();
    }
    let fields = raw_fields
        .into_iter()
        .filter(|field| *field != b"\n")
        .map(|field| {
            std::str::from_utf8(field)
                .map(str::to_owned)
                .context("Git a renvoyé un champ d'historique non UTF-8")
        })
        .collect::<Result<Vec<_>>>()?;
    if fields.len() % 4 != 0 {
        bail!("format inattendu de `git log`");
    }
    Ok(fields
        .chunks_exact(4)
        .map(|fields| {
            json!({
                "commit": fields[0],
                "short": fields[1],
                "date": fields[2],
                "subject": fields[3],
            })
        })
        .collect())
}

fn is_versionable_path(path: &str) -> bool {
    if path.is_empty()
        || path.starts_with('/')
        || path.contains('\\')
        || path.chars().any(char::is_control)
    {
        return false;
    }
    if matches!(path, ".gitignore" | ".gitattributes") {
        return true;
    }
    let parts = path.split('/').collect::<Vec<_>>();
    if parts
        .iter()
        .any(|part| part.is_empty() || *part == "." || *part == ".." || part.starts_with('.'))
    {
        return false;
    }
    match parts.as_slice() {
        ["nemo-vault.toml" | ".gitignore" | ".gitattributes"] => true,
        ["prompts", rest @ ..] | ["schemas", rest @ ..] | ["glossary", rest @ ..] => {
            !rest.is_empty() && is_text_extension(rest.last().copied().unwrap_or_default())
        }
        ["academic-years", _year, "courses", _course, "sessions", _session, "notes", filename] => {
            Path::new(filename).extension().is_some_and(|extension| extension == "md")
        }
        ["academic-years", _year, "courses", _course, "materials", _material, "metadata.json"] => {
            true
        }
        ["backups-manifests", rest @ ..] => {
            !rest.is_empty() && is_text_extension(rest.last().copied().unwrap_or_default())
        }
        _ => false,
    }
}

fn is_text_extension(filename: &str) -> bool {
    Path::new(filename).extension().is_some_and(|extension| {
        matches!(extension.to_str(), Some("md" | "json" | "toml" | "yaml" | "yml" | "txt"))
    })
}

fn is_text_file_candidate(vault_root: &Path, relative: &str) -> Result<bool> {
    let components = relative.split('/').collect::<Vec<_>>();
    let mut path = vault_root.to_path_buf();
    for (index, component) in components.iter().enumerate() {
        path.push(component);
        match fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.file_type().is_symlink() => return Ok(false),
            Ok(metadata) if index + 1 < components.len() && !metadata.is_dir() => {
                return Ok(false);
            }
            Ok(metadata) if index + 1 == components.len() && !metadata.is_file() => {
                return Ok(false);
            }
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(error) => {
                return Err(error).with_context(|| format!("inspection de {}", path.display()));
            }
        }
    }
    let metadata = fs::symlink_metadata(&path)?;
    if !metadata.is_file() || metadata.len() > MAX_VERSIONED_FILE_BYTES {
        return Ok(false);
    }
    let bytes = fs::read(&path).with_context(|| format!("lecture de {}", path.display()))?;
    Ok(bytes.len() as u64 <= MAX_VERSIONED_FILE_BYTES
        && !bytes.contains(&0)
        && std::str::from_utf8(&bytes).is_ok())
}

fn can_confirm(no_interactive: bool) -> bool {
    !no_interactive && io::stdin().is_terminal() && io::stdout().is_terminal()
}

fn confirm(question: &str, yes: bool) -> Result<bool> {
    if yes {
        return Ok(true);
    }
    let answer = crate::cli::prompt_line(&format!("{question} [o/N] "))?;
    Ok(matches!(answer.to_ascii_lowercase().as_str(), "o" | "oui" | "y" | "yes"))
}

fn emit_sync_preview(
    remote: &str,
    upstream: &str,
    commits: &[Value],
    ahead_count: usize,
) -> Result<()> {
    let mut model = nemo_core::PresentationModel::with_title("Prévisualisation de synchronisation");
    let mut details = nemo_core::KeyValueGroup::with_title("Destination");
    details
        .add("Remote", remote)
        .add("Branche distante", upstream)
        .add("Commits à envoyer", ahead_count.to_string());
    model.add_key_values(details);
    let mut table = nemo_core::PresentationTable::new(["Révision", "Message"]);
    for commit in commits {
        table.add_row([
            commit["short"].as_str().unwrap_or_default().to_owned(),
            commit["subject"].as_str().unwrap_or_default().to_owned(),
        ]);
    }
    if !commits.is_empty() {
        model.add_table(table);
    }
    if ahead_count > commits.len() {
        model.add_paragraph(format!("Aperçu limité à {} commits.", commits.len()));
    }
    crate::cli::output::emit_model(false, &model)
}

fn emit_excluded(paths: &[String]) -> Result<()> {
    if paths.is_empty() {
        return Ok(());
    }
    let mut model = nemo_core::PresentationModel::with_title(
        "Chemins exclus par la politique de versionnement",
    );
    model.add_list(nemo_core::PresentationList::bullet(paths.iter().cloned()));
    crate::cli::output::emit_model(false, &model)
}

fn output_text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn render_captured_stderr(output: &Output) -> Result<()> {
    if !output.stderr.is_empty() {
        let stderr = io::stderr();
        crate::cli::output::render_paragraph_to(
            &mut stderr.lock(),
            &String::from_utf8_lossy(&output.stderr),
            false,
            stderr.is_terminal(),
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
            stdout.is_terminal(),
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::{fs, path::Path, process::Command};

    use anyhow::Result;

    use super::{checkpoint, is_versionable_path, parse_log, parse_status, restore, sync};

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
}
