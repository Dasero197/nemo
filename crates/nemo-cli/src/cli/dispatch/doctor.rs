use super::*;
use nemo_fs::ReadablePath;

/// Exécute le diagnostic sans rendre l'existence d'un vault préalable obligatoire.
///
/// Les contrôles du vault ne sont ajoutés que lorsqu'un vault est présent et
/// ouvrable. Les contrôles système proviennent toujours du catalogue `nemo-deps`.
pub(super) fn run(
    args: DoctorArgs,
    json: bool,
    vault_path: Option<&Path>,
    vault_resolution_error: Option<&anyhow::Error>,
) -> Result<()> {
    let mut report = if let Some(error) = vault_resolution_error {
        // Le chemin du vault vient de `defaults.toml` : son erreur figure déjà dans
        // le contrôle `user_defaults`, inutile de la répéter ici.
        if crate::cli::configuration::user_defaults_file_error(error).is_some() {
            report_with_vault_check(
                args.full,
                nemo_app::CheckStatus::Warning,
                "vault_configuration",
                "vault non vérifié : son chemin se lit dans les préférences, illisibles (voir `user_defaults`)".to_owned(),
            )
        } else {
            report_with_vault_check(
                args.full,
                nemo_app::CheckStatus::Error,
                "vault_configuration",
                format!(
                    "impossible de résoudre la configuration du vault : {}",
                    crate::cli::support::error_text(error)
                ),
            )
        }
    } else if let Some(path) = vault_path {
        inspect_vault_path(path, args.full)
    } else {
        report_with_vault_check(
            args.full,
            nemo_app::CheckStatus::NotConfigured,
            "vault",
            "aucun vault configuré ; exécute `nemo setup` ou `nemo init --vault PATH`".to_owned(),
        )
    };

    // Toujours exécuter les contrôles système, même si le vault est absent,
    // inaccessible ou invalide. Cela rend `doctor` utile dès le premier lancement.
    report.checks.extend(crate::cli::dependency_commands::doctor_checks());

    emit_doctor_report(json, &report)?;
    if report.has_errors() {
        anyhow::bail!(
            "doctor a détecté au moins une erreur bloquante ; consulte le rapport ci-dessus"
        );
    }
    Ok(())
}

fn inspect_vault_path(path: &Path, full: bool) -> nemo_app::DoctorReport {
    match std::fs::metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => report_with_vault_check(
            full,
            nemo_app::CheckStatus::NotConfigured,
            "vault",
            uninitialized_vault_detail(path),
        ),
        Err(error) => report_with_vault_check(
            full,
            nemo_app::CheckStatus::Error,
            "vault",
            format!("impossible d'inspecter {} : {error}", path.readable()),
        ),
        Ok(metadata) if !metadata.is_dir() => report_with_vault_check(
            full,
            nemo_app::CheckStatus::Error,
            "vault",
            format!("le chemin du vault n'est pas un dossier : {}", path.readable()),
        ),
        Ok(_) => match std::fs::symlink_metadata(path.join("nemo-vault.toml")) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                inspect_uninitialized_vault_directory(path, full)
            }
            Err(error) => report_with_vault_check(
                full,
                nemo_app::CheckStatus::Error,
                "vault",
                format!(
                    "impossible d'inspecter la configuration du vault {} : {error}",
                    path.readable()
                ),
            ),
            Ok(_) => match NemoApp::open_with_full_sweep(path) {
                Ok(app) => app.doctor_use_case(&DoctorInput { full }).data,
                Err(error) => report_with_vault_check(
                    full,
                    nemo_app::CheckStatus::Error,
                    "vault",
                    format!("ouverture de {} impossible : {error}", path.readable()),
                ),
            },
        },
    }
}

fn inspect_uninitialized_vault_directory(path: &Path, full: bool) -> nemo_app::DoctorReport {
    // Un dossier vide peut être une destination choisie avant `nemo init`.
    // En revanche, des métadonnées internes sans configuration racine indiquent
    // un vault incomplet ou une restauration interrompue : ne pas le banaliser.
    for marker in [".nemo", ".nemo-restore-in-progress"] {
        let marker_path = path.join(marker);
        match std::fs::symlink_metadata(&marker_path) {
            Ok(_) => {
                return report_with_vault_check(
                    full,
                    nemo_app::CheckStatus::Error,
                    "vault",
                    format!(
                        "vault incomplet : {} existe mais nemo-vault.toml est absent",
                        marker_path.readable()
                    ),
                );
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return report_with_vault_check(
                    full,
                    nemo_app::CheckStatus::Error,
                    "vault",
                    format!("impossible d'inspecter {} : {error}", marker_path.readable()),
                );
            }
        }
    }

    report_with_vault_check(
        full,
        nemo_app::CheckStatus::NotConfigured,
        "vault",
        uninitialized_vault_detail(path),
    )
}

fn uninitialized_vault_detail(path: &Path) -> String {
    let shown = path.readable();
    format!(
        "aucun vault Nemo initialisé à {shown}. Exécute `{}` ou `{}`.",
        crate::cli::hints::setup_vault(&shown),
        crate::cli::hints::init(&shown, None)
    )
}

fn report_with_vault_check(
    full: bool,
    status: nemo_app::CheckStatus,
    name: &str,
    detail: String,
) -> nemo_app::DoctorReport {
    let mut checks = vec![
        nemo_app::DoctorCheck {
            name: "nemo".to_owned(),
            status: nemo_app::CheckStatus::Ok,
            detail: format!("version {}", env!("CARGO_PKG_VERSION")),
        },
        nemo_app::DoctorCheck { name: name.to_owned(), status, detail },
    ];
    if full {
        checks.push(nemo_app::DoctorCheck {
            name: "full_mode".to_owned(),
            status: nemo_app::CheckStatus::Ok,
            detail: "aucun benchmark ou traitement lourd n'est lancé implicitement".to_owned(),
        });
    }
    nemo_app::DoctorReport { version: env!("CARGO_PKG_VERSION").to_owned(), full, checks }
}
