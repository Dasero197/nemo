//! Vues de la restauration, du diagnostic, du contexte et des sauvegardes.

use super::*;
use nemo_fs::ReadablePath;

/// Signale les documents actifs dont l'original manquait déjà dans le vault d'origine.
fn add_missing_originals_notice(model: &mut PresentationModel, missing: &[String]) {
    if missing.is_empty() {
        return;
    }
    model.add_paragraph(format!(
        "Attention : {} document(s) actif(s) n'avaient déjà plus leur original dans le vault (chemins : {}). La copie reproduit cet état ; `nemo doctor` donne la référence de chaque document concerné : retire-le avec `nemo doc remove <référence> --yes` ou remets son fichier en place.",
        missing.len(),
        missing.join(", ")
    ));
}

pub(crate) fn emit_restore_report(
    json: bool,
    report: &nemo_app::BackupRestoreReport,
) -> Result<()> {
    let title = if report.dry_run {
        "Prévalidation de restauration réussie"
    } else {
        "Restauration terminée"
    };
    let mut model = presentation_from_data(title, report)?
        .with_badge(PresentationBadge::success(if report.dry_run { "DRY-RUN" } else { "OK" }));
    let mut kv = KeyValueGroup::new();
    kv.add("Sauvegarde", short_or_full(&report.backup_id))
        .add("Destination", report.destination.readable())
        .add(
            "Fichiers",
            format!("{} · {}", report.files_count, format_size_bytes(report.total_bytes)),
        )
        .add("Médias", if report.media_included { "inclus" } else { "exclus" })
        .add(
            "SQLite",
            format!(
                "migrations jusqu'à {} · {} document(s) FTS5 {}",
                report.database_migration_version,
                report.search_documents_reindexed,
                if report.dry_run { "reconstruisible(s)" } else { "reconstruits" }
            ),
        );
    model.add_key_values(kv);
    add_missing_originals_notice(&mut model, &report.missing_originals);
    if report.dry_run {
        model.add_paragraph("Aucun fichier n'a été restauré ; la destination n'a pas été créée.");
    }
    emit_presentation(json, &model)
}

/// Libellé français d'une vérification de `doctor`. L'identifiant technique
/// (`vault_writable`…) reste dans `--json` ; un identifiant inconnu s'affiche tel quel.
pub(crate) fn doctor_check_label(name: &str) -> String {
    if let Some(resource) = nemo_deps::ResourceId::parse(name) {
        return resource.display_name().to_owned();
    }
    let fixed = match name {
        "nemo" => "Version de Nemo",
        "vault" => "Vault",
        "vault_configuration" => "Configuration du vault",
        "vault_writable" => "Écriture dans le vault",
        "vault_privacy" => "Confidentialité du vault",
        "vault_originals" => "Originaux du vault",
        "vault_orphan_folders" => "Dossiers de documents orphelins",
        "material_originals" => "Originaux des documents",
        "disk_space" => "Espace disque",
        "audio_scratch" => "Dossiers de travail audio",
        "crash_leftovers" => "Restes d'un arrêt brutal",
        "sqlite_integrity" => "Intégrité de la base",
        "sqlite_foreign_keys" => "Liens entre les tables de la base",
        "sqlite_fts5" => "Recherche plein texte (FTS5)",
        "sqlite_migrations" => "Version de la base",
        "full_mode" => "Mode complet",
        "user_defaults" => "Préférences",
        "dependency_target" => "Plateforme des dépendances",
        "dependency_plan" => "Plan des dépendances",
        "tesseract_languages" => "Langues OCR",
        "asr_engine" => "Moteur de transcription",
        "asr_default_model" => "Modèle de transcription par défaut",
        "asr_transcribe_set" | "asr_transcribe_sets" => "Profil technique par défaut",
        "asr_remote_profile" => "Profil de transcription distante",
        "voice_enhancement" => "Débruiteur audio",
        "ai_providers" => "Fournisseurs IA",
        "ai_defaults" => "Profils IA par défaut",
        "ai_credential_bindings" => "Liaisons des clés IA",
        _ => "",
    };
    if !fixed.is_empty() {
        return fixed.to_owned();
    }
    for (prefix, label) in [
        ("voice_enhancement_", "Débruiteur audio"),
        ("asr_auxiliary_", "Composant de transcription"),
        ("ai_connection_", "Connexion IA"),
        ("ai_profile_", "Profil IA"),
    ] {
        if let Some(rest) = name.strip_prefix(prefix) {
            return format!("{label} {rest}");
        }
    }
    name.to_owned()
}

