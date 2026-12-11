//! Notifications de fin de commande et de question en attente (`nemo-notify`).
//!
//! Elles ne concernent qu'une session humaine : terminal interactif, sans
//! `--json` ni `--no-interactive`. Les réglages viennent des defaults
//! `notifications.*` (`nemo config defaults set …`).

use std::process::ExitCode;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use anyhow::Result;
use clap::CommandFactory;
use nemo_notify::{Backend, Notice, NoticeKind, NotifyPolicy, WhenFocusUnknown};

/// Libellé de la commande en cours (« digest run »).
static COMMAND_LABEL: OnceLock<String> = OnceLock::new();

/// Clés `notifications.*` acceptées par `nemo config defaults set`.
pub(crate) const KEYS: [&str; 7] = [
    "notifications.enabled",
    "notifications.events",
    "notifications.min_task_seconds",
    "notifications.input_wait_seconds",
    "notifications.when_focus_unknown",
    "notifications.backend",
    "notifications.focus_detection",
];

/// Valeur effective d'un réglage : default utilisateur, sinon valeur livrée.
fn setting(values: &std::collections::BTreeMap<String, String>, key: &str) -> Option<String> {
    values.get(key).or_else(|| nemo_config::defaults().user_defaults.get(key)).cloned()
}

/// Valide une valeur `notifications.*` avant enregistrement.
pub(crate) fn validate(key: &str, value: &str) -> Result<()> {
    let value = value.trim();
    match key {
        "notifications.enabled" | "notifications.focus_detection" => {
            if !matches!(value, "true" | "false") {
                anyhow::bail!("{key} doit valoir true ou false");
            }
        }
        "notifications.events" => {
            let kinds = value.split(',').filter(|kind| !kind.trim().is_empty());
            for kind in kinds {
                if NoticeKind::parse(kind).is_none() {
                    anyhow::bail!(
                        "{key} : `{}` inconnu (attendu task_completed, task_failed, input_required, séparés par des virgules)",
                        kind.trim()
                    );
                }
            }
        }
        "notifications.min_task_seconds" => {
            let seconds: u64 =
                value.parse().map_err(|_| anyhow::anyhow!("{key} doit être un entier"))?;
            if seconds > 86_400 {
                anyhow::bail!("{key} doit être compris entre 0 et 86400");
            }
        }
        "notifications.input_wait_seconds" => {
            let seconds: u64 =
                value.parse().map_err(|_| anyhow::anyhow!("{key} doit être un entier"))?;
            if seconds > 3_600 {
                anyhow::bail!("{key} doit être compris entre 0 et 3600");
            }
        }
        "notifications.when_focus_unknown" => {
            if !matches!(value, "notify" | "skip") {
                anyhow::bail!("{key} doit valoir notify ou skip");
            }
        }
        "notifications.backend" => {
            if !matches!(value, "auto" | "terminal" | "system") {
                anyhow::bail!("{key} doit valoir auto, terminal ou system");
            }
        }
        _ => anyhow::bail!("clé de notification inconnue : {key}"),
    }
    Ok(())
}

/// Politique effective d'après les defaults ; une valeur illisible garde le
/// réglage livré (les defaults sont validés à l'enregistrement).
pub(crate) fn policy(values: &std::collections::BTreeMap<String, String>) -> (NotifyPolicy, bool) {
    let base = NotifyPolicy::default();
    let get = |key: &str| setting(values, key);
    let seconds = |key: &str, fallback: Duration| {
        get(key)
            .and_then(|value| value.trim().parse::<u64>().ok())
            .map_or(fallback, Duration::from_secs)
    };
    let policy = NotifyPolicy {
        enabled: get("notifications.enabled").is_none_or(|value| value.trim() != "false"),
        kinds: get("notifications.events")
            .map(|value| value.split(',').filter_map(NoticeKind::parse).collect())
            .unwrap_or(base.kinds),
        min_task_duration: seconds("notifications.min_task_seconds", base.min_task_duration),
        input_wait: seconds("notifications.input_wait_seconds", base.input_wait),
        when_focus_unknown: match get("notifications.when_focus_unknown").as_deref().map(str::trim)
        {
            Some("skip") => WhenFocusUnknown::Skip,
            _ => WhenFocusUnknown::Notify,
        },
        backend: match get("notifications.backend").as_deref().map(str::trim) {
            Some("terminal") => Backend::Terminal,
            Some("system") => Backend::System,
            _ => Backend::Auto,
        },
    };
    let focus_detection =
        get("notifications.focus_detection").is_none_or(|value| value.trim() != "false");
    (policy, focus_detection)
}

