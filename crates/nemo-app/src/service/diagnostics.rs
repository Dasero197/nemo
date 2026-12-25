//! Diagnostics de l'environnement et du vault.

use super::*;
use nemo_fs::ReadablePath;

impl NemoApp {
    /// Restes d'un arrêt brutal (copies d'originaux interrompues, dossiers de travail
    /// orphelins). L'ouverture du vault retire ceux dont l'auteur est mort ; le contrôle
    /// dit ce qui a été retiré et ce qui reste.
    fn crash_leftovers_check(&self) -> DoctorCheck {
        let vault = self.vault.crash_leftover_inventory();
        let user = nemo_config::user_leftover_inventory();
        let remaining = nemo_fs::scratch::SweepReport {
            removed: vault.removed + user.removed,
            bytes: vault.bytes.saturating_add(user.bytes),
            kept: vault.kept + user.kept,
        };
        let vault_swept = self.swept_crash_leftovers;
        let user_swept = nemo_config::swept_user_leftovers();
        let swept = nemo_fs::scratch::SweepReport {
            removed: vault_swept.removed + user_swept.removed,
            bytes: vault_swept.bytes.saturating_add(user_swept.bytes),
            kept: vault_swept.kept + user_swept.kept,
        };
        let store_workdirs = nemo_config::user_store_workdirs_inventory();
        let store_note = if store_workdirs.count > 0 {
            format!(
                " ; {} dossier(s) de travail dans le magasin de ressources ({}) : vérifie avec `nemo deps verify` ou relance l'installation/suppression concernée",
                store_workdirs.count,
                nemo_core::format_size_bytes(store_workdirs.bytes),
            )
        } else {
            String::new()
        };
        if remaining.removed > 0 {
            return DoctorCheck {
                name: "crash_leftovers".to_owned(),
                status: CheckStatus::Warning,
                detail: format!(
                    "{} reste(s) d'un arrêt brutal ({}) n'ont pas pu être retirés ; la prochaine commande réessaiera (relance `nemo doctor`) ; sinon supprime à la main les fichiers `.nemo-*.partial` du vault et des dossiers de Nemo, et les dossiers de `.nemo/work`{store_note}",
                    remaining.removed,
                    nemo_core::format_size_bytes(remaining.bytes)
                ),
            };
        }
        if store_workdirs.count > 0 {
            return DoctorCheck {
                name: "crash_leftovers".to_owned(),
                status: CheckStatus::Warning,
                detail: format!(
                    "aucun reste `.nemo-*.partial` ni dossier de `.nemo/work`{}",
                    store_note
                ),
            };
        }
        if swept.removed > 0 {
            return ok_check(
                "crash_leftovers",
                format!(
                    "{} reste(s) d'un arrêt brutal retiré(s) au lancement de la commande ({} libérés)",
                    swept.removed,
                    nemo_core::format_size_bytes(swept.bytes)
                ),
            );
        }
        ok_check(
            "crash_leftovers",
            "aucun reste d'un arrêt brutal dans le vault ni dans les dossiers de Nemo",
        )
    }

    /// Contrôles du contenu du vault réservés à `doctor --full` : l'empreinte de chaque
    /// original actif (lecture complète des fichiers) et les dossiers de ressource que la
    /// base ne connaît pas (base remplacée par une copie plus ancienne).
    fn vault_files_checks(&self) -> Vec<DoctorCheck> {
        let mut checks = Vec::new();
        let active = match self.repository.list_materials(None) {
            Ok(materials) => materials,
            Err(error) => {
                checks.push(error_check("vault_originals", error.to_string()));
                return checks;
            }
        };
        let mut changed: Vec<String> = Vec::new();
        let mut unreadable: Vec<String> = Vec::new();
        for material in &active {
            let Ok(path) = self.vault.resolve_relative(&material.stored_path) else {
                continue;
            };
            match std::fs::symlink_metadata(&path) {
                Ok(metadata) if metadata.is_file() => match Vault::fingerprint_file(&path) {
                    Ok(fingerprint) => {
                        if fingerprint.sha256 != material.sha256
                            || fingerprint.size_bytes != material.size_bytes
                        {
                            changed.push(material.id.short_ref());
                        }
                    }
                    Err(_) => unreadable.push(material.id.short_ref()),
                },
                // Absent ou pas un fichier ordinaire : déjà signalé par `material_originals`.
                _ => {}
            }
        }
        if changed.is_empty() && unreadable.is_empty() {
            checks.push(ok_check(
                "vault_originals",
                "l'empreinte de chaque original actif correspond à celle de son import",
            ));
        }
        if !changed.is_empty() {
            checks.push(DoctorCheck {
                name: "vault_originals".to_owned(),
                status: CheckStatus::Warning,
                detail: format!(
                    "{} original(aux) modifié(s) depuis l'import ({}) ; si tu les as modifiés volontairement, accepte-les avec `nemo doc refresh <référence>` ; sinon restaure-les depuis une sauvegarde (`nemo backup list`, puis `nemo restore <sauvegarde> --to <dossier>`)",
                    changed.len(),
                    changed.join(", ")
                ),
            });
        }
        if !unreadable.is_empty() {
            checks.push(DoctorCheck {
                name: "vault_originals".to_owned(),
                status: CheckStatus::Warning,
                detail: format!(
                    "{} original(aux) illisible(s) ({}) ; vérifie les droits du fichier, ou restaure-le depuis une sauvegarde (`nemo backup list`, puis `nemo restore <sauvegarde> --to <dossier>`)",
                    unreadable.len(),
                    unreadable.join(", ")
                ),
            });
        }
        checks.push(self.orphan_material_folders_check(&active));
        checks
    }

