//! Diagnostics de l'environnement et du vault.

use super::*;

impl NemoApp {
    /// Restes d'un arrêt brutal (copies d'originaux interrompues, dossiers de travail
    /// orphelins). L'ouverture du vault retire ceux dont l'auteur est mort ; le contrôle
    /// dit ce qui a été retiré et ce qui reste.
    fn crash_leftovers_check(&self) -> DoctorCheck {
        let remaining = self.vault.crash_leftover_inventory();
        let swept = self.swept_crash_leftovers;
        if remaining.removed > 0 {
            return DoctorCheck {
                name: "crash_leftovers".to_owned(),
                status: CheckStatus::Warning,
                detail: format!(
                    "{} reste(s) d'un arrêt brutal ({} octets) n'ont pas pu être retirés ; la prochaine commande réessaiera (relance `nemo doctor`) ; sinon supprime à la main les fichiers `.nemo-*.partial` sous academic-years et les dossiers de `.nemo/work`",
                    remaining.removed, remaining.bytes
                ),
            };
        }
        if swept.removed > 0 {
            return ok_check(
                "crash_leftovers",
                format!(
                    "{} reste(s) d'un arrêt brutal retiré(s) à l'ouverture du vault ({} octets libérés)",
                    swept.removed, swept.bytes
                ),
            );
        }
        ok_check("crash_leftovers", "aucun reste d'un arrêt brutal")
    }

    /// Diagnostics internes du vault et de l'application.
    /// Les dépendances système sont ajoutées par l'orchestrateur CLI depuis `nemo-deps`.
    pub fn doctor(&self, full: bool) -> DoctorReport {
        let mut checks = vec![
            DoctorCheck {
                name: "nemo".to_owned(),
                status: CheckStatus::Ok,
                detail: format!("version {}", env!("CARGO_PKG_VERSION")),
            },
            DoctorCheck {
                name: "vault".to_owned(),
                status: CheckStatus::Ok,
                detail: self.vault.root().display().to_string(),
            },
        ];
        match self.vault.writable_probe() {
            Ok(()) => checks.push(ok_check("vault_writable", "écriture dans .nemo possible")),
            Err(error) => checks.push(error_check("vault_writable", error.to_string())),
        }
        match self.vault.available_space_bytes() {
            Ok(bytes) => checks.push(ok_check(
                "disk_space",
                format!("{bytes} octets disponibles sur le volume du vault"),
            )),
            Err(error) => checks.push(DoctorCheck {
                name: "disk_space".to_owned(),
                status: CheckStatus::Warning,
                detail: format!("espace disponible non vérifié : {error}"),
            }),
        }
        checks.push(vault_privacy_check(self.vault.root()));
        let orphans = self.vault.audio_scratch_inventory(super::audio::legacy_scratch_min_age());
        if orphans.removed == 0 {
            checks.push(ok_check("audio_scratch", "aucun dossier de travail audio orphelin"));
        } else {
            checks.push(DoctorCheck {
                name: "audio_scratch".to_owned(),
                status: CheckStatus::Warning,
                detail: format!(
                    "{} dossier(s) de travail audio orphelin(s) ({} octets) ; ils sont retirés à la prochaine normalisation (`nemo audio normalize`)",
                    orphans.removed, orphans.bytes
                ),
            });
        }
        checks.push(self.crash_leftovers_check());
        match self.store.integrity_check() {
            Ok(value) if value.eq_ignore_ascii_case("ok") => {
                checks.push(ok_check("sqlite_integrity", "PRAGMA integrity_check: ok"))
            }
            Ok(value) => checks.push(error_check("sqlite_integrity", value)),
            Err(error) => checks.push(error_check("sqlite_integrity", error.to_string())),
        }
        match self.store.foreign_key_violations() {
            Ok(0) => checks.push(ok_check("sqlite_foreign_keys", "aucune violation")),
            Ok(count) => checks.push(error_check(
                "sqlite_foreign_keys",
                format!("{count} violation(s) détectée(s)"),
            )),
            Err(error) => checks.push(error_check("sqlite_foreign_keys", error.to_string())),
        }
        match self.repository.list_materials(None) {
            Ok(materials) => {
                let mut missing: Vec<String> = Vec::new();
                let mut unsafe_paths: Vec<String> = Vec::new();
                for material in &materials {
                    match self.vault.resolve_relative(&material.stored_path) {
                        Ok(path) => {
                            if std::fs::symlink_metadata(path).is_err() {
                                missing.push(material.id.short_ref());
                            }
                        }
                        Err(_) => unsafe_paths.push(material.id.short_ref()),
                    }
                }
                if !unsafe_paths.is_empty() {
                    checks.push(DoctorCheck {
                        name: "material_originals".to_owned(),
                        status: CheckStatus::Warning,
                        detail: format!(
                            "{} document(s) actif(s) dont le chemin de l'original est un lien symbolique ou sort du vault ({}) ; supprime ce lien à la main, puis remets l'original en place ou retire le document avec `nemo doc remove <référence> --yes`",
                            unsafe_paths.len(),
                            unsafe_paths.join(", ")
                        ),
                    });
                }
                if missing.is_empty() {
                    if unsafe_paths.is_empty() {
                        checks.push(ok_check(
                            "material_originals",
                            "tous les originaux des documents actifs sont présents",
                        ));
                    }
                } else {
                    checks.push(DoctorCheck {
                        name: "material_originals".to_owned(),
                        status: CheckStatus::Warning,
                        detail: format!(
                            "{} document(s) actif(s) sans original sur le disque ({}) ; retire chacun avec `nemo doc remove <référence> --yes`, puis réimporte-le si besoin",
                            missing.len(),
                            missing.join(", ")
                        ),
                    });
                }
            }
            Err(error) => checks.push(error_check("material_originals", error.to_string())),
        }
        match self.store.fts5_available() {
            Ok(true) => checks.push(ok_check("sqlite_fts5", "FTS5 disponible")),
            Ok(false) => checks.push(error_check("sqlite_fts5", "FTS5 indisponible")),
            Err(error) => checks.push(error_check("sqlite_fts5", error.to_string())),
        }
        match self.store.migration_version() {
            Ok(version) => checks
                .push(ok_check("sqlite_migrations", format!("migration courante : {version}"))),
            Err(error) => checks.push(error_check("sqlite_migrations", error.to_string())),
        }
        if full {
            checks.push(ok_check(
                "full_mode",
                "aucun benchmark ou traitement lourd n'est lancé implicitement",
            ));
        }
        DoctorReport { version: env!("CARGO_PKG_VERSION").to_owned(), full, checks }
    }

