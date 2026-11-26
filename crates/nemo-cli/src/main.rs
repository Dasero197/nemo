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
            crate::nemo_eprintln!("erreur: {error:#}");
            ExitCode::from(2)
        }
    }
}