/// « digest run » d'après la ligne de commande (sans les valeurs des options).
fn command_label() -> String {
    let Ok(matches) = super::Cli::command().try_get_matches_from(std::env::args_os()) else {
        return "commande".to_owned();
    };
    let mut words = Vec::new();
    let mut current = &matches;
    while let Some((name, sub)) = current.subcommand() {
        words.push(name.to_owned());
        if words.len() == 2 {
            break;
        }
        current = sub;
    }
    if words.is_empty() { "commande".to_owned() } else { words.join(" ") }
}

/// Installe les notifications pour une session humaine (`interactive` : terminal
/// sur l'entrée et la sortie d'erreur, ni `--json` ni `--no-interactive`).
pub(super) fn install(interactive: bool) {
    nemo_shutdown::on_exit(nemo_notify::focus::restore_terminal);
    let interactive = interactive
        && std::env::var_os("NEMO_NO_NOTIFY").is_none_or(|value| value.is_empty() || value == "0");
    if !interactive {
        return;
    }
    let values = super::defaults_config_path()
        .and_then(|path| super::load_defaults(&path))
        .map(|defaults| defaults.values)
        .unwrap_or_default();
    let (policy, focus_detection) = policy(&values);
    if !policy.enabled {
        return;
    }
    let protocol = nemo_notify::TerminalProtocol::detect(|name| std::env::var(name).ok());
    nemo_notify::install(nemo_notify::Notifier::new(
        policy,
        protocol,
        Arc::new(nemo_notify::SystemSink),
    ));
    nemo_notify::focus::set_allowed(focus_detection);
    let _label = COMMAND_LABEL.get_or_init(command_label);
}

/// Notifie la fin ou l'échec de la commande si elle a été longue.
pub(super) fn command_finished(result: &Result<ExitCode>) {
    let Some(label) = COMMAND_LABEL.get() else { return };
    nemo_notify::focus::restore_terminal();
    let active = nemo_notify::active_time();
    let duration = nemo_notify::format_duration(active);
    let notice = match result {
        Ok(code) if *code == ExitCode::SUCCESS => Notice::new(
            NoticeKind::TaskCompleted,
            format!("Nemo : {label} terminé"),
            format!("Durée : {duration}"),
        ),
        Ok(_) => Notice::new(
            NoticeKind::TaskFailed,
            format!("Nemo : {label} en échec"),
            format!("Après {duration}. Le détail est dans le terminal."),
        ),
        Err(error) => {
            let message = nemo_core::redact_secrets(&format!("{error}"));
            Notice::new(
                NoticeKind::TaskFailed,
                format!("Nemo : {label} en échec"),
                format!("Après {duration} : {message}"),
            )
        }
    };
    let delivery = nemo_notify::notify(&notice, Some(active));
    tracing::debug!(?delivery, command = %label, "notification de fin de commande");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notification_settings_are_validated_and_read() -> Result<()> {
        validate("notifications.enabled", "false")?;
        validate("notifications.events", "task_failed,input_required")?;
        validate("notifications.min_task_seconds", "0")?;
        assert!(validate("notifications.events", "task_failed,boom").is_err());
        assert!(validate("notifications.backend", "pigeon").is_err());
        assert!(validate("notifications.input_wait_seconds", "7200").is_err());

        let mut values = std::collections::BTreeMap::new();
        values.insert("notifications.events".to_owned(), "task_failed".to_owned());
        values.insert("notifications.min_task_seconds".to_owned(), "90".to_owned());
        values.insert("notifications.when_focus_unknown".to_owned(), "skip".to_owned());
        values.insert("notifications.backend".to_owned(), "system".to_owned());
        values.insert("notifications.focus_detection".to_owned(), "false".to_owned());
        let (policy, focus_detection) = policy(&values);
        assert!(policy.enabled);
        assert_eq!(policy.kinds.len(), 1);
        assert_eq!(policy.min_task_duration, Duration::from_secs(90));
        assert_eq!(policy.when_focus_unknown, WhenFocusUnknown::Skip);
        assert_eq!(policy.backend, Backend::System);
        assert!(!focus_detection);
        Ok(())
    }
}
