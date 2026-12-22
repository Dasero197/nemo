//! Notifications système par les outils standard de chaque plateforme.
//!
//! - Linux / BSD : `notify-send` (libnotify, notifications freedesktop) ;
//! - macOS : `osascript` (centre de notifications) ;
//! - Windows : toast par PowerShell (`Windows.UI.Notifications`).
//!
//! Le texte passe en argument (jamais interprété par un shell) ; pour
//! AppleScript et PowerShell il est échappé dans une chaîne littérale.

use std::process::{Command, Stdio};

use crate::Notice;
#[cfg(not(any(target_os = "macos", windows)))]
use crate::NoticeKind;

/// Commande d'affichage pour cette plateforme.
pub(crate) fn command(notice: &Notice) -> Command {
    #[cfg(target_os = "macos")]
    {
        let script = format!(
            "display notification \"{}\" with title \"{}\"",
            applescript_escape(&notice.body),
            applescript_escape(&notice.title)
        );
        let mut command = Command::new("osascript");
        command.arg("-e").arg(script);
        command
    }
    #[cfg(windows)]
    {
        // Titre et corps (titres générés, messages d'erreur) ne sont jamais
        // insérés dans le script : PowerShell les lit dans l'environnement du
        // processus, ce qui exclut toute injection par une apostrophe.
        let script = "[Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType = WindowsRuntime] > $null; \
             $template = [Windows.UI.Notifications.ToastNotificationManager]::GetTemplateContent([Windows.UI.Notifications.ToastTemplateType]::ToastText02); \
             $texts = $template.GetElementsByTagName('text'); \
             $texts.Item(0).AppendChild($template.CreateTextNode($env:NEMO_NOTIFY_TITLE)) > $null; \
             $texts.Item(1).AppendChild($template.CreateTextNode($env:NEMO_NOTIFY_BODY)) > $null; \
             $toast = [Windows.UI.Notifications.ToastNotification]::new($template); \
             [Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier('Nemo').Show($toast)";
        let mut command = Command::new("powershell.exe");
        command
            .args(["-NoProfile", "-NonInteractive", "-Command", script])
            .env("NEMO_NOTIFY_TITLE", &notice.title)
            .env("NEMO_NOTIFY_BODY", &notice.body);
        command
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let urgency = if notice.kind == NoticeKind::TaskFailed { "critical" } else { "normal" };
        let mut command = Command::new("notify-send");
        command
            .args(["--app-name=Nemo", "--icon=utilities-terminal"])
            .arg(format!("--urgency={urgency}"))
            .arg("--")
            .arg(&notice.title)
            .arg(&notice.body);
        command
    }
}

/// Lance la commande sans bloquer et récupère son statut sur un fil dédié.
pub(crate) fn show(notice: &Notice, prepare: Option<fn(&mut Command)>) -> std::io::Result<()> {
    let mut command = command(notice);
    if let Some(prepare) = prepare {
        prepare(&mut command);
    }
    let mut child =
        command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?;
    std::thread::Builder::new().name("nemo-notify-system".to_owned()).spawn(move || {
        let _status = child.wait();
    })?;
    Ok(())
}

#[cfg(any(target_os = "macos", test))]
pub(crate) fn applescript_escape(text: &str) -> String {
    text.replace('\\', "\\\\").replace('"', "\\\"")
}
