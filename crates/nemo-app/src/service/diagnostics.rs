//! Diagnostics de l'environnement et du vault.

use super::*;

impl NemoApp {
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
