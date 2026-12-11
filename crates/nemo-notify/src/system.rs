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
        let script = format!(
            "[Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType = WindowsRuntime] > $null; \
             $template = [Windows.UI.Notifications.ToastNotificationManager]::GetTemplateContent([Windows.UI.Notifications.ToastTemplateType]::ToastText02); \
             $texts = $template.GetElementsByTagName('text'); \
             $texts.Item(0).AppendChild($template.CreateTextNode('{}')) > $null; \
             $texts.Item(1).AppendChild($template.CreateTextNode('{}')) > $null; \
             $toast = [Windows.UI.Notifications.ToastNotification]::new($template); \
             [Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier('Nemo').Show($toast)",
            powershell_escape(&notice.title),
            powershell_escape(&notice.body)
        );
        let mut command = Command::new("powershell.exe");
        command.args(["-NoProfile", "-NonInteractive", "-Command", &script]);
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
pub(crate) fn show(notice: &Notice) -> std::io::Result<()> {
    let mut child =
        command(notice).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?;
    std::thread::Builder::new().name("nemo-notify-system".to_owned()).spawn(move || {
        let _status = child.wait();
    })?;
    Ok(())
}

#[cfg(any(target_os = "macos", test))]
pub(crate) fn applescript_escape(text: &str) -> String {
    text.replace('\\', "\\\\").replace('"', "\\\"")
}

#[cfg(any(windows, test))]
pub(crate) fn powershell_escape(text: &str) -> String {
    text.replace('\'', "''")
}
