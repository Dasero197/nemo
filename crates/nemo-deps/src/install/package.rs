//! Installation par gestionnaire de paquets du système.

use super::*;

impl<'a> Installer<'a> {
    pub(super) fn install_package(
        &self,
        id: ResourceId,
        manager: PackageManager,
        packages: &[&str],
        run: &mut Run<'_>,
    ) -> Result<()> {
        if run.refreshed.insert(manager) {
            if let Some(refresh) = manager.refresh_command() {
                self.run_command(id, &refresh, run)?;
            }
        }
        for command in manager.install_commands(packages) {
            self.run_command(id, &command, run).map_err(|mut error| {
                if error.kind == ErrorKind::ProcessFailed {
                    if let Some(hint) = manager.failure_hint() {
                        error.message = format!("{} ; {hint}", error.message);
                    }
                }
                error
            })?;
        }
        Ok(())
    }

    pub(super) fn run_command(
        &self,
        id: ResourceId,
        command: &CommandSpec,
        run: &mut Run<'_>,
    ) -> Result<()> {
        run.observer.on_event(&InstallEvent::Command { id, command: command.display() });
        self.inspector.runner().run(command, run.cancel)
    }
}
