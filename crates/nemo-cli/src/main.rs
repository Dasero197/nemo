#[macro_use]
mod output_macros;

pub(crate) mod cli;
mod history;
mod pdf_export;
mod presentation;

use std::process::ExitCode;

fn main() -> ExitCode {
    match cli::run() {
        Ok(code) => code,
        Err(error) => {
            // Interrompu par l'utilisateur : ce n'est pas un échec, aucun message.
            if let Some(code) = cli::interruption_exit_code(&error) {
                return code;
            }
            // Sortie lue par un programme qui s'est arrêté (`| head`) : rien à dire.
            if cli::is_broken_pipe(&error) {
                return ExitCode::from(cli::BROKEN_PIPE_EXIT_CODE);
            }
            // Une cause tierce (corps HTTP, en-tête) peut contenir un jeton.
            crate::nemo_eprintln!(
                "erreur: {}",
                nemo_core::redact_secrets(&cli::error_text(&error))
            );
            if let Some(hint) = cli::missing_credential_hint(&error) {
                crate::nemo_eprintln!("{hint}");
            }
            ExitCode::from(2)
        }
    }
}