pub(crate) fn emit_doctor_report(json: bool, report: &nemo_app::DoctorReport) -> Result<()> {
    let mut model = presentation_from_data(
        format!("Nemo {} — doctor {}", report.version, if report.full { "--full" } else { "" })
            .trim_end()
            .to_owned(),
        report,
    )?
    .with_badge(if report.has_errors() {
        PresentationBadge::error("ERREURS")
    } else {
        PresentationBadge::success("OK")
    });

    let mut table =
        PresentationTable::new(["État", "Vérification", "Détail"]).with_status_columns([0]);
    for check in &report.checks {
        let marker = match check.status {
            nemo_app::CheckStatus::Ok => "OK",
            nemo_app::CheckStatus::NotConfigured => "INFO",
            nemo_app::CheckStatus::OptionalMissing => "OPTIONNEL",
            nemo_app::CheckStatus::Warning => "ATTENTION",
            nemo_app::CheckStatus::Error => "ERREUR",
        };
        table.add_row([marker.to_owned(), doctor_check_label(&check.name), check.detail.clone()]);
    }
    model.add_table(table);
    emit_presentation(json, &model)
}

pub(crate) fn emit_context_show(
    json: bool,
    today: &nemo_app::TodaySummary,
    course: Option<&nemo_domain::Course>,
) -> Result<()> {
    let data = if let Some(course) = course {
        serde_json::json!({
            "date": today.date,
            "context": today.current_context,
            "active_year": today.active_year,
            "course": course
        })
    } else {
        serde_json::to_value(today)?
    };
    let mut model = presentation_from_data("Contexte courant", &data)?;
    model.add_key_values(context_key_values(today, course));
    model.add_paragraph(
        "Utilise `nemo context use <référence>` pour changer le contexte ou `nemo context clear` pour l'effacer.",
    );
    emit_presentation(json, &model)
}

/// Contexte après `context set|use|clear` : ce qui vient de changer, puis le contexte courant
/// nommé. `data` reste le document `--json` de la commande.
pub(crate) fn emit_context_changed(
    json: bool,
    title: &str,
    sentence: &str,
    today: &nemo_app::TodaySummary,
    data: &serde_json::Value,
) -> Result<()> {
    let mut model = presentation_from_data(title, data)?;
    model.add_paragraph(sentence);
    model.add_key_values(context_key_values(today, None));
    emit_presentation(json, &model)
}

/// `nemo today` : la date, le contexte courant et les dernières séances déjà tenues.
pub(crate) fn emit_today(json: bool, today: &nemo_app::TodaySummary) -> Result<()> {
    let mut model = presentation_from_data("Aujourd'hui", today)?;
    model.add_key_values(context_key_values(today, None));
    if today.recent_sessions.is_empty() {
        model.add_paragraph("Aucune séance passée ; crée-en une avec `nemo session new`.");
    } else {
        model.add_heading("Séances récentes");
        let mut table =
            PresentationTable::new(["Réf.", "Date", "Titre", "État"]).with_status_columns([3]);
        for session in &today.recent_sessions {
            table.add_row([
                session.id.short_ref(),
                session.session_date.to_string(),
                session.title.clone(),
                session.status.label().to_owned(),
            ]);
        }
        model.add_table(table);
    }
    emit_presentation(json, &model)
}

fn context_key_values(
    today: &nemo_app::TodaySummary,
    course: Option<&nemo_domain::Course>,
) -> KeyValueGroup {
    let context = &today.current_context;
    let mut kv = KeyValueGroup::new();
    kv.add("Date", today.date.to_string())
        .add(
            "Année",
            context_entry(
                today.active_year.as_deref(),
                None,
                today.active_year_id.map(|id| id.short_ref()),
            ),
        )
        .add(
            "Cours",
            context_entry(
                today.current_course.as_deref(),
                today.current_course_slug.as_deref(),
                context.course_id.map(|id| id.short_ref()),
            ),
        )
        .add(
            "Séance",
            context_entry(
                today.current_session.as_deref(),
                None,
                context.session_id.map(|id| id.short_ref()),
            ),
        );
    if let Some(course) = course {
        kv.add(
            "Cours filtré",
            context_entry(Some(&course.name), Some(&course.slug), Some(course.id.short_ref())),
        );
    }
    kv
}

/// `Nom (slug … · id …)` : le nom pour lire, le slug et l'identifiant court pour
/// les réutiliser comme références explicites.
fn context_entry(name: Option<&str>, slug: Option<&str>, short_id: Option<String>) -> String {
    let Some(name) = name else {
        return short_id.map_or_else(|| "—".to_owned(), |id| format!("— (id {id})"));
    };
    let mut details = Vec::new();
    if let Some(slug) = slug.filter(|slug| *slug != name) {
        details.push(format!("slug {slug}"));
    }
    if let Some(id) = short_id {
        details.push(format!("id {id}"));
    }
    if details.is_empty() { name.to_owned() } else { format!("{name} ({})", details.join(" · ")) }
}

