//! Sous-commandes `nemo history` : état, journal, différences, jalons, synchronisation
//! et restauration d'artefacts versionnés.
use super::*;
use nemo_fs::ReadablePath;

pub(super) fn status(vault_root: &Path, json_output: bool) -> Result<ExitCode> {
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

pub(super) fn log(vault_root: &Path, limit: usize, json_output: bool) -> Result<ExitCode> {
    // Un dépôt neuf n'a pas d'historique : ce n'est pas une panne de Git.
    let commits = if has_commit(vault_root)? {
        let output = git(
            vault_root,
            ["log", &format!("-{limit}"), "--date=short", "--format=%H%x00%h%x00%ad%x00%s%x00"],
            "lecture de l'historique Git",
        )?;
        parse_log(&output.stdout)?
    } else {
        Vec::new()
    };
    if json_output {
        emit_history_json("Historique Git", &commits)?;
    } else if commits.is_empty() {
        crate::nemo_println!(
            "Aucun checkpoint dans l'historique ; `nemo history checkpoint` en crée un."
        );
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

pub(super) fn diff(
    vault_root: &Path,
    reference: Option<&str>,
    json_output: bool,
) -> Result<ExitCode> {
    let mut args = vec!["diff", "--no-ext-diff", "--no-color"];
    if let Some(reference) = reference {
        if reference.starts_with('-') {
            bail!("REF ne peut pas commencer par `-`");
        }
        if git_probe(
            vault_root,
            [
                "rev-parse",
                "--verify",
                "--quiet",
                "--end-of-options",
                &format!("{reference}^{{tree}}"),
            ],
        )?
        .is_none()
        {
            bail!(
                "la révision `{reference}` est inconnue dans ce dépôt ; `nemo history log` liste les checkpoints"
            );
        }
        args.push(reference);
    } else {
        if !has_commit(vault_root)? {
            return Err(no_checkpoint_error("lecture des différences"));
        }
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

pub(super) fn checkpoint(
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
            "l'index Git contient déjà des changements ; `nemo history -- status` les liste, `nemo history -- commit` les enregistre et `nemo history -- reset` les retire de l'index sans toucher aux fichiers, puis relance `nemo history checkpoint`"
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
    if !yes && !crate::cli::can_ask(json_output, no_interactive) {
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

    // Sans identité, le commit échouerait après l'ajout à l'index : on le sait avant.
    if git_probe(vault_root, ["var", "GIT_COMMITTER_IDENT"])?.is_none() {
        bail!(
            "Git ne connaît pas ton identité d'auteur ; renseigne-la avec `nemo history -- config user.name <nom>` et `nemo history -- config user.email <adresse>`, puis relance `nemo history checkpoint`"
        );
    }
    let mut add_args = vec!["add", "--"];
    add_args.extend(candidates.iter().map(String::as_str));
    git(vault_root, add_args, "ajout des artefacts versionnables à l'index")?;
    let committed = git(vault_root, ["diff", "--cached", "--check"], "vérification du checkpoint")
        .and_then(|_| {
            git(vault_root, ["commit", "-m", &commit_message], "création du checkpoint Git")
        });
    if let Err(error) = committed {
        // Un échec ne doit pas laisser l'index modifié : le checkpoint suivant
        // serait refusé. Seuls les chemins ajoutés par cette commande sont retirés.
        let mut reset_args = vec!["reset", "--quiet", "--"];
        reset_args.extend(candidates.iter().map(String::as_str));
        let unstaged = git_probe(vault_root, reset_args)?.is_some();
        return Err(if unstaged {
            error.context("rien n'a été enregistré : l'index est revenu à son état d'avant")
        } else {
            error.context(
                "l'index n'a pas pu être remis en état ; `nemo history -- reset` le vide sans toucher aux fichiers",
            )
        });
    }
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

pub(super) fn sync(
    vault_root: &Path,
    json_output: bool,
    no_interactive: bool,
    yes: bool,
) -> Result<ExitCode> {
    if !has_commit(vault_root)? {
        return Err(no_checkpoint_error("synchronisation"));
    }
    let branch_output =
        git(vault_root, ["branch", "--show-current"], "détection de la branche courante")?;
    let branch = output_text(&branch_output.stdout).trim().to_owned();
    if branch.is_empty() {
        bail!("`nemo history sync` exige une branche courante, pas un HEAD détaché");
    }
    // `git config --get` sort avec 1 quand la clé n'existe pas : c'est une réponse.
    let remote = git_probe(vault_root, ["config", "--get", &format!("branch.{branch}.remote")])?
        .map(|output| output_text(&output.stdout).trim().to_owned())
        .unwrap_or_default();
    if remote.is_empty() || remote == "." {
        let known = git_probe(vault_root, ["remote"])?
            .map(|output| output_text(&output.stdout).lines().next().map(str::to_owned))
            .unwrap_or_default();
        match known {
            Some(name) => bail!(
                "aucun upstream n'est configuré pour `{branch}` ; configure-le avec `{}`",
                crate::cli::hints::history_push_set_upstream(&name, &branch)
            ),
            None => bail!(
                "aucun remote n'est configuré ; ajoute-le avec `nemo history -- remote add origin <url>`, puis `{}`",
                crate::cli::hints::history_push_set_upstream("origin", &branch)
            ),
        }
    }
    let upstream = scrubbed(Command::new("git"))
        .args(["rev-parse", "--symbolic-full-name", "--verify", "HEAD@{upstream}"])
        .current_dir(vault_root)
        .output()
        .context("impossible de détecter la branche upstream")?;
    if !upstream.status.success() {
        bail!(
            "aucune branche upstream n'est configurée ; configure-la avec `{}`",
            crate::cli::hints::history_push_set_upstream(&remote, &branch)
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
    let merge_output = git(
        vault_root,
        ["config", "--get", &format!("branch.{branch}.merge")],
        "détection de la branche distante suivie",
    )?;
    let merge_ref = output_text(&merge_output.stdout).trim().to_owned();
    if !merge_ref.starts_with("refs/heads/") || merge_ref.len() <= "refs/heads/".len() {
        bail!("la branche distante suivie par `{branch}` n'est pas une branche valide");
    }

    git(vault_root, ["fetch", "--quiet", &remote], "actualisation des références du remote")?;
    // On fige le commit prévisualisé : le push enverra exactement celui-ci vers
    // la branche suivie, quelle que soit la configuration `push.default`.
    let head_output =
        git(vault_root, ["rev-parse", "--verify", "HEAD"], "lecture du commit courant")?;
    let head = output_text(&head_output.stdout).trim().to_owned();
    if head.is_empty() || !head.chars().all(|character| character.is_ascii_hexdigit()) {
        bail!("Git a renvoyé un commit courant invalide");
    }
    let count_output = git(
        vault_root,
        ["rev-list", "--count", &format!("{upstream}..{head}")],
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
            &format!("{upstream}..{head}"),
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
    if !yes && !crate::cli::can_ask(json_output, no_interactive) {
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
    let push = scrubbed(Command::new("git"))
        .args(["push", "--", &remote, &format!("{head}:{merge_ref}")])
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

pub(super) fn restore(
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
    let Some(commit) = git_probe(
        vault_root,
        [
            "rev-parse",
            "--verify",
            "--quiet",
            "--end-of-options",
            &format!("{reference}^{{commit}}"),
        ],
    )?
    else {
        bail!(
            "la révision `{reference}` est inconnue dans ce dépôt ; `nemo history log` liste les checkpoints"
        );
    };
    let commit = output_text(&commit.stdout).trim().to_owned();
    let object = format!("{commit}:{versioned_path}");
    if git_probe(vault_root, ["cat-file", "-e", &object])?.is_none() {
        bail!(
            "`{versioned_path}` n'existe pas dans la révision `{reference}` ; `{}` liste ses fichiers",
            crate::cli::hints::history_files_of(reference)
        );
    }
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
        .with_context(|| format!("répertoire destination introuvable : {}", parent.readable()))?;
    if parent.starts_with(vault_root) {
        bail!("la restauration Git doit copier l'artefact hors du vault");
    }
    let filename = destination.file_name().context("la destination doit désigner un fichier")?;
    let destination = parent.join(filename);
    match fs::symlink_metadata(&destination) {
        Ok(_) => {
            bail!(
                "la destination existe déjà et ne sera pas écrasée : {} ; choisis un autre nom avec `--to`, ou supprime ce fichier pour le remplacer",
                destination.readable()
            )
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(error).with_context(|| format!("inspection de {}", destination.readable()));
        }
    }
    // Un arrêt brutal laisse un fichier partiel reconnaissable, retiré par le
    // prochain export ou restauration dans ce dossier.
    let _swept = nemo_fs::scratch::partial::sweep_kind(&parent, "restore");
    let mut temporary = nemo_fs::scratch::partial::PartialFile::create(&parent, "restore")
        .with_context(|| format!("création du fichier temporaire dans {}", parent.readable()))?;
    temporary.file_mut().write_all(&content).context("écriture de l'artefact restauré")?;
    temporary.sync().context("synchronisation de l'artefact restauré")?;
    temporary
        .publish_new(&destination)
        .with_context(|| format!("publication sans écrasement vers {}", destination.readable()))?;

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
        crate::nemo_println!("Artefact restauré sans écrasement : {}", destination.readable());
    }
    Ok(ExitCode::SUCCESS)
}

pub(super) fn emit_history_json<T: serde::Serialize + ?Sized>(
    title: &str,
    value: &T,
) -> Result<()> {
    crate::cli::output::emit_data(true, title, value)
}

pub(super) fn confirm(question: &str, yes: bool) -> Result<bool> {
    if yes {
        return Ok(true);
    }
    crate::cli::prompt_yes_no(question)
}

pub(super) fn emit_sync_preview(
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
        model.add_paragraph(format!(
            "Aperçu limité à {}.",
            nemo_core::count_noun(commits.len() as u64, "commit", "commits")
        ));
    }
    crate::cli::output::emit_model(false, &model)
}

pub(super) fn emit_excluded(paths: &[String]) -> Result<()> {
    if paths.is_empty() {
        return Ok(());
    }
    let mut model = nemo_core::PresentationModel::with_title(
        "Chemins exclus par la politique de versionnement",
    );
    model.add_list(nemo_core::PresentationList::bullet(paths.iter().cloned()));
    crate::cli::output::emit_model(false, &model)
}
