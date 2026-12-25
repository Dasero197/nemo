//! Analyse de la sortie de `git status` et `git log` en valeurs JSON.
use super::*;

pub(super) fn parse_status(bytes: &[u8]) -> Result<Vec<Value>> {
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

pub(super) fn parse_log(bytes: &[u8]) -> Result<Vec<Value>> {
    // `--format` est un tformat : Git termine chaque commit par `\n`, qui se retrouve en
    // tête du premier champ du commit suivant et seul dans le dernier champ.
    let mut raw_fields = bytes
        .split(|byte| *byte == 0)
        .map(|field| field.strip_prefix(b"\n").unwrap_or(field))
        .collect::<Vec<_>>();
    if raw_fields.last().is_some_and(|field| field.is_empty()) {
        raw_fields.pop();
    }
    let fields = raw_fields
        .into_iter()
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
        .as_chunks::<4>()
        .0
        .iter()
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