pub(crate) fn emit_backups_list(json: bool, backups: &[nemo_app::BackupListEntry]) -> Result<()> {
    let mut model = presentation_from_data("Sauvegardes locales", backups)?;
    if backups.is_empty() {
        model.add_paragraph("Aucune sauvegarde dans ce vault.");
        return emit_presentation(json, &model);
    }

    model.add_paragraph("Le contenu n'est pas intégralement vérifié par cette liste.");
    let mut table =
        PresentationTable::new(["Réf.", "Créée le", "Fichiers", "Taille", "Médias", "Manifest"])
            .with_status_columns([5]);
    let mut issues = Vec::new();
    for backup in backups {
        let status = match backup.manifest_status {
            nemo_app::BackupManifestStatus::Valid => "À vérifier",
            nemo_app::BackupManifestStatus::Invalid => "Invalide",
            nemo_app::BackupManifestStatus::Unsafe => "Dangereux",
        };
        let created_at = backup
            .created_at
            .map(|value| format_instant(&value))
            .unwrap_or_else(|| "date inconnue".to_owned());
        let files =
            backup.files_count.map(|value| value.to_string()).unwrap_or_else(|| "?".to_owned());
        let bytes = backup.total_bytes.map(format_size_bytes).unwrap_or_else(|| "?".to_owned());
        let media = match backup.media_included {
            Some(true) => "médias inclus",
            Some(false) => "médias exclus",
            None => "médias inconnus",
        };
        let reference = short_or_full(&backup.backup_id);
        table.add_row([
            reference.clone(),
            created_at,
            files,
            bytes,
            media.to_owned(),
            status.to_owned(),
        ]);
        if let Some(issue) = &backup.issue {
            issues.push(format!("{reference} : {issue}"));
        }
    }
    model.add_table(table);
    if !issues.is_empty() {
        model.add_list(PresentationList::bullet(issues));
    }
    model.add_paragraph("Pour contrôler les empreintes : `nemo backup verify <BACKUP_REF>`");
    emit_presentation(json, &model)
}

pub(crate) fn emit_backup_verification(
    json: bool,
    verification: &nemo_app::BackupVerification,
) -> Result<()> {
    let mut model = presentation_from_data("Intégrité de la sauvegarde vérifiée", verification)?
        .with_badge(PresentationBadge::success("OK"));
    let mut kv = KeyValueGroup::new();
    kv.add("Référence", short_or_full(&verification.backup_id))
        .add(
            "Fichiers contrôlés",
            format!(
                "{} · {}",
                verification.files_checked,
                format_size_bytes(verification.total_bytes)
            ),
        )
        .add("Base SQLite", "présente");
    model.add_key_values(kv);
    add_missing_originals_notice(&mut model, &verification.missing_originals);
    emit_presentation(json, &model)
}

pub(crate) fn emit_backup_created(
    json: bool,
    summary: &nemo_app::BackupSummary,
    verification: Option<&nemo_app::BackupVerification>,
) -> Result<()> {
    let data = serde_json::json!({
        "backup": summary,
        "verification": verification,
    });
    let mut model = presentation_from_data("Sauvegarde créée", &data)?
        .with_badge(PresentationBadge::success("OK"));
    let mut kv = KeyValueGroup::new();
    kv.add("Fichier", summary.path.readable())
        .add("Identifiant", short_or_full(&summary.backup_id))
        .add(
            "Fichiers",
            format!("{} · {}", summary.files_count, format_size_bytes(summary.total_bytes)),
        )
        .add(
            "Médias",
            if summary.media_included {
                "inclus (comportement par défaut)".to_owned()
            } else {
                format!("{} fichier(s) exclus", summary.excluded_media_count)
            },
        )
        .add("Originaux confidentiels exclus", summary.excluded_sensitive_count.to_string());
    if let Some(verification) = verification {
        kv.add(
            "Vérification",
            format!("OK · {} fichier(s) contrôlé(s)", verification.files_checked),
        );
    }
    model.add_key_values(kv);
    add_missing_originals_notice(&mut model, &summary.missing_originals);
    emit_presentation(json, &model)
}

#[cfg(test)]
mod tests {
    use super::doctor_check_label;

    #[test]
    fn doctor_checks_are_labelled_in_french() {
        for (id, label) in [
            ("vault_writable", "Écriture dans le vault"),
            ("disk_space", "Espace disque"),
            ("sqlite_integrity", "Intégrité de la base"),
            ("nemo_faster_whisper_worker", "worker faster-whisper Nemo"),
            ("audio_scratch", "Dossiers de travail audio"),
            ("ai_profile_local", "Profil IA local"),
            ("inconnu_demain", "inconnu_demain"),
        ] {
            assert_eq!(doctor_check_label(id), label);
        }
    }
}