    /// Dossiers `materials/<id>` dont aucune ressource (active ou retirée) de la base ne
    /// porte l'identifiant : signe d'une base remplacée par une copie plus ancienne.
    fn orphan_material_folders_check(&self, active: &[Material]) -> DoctorCheck {
        let archived = match self.repository.list_archived_materials(None, None) {
            Ok(archived) => archived,
            Err(error) => return error_check("vault_orphan_folders", error.to_string()),
        };
        let known: std::collections::HashSet<String> =
            active.iter().chain(archived.iter()).map(|material| material.id.to_string()).collect();
        let orphans: Vec<String> = self
            .vault
            .material_directories()
            .iter()
            .filter_map(|directory| directory.file_name()?.to_str().map(str::to_owned))
            .filter(|name| !known.contains(name))
            .collect();
        if orphans.is_empty() {
            return ok_check(
                "vault_orphan_folders",
                "tous les dossiers de ressources du vault sont connus de la base",
            );
        }
        let shown = orphans.iter().take(5).cloned().collect::<Vec<_>>().join(", ");
        let more = if orphans.len() > 5 { ", …" } else { "" };
        DoctorCheck {
            name: "vault_orphan_folders".to_owned(),
            status: CheckStatus::Warning,
            detail: format!(
                "{} dossier(s) de ressource absent(s) de la base ({shown}{more}) : la base a peut-être été remplacée par une copie plus ancienne, ou un import est en cours ; restaure la base depuis une sauvegarde (`nemo backup list`, puis `nemo restore <sauvegarde> --to <dossier>`) ou, si ces fichiers ne servent plus, supprime ces dossiers à la main",
                orphans.len()
            ),
        }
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
                detail: self.vault.display_root().readable(),
            },
        ];
        match self.vault.writable_probe() {
            Ok(()) => checks.push(ok_check("vault_writable", "écriture dans .nemo possible")),
            Err(error) => checks.push(error_check("vault_writable", error.to_string())),
        }
        match self.vault.available_space_bytes() {
            Ok(bytes) => checks.push(ok_check(
                "disk_space",
                format!(
                    "{} disponibles sur le volume du vault",
                    nemo_core::format_size_bytes(bytes)
                ),
            )),
            Err(error) => checks.push(DoctorCheck {
                name: "disk_space".to_owned(),
                status: CheckStatus::Warning,
                detail: format!("espace disponible non vérifié : {error}"),
            }),
        }
        checks.push(vault_privacy_check(self.vault.root()));
        let orphans = self.vault.audio_scratch_inventory(super::audio::legacy_scratch_min_age());
        if let Err((directory, error)) = self.vault.work_directories_probe() {
            checks.push(DoctorCheck {
                name: "audio_scratch".to_owned(),
                status: CheckStatus::Error,
                detail: format!(
                    "le dossier de travail {} n'est pas utilisable ({}) ; rends-le accessible en écriture à ton compte (`chmod -R u+rwX <dossier>`), puis relance `nemo doctor`",
                    directory.readable(),
                    nemo_fs::io_cause(&error)
                ),
            });
        } else if orphans.removed == 0 {
            checks.push(ok_check("audio_scratch", "aucun dossier de travail audio orphelin"));
        } else {
            checks.push(DoctorCheck {
                name: "audio_scratch".to_owned(),
                status: CheckStatus::Warning,
                detail: format!(
                    "{} dossier(s) de travail audio orphelin(s) ({}) ; ils sont retirés automatiquement par une prochaine commande, dès qu'ils sont assez anciens pour ne plus appartenir à une exécution en cours",
                    orphans.removed, nemo_core::format_size_bytes(orphans.bytes)
                ),
            });
        }
        checks.push(self.crash_leftovers_check());
        match self.store.integrity_check() {
            Ok(value) if value.eq_ignore_ascii_case("ok") => checks.push(ok_check(
                "sqlite_integrity",
                "aucune anomalie détectée (contrôle d'intégrité SQLite)",
            )),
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
                let mut withheld = 0usize;
                for material in &materials {
                    if material.original_removed {
                        withheld = withheld.saturating_add(1);
                        continue;
                    }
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
                if missing.is_empty() && unsafe_paths.is_empty() && withheld > 0 {
                    checks.push(ok_check(
                        "material_originals",
                        format!("tous les originaux attendus sont présents ; {withheld} original(aux) retiré(s) volontairement"),
                    ));
                } else if missing.is_empty() {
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
                            "{} document(s) actif(s) sans original sur le disque ({}) ; restaure-les depuis une sauvegarde (`nemo backup list`, puis `nemo restore <sauvegarde> --to <dossier>`), ou retire chacun avec `nemo doc remove <référence> --yes` puis réimporte-le si besoin",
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
            checks.extend(self.vault_files_checks());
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
        .map(|entry| format!("{} ({:03o})", entry.path.readable(), entry.mode))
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
    format!("'{}'", path.readable().replace('\'', "'\\''"))
}