    /// Cas d'usage typé des diagnostics du vault et de l'environnement.
    #[tracing::instrument(skip_all, fields(operation = "diagnostics.doctor"))]
    pub fn doctor_use_case(&self, input: &crate::DoctorInput) -> ApplicationResult<DoctorReport> {
        ApplicationResult::ok(self.doctor(input.full))
    }
}

/// Nombre maximal d'éléments examinés pour les droits du vault : un très gros
/// vault ne fait pas durer `nemo doctor`, et la vérification partielle est dite.
const PRIVACY_SCAN_LIMIT: usize = 200_000;

/// Nombre d'exemples cités dans le message.
const PRIVACY_SAMPLE: usize = 3;

/// Signale un vault dont des dossiers ou fichiers sont accessibles par le groupe
/// ou d'autres comptes (créé par une version qui suivait l'umask). Rien n'est
/// modifié : la commande qui corrige est nommée. Sous Windows, les droits sont
/// hérités du profil de l'utilisateur et il n'y a rien à vérifier.
fn vault_privacy_check(root: &Path) -> DoctorCheck {
    if !cfg!(unix) {
        return ok_check("vault_privacy", "droits hérités du profil de l'utilisateur (Windows)");
    }
    let exposure = nemo_fs::find_exposed(root, PRIVACY_SCAN_LIMIT, PRIVACY_SAMPLE);
    let partial = if exposure.complete {
        String::new()
    } else {
        format!(
            " ; vérification partielle : seuls les {} premiers éléments ont été examinés",
            exposure.examined
        )
    };
    if exposure.exposed == 0 {
        return ok_check(
            "vault_privacy",
            format!("dossiers et fichiers du vault réservés à ton compte{partial}"),
        );
    }
    let examples = exposure
        .samples
        .iter()
        .map(|entry| format!("{} ({:03o})", entry.path.display(), entry.mode))
        .collect::<Vec<_>>()
        .join(", ");
    DoctorCheck {
        name: "vault_privacy".to_owned(),
        status: CheckStatus::Warning,
        detail: format!(
            "{} élément(s) du vault lisibles par d'autres comptes, par exemple {examples}{partial} ; réserve-les à ton compte avec `chmod -R go-rwx {}`",
            exposure.exposed,
            shell_quote(root),
        ),
    }
}

/// Protège un chemin pour le shell : apostrophes simples, doublées au besoin.
fn shell_quote(path: &Path) -> String {
    format!("'{}'", path.display().to_string().replace('\'', "'\\''"))
}
