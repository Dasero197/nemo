mod cli;
mod history;
mod pdf_export;
mod pretty;

use std::process::ExitCode;

fn main() -> ExitCode {
    match cli::run() {
        Ok(code) => code,
        Err(error) => {
            eprintln!("erreur: {error:#}");
            ExitCode::from(2)
        }
    }
}
