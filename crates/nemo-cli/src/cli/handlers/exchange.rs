//! Présentation des commandes d'échange `nemo export` et `nemo import`.
use super::*;

fn counts_line(counts: &BTreeMap<String, u64>) -> String {
    let parts = counts
        .iter()
        .filter(|(_, count)| **count > 0)
        .map(|(entity, count)| format!("{count} {}", entity_label(entity)))
        .collect::<Vec<_>>();
    if parts.is_empty() { "aucun".to_owned() } else { parts.join(" · ") }
}

fn entity_label(entity: &str) -> &str {
    match entity {
        "academic_year" => "année(s)",
        "course" => "cours",
        "session" => "séance(s)",
        "material" => "document(s)",
        "session_material" => "lien(s) séance-document",
        "processing_job" => "traitement(s)",
        "processing_run" => "exécution(s)",
        "topic" => "notion(s)",
        "topic_relation" => "relation(s) de notions",
        "session_topic" | "material_topic" | "question_topic" => "rattachement(s) de notions",
        "question" => "question(s)",
        "question_version" => "version(s) de question",
        "question_option" => "option(s)",
        "question_evidence" => "preuve(s)",
        "search_document" => "entrée(s) d'index",
        other => other,
    }
}

pub(crate) fn emit_documents_export_report(
    json: bool,
    report: &nemo_app::ExportDocumentsReport,
) -> Result<()> {
    let mut model = presentation_from_data("Documents exportés", report)?
        .with_badge(PresentationBadge::success("OK"));
    let mut kv = KeyValueGroup::new();
    kv.add(
        match report.format {
            nemo_app::DocumentsExportFormat::Zip => "Archive",
            nemo_app::DocumentsExportFormat::Folder => "Dossier",
        },
        report.path.clone(),
    )
    .add("Contenu", format!("{} « {} »", report.scope.label(), report.label))
    .add(
        "Documents",
        if report.files == report.documents {
            report.documents.to_string()
        } else {
            format!(
                "{} ({} : un document lié à plusieurs séances figure dans chacune)",
                report.documents,
                count_noun(report.files as u64, "fichier", "fichiers")
            )
        },
    )
    .add("Taille", nemo_app::human_bytes(report.total_bytes));
    if report.withheld_sensitive > 0 {
        model.add_paragraph(format!(
            "{} original(aux) confidentiel(s) ont été remplacés par un fichier explicatif. Ajoute `--include-sensitive` pour les inclure.",
            report.withheld_sensitive
        ));
    }
    model.add_key_values(kv);
    for (folder, names) in nemo_app::documents_by_folder(&report.entries) {
        model.add_heading(folder);
        model.add_list(PresentationList::bullet(names));
    }
    model.add_paragraph(
        "Seuls les documents sources sont exportés, sous leur nom d'origine ; pour transférer un cours vers un autre vault, utilise le format pack.",
    );
    emit_presentation(json, &model)
}

