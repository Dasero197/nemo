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

/// Valeur effective d'un réglage : default utilisateur, sinon valeur livrée.
fn setting(values: &std::collections::BTreeMap<String, String>, key: &str) -> Option<String> {
    values.get(key).or_else(|| nemo_config::defaults().user_defaults.get(key)).cloned()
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

/// Une session humaine, avec un terminal qui comprend les séquences d'écran :
/// sur un terminal `dumb`, ni suivi du focus (`ESC[?1004h`) ni notification OSC.
fn session_allows_notifications(
    interactive: bool,
    no_notify: Option<&std::ffi::OsStr>,
    dumb_terminal: bool,
) -> bool {
    interactive && !dumb_terminal && no_notify.is_none_or(|value| value.is_empty() || value == "0")
}

/// Installe les notifications pour une session humaine (`interactive` : terminal
/// sur l'entrée et la sortie d'erreur, ni `--json` ni `--no-interactive`).
pub(super) fn install(interactive: bool) {
    nemo_shutdown::on_exit(nemo_notify::focus::restore_terminal);
    let no_notify = std::env::var_os("NEMO_NO_NOTIFY");
    if !session_allows_notifications(
        interactive,
        no_notify.as_deref(),
        super::terminal::detected_dumb(),
    ) {
        return;
    }
    // Les notifications sont un confort : des préférences illisibles ne bloquent
    // pas la commande (qui signale elle-même le fichier si elle en a besoin), et
    // les réglages livrés s'appliquent. La cause reste dans le journal.
    let values = match super::defaults_config_path().and_then(|path| super::load_defaults(&path)) {
        Ok(defaults) => defaults.values,
        Err(error) => {
            tracing::warn!(error = %crate::cli::support::error_text(&error), "préférences de notification illisibles ; réglages livrés appliqués");
            std::collections::BTreeMap::new()
        }
    };
    let (policy, focus_detection) = policy(&values);
    if !policy.enabled {
        return;
    }
    let protocol = nemo_notify::TerminalProtocol::detect(|name| std::env::var(name).ok());
    nemo_notify::install(nemo_notify::Notifier::new(
        policy,
        protocol,
        Arc::new(nemo_notify::SystemSink::new().with_prepare(|command| {
            nemo_shutdown::process::scrub_secrets(command);
        })),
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

    /// Les événements que la configuration accepte sont exactement ceux que
    /// `nemo-notify` sait envoyer.
    #[test]
    fn configured_events_are_the_notice_kinds() {
        let kinds: Vec<&str> = NoticeKind::ALL.into_iter().map(NoticeKind::as_str).collect();
        assert_eq!(kinds, nemo_config::NOTIFICATION_EVENTS);
    }

    #[test]
    fn dumb_terminals_and_opt_outs_disable_notifications() {
        use std::ffi::OsStr;
        assert!(session_allows_notifications(true, None, false));
        assert!(session_allows_notifications(true, Some(OsStr::new("0")), false));
        assert!(!session_allows_notifications(true, None, true));
        assert!(!session_allows_notifications(false, None, false));
        assert!(!session_allows_notifications(true, Some(OsStr::new("1")), false));
    }

    #[test]
    fn notification_settings_are_validated_and_read() -> Result<()> {
        let check = |key: &str, value: &str| {
            super::super::configuration::validate_default_value(key, value)
        };
        check("notifications.enabled", "false")?;
        check("notifications.events", "task_failed,input_required")?;
        check("notifications.min_task_seconds", "0")?;
        assert!(check("notifications.events", "task_failed,boom").is_err());
        assert!(check("notifications.backend", "pigeon").is_err());
        assert!(check("notifications.input_wait_seconds", "7200").is_err());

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