pub(crate) fn emit_export_report(json: bool, report: &nemo_app::ExportPackageReport) -> Result<()> {
    let mut model = presentation_from_data("Package exporté", report)?
        .with_badge(PresentationBadge::success("OK"));
    let mut kv = KeyValueGroup::new();
    kv.add("Fichier", report.path.clone())
        .add("Contenu", format!("{} « {} »", report.scope.label(), report.label))
        .add("Enregistrements", counts_line(&report.records))
        .add("Fichiers", report.files.to_string())
        .add("Originaux confidentiels retirés", report.withheld_sensitive.to_string())
        .add(
            "Taille",
            format!(
                "{} → {} ({} %, compression {})",
                nemo_app::human_bytes(report.uncompressed_bytes),
                nemo_app::human_bytes(report.compressed_bytes),
                report.size_percent,
                report.compression
            ),
        )
        .add("Identifiant", report.package_id.clone())
        .add(
            "Protection",
            if report.encrypted {
                "chiffré par phrase secrète (age)".to_owned()
            } else {
                "non chiffré".to_owned()
            },
        )
        .add("Code de contrôle", report.check_code.clone());
    model.add_key_values(kv);
    if report.withheld_sensitive > 0 {
        model.add_paragraph(format!(
            "{} original(aux) confidentiel(s) non inclus ; le package marque ces documents comme retirés. Ajoute `--include-sensitive` pour inclure explicitement les originaux.",
            report.withheld_sensitive
        ));
    }
    model.add_paragraph(format!(
        "Transmets le code de contrôle par un autre canal que le fichier (message, oral) ; le destinataire le vérifie avec `{}`.",
        crate::cli::hints::import_expecting(&report.check_code)
    ));
    if report.encrypted {
        model.add_paragraph(
            "La phrase secrète n'est enregistrée nulle part : sans elle, le package est illisible.",
        );
    }
    if !report.exclusions.is_empty() {
        model.add_paragraph(format!(
            "Non exporté : {}.",
            report
                .exclusions
                .iter()
                .map(|id| crate::presentation::vocabulary::exclusion_label(id))
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    emit_presentation(json, &model)
}

/// Lignes de l'arborescence d'un package, indentées par niveau.
fn add_outline_rows(
    table: &mut PresentationTable,
    nodes: &[nemo_app::PackageOutlineNode],
    depth: usize,
) {
    for node in nodes {
        let indent = "  ".repeat(depth);
        table.add_row([
            format!("{indent}{} « {} »", node.kind.label(), node.label),
            node.reference.clone(),
            nemo_app::human_bytes(node.bytes),
        ]);
        add_outline_rows(table, &node.children, depth.saturating_add(1));
    }
}

pub(crate) fn emit_package_inspection(
    json: bool,
    inspection: &nemo_app::PackageInspection,
) -> Result<()> {
    let title = if inspection.verified { "Package vérifié" } else { "Package Nemo" };
    let mut model = presentation_from_data(title, inspection)?;
    if inspection.verified {
        model = model.with_badge(PresentationBadge::success("INTÈGRE"));
    }
    let mut kv = KeyValueGroup::new();
    kv.add(
        "Contenu",
        format!(
            "{} « {} »",
            inspection.scope.label(),
            inspection.label.clone().unwrap_or_else(|| "sans titre".to_owned())
        ),
    )
    .add(
        "Créé le",
        format!("{} par {}", format_instant_text(&inspection.created_at), inspection.created_by),
    )
    .add("Format", format!("nemo-package {}", inspection.format_version))
    .add("Enregistrements", counts_line(&inspection.records))
    .add(
        "Taille",
        format!(
            "{} fichier(s) · {} décompressés · {} sur disque",
            inspection.files,
            nemo_app::human_bytes(inspection.uncompressed_bytes),
            nemo_app::human_bytes(inspection.compressed_bytes)
        ),
    )
    .add("Identifiant", inspection.package_id.clone())
    .add("Protection", if inspection.encrypted { "chiffré" } else { "non chiffré" }.to_owned())
    .add(
        "Code de contrôle",
        if inspection.check_code_confirmed {
            format!("{} (conforme au code annoncé)", inspection.check_code)
        } else {
            inspection.check_code.clone()
        },
    );
    model.add_key_values(kv);
    if !inspection.contents.is_empty() {
        let mut table = PresentationTable::new(["Élément", "Référence", "Taille"]);
        add_outline_rows(&mut table, &inspection.contents, 0);
        model.add_table(table);
        model.add_paragraph(
            "Pour n'importer qu'une partie : `nemo import <package> --only <référence>` (répétable), avec --into-course ou --into-year selon la destination.",
        );
    }
    if !inspection.previous_imports.is_empty() {
        model.add_paragraph(format!(
            "Déjà importé {} fois dans ce vault (dernier import : {}).",
            inspection.previous_imports.len(),
            inspection
                .previous_imports
                .first()
                .map(|import| format_instant_text(&import.imported_at))
                .unwrap_or_default()
        ));
    }
    if !inspection.verified {
        model.add_paragraph(
            "Manifeste et enregistrements lus sans contrôle des fichiers : `nemo import verify` vérifie tout le package.",
        );
    }
    emit_presentation(json, &model)
}

pub(crate) fn emit_import_plan(json: bool, plan: &nemo_app::ImportPlanReport) -> Result<()> {
    let badge = match plan.state.as_str() {
        "applied" => PresentationBadge::success("APPLIQUÉ"),
        "abandoned" => PresentationBadge::warning("ABANDONNÉ"),
        _ if !plan.conflicts.is_empty() => PresentationBadge::warning("CONFLITS"),
        _ => PresentationBadge::info("PLANIFIÉ"),
    };
    let mut model = presentation_from_data("Plan d'import", plan)?.with_badge(badge);
    let mut kv = KeyValueGroup::new();
    kv.add("Plan", short_or_full(&plan.plan_id))
        .add(
            "Package",
            format!(
                "{} « {} »",
                plan.scope.label(),
                plan.label.clone().unwrap_or_else(|| "sans titre".to_owned())
            ),
        )
        .add("Destination", plan.destination.clone());
    if !plan.selection.is_empty() {
        kv.add("Sélection", plan.selection.join(" · "));
    }
    kv.add("À créer", counts_line(&plan.creates))
        .add("Déjà présent", counts_line(&plan.present))
        .add(
            "Fichiers",
            format!(
                "{} nouveau(x) ({}) · {} identique(s) · {} conflit(s)",
                plan.files_new,
                nemo_app::human_bytes(plan.files_new_bytes),
                plan.files_identical,
                plan.conflicts.len()
            ),
        );
    if plan.files_linked > 0 {
        kv.add(
            "Originaux partagés",
            format!("{} (lien vers un fichier local identique, sans copie)", plan.files_linked),
        );
    }
    if plan.reanchored_documents > 0 {
        kv.add(
            "Documents déjà présents",
            format!(
                "{} (même empreinte) : dérivations rattachées au document local, {} fichier(s) adapté(s)",
                plan.reanchored_documents, plan.files_rewritten
            ),
        );
    }
    if !plan.check_code.is_empty() {
        kv.add(
            "Package",
            format!(
                "code {} · {}",
                plan.check_code,
                if plan.encrypted { "chiffré" } else { "non chiffré" }
            ),
        );
    }
    model.add_key_values(kv);
    for merge in &plan.merges {
        model.add_paragraph(format!("Rapprochement : {merge}."));
    }
    if !plan.conflicts.is_empty() {
        let mut table = PresentationTable::new(["Fichier en conflit", "Raison"]);
        for conflict in &plan.conflicts {
            table.add_row([conflict.path.clone(), conflict.reason.clone()]);
        }
        model.add_table(table);
        model.add_paragraph(
            "Avec --keep-local, la version locale est conservée et la version importée rangée à part.",
        );
    }
    for warning in &plan.warnings {
        model.add_paragraph(format!("Attention : {warning}"));
    }
    if !plan.previous_imports.is_empty() {
        model.add_paragraph(format!(
            "Ce package a déjà été importé {} fois dans ce vault.",
            plan.previous_imports.len()
        ));
    }
    emit_presentation(json, &model)
}

pub(crate) fn emit_import_outcome(
    json: bool,
    scope: nemo_app::ExchangeScope,
    outcome: &nemo_app::ImportOutcome,
) -> Result<()> {
    let mut model = presentation_from_data("Import appliqué", outcome)?
        .with_badge(PresentationBadge::success("OK"));
    let mut kv = KeyValueGroup::new();
    kv.add("Plan", short_or_full(&outcome.plan_id))
        .add(
            "Lignes",
            format!("{} créée(s) · {} déjà présente(s)", outcome.inserted, outcome.already_present),
        )
        .add(
            "Fichiers",
            format!(
                "{} écrit(s) · {} partagé(s) par lien",
                outcome.files_written, outcome.files_linked
            ),
        );
    if let Some(directory) = &outcome.conflicts_directory {
        kv.add(
            "Conflits",
            format!("{} version(s) importée(s) rangée(s) dans {directory}", outcome.conflicts_kept),
        );
    }
    model.add_key_values(kv);
    if scope == nemo_app::ExchangeScope::AcademicYear {
        model.add_paragraph(
            "Une année importée n'est jamais activée : `nemo context use <année>` la sélectionne.",
        );
    }
    emit_presentation(json, &model)
}

pub(crate) fn emit_import_plans(json: bool, plans: &[nemo_app::ImportPlanReport]) -> Result<()> {
    let mut model = presentation_from_data("Plans d'import", plans)?;
    if plans.is_empty() {
        model.add_paragraph("Aucun plan d'import dans ce vault.");
        return emit_presentation(json, &model);
    }
    let mut table = PresentationTable::new(["Plan", "État", "Package", "Destination", "Conflits"])
        .with_status_columns([1]);
    for plan in plans {
        let state = match plan.state.as_str() {
            "applied" => "Appliqué",
            "abandoned" => "Abandonné",
            "planned" => "Planifié",
            other => other,
        };
        table.add_row([
            short_or_full(&plan.plan_id),
            state.to_owned(),
            format!("{} « {} »", plan.scope.label(), plan.label.clone().unwrap_or_default()),
            plan.destination.clone(),
            plan.conflicts.len().to_string(),
        ]);
    }
    model.add_table(table);
    emit_presentation(json, &model)
}

/// Référence courte d'un identifiant UUID, comme dans le reste de la CLI ; une valeur qui n'est
/// pas un UUID reste telle quelle.
pub(crate) fn short_or_full(id: &str) -> String {
    nemo_domain::short_ref_from_str(id).unwrap_or_else(|| id.to_owned())
}
