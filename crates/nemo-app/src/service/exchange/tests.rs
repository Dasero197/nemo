use super::*;
use chrono::NaiveDate;
use nemo_domain::{QuestionEvidence, QuestionOption, QuestionPayload, QuestionType};
use std::path::Path;

type TestResult = Result<(), Box<dyn std::error::Error>>;

struct Source {
    app: NemoApp,
    year_label: String,
    course_ref: String,
    session_ref: String,
    material_id: String,
    material_path: String,
}

fn invalid(message: &str) -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::InvalidData, message.to_owned())
}

/// Coffre source : une année, un cours, une séance, un document lié à la séance, une notion,
/// une question à deux versions et une question archivée.
fn populate(root: &Path) -> Result<Source, Box<dyn std::error::Error>> {
    let app = NemoApp::initialize(root.join("source"), None)?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Apprentissage automatique", None)?;
    let course_ref = course.id.short_ref();
    let date = NaiveDate::from_ymd_opt(2026, 11, 6).ok_or_else(|| invalid("date invalide"))?;
    let session = app.create_session(&course_ref, Some(date), None)?;
    let session_ref = session.id.short_ref();
    let topic = app.create_topic("Régularisation", Some(&course_ref), None, Vec::new(), None)?;
    let text = root.join("support.txt");
    std::fs::write(&text, "La régularisation L2 pénalise les grands coefficients.")?;
    let material =
        app.ingest_add(&text, "professor_material", Some(&course_ref), Some(&session_ref))?;
    let payload = |stem: &str| -> Result<QuestionPayload, Box<dyn std::error::Error>> {
        Ok(QuestionPayload::new(
            QuestionType::SingleChoice,
            stem,
            vec![
                QuestionOption::new("a", "Pénaliser les grands coefficients", true)?,
                QuestionOption::new("b", "Supprimer les observations", false)?,
            ],
            "La pénalité L2 réduit les coefficients.",
            vec![topic.id],
            vec![QuestionEvidence::new(material.material.id, None, Some(0), Some(100), None)?],
        )?)
    };
    let (first, _) = app.create_question_draft(payload("Effet de L2 ?")?, Some(&course_ref))?;
    app.revise_question(&first.id.short_ref(), payload("Effet de la pénalité L2 ?")?, None)?;
    let (second, _) = app.create_question_draft(payload("Rôle de L2 ?")?, Some(&course_ref))?;
    app.archive_question(&second.id.short_ref(), Some(&course_ref))?;
    Ok(Source {
        app,
        year_label: year.label,
        course_ref,
        session_ref,
        material_id: material.material.id.to_string(),
        material_path: material.material.stored_path,
    })
}

fn export(
    app: &NemoApp,
    scope: ExchangeScope,
    reference: &str,
    output: &Path,
) -> Result<ExportPackageReport, AppError> {
    app.export_package(
        &ExportPackageInput {
            scope,
            reference: reference.to_owned(),
            output: output.to_path_buf(),
            compression: ExportCompression::Fast,
            overwrite: false,
            include_sensitive: false,
            passphrase: None,
        },
        &mut |_| {},
    )
}

fn target(year: Option<&str>, course: Option<&str>) -> ImportTargetInput {
    ImportTargetInput {
        into_year: year.map(str::to_owned),
        into_course: course.map(str::to_owned),
        into_session: None,
        only: Vec::new(),
    }
}

fn count(app: &NemoApp, table: &str) -> Result<i64, Box<dyn std::error::Error>> {
    let path = app.vault().root().join(".nemo").join("state.sqlite3");
    let connection = rusqlite::Connection::open(path)?;
    Ok(connection.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| row.get(0))?)
}

#[test]
fn year_round_trip_preserves_everything_and_is_idempotent() -> TestResult {
    let directory = tempfile::tempdir()?;
    let source = populate(directory.path())?;
    let package = directory.path().join("annee.nemo-pack");
    let report = export(&source.app, ExchangeScope::AcademicYear, &source.year_label, &package)?;
    assert!(report.files >= 1);
    assert_eq!(report.records.get("course"), Some(&1));
    assert_eq!(report.records.get("question"), Some(&2));
    assert!(
        export(&source.app, ExchangeScope::AcademicYear, &source.year_label, &package).is_err(),
        "un package existant n'est jamais écrasé sans --force"
    );

    let inspection = source.app.inspect_package(
        &package,
        true,
        &ImportPackageOptions::default(),
        &mut |_| {},
    )?;
    assert!(inspection.verified);
    assert_eq!(inspection.scope, ExchangeScope::AcademicYear);

    let destination = NemoApp::initialize(directory.path().join("destination"), None)?;
    let plan = destination.plan_import(
        &package,
        &target(None, None),
        &ImportPackageOptions::default(),
        &mut |_| {},
    )?;
    assert!(plan.conflicts.is_empty());
    assert_eq!(plan.creates.get("course"), Some(&1));
    // La référence courte de `nemo import list` désigne le plan comme son identifiant complet.
    let short = nemo_domain::short_ref_from_str(&plan.plan_id).ok_or("référence courte")?;
    assert_eq!(destination.find_import_plan(&short)?.plan_id, plan.plan_id);
    assert_eq!(destination.find_import_plan(&plan.plan_id)?.plan_id, plan.plan_id);
    assert!(destination.find_import_plan("ffffffffffff").is_err());
    let outcome = destination.apply_import(&plan.plan_id, false, &mut |_| {})?;
    assert!(outcome.inserted > 0);
    assert!(outcome.files_written >= 1);

    for table in [
        "academic_years",
        "courses",
        "sessions",
        "materials",
        "session_materials",
        "topics",
        "quiz_questions",
        "question_versions",
        "quiz_options",
        "search_documents",
    ] {
        assert_eq!(count(&destination, table)?, count(&source.app, table)?, "table {table}");
    }
    let original = std::fs::read(source.app.vault().root().join(&source.material_path))?;
    let copied = std::fs::read(destination.vault().root().join(&source.material_path))?;
    assert_eq!(original, copied);
    assert_eq!(
        destination.find("régularisation", 10)?.len(),
        source.app.find("régularisation", 10)?.len()
    );
    let questions = destination.list_questions(None, None, 10)?;
    assert_eq!(questions.len(), 2);
    assert!(questions.iter().any(|item| item.latest_version_no == Some(2)));

    // Réimporter le même package ne crée rien : les identités sont conservées.
    let again = destination.plan_import(
        &package,
        &target(None, None),
        &ImportPackageOptions::default(),
        &mut |_| {},
    )?;
    assert_eq!(again.files_new, 0);
    assert!(!again.previous_imports.is_empty());
    let repeated = destination.apply_import(&again.plan_id, false, &mut |_| {})?;
    assert_eq!(repeated.inserted, 0);
    assert_eq!(count(&destination, "quiz_questions")?, 2);
    assert_eq!(count(&destination, "imported_packages")?, 2);

    // Une autre année homonyme est une collision, sauf fusion explicite par --into-year.
    let other = NemoApp::initialize(directory.path().join("autre"), None)?;
    other.create_year(&source.year_label, None, None, None)?;
    assert!(
        other
            .plan_import(
                &package,
                &target(None, None),
                &ImportPackageOptions::default(),
                &mut |_| {}
            )
            .is_err()
    );
    let merge = other.plan_import(
        &package,
        &target(Some(&source.year_label), None),
        &ImportPackageOptions::default(),
        &mut |_| {},
    )?;
    assert!(!merge.merges.is_empty());
    other.apply_import(&merge.plan_id, false, &mut |_| {})?;
    assert_eq!(count(&other, "academic_years")?, 1);
    assert_eq!(count(&other, "courses")?, 1);
    Ok(())
}

#[test]
fn sensitive_document_export_withholds_original_and_marks_package_v11() -> TestResult {
    let directory = tempfile::tempdir()?;
    let source = populate(directory.path())?;
    source.app.set_material_sensitive(&source.material_id, true)?;
    let package = directory.path().join("confidentiel.nemo-pack");
    let report = export(&source.app, ExchangeScope::Document, &source.material_id, &package)?;
    assert_eq!(report.withheld_sensitive, 1);
    let verified = nemo_package::PackageReader::open(&package)?.verify(&mut |_| true)?;
    assert_eq!(verified.manifest.format_version.minor, 1);
    assert_eq!(
        verified.manifest.withheld.as_ref().map(|summary| (summary.mode.as_str(), summary.count)),
        Some(("originals", 1))
    );
    let record = verified
        .records
        .iter()
        .find(|record| record.entity_type == "material")
        .ok_or("document absent du package")?;
    assert_eq!(record.data.get("sensitive").and_then(serde_json::Value::as_bool), Some(true));
    assert_eq!(
        record.data.get("original_removed").and_then(serde_json::Value::as_bool),
        Some(true)
    );
    let withheld_original = record
        .files
        .iter()
        .find(|file| file.role == "original")
        .ok_or("entrée retirée de l'original absente")?;
    assert!(withheld_original.withheld);
    assert!(verified.manifest.required_features.iter().any(|feature| feature == "withheld-files"));
    assert!(verified.manifest.blobs.iter().all(|blob| blob.sha256 != withheld_original.sha256));
    let original_sha = source.app.show_material(&source.material_id)?.sha256;
    assert!(verified.manifest.blobs.iter().all(|blob| blob.sha256 != original_sha));
    let destination = NemoApp::initialize(directory.path().join("withheld-destination"), None)?;
    let destination_year = destination.create_year(&source.year_label, None, None, None)?;
    destination.use_year(&destination_year.label)?;
    let destination_course = destination.create_course("Apprentissage automatique", None)?;
    let plan = destination.plan_import(
        &package,
        &target(None, Some(&destination_course.id.short_ref())),
        &ImportPackageOptions::default(),
        &mut |_| {},
    )?;
    destination.apply_import(&plan.plan_id, false, &mut |_| {})?;
    let imported = destination.show_material(&source.material_id)?;
    assert!(imported.sensitive && imported.original_removed);
    assert!(!destination.vault().resolve_relative(&imported.stored_path)?.exists());
    Ok(())
}

#[test]
fn complete_package_restores_same_sha_withheld_original_on_import() -> TestResult {
    let directory = tempfile::tempdir()?;
    let source = populate(directory.path())?;
    let package = directory.path().join("complete.nemo-pack");
    export(&source.app, ExchangeScope::Document, &source.material_id, &package)?;
    source.app.set_material_sensitive(&source.material_id, true)?;
    let withheld = source.app.withhold_material_original(&source.material_id)?;
    assert!(withheld.original_removed);
    assert!(!source.app.vault().resolve_relative(&withheld.stored_path)?.exists());

    let plan = source.app.plan_import(
        &package,
        &target(None, None),
        &ImportPackageOptions::default(),
        &mut |_| {},
    )?;
    assert!(plan.conflicts.is_empty(), "conflits inattendus : {:?}", plan.conflicts);
    source.app.apply_import(&plan.plan_id, false, &mut |_| {})?;
    let restored = source.app.show_material(&source.material_id)?;
    assert!(restored.sensitive);
    assert!(!restored.original_removed);
    assert!(source.app.vault().resolve_relative(&restored.stored_path)?.is_file());

    // Simule l'état laissé par une ancienne version interrompue après le commit SQLite :
    // le journal doit rendre la réparation du manifeste reprenable.
    source.app.repository.set_material_original_removed(restored.id, true)?;
    let mut stale_manifest = source.app.show_material(&source.material_id)?;
    stale_manifest.original_removed = true;
    source.app.sync_material_manifest_privacy(&stale_manifest)?;
    let journal =
        source.app.vault().root().join(IMPORTS_DIRECTORY).join(&plan.plan_id).join("journal.jsonl");
    let header = serde_json::json!({
        "import_id": source.app.exchange().imported_packages(&plan.package_id)?[0].import_id,
        "restore_material_originals": [restored.id.to_string()],
    });
    std::fs::write(&journal, format!("{}\n", header))?;
    source.app.recover_interrupted_imports(&mut |_| {})?;
    let recovered = source.app.show_material(&source.material_id)?;
    assert!(!recovered.original_removed);
    let manifest_path = source.app.vault().resolve_relative(
        Path::new(&recovered.stored_path).parent().ok_or("dossier source")?.join("metadata.json"),
    )?;
    let manifest: serde_json::Value = serde_json::from_slice(&std::fs::read(manifest_path)?)?;
    assert_eq!(manifest["original_removed"], false);
    Ok(())
}

#[test]
fn importing_an_old_same_sha_copy_in_another_course_inherits_sensitive_state() -> TestResult {
    let directory = tempfile::tempdir()?;
    let source = populate(directory.path())?;
    let source_material = source.app.show_material(&source.material_id)?;
    let package = directory.path().join("ordinary.nemo-pack");
    export(&source.app, ExchangeScope::Document, &source.material_id, &package)?;

    let destination = NemoApp::initialize(directory.path().join("destination"), None)?;
    let year = destination.create_year("2026-2027", None, None, None)?;
    destination.use_year(&year.label)?;
    let privacy_course = destination.create_course("Privé", None)?;
    let import_course = destination.create_course("Public", None)?;
    let bytes = std::fs::read(source.app.vault().resolve_relative(&source_material.stored_path)?)?;
    let local_file = directory.path().join("same-content.txt");
    std::fs::write(&local_file, bytes)?;
    let local = destination.ingest_add(
        &local_file,
        "personal_note",
        Some(&privacy_course.id.short_ref()),
        None,
    )?;
    destination.set_material_sensitive(&local.material.id.short_ref(), true)?;

    let plan = destination.plan_import(
        &package,
        &target(None, Some(&import_course.id.short_ref())),
        &ImportPackageOptions::default(),
        &mut |_| {},
    )?;
    destination.apply_import(&plan.plan_id, false, &mut |_| {})?;
    let imported = destination
        .list_materials(Some(&import_course.id.short_ref()), None)?
        .into_iter()
        .find(|material| material.sha256 == local.material.sha256)
        .ok_or("copie importée absente")?;
    assert!(imported.sensitive, "la sensibilité doit suivre le SHA entre cours");
    Ok(())
}

#[test]
fn local_conflicts_require_keep_local_and_stay_untouched() -> TestResult {
    let directory = tempfile::tempdir()?;
    let source = populate(directory.path())?;
    let package = directory.path().join("cours.nemo-pack");
    export(&source.app, ExchangeScope::Course, &source.course_ref, &package)?;
    let destination = NemoApp::initialize(directory.path().join("destination"), None)?;
    let year = destination.create_year("2026-2027", None, None, None)?;
    let first = destination.plan_import(
        &package,
        &target(Some(&year.label), None),
        &ImportPackageOptions::default(),
        &mut |_| {},
    )?;
    destination.apply_import(&first.plan_id, false, &mut |_| {})?;

    let local = destination.vault().root().join(&source.material_path);
    std::fs::write(&local, "version locale modifiée")?;
    let plan = destination.plan_import(
        &package,
        &target(None, Some(&source.course_ref)),
        &ImportPackageOptions::default(),
        &mut |_| {},
    )?;
    assert_eq!(plan.conflicts.len(), 1);
    assert!(destination.apply_import(&plan.plan_id, false, &mut |_| {}).is_err());
    let outcome = destination.apply_import(&plan.plan_id, true, &mut |_| {})?;
    assert_eq!(outcome.conflicts_kept, 1);
    assert_eq!(std::fs::read_to_string(&local)?, "version locale modifiée");
    let kept = outcome.conflicts_directory.ok_or_else(|| invalid("dossier de conflits absent"))?;
    assert!(destination.vault().root().join(kept).join(&source.material_path).is_file());
    assert!(destination.apply_import(&plan.plan_id, true, &mut |_| {}).is_err(), "déjà appliqué");
    Ok(())
}

#[test]
fn document_and_session_imports_need_a_destination_course() -> TestResult {
    let directory = tempfile::tempdir()?;
    let source = populate(directory.path())?;
    let document = directory.path().join("document.nemo-pack");
    export(&source.app, ExchangeScope::Document, &source.material_id, &document)?;
    let session = directory.path().join("seance.nemo-pack");
    export(&source.app, ExchangeScope::Session, &source.session_ref, &session)?;

    let destination = NemoApp::initialize(directory.path().join("destination"), None)?;
    let year = destination.create_year("2025-2026", None, None, None)?;
    destination.use_year(&year.label)?;
    let course = destination.create_course("Statistiques", None)?;
    assert!(
        destination
            .plan_import(
                &document,
                &target(None, None),
                &ImportPackageOptions::default(),
                &mut |_| {}
            )
            .is_err()
    );

    let plan = destination.plan_import(
        &document,
        &target(None, Some(&course.id.short_ref())),
        &ImportPackageOptions::default(),
        &mut |_| {},
    )?;
    destination.apply_import(&plan.plan_id, false, &mut |_| {})?;
    let materials = destination.list_materials(Some(&course.id.short_ref()), None)?;
    assert_eq!(materials.len(), 1);
    assert_eq!(materials[0].course_id, course.id);
    assert!(destination.vault().root().join(&materials[0].stored_path).is_file());

    let plan = destination.plan_import(
        &session,
        &target(None, Some(&course.id.short_ref())),
        &ImportPackageOptions::default(),
        &mut |_| {},
    )?;
    assert_eq!(plan.present.get("material"), Some(&1));
    destination.apply_import(&plan.plan_id, false, &mut |_| {})?;
    let sessions = destination.list_sessions(Some(&course.id.short_ref()))?;
    assert_eq!(sessions.len(), 1);
    assert_eq!(count(&destination, "materials")?, 1, "le document déjà présent est réutilisé");
    assert_eq!(count(&destination, "session_materials")?, 1);
    Ok(())
}

#[test]
fn abandoned_plans_free_their_staging_and_cannot_be_applied() -> TestResult {
    let directory = tempfile::tempdir()?;
    let source = populate(directory.path())?;
    let package = directory.path().join("annee.nemo-pack");
    export(&source.app, ExchangeScope::AcademicYear, &source.year_label, &package)?;
    let destination = NemoApp::initialize(directory.path().join("destination"), None)?;
    let plan = destination.plan_import(
        &package,
        &target(None, None),
        &ImportPackageOptions::default(),
        &mut |_| {},
    )?;
    let staging =
        destination.vault().root().join(IMPORTS_DIRECTORY).join(&plan.plan_id).join("staging");
    assert!(staging.is_dir());
    let abandoned = destination.abandon_import(&plan.plan_id[..8])?;
    assert_eq!(abandoned.state, "abandoned");
    assert!(!staging.exists());
    assert!(destination.apply_import(&plan.plan_id, false, &mut |_| {}).is_err());
    assert_eq!(count(&destination, "courses")?, 0);
    assert_eq!(destination.list_import_plans()?.len(), 1);
    Ok(())
}

#[test]
fn an_oversized_plan_file_is_refused_instead_of_loaded() -> TestResult {
    let directory = tempfile::tempdir()?;
    let source = populate(directory.path())?;
    let package = directory.path().join("annee.nemo-pack");
    export(&source.app, ExchangeScope::AcademicYear, &source.year_label, &package)?;
    let destination = NemoApp::initialize(directory.path().join("destination"), None)?;
    let plan = destination.plan_import(
        &package,
        &target(None, None),
        &ImportPackageOptions::default(),
        &mut |_| {},
    )?;
    let file =
        destination.vault().root().join(IMPORTS_DIRECTORY).join(&plan.plan_id).join("plan.json");
    std::fs::OpenOptions::new().write(true).open(&file)?.set_len(MAX_STORE_JSON_BYTES + 1)?;
    let message = match destination.load_plan(&plan.plan_id) {
        Err(error) => error.to_string(),
        Ok(_) => return Err(invalid("un plan démesuré a été chargé").into()),
    };
    assert!(message.contains("plan d'import illisible") && message.contains("limite"), "{message}");
    Ok(())
}

#[test]
fn plans_are_invalidated_when_the_destination_changes() -> TestResult {
    let directory = tempfile::tempdir()?;
    let source = populate(directory.path())?;
    let package = directory.path().join("cours.nemo-pack");
    export(&source.app, ExchangeScope::Course, &source.course_ref, &package)?;
    let destination = NemoApp::initialize(directory.path().join("destination"), None)?;
    let year = destination.create_year("2026-2027", None, None, None)?;
    let plan = destination.plan_import(
        &package,
        &target(Some(&year.label), None),
        &ImportPackageOptions::default(),
        &mut |_| {},
    )?;
    let other = destination.plan_import(
        &package,
        &target(Some(&year.label), None),
        &ImportPackageOptions::default(),
        &mut |_| {},
    )?;
    destination.apply_import(&other.plan_id, false, &mut |_| {})?;
    assert!(
        destination.apply_import(&plan.plan_id, false, &mut |_| {}).is_err(),
        "le premier plan ne correspond plus à l'état du coffre"
    );
    Ok(())
}

// ─── Documents : empreinte, réancrage, identité dérivée, restauration ───────────────────

const PDF_BYTES: &[u8] = b"%PDF-1.7\nsupport de cours, contenu de test\n";

fn query_strings(app: &NemoApp, sql: &str) -> Result<Vec<String>, Box<dyn std::error::Error>> {
    let path = app.vault().root().join(".nemo").join("state.sqlite3");
    let connection = rusqlite::Connection::open(path)?;
    let mut statement = connection.prepare(sql)?;
    let rows = statement.query_map([], |row| row.get::<_, String>(0))?;
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

/// Vault avec un cours et un PDF extrait (un job, un run, des fichiers dérivés).
struct PdfVault {
    app: NemoApp,
    course_ref: String,
    material_id: String,
}

fn pdf_vault(
    root: &Path,
    name: &str,
    course: &str,
) -> Result<PdfVault, Box<dyn std::error::Error>> {
    let app = NemoApp::initialize(root.join(name), None)?;
    app.create_year("2026-2027", None, None, None)?;
    app.use_year("2026-2027")?;
    let created = app.create_course(course, None)?;
    let course_ref = created.id.short_ref();
    let source = root.join(format!("{name}-support.pdf"));
    std::fs::write(&source, PDF_BYTES)?;
    let material = app.ingest_add(&source, "professor_material", Some(&course_ref), None)?;
    Ok(PdfVault { app, course_ref, material_id: material.material.id.to_string() })
}

fn extract(app: &NemoApp, material: &str, text: &str) -> Result<PdfExtractionOutcome, AppError> {
    app.extract_pdf_with(material, false, "fra", |input, _| {
        Ok(nemo_docs::ExtractionOutput {
            source_path: input.display().to_string(),
            pages: vec![nemo_docs::ExtractedPage {
                page_number: 1,
                text: text.to_owned(),
                extraction_method: nemo_docs::ExtractionMethod::Native,
                blocks: vec![nemo_docs::ExtractedBlock {
                    block_index: 1,
                    origin: nemo_docs::ExtractionOrigin::Native,
                    image_index: None,
                    text: text.to_owned(),
                    possible_overlap_with_native: false,
                }],
                ocr_attempted: false,
                duplicate_blocks_suppressed: 0,
            }],
            native_pages: 1,
            ocr_pages: 0,
            mixed_pages: 0,
            ocr_attempted_pages: 0,
            embedded_images_detected: 0,
            empty_pages: 0,
            total_pages: 0,
            selected_pages: None,
        })
    })
}

fn options() -> ImportPackageOptions {
    ImportPackageOptions::default()
}

#[test]
fn same_content_under_another_id_is_reanchored_with_its_derivations() -> TestResult {
    let directory = tempfile::tempdir()?;
    let source = pdf_vault(directory.path(), "source", "Probabilités")?;
    extract(&source.app, &source.material_id, "Loi normale et théorème central limite.")?;
    let package = directory.path().join("cours.nemo-pack");
    export(&source.app, ExchangeScope::Course, &source.course_ref, &package)?;

    // Le destinataire a déjà le même PDF, ajouté de son côté : autre identifiant.
    let destination = pdf_vault(directory.path(), "destination", "Probabilités")?;
    assert_ne!(destination.material_id, source.material_id);
    let local = destination.app.show_material(&destination.material_id)?;
    let plan = destination.app.plan_import(
        &package,
        &target(None, Some(&destination.course_ref)),
        &options(),
        &mut |_| {},
    )?;
    assert_eq!(plan.reanchored_documents, 1);
    assert_eq!(plan.creates.get("material"), None, "aucun doublon du document");
    assert!(plan.files_rewritten > 0, "les fichiers dérivés citent le document local");
    destination.app.apply_import(&plan.plan_id, false, &mut |_| {})?;

    assert_eq!(count(&destination.app, "materials")?, 1);
    assert_eq!(
        query_strings(&destination.app, "SELECT target_id FROM processing_jobs")?,
        vec![destination.material_id.clone()]
    );
    let local_directory = parent_directory(&local.stored_path);
    for path in query_strings(&destination.app, "SELECT output_path FROM processing_runs")? {
        assert!(path.starts_with(&format!("{local_directory}/")), "{path}");
        let bytes = std::fs::read(destination.app.vault().root().join(&path))?;
        let text = String::from_utf8_lossy(&bytes);
        assert!(
            !text.contains(&source.material_id),
            "plus aucune trace de l'identifiant d'origine"
        );
    }
    assert!(!destination.app.find("théorème", 10)?.is_empty());
    // Rien de nouveau au second passage.
    let again = destination.app.plan_import(
        &package,
        &target(None, Some(&destination.course_ref)),
        &options(),
        &mut |_| {},
    )?;
    assert_eq!(again.files_new, 0);
    assert!(again.conflicts.is_empty());
    Ok(())
}

#[test]
fn a_document_filed_in_another_course_becomes_a_new_document_sharing_its_file() -> TestResult {
    let directory = tempfile::tempdir()?;
    let source = pdf_vault(directory.path(), "source", "Probabilités")?;
    extract(&source.app, &source.material_id, "Espérance conditionnelle.")?;
    let package = directory.path().join("document.nemo-pack");
    export(&source.app, ExchangeScope::Document, &source.material_id, &package)?;

    let destination = NemoApp::initialize(directory.path().join("destination"), None)?;
    destination.create_year("2026-2027", None, None, None)?;
    destination.use_year("2026-2027")?;
    let first = destination.create_course("Statistiques", None)?.id.short_ref();
    let second = destination.create_course("Économétrie", None)?.id.short_ref();
    let plan =
        destination.plan_import(&package, &target(None, Some(&first)), &options(), &mut |_| {})?;
    destination.apply_import(&plan.plan_id, false, &mut |_| {})?;
    let plan =
        destination.plan_import(&package, &target(None, Some(&second)), &options(), &mut |_| {})?;
    assert_eq!(plan.creates.get("material"), Some(&1));
    assert_eq!(plan.files_linked, 1);
    let outcome = destination.apply_import(&plan.plan_id, false, &mut |_| {})?;
    assert_eq!(outcome.files_linked + outcome.files_written, plan.files_new);

    let in_first = destination.list_materials(Some(&first), None)?;
    let in_second = destination.list_materials(Some(&second), None)?;
    assert_eq!((in_first.len(), in_second.len()), (1, 1));
    assert_eq!(in_first[0].id.to_string(), source.material_id);
    assert_ne!(in_second[0].id, in_first[0].id);
    assert_eq!(in_second[0].sha256, in_first[0].sha256);
    assert!(in_second[0].stored_path.contains(&second), "rangé dans le dossier du cours cible");
    let first_path = destination.vault().root().join(&in_first[0].stored_path);
    let second_path = destination.vault().root().join(&in_second[0].stored_path);
    assert_eq!(std::fs::read(&second_path)?, PDF_BYTES);
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        assert_eq!(std::fs::metadata(&first_path)?.ino(), std::fs::metadata(&second_path)?.ino());
    }
    let _ = first_path;
    // Chaque document a ses propres dérivations, l'existant n'est pas modifié.
    let mut targets = query_strings(&destination, "SELECT target_id FROM processing_jobs")?;
    targets.sort();
    let mut expected = vec![in_first[0].id.to_string(), in_second[0].id.to_string()];
    expected.sort();
    assert_eq!(targets, expected);
    // Même import, même résultat : identité dérivée stable.
    let again =
        destination.plan_import(&package, &target(None, Some(&second)), &options(), &mut |_| {})?;
    assert_eq!(again.creates.get("material"), None);
    assert_eq!(again.files_new, 0);
    Ok(())
}

#[test]
fn a_document_removed_locally_is_restored_by_a_new_import() -> TestResult {
    let directory = tempfile::tempdir()?;
    let source = populate(directory.path())?;
    let package = directory.path().join("document.nemo-pack");
    export(&source.app, ExchangeScope::Document, &source.material_id, &package)?;
    let destination = NemoApp::initialize(directory.path().join("destination"), None)?;
    destination.create_year("2026-2027", None, None, None)?;
    destination.use_year("2026-2027")?;
    let course = destination.create_course("Statistiques", None)?.id.short_ref();
    let plan =
        destination.plan_import(&package, &target(None, Some(&course)), &options(), &mut |_| {})?;
    destination.apply_import(&plan.plan_id, false, &mut |_| {})?;
    let removed = destination.remove_material(&source.material_id)?;
    let path = destination.vault().root().join(&removed.stored_path);
    assert!(!path.exists());
    assert!(destination.list_materials(Some(&course), None)?.is_empty());

    let plan =
        destination.plan_import(&package, &target(None, Some(&course)), &options(), &mut |_| {})?;
    assert!(plan.merges.iter().any(|merge| merge.contains("restauré")), "{:?}", plan.merges);
    destination.apply_import(&plan.plan_id, false, &mut |_| {})?;
    assert_eq!(destination.list_materials(Some(&course), None)?.len(), 1);
    assert!(path.is_file());
    assert_eq!(count(&destination, "materials")?, 1);
    Ok(())
}

// ─── Packages altérés ou malveillants ────────────────────────────────────────────────

type EditFn<'a> =
    dyn Fn(&mut Vec<nemo_package::PackageRecord>, &mut nemo_package::PackageBuilder) + 'a;
type Edit<'a> = &'a EditFn<'a>;

/// Reconstruit un package valide après modification de ses enregistrements, comme le
/// ferait quelqu'un qui fabrique un package à la main.
fn repack(source: &Path, output: &Path, edit: Edit<'_>) -> TestResult {
    repack_with_label(source, output, None, edit)
}

/// Comme [`repack`], en remplaçant le libellé de la portée du manifeste quand il est fourni.
fn repack_with_label(
    source: &Path,
    output: &Path,
    label: Option<&str>,
    edit: Edit<'_>,
) -> TestResult {
    let staging = tempfile::tempdir()?;
    let extracted =
        nemo_package::PackageReader::open(source)?.extract(staging.path(), &mut |_| true)?;
    let manifest = &extracted.package.manifest;
    let mut builder = nemo_package::PackageBuilder::new(nemo_package::PackageHeader {
        scope: {
            let mut scope = manifest.scope.clone();
            if let Some(label) = label {
                scope.label = Some(label.to_owned());
            }
            scope
        },
        source_vault_id: manifest.source_vault_id.clone(),
        producer: manifest.created_by.clone(),
        exclusions: manifest.exclusions.clone(),
        origin_context: manifest.origin_context.clone(),
    });
    let mut records = extracted.package.records.clone();
    edit(&mut records, &mut builder);
    for record in &records {
        for file in &record.files {
            // Les contenus ajoutés par la modification sont déjà dans le builder.
            if let Some(blob) = extracted.blob_path(&file.sha256) {
                builder.add_file(&blob, &file.role, file.name.as_deref())?;
            }
        }
    }
    for record in records {
        builder.add_record(record)?;
    }
    builder.write(output, nemo_package::WriteOptions::default(), &mut |_| true)?;
    Ok(())
}

fn record_of<'a>(
    records: &'a mut [nemo_package::PackageRecord],
    entity_type: &str,
) -> Option<&'a mut nemo_package::PackageRecord> {
    records.iter_mut().find(|record| record.entity_type == entity_type)
}

#[cfg(unix)]
#[test]
fn a_symlinked_original_is_named_as_such_by_the_package_export() -> TestResult {
    let directory = tempfile::tempdir()?;
    let source = populate(directory.path())?;
    let original = source.app.vault().root().join(&source.material_path);
    let outside = directory.path().join("dehors.txt");
    std::fs::write(&outside, "autre contenu")?;
    std::fs::remove_file(&original)?;
    std::os::unix::fs::symlink(&outside, &original)?;
    let package = directory.path().join("document.nemo-pack");
    let error = export(&source.app, ExchangeScope::Document, &source.material_id, &package)
        .err()
        .ok_or_else(|| invalid("l'export aurait dû être refusé"))?;
    let message = error.to_string();
    assert!(message.contains("lien symbolique"), "{message}");
    assert!(message.contains("nemo backup list") && !message.contains("est absent"), "{message}");
    Ok(())
}

#[test]
fn a_forged_year_timezone_is_refused_at_import() -> TestResult {
    let directory = tempfile::tempdir()?;
    let source = populate(directory.path())?;
    let package = directory.path().join("year.nemo-pack");
    export(&source.app, ExchangeScope::AcademicYear, &source.year_label, &package)?;
    let forged = directory.path().join("forged.nemo-pack");
    repack(&package, &forged, &|records, _| {
        if let Some(year) = record_of(records, "academic_year") {
            year.data["timezone"] = serde_json::Value::from("Nowhere/Land\n\u{1b}[31mX");
            year.data["label"] = serde_json::Value::from("2026\nforgé\u{1b}[0m");
        }
    })?;
    let destination = NemoApp::initialize(directory.path().join("destination"), None)?;
    let error = destination
        .plan_import(&forged, &target(None, None), &options(), &mut |_| {})
        .err()
        .ok_or_else(|| invalid("le fuseau inconnu aurait dû être refusé"))?;
    let message = error.to_string();
    assert!(
        message.contains("`Nowhere/Land [31mX`") && message.contains("`2026 forgé [0m`"),
        "{message:?}"
    );
    assert!(!message.contains('\n') && !message.contains('\u{1b}'), "{message:?}");
    Ok(())
}

#[test]
fn forged_packages_are_refused_before_anything_is_written() -> TestResult {
    let directory = tempfile::tempdir()?;
    let source = pdf_vault(directory.path(), "source", "Probabilités")?;
    extract(&source.app, &source.material_id, "Variables aléatoires.")?;
    let package = directory.path().join("document.nemo-pack");
    export(&source.app, ExchangeScope::Document, &source.material_id, &package)?;
    let destination = pdf_vault(directory.path(), "destination", "Statistiques")?;
    let local_material = destination.material_id.clone();
    let material_dir = |records: &[nemo_package::PackageRecord]| {
        records
            .iter()
            .find(|record| record.entity_type == "material")
            .and_then(|record| record.data.get("stored_path").and_then(|value| value.as_str()))
            .map(parent_directory)
            .unwrap_or_default()
    };

    let cases: Vec<(&str, &str, Box<EditFn<'_>>)> = vec![
        (
            "traitement visant un document local",
            "hors du package",
            Box::new(|records, _| {
                if let Some(job) = record_of(records, "processing_job") {
                    job.refs.remove("target_id");
                    job.data["target_id"] = serde_json::Value::from(local_material.clone());
                }
            }),
        ),
        (
            "document sans original",
            "exactement un original",
            Box::new(|records, _| {
                if let Some(material) = record_of(records, "material") {
                    material.files.retain(|file| file.role != "original");
                }
            }),
        ),
        (
            "chemin de traitement hors zone",
            "hors de la zone",
            Box::new(|records, _| {
                if let Some(run) = record_of(records, "processing_run") {
                    run.data["output_path"] =
                        serde_json::Value::from("academic-years/x/courses/y/materials/z/out.json");
                }
            }),
        ),
        (
            "table hors portée",
            "n'ont pas leur place",
            Box::new(|records, _| {
                records.push(nemo_package::PackageRecord::new(
                    "course",
                    "0190f0a0-0000-7000-8000-000000000001",
                    serde_json::json!({"id": "0190f0a0-0000-7000-8000-000000000001"}),
                ));
            }),
        ),
        (
            "remontée de répertoire",
            "non autorisé",
            Box::new(|records, builder| {
                let file = builder.add_bytes(
                    b"x".to_vec(),
                    "derived",
                    Some("academic-years/../../evil.txt"),
                );
                if let Some(material) = record_of(records, "material") {
                    material.files.push(file);
                }
            }),
        ),
        (
            "script exécutable",
            "script exécutable",
            Box::new(|records, builder| {
                let directory = material_dir(records);
                let file = builder.add_bytes(
                    b"@echo off".to_vec(),
                    "derived",
                    Some(&format!("{directory}/derived/outil.bat")),
                );
                if let Some(material) = record_of(records, "material") {
                    material.files.push(file);
                }
            }),
        ),
        (
            "programme natif déguisé",
            "programme exécutable",
            Box::new(|records, builder| {
                let directory = material_dir(records);
                let mut elf = b"\x7fELF".to_vec();
                elf.extend_from_slice(&[0_u8; 60]);
                let file = builder.add_bytes(
                    elf,
                    "derived",
                    Some(&format!("{directory}/derived/donnees.json")),
                );
                if let Some(material) = record_of(records, "material") {
                    material.files.push(file);
                }
            }),
        ),
    ];
    for (index, (label, reason, edit)) in cases.into_iter().enumerate() {
        let forged = directory.path().join(format!("forge-{index}.nemo-pack"));
        repack(&package, &forged, &*edit)?;
        let result = destination.app.plan_import(
            &forged,
            &target(None, Some(&destination.course_ref)),
            &options(),
            &mut |_| {},
        );
        match result {
            Ok(_) => {
                return Err(invalid(&format!("{label} : le package aurait dû être refusé")).into());
            }
            Err(error) => assert!(error.to_string().contains(reason), "{label} : {error}"),
        }
    }
    assert!(destination.app.list_import_plans()?.is_empty(), "aucun plan conservé");
    assert_eq!(count(&destination.app, "materials")?, 1);
    Ok(())
}

// ─── Chiffrement et code de contrôle ─────────────────────────────────────────────────

#[test]
fn an_encrypted_package_needs_its_passphrase_and_matches_its_check_code() -> TestResult {
    let directory = tempfile::tempdir()?;
    let source = populate(directory.path())?;
    let package = directory.path().join("document.nemo-pack");
    let report = source.app.export_package(
        &ExportPackageInput {
            scope: ExchangeScope::Document,
            reference: source.material_id.clone(),
            output: package.clone(),
            compression: ExportCompression::Fast,
            overwrite: false,
            include_sensitive: false,
            passphrase: Some(nemo_package::SecretString::from("cheval agrafe pile".to_owned())),
        },
        &mut |_| {},
    )?;
    assert!(report.encrypted);
    assert_eq!(report.check_code.len(), 19);
    let destination = NemoApp::initialize(directory.path().join("destination"), None)?;
    destination.create_year("2026-2027", None, None, None)?;
    destination.use_year("2026-2027")?;
    let course = destination.create_course("Statistiques", None)?.id.short_ref();
    let into = target(None, Some(&course));

    assert!(destination.plan_import(&package, &into, &options(), &mut |_| {}).is_err());
    let wrong = ImportPackageOptions {
        passphrase: Some(nemo_package::SecretString::from("mauvaise".to_owned())),
        expect_code: None,
    };
    assert!(destination.plan_import(&package, &into, &wrong, &mut |_| {}).is_err());
    let good = |code: &str| ImportPackageOptions {
        passphrase: Some(nemo_package::SecretString::from("cheval agrafe pile".to_owned())),
        expect_code: Some(code.to_owned()),
    };
    assert!(
        destination
            .plan_import(&package, &into, &good("AAAA-AAAA-AAAA-AAAA"), &mut |_| {})
            .is_err(),
        "un code annoncé différent bloque l'import"
    );
    let typed = report.check_code.to_lowercase().replace('-', " ");
    let plan = destination.plan_import(&package, &into, &good(&typed), &mut |_| {})?;
    assert!(plan.encrypted);
    assert_eq!(plan.check_code, report.check_code);
    destination.apply_import(&plan.plan_id, false, &mut |_| {})?;
    assert_eq!(destination.list_materials(Some(&course), None)?.len(), 1);
    Ok(())
}

// ─── Reprise après interruption, jamais d'écrasement ─────────────────────────────────

fn write_journal(app: &NemoApp, plan_id: &str, import_id: &str, files: &[&str]) -> TestResult {
    let mut lines = vec![serde_json::json!({ "import_id": import_id }).to_string()];
    for file in files {
        let fingerprint = Vault::fingerprint_file(app.vault().root().join(file))?;
        lines.push(serde_json::json!({ "path": file, "sha256": fingerprint.sha256 }).to_string());
    }
    lines.push("{\"path\":\"tronqu".to_owned());
    let journal = app.vault().root().join(IMPORTS_DIRECTORY).join(plan_id).join("journal.jsonl");
    std::fs::write(journal, lines.join("\n"))?;
    Ok(())
}

#[test]
fn an_interrupted_import_is_rolled_back_or_completed_without_touching_other_files() -> TestResult {
    let directory = tempfile::tempdir()?;
    let source = populate(directory.path())?;
    let package = directory.path().join("document.nemo-pack");
    export(&source.app, ExchangeScope::Document, &source.material_id, &package)?;
    let destination = NemoApp::initialize(directory.path().join("destination"), None)?;
    destination.create_year("2026-2027", None, None, None)?;
    destination.use_year("2026-2027")?;
    let course = destination.create_course("Statistiques", None)?.id.short_ref();
    let into = target(None, Some(&course));
    let root = destination.vault().root().to_path_buf();
    std::fs::create_dir_all(root.join("notes"))?;

    // Non validé en base : seuls les fichiers encore identiques à ce qu'a écrit l'import partent.
    let plan = destination.plan_import(&package, &into, &options(), &mut |_| {})?;
    std::fs::write(root.join("notes/ecrit.txt"), "écrit par l'import")?;
    std::fs::write(root.join("notes/modifie.txt"), "écrit par l'import")?;
    write_journal(
        &destination,
        &plan.plan_id,
        &uuid::Uuid::now_v7().to_string(),
        &["notes/ecrit.txt", "notes/modifie.txt"],
    )?;
    std::fs::write(root.join("notes/modifie.txt"), "modifié ensuite par l'utilisateur")?;
    let outcome = destination.apply_import(&plan.plan_id, false, &mut |_| {})?;
    assert!(!root.join("notes/ecrit.txt").exists());
    assert_eq!(
        std::fs::read_to_string(root.join("notes/modifie.txt"))?,
        "modifié ensuite par l'utilisateur"
    );

    // Calcul de plan interrompu : son extraction orpheline est retirée.
    let orphan = root.join(IMPORTS_DIRECTORY).join(uuid::Uuid::now_v7().to_string());
    std::fs::create_dir_all(orphan.join("staging"))?;
    std::fs::write(orphan.join("staging").join("manifest.json"), "{}")?;

    // Validé en base avant l'interruption : les fichiers restent, le plan est terminé.
    std::fs::write(root.join("notes/garde.txt"), "fichier de l'import validé")?;
    write_journal(&destination, &plan.plan_id, &outcome.import_id, &["notes/garde.txt"])?;
    let report = destination.plan_import(&package, &into, &options(), &mut |_| {})?;
    assert!(root.join("notes/garde.txt").is_file());
    assert!(!orphan.exists());
    assert!(!root.join(IMPORTS_DIRECTORY).join(&plan.plan_id).join("journal.jsonl").exists());
    let plans = destination.list_import_plans()?;
    assert!(plans.iter().any(|item| item.plan_id == plan.plan_id && item.state == "applied"));
    destination.abandon_import(&report.plan_id)?;
    Ok(())
}

#[test]
fn an_unreadable_import_journal_names_the_way_out_and_a_torn_utf8_tail_is_tolerated() -> TestResult
{
    let directory = tempfile::tempdir()?;
    let source = populate(directory.path())?;
    let package = directory.path().join("document.nemo-pack");
    export(&source.app, ExchangeScope::Document, &source.material_id, &package)?;
    let destination = NemoApp::initialize(directory.path().join("destination"), None)?;
    destination.create_year("2026-2027", None, None, None)?;
    destination.use_year("2026-2027")?;
    let course = destination.create_course("Statistiques", None)?.id.short_ref();
    let into = target(None, Some(&course));
    let plan = destination.plan_import(&package, &into, &options(), &mut |_| {})?;
    let plan_directory = destination.vault().root().join(IMPORTS_DIRECTORY).join(&plan.plan_id);
    let journal = plan_directory.join("journal.jsonl");

    // En-tête non UTF-8 : l'erreur dit quoi faire et quel dossier supprimer.
    std::fs::write(&journal, b"{\"bad\":\xff\xfe")?;
    let error = destination
        .plan_import(&package, &into, &options(), &mut |_| {})
        .err()
        .map(|error| error.to_string())
        .ok_or("un journal illisible doit arrêter la reprise")?;
    assert!(error.contains("nemo doctor"), "{error}");
    assert!(error.contains(&plan.plan_id), "{error}");

    // `import abandon` sort de l'impasse : le journal illisible du plan est supprimé.
    let abandoned = destination.abandon_import(&plan.plan_id)?;
    assert_eq!(abandoned.state, "abandoned");
    assert!(!journal.exists());
    let plan = destination.plan_import(&package, &into, &options(), &mut |_| {})?;
    let plan_directory = destination.vault().root().join(IMPORTS_DIRECTORY).join(&plan.plan_id);
    let journal = plan_directory.join("journal.jsonl");

    // Journal valide dont la dernière ligne est coupée au milieu d'un caractère.
    let mut bytes = serde_json::json!({ "import_id": uuid::Uuid::now_v7().to_string() })
        .to_string()
        .into_bytes();
    bytes.extend_from_slice(b"\n{\"path\":\"n\xc3");
    std::fs::write(&journal, bytes)?;
    destination.plan_import(&package, &into, &options(), &mut |_| {})?;
    assert!(!journal.exists());
    Ok(())
}

#[test]
fn a_file_appearing_after_the_plan_is_never_overwritten() -> TestResult {
    let directory = tempfile::tempdir()?;
    let source = populate(directory.path())?;
    let package = directory.path().join("document.nemo-pack");
    export(&source.app, ExchangeScope::Document, &source.material_id, &package)?;
    let destination = NemoApp::initialize(directory.path().join("destination"), None)?;
    destination.create_year("2026-2027", None, None, None)?;
    destination.use_year("2026-2027")?;
    let course = destination.create_course("Statistiques", None)?.id.short_ref();
    let plan =
        destination.plan_import(&package, &target(None, Some(&course)), &options(), &mut |_| {})?;
    // Le document ira dans le dossier du cours cible ; un fichier y apparaît entre-temps.
    let file_name = source.material_path.rsplit('/').next().unwrap_or_default();
    let relative = format!(
        "academic-years/2026-2027/courses/{course}_statistiques/materials/{}/{file_name}",
        source.material_id
    );
    let path = destination.vault().root().join(&relative);
    std::fs::create_dir_all(path.parent().ok_or_else(|| invalid("chemin"))?)?;
    std::fs::write(&path, "fichier local")?;
    assert!(destination.apply_import(&plan.plan_id, true, &mut |_| {}).is_err(), "plan périmé");
    assert_eq!(std::fs::read_to_string(&path)?, "fichier local");
    let plan =
        destination.plan_import(&package, &target(None, Some(&course)), &options(), &mut |_| {})?;
    assert_eq!(plan.conflicts.len(), 1);
    assert_eq!(plan.conflicts[0].path, relative);
    destination.apply_import(&plan.plan_id, true, &mut |_| {})?;
    assert_eq!(std::fs::read_to_string(&path)?, "fichier local");
    Ok(())
}

fn parent_directory(path: &str) -> String {
    path.rsplit_once('/').map(|(directory, _)| directory.to_owned()).unwrap_or_default()
}

#[test]
fn package_names_of_non_latin_or_reserved_labels_carry_the_short_reference() -> TestResult {
    let directory = tempfile::tempdir()?;
    let first = nemo_domain::CourseId::new();
    let second = nemo_domain::CourseId::new();
    let name = |label: &str, id: &nemo_domain::CourseId| {
        package_output_path(directory.path(), label, &id.to_string())
    };
    assert_ne!(name("数学", &first), name("日本語", &second));
    assert_eq!(
        name("数学", &first),
        directory.path().join(format!("package-{}.nemo-pack", first.short_ref()))
    );
    assert_eq!(
        name("AUX", &first),
        directory.path().join(format!("aux-{}.nemo-pack", first.short_ref()))
    );
    assert_eq!(name("Algèbre", &first), directory.path().join("algebre.nemo-pack"));
    Ok(())
}

#[test]
fn the_package_extension_is_always_applied() -> TestResult {
    let directory = tempfile::tempdir()?;
    let with = |name: &str| directory.path().join(name);
    assert_eq!(package_output_path(&with("cours.nemo-pack"), "x", ""), with("cours.nemo-pack"));
    assert_eq!(package_output_path(&with("cours.NEMO-PACK"), "x", ""), with("cours.NEMO-PACK"));
    assert_eq!(package_output_path(&with("cours"), "x", ""), with("cours.nemo-pack"));
    assert_eq!(package_output_path(&with("cours.zip"), "x", ""), with("cours.zip.nemo-pack"));
    assert_eq!(package_output_path(&with("notes.v2"), "x", ""), with("notes.v2.nemo-pack"));
    assert_eq!(
        package_output_path(directory.path(), "Apprentissage automatique", ""),
        with("apprentissage-automatique.nemo-pack"),
        "un dossier existant reçoit un nom dérivé de l'élément exporté"
    );
    let mut absent = with("partages").into_os_string();
    absent.push(std::path::MAIN_SEPARATOR_STR);
    assert_eq!(
        package_output_path(Path::new(&absent), "Anglais", ""),
        with("partages").join("anglais.nemo-pack"),
        "un chemin terminé par un séparateur désigne un dossier, jamais un fichier caché"
    );

    let source = populate(directory.path())?;
    let report =
        export(&source.app, ExchangeScope::Course, &source.course_ref, &with("sans-extension"))?;
    assert_eq!(report.path, with("sans-extension.nemo-pack").display().to_string());
    assert!(with("sans-extension.nemo-pack").is_file());
    assert!(!with("sans-extension").exists());
    Ok(())
}

#[test]
fn a_resource_removed_from_the_catalogue_is_left_out_of_the_package() -> TestResult {
    let directory = tempfile::tempdir()?;
    let source = populate(directory.path())?;
    let removed_file = directory.path().join("retire.txt");
    std::fs::write(&removed_file, "Ressource retirée ensuite du catalogue.")?;
    let removed = source.app.ingest_add(
        &removed_file,
        "professor_material",
        Some(&source.course_ref),
        Some(&source.session_ref),
    )?;
    source.app.remove_material(&removed.material.id.to_string())?;

    for (scope, reference, name) in [
        (ExchangeScope::AcademicYear, source.year_label.as_str(), "annee.nemo-pack"),
        (ExchangeScope::Course, source.course_ref.as_str(), "cours.nemo-pack"),
        (ExchangeScope::Session, source.session_ref.as_str(), "seance.nemo-pack"),
    ] {
        let report = export(&source.app, scope, reference, &directory.path().join(name))?;
        assert_eq!(report.records.get("material"), Some(&1), "{name} : seul le document actif");
        assert_eq!(report.records.get("session_material"), Some(&1), "{name}");
        assert!(report.exclusions.iter().any(|value| value == "archived_materials"));
    }
    Ok(())
}

#[test]
fn export_refuses_files_that_the_import_would_refuse_and_names_them() -> TestResult {
    let directory = tempfile::tempdir()?;
    let source = populate(directory.path())?;
    let material_directory = source.app.vault().resolve_relative(
        Path::new(&source.material_path).parent().ok_or_else(|| invalid("parent"))?,
    )?;
    // Un tel nom n'existe que sur Unix : sous Windows, `:` sépare un flux de
    // données alternatif et le fichier créé s'appellerait `notes`.
    #[cfg(unix)]
    {
        let unportable = material_directory.join("notes: v2.md");
        std::fs::write(&unportable, "notes")?;
        let refused = export(
            &source.app,
            ExchangeScope::Course,
            &source.course_ref,
            &directory.path().join("course.nemo"),
        );
        assert!(refused.is_err_and(|error| error.to_string().contains("notes: v2.md")));
        std::fs::remove_file(&unportable)?;
    }

    let program = material_directory.join("tp.bin");
    std::fs::write(&program, b"\x7fELF\x02\x01\x01\0")?;
    let refused = export(
        &source.app,
        ExchangeScope::Course,
        &source.course_ref,
        &directory.path().join("course-2.nemo"),
    );
    assert!(refused.is_err_and(|error| error.to_string().contains("tp.bin")));
    Ok(())
}

#[test]
fn export_names_a_missing_material_original_without_conflict_prefix() -> TestResult {
    let directory = tempfile::tempdir()?;
    let source = populate(directory.path())?;
    let original = source.app.vault().resolve_relative(Path::new(&source.material_path))?;
    std::fs::remove_file(&original)?;
    let refused = export(
        &source.app,
        ExchangeScope::Course,
        &source.course_ref,
        &directory.path().join("missing.nemo"),
    );
    let message =
        refused.err().ok_or_else(|| invalid("l'export aurait dû être refusé"))?.to_string();
    assert!(message.contains("l'original de la ressource"), "{message}");
    assert!(message.contains("nemo doctor"), "{message}");
    assert!(!message.contains("conflit :"), "{message}");
    assert!(!message.contains("erreur de persistance"), "{message}");
    Ok(())
}

#[test]
fn export_leaves_scratch_out_of_packs() -> TestResult {
    let directory = tempfile::tempdir()?;
    let source = populate(directory.path())?;
    let material_directory = source.app.vault().resolve_relative(
        Path::new(&source.material_path).parent().ok_or_else(|| invalid("parent"))?,
    )?;
    let clean = export(
        &source.app,
        ExchangeScope::Course,
        &source.course_ref,
        &directory.path().join("clean.nemo-pack"),
    )?;

    let run = material_directory.join("derived/audio/run-abc");
    std::fs::create_dir_all(run.join(".nemo-audio-2.partial.deepfilter/denoised"))?;
    std::fs::write(run.join(".nemo-audio-1.partial.wav"), b"partiel")?;
    std::fs::write(run.join(".nemo-audio-2.partial.deepfilter/source.wav"), b"source")?;
    std::fs::write(run.join(".nemo-audio-2.partial.deepfilter/denoised/source.wav"), b"net")?;
    std::fs::write(run.join("normalized.wav"), b"wav")?;
    let with_scratch = export(
        &source.app,
        ExchangeScope::Course,
        &source.course_ref,
        &directory.path().join("scratch.nemo-pack"),
    )?;

    assert_eq!(
        with_scratch.files,
        clean.files + 1,
        "seul `normalized.wav` s'ajoute : aucun fichier de travail n'est empaqueté"
    );
    Ok(())
}

#[test]
fn paths_that_differ_only_by_case_or_nest_in_a_file_are_refused() {
    use super::portable::refuse_path_collisions;
    assert!(refuse_path_collisions(["a/Notes.md", "a/b.md"].into_iter()).is_ok());
    assert!(refuse_path_collisions(["a/Notes.md", "a/notes.md"].into_iter()).is_err());
    assert!(refuse_path_collisions(["a/b", "a/b/c.md"].into_iter()).is_err());
    assert!(refuse_path_collisions(["a/b", "a/b.md", "a/bc/d.md"].into_iter()).is_ok());
}

#[test]
fn operation_files_must_be_cited_by_the_package_digests() -> TestResult {
    let directory = tempfile::tempdir()?;
    let source = populate(directory.path())?;
    let package = directory.path().join("annee.nemo-pack");
    export(&source.app, ExchangeScope::AcademicYear, &source.year_label, &package)?;
    let forged = directory.path().join("forge.nemo-pack");
    repack(&package, &forged, &|records, builder| {
        let file = builder.add_bytes(
            b"{}".to_vec(),
            "operation",
            Some("ai/runs/0190f0a0-0000-7000-8000-0000000000aa/result.json"),
        );
        if let Some(session) = record_of(records, "session") {
            session.files.push(file);
        }
    })?;
    let destination = NemoApp::initialize(directory.path().join("destination"), None)?;
    match destination.plan_import(&forged, &target(None, None), &options(), &mut |_| {}) {
        Ok(_) => Err(invalid("une opération non citée aurait dû être refusée").into()),
        Err(error) => {
            assert!(error.to_string().contains("ne citent pas"), "{error}");
            Ok(())
        }
    }
}

/// Références d'un niveau de l'arborescence d'un package, par type.
fn outline_references(nodes: &[PackageOutlineNode], kind: ExchangeScope) -> Vec<String> {
    let mut found = Vec::new();
    for node in nodes {
        if node.kind == kind {
            found.push(node.reference.clone());
        }
        found.extend(outline_references(&node.children, kind));
    }
    found
}

#[test]
fn a_part_of_a_package_can_be_listed_then_imported_alone() -> TestResult {
    let directory = tempfile::tempdir()?;
    let source = populate(directory.path())?;
    let date = NaiveDate::from_ymd_opt(2026, 11, 13).ok_or_else(|| invalid("date invalide"))?;
    let second = source.app.create_session(&source.course_ref, Some(date), None)?;
    let text = directory.path().join("exercices.txt");
    std::fs::write(&text, "Exercices sur la validation croisée.")?;
    let exercises = source.app.ingest_add(
        &text,
        "professor_material",
        Some(&source.course_ref),
        Some(&second.id.short_ref()),
    )?;
    let package = directory.path().join("annee.nemo-pack");
    export(&source.app, ExchangeScope::AcademicYear, &source.year_label, &package)?;

    // L'arborescence se lit sans extraire le package.
    let inspection = source.app.inspect_package(
        &package,
        false,
        &ImportPackageOptions::default(),
        &mut |_| {},
    )?;
    assert!(!inspection.verified);
    assert_eq!(outline_references(&inspection.contents, ExchangeScope::AcademicYear).len(), 1);
    assert_eq!(outline_references(&inspection.contents, ExchangeScope::Course).len(), 1);
    let sessions = outline_references(&inspection.contents, ExchangeScope::Session);
    assert_eq!(sessions.len(), 2);
    assert!(sessions.contains(&second.id.short_ref()));
    assert_eq!(outline_references(&inspection.contents, ExchangeScope::Document).len(), 2);

    // Une séance seule rejoint un cours local existant.
    let destination = NemoApp::initialize(directory.path().join("destination"), None)?;
    let year = destination.create_year("2026-2027", None, None, None)?;
    destination.use_year(&year.label)?;
    let course = destination.create_course("Statistiques", None)?;
    let mut only_second = target(None, Some(&course.id.short_ref()));
    only_second.only = vec![second.id.short_ref()];
    let plan = destination.plan_import(
        &package,
        &only_second,
        &ImportPackageOptions::default(),
        &mut |_| {},
    )?;
    assert_eq!(plan.scope, ExchangeScope::Session);
    assert_eq!(plan.selection.len(), 1);
    assert_eq!(plan.creates.get("session"), Some(&1));
    assert_eq!(plan.creates.get("material"), Some(&1));
    destination.apply_import(&plan.plan_id, false, &mut |_| {})?;
    assert_eq!(count(&destination, "courses")?, 1);
    assert_eq!(count(&destination, "sessions")?, 1);
    assert_eq!(count(&destination, "materials")?, 1);
    assert_eq!(
        query_strings(&destination, "SELECT id FROM materials")?,
        vec![exercises.material.id.to_string()]
    );
    assert!(!destination.vault().root().join(&source.material_path).exists());

    // Plusieurs séances d'un même cours gardent ce cours pour racine.
    let mut both = target(Some(&year.label), None);
    both.only = sessions.clone();
    let other = NemoApp::initialize(directory.path().join("autre"), None)?;
    let other_year = other.create_year("2026-2027 bis", None, None, None)?;
    both.into_year = Some(other_year.label.clone());
    let plan = other.plan_import(&package, &both, &ImportPackageOptions::default(), &mut |_| {})?;
    assert_eq!(plan.scope, ExchangeScope::Course);
    assert_eq!(plan.creates.get("session"), Some(&2));
    assert_eq!(plan.creates.get("academic_year"), None);

    // Une référence inconnue est refusée avant toute extraction.
    let mut unknown = target(None, Some(&course.id.short_ref()));
    unknown.only = vec!["zzzz000000000000".to_owned()];
    match destination.plan_import(&package, &unknown, &ImportPackageOptions::default(), &mut |_| {})
    {
        Ok(_) => Err(invalid("une référence inconnue aurait dû être refusée").into()),
        Err(error) => {
            assert!(error.to_string().contains("ne désigne aucune"), "{error}");
            Ok(())
        }
    }
}

#[test]
fn imports_respect_the_lifecycle_of_the_destination_course() -> TestResult {
    let directory = tempfile::tempdir()?;
    let source = populate(directory.path())?;
    let session = directory.path().join("seance.nemo-pack");
    export(&source.app, ExchangeScope::Session, &source.session_ref, &session)?;
    let course_pack = directory.path().join("cours.nemo-pack");
    export(&source.app, ExchangeScope::Course, &source.course_ref, &course_pack)?;

    let destination = NemoApp::initialize(directory.path().join("destination"), None)?;
    let year = destination.create_year("2025-2026", None, None, None)?;
    destination.use_year(&year.label)?;
    let course = destination.create_course("Statistiques", None)?;
    let course_ref = course.id.short_ref();
    let plan_into = |reference: &str, package: &Path| {
        destination.plan_import(
            package,
            &target(None, Some(reference)),
            &ImportPackageOptions::default(),
            &mut |_| {},
        )
    };

    // Terminé : une nouvelle séance (et ses documents) est refusée.
    destination.end_course(&course_ref)?;
    let refused = plan_into(&course_ref, &session);
    assert!(refused.is_err_and(|error| error.to_string().contains("terminé")));
    // Archivé : rien ne s'ajoute.
    destination.archive_course(&course_ref)?;
    assert!(
        plan_into(&course_ref, &session).is_err_and(|error| error.to_string().contains("archivé"))
    );

    // En cours : l'import passe ; terminé ensuite, réimporter le même cours (rien
    // de nouveau) reste possible.
    destination.reopen_course(&course_ref)?;
    let plan = plan_into(&course_ref, &session)?;
    destination.apply_import(&plan.plan_id, false, &mut |_| {})?;
    assert_eq!(count(&destination, "session_materials")?, 1);

    // Un cours importé puis archivé : réimporter le même package (rien de
    // nouveau) reste permis.
    let other = NemoApp::initialize(directory.path().join("autre"), None)?;
    let other_year = other.create_year("2026-2027", None, None, None)?;
    other.use_year(&other_year.label)?;
    let plan_course = |app: &NemoApp| {
        app.plan_import(
            &course_pack,
            &target(Some(&other_year.label), None),
            &ImportPackageOptions::default(),
            &mut |_| {},
        )
    };
    let imported = plan_course(&other)?;
    other.apply_import(&imported.plan_id, false, &mut |_| {})?;
    let imported_course = other
        .list_courses(Some(&other_year.label))?
        .into_iter()
        .next()
        .ok_or_else(|| invalid("cours importé absent"))?;
    other.archive_course(&imported_course.id.short_ref())?;
    let again = plan_course(&other)?;
    assert!(again.creates.is_empty(), "rien de nouveau : l'import reste permis");
    Ok(())
}

#[test]
fn export_destinations_are_checked_with_actionable_messages() -> TestResult {
    let directory = tempfile::tempdir()?;
    let existing = directory.path().join("deja.nemo-pack");
    std::fs::write(&existing, "x")?;
    let refused = check_export_output(&existing, false).err().map(|error| error.to_string());
    let refused = refused.ok_or_else(|| invalid("destination existante acceptée"))?;
    assert!(refused.contains("existe déjà") && refused.contains("--force"), "{refused}");
    assert!(!refused.contains("conflit"), "{refused}");
    assert!(check_export_output(&existing, true).is_ok());
    assert!(check_export_output(directory.path(), false).is_ok());
    assert!(check_export_output(&directory.path().join("nouveau.nemo-pack"), false).is_ok());

    let missing = directory.path().join("nodir").join("x.nemo-pack");
    let message = check_export_output(&missing, false).err().map(|error| error.to_string());
    let message = message.ok_or_else(|| invalid("dossier absent accepté"))?;
    assert!(message.contains("nodir") && message.contains("n'existe pas"), "{message}");

    let new_directory = format!("{}/nouveau/", directory.path().display());
    let message = check_export_output(Path::new(&new_directory), false)
        .err()
        .map(|error| error.to_string())
        .ok_or_else(|| invalid("dossier de sortie absent accepté"))?;
    assert!(message.contains("nouveau") && message.contains("n'existe pas"), "{message}");

    let wrong = package_error(nemo_package::PackageError::WrongPassphrase).to_string();
    assert!(!wrong.contains("conflit") && wrong.contains("relance"), "{wrong}");
    // Un en-tête altéré donne la même erreur qu'une phrase fausse : le message le dit et
    // oriente vers le code de contrôle.
    assert!(wrong.contains("en-tête") && wrong.contains("--expect"), "{wrong}");
    let absent = package_write_error(
        nemo_package::PackageError::Io(std::io::ErrorKind::NotFound.into()),
        &missing,
    )
    .to_string();
    assert!(absent.contains("nodir") && !absent.contains("fichier absent"), "{absent}");
    let denied = package_write_error(
        nemo_package::PackageError::Io(std::io::ErrorKind::PermissionDenied.into()),
        &missing,
    )
    .to_string();
    assert!(denied.contains("nodir") && denied.contains("--output"), "{denied}");
    Ok(())
}

#[test]
fn a_source_file_error_names_the_file_not_the_destination() {
    let message = package_write_error(
        nemo_package::PackageError::Source {
            path: PathBuf::from("/vault/cours/support.txt"),
            error: std::io::ErrorKind::NotFound.into(),
        },
        Path::new("/sortie/existe/x.nemo-pack"),
    )
    .to_string();
    assert!(message.contains("support.txt"), "{message}");
    assert!(!message.contains("--output") && !message.contains("n'existe pas"), "{message}");
}

#[test]
fn export_destination_check_finds_an_existing_file_inside_a_folder_output() -> TestResult {
    let directory = tempfile::tempdir()?;
    let source = populate(directory.path())?;
    let folder = directory.path().join("sortie");
    std::fs::create_dir(&folder)?;
    let existing = package_output_path(&folder, "Apprentissage automatique", "");
    std::fs::write(&existing, "x")?;
    let refused = source
        .app
        .check_export_destination(ExchangeScope::Course, &source.course_ref, &folder, false)
        .err()
        .map(|error| error.to_string())
        .ok_or_else(|| invalid("fichier existant accepté"))?;
    assert!(refused.contains("existe déjà") && refused.contains("--force"), "{refused}");
    source.app.check_export_destination(
        ExchangeScope::Course,
        &source.course_ref,
        &folder,
        true,
    )?;
    Ok(())
}

#[cfg(unix)]
#[test]
fn export_precheck_does_not_guess_write_access_from_folder_attributes() -> TestResult {
    use std::os::unix::fs::PermissionsExt;
    let directory = tempfile::tempdir()?;
    std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o555))?;
    let outcome = check_export_output(&directory.path().join("x.nemo-pack"), false);
    std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o755))?;
    assert!(outcome.is_ok(), "{outcome:?}");
    Ok(())
}

#[test]
fn sizes_use_a_decimal_comma() {
    assert_eq!(human_bytes(1_572_864), "1,5 Mio");
    assert_eq!(human_bytes(512), "512 o");
}

#[test]
fn a_session_held_by_another_course_is_refused_naming_that_course() -> TestResult {
    let directory = tempfile::tempdir()?;
    let source = populate(directory.path())?;
    let session = directory.path().join("seance.nemo-pack");
    export(&source.app, ExchangeScope::Session, &source.session_ref, &session)?;

    let destination = NemoApp::initialize(directory.path().join("destination"), None)?;
    let year = destination.create_year("2025-2026", None, None, None)?;
    destination.use_year(&year.label)?;
    let first = destination.create_course("Statistiques", None)?;
    let other = destination.create_course("Algèbre", None)?;
    let plan = destination.plan_import(
        &session,
        &target(None, Some(&first.id.short_ref())),
        &ImportPackageOptions::default(),
        &mut |_| {},
    )?;
    destination.apply_import(&plan.plan_id, false, &mut |_| {})?;

    let error = destination
        .plan_import(
            &session,
            &target(None, Some(&other.id.short_ref())),
            &ImportPackageOptions::default(),
            &mut |_| {},
        )
        .err()
        .ok_or("l'import dans un autre cours aurait dû être refusé")?;
    let message = error.to_string();
    assert!(message.contains("« Statistiques »"), "{message}");
    assert!(message.contains("sans --into-course"), "{message}");
    Ok(())
}

#[test]
fn a_mistyped_destination_fails_before_any_extraction() -> TestResult {
    let directory = tempfile::tempdir()?;
    let source = populate(directory.path())?;
    let package = directory.path().join("cours.nemo-pack");
    export(&source.app, ExchangeScope::Course, &source.course_ref, &package)?;
    let destination = NemoApp::initialize(directory.path().join("destination"), None)?;
    let year = destination.create_year("2025-2026", None, None, None)?;
    destination.use_year(&year.label)?;

    let mut steps = Vec::new();
    for wrong in [target(None, Some("inexistant")), target(Some("inexistante"), None)] {
        let result = destination.plan_import(
            &package,
            &wrong,
            &ImportPackageOptions::default(),
            &mut |event| steps.push(format!("{event:?}")),
        );
        assert!(result.is_err());
    }
    let mut into_session = target(Some(&year.label), None);
    into_session.into_session = Some("x".to_owned());
    assert!(
        destination
            .plan_import(&package, &into_session, &ImportPackageOptions::default(), &mut |event| {
                steps.push(format!("{event:?}"));
            })
            .is_err()
    );
    assert!(steps.is_empty(), "aucune extraction ni calcul avant l'erreur : {steps:?}");
    let staging = destination.vault().root().join(".nemo/imports");
    let leftovers = std::fs::read_dir(&staging).map_or(0, |entries| entries.count());
    assert_eq!(leftovers, 0);
    Ok(())
}

#[test]
fn a_year_folder_created_before_reserved_names_were_avoided_is_exported_portably() -> TestResult {
    let directory = tempfile::tempdir()?;
    let app = NemoApp::initialize(directory.path().join("source"), None)?;
    let year = app.create_year("Aux", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Maths", None)?;
    let text = directory.path().join("notes.txt");
    std::fs::write(&text, "Des notes.")?;
    let material = app.ingest_add(&text, "other", Some(&course.id.short_ref()), None)?;
    let reserved_free = format!("academic-years/aux-{}/", year.id.short_ref());
    assert!(
        material.material.stored_path.starts_with(&reserved_free),
        "{}",
        material.material.stored_path
    );

    // Vault d'une version antérieure : le dossier s'appelait `aux`.
    let root = app.vault().root().to_path_buf();
    nemo_fs::rename_dir_no_replace(
        &root.join(format!("academic-years/aux-{}", year.id.short_ref())),
        &root.join("academic-years/aux"),
    )?;
    // Le dossier existant est réutilisé : l'année n'est jamais coupée en deux.
    assert_eq!(app.year_directory("Aux", &year.id.short_ref()), "aux");
    let second = directory.path().join("autres.txt");
    std::fs::write(&second, "D'autres notes.")?;
    let later = app.ingest_add(&second, "other", Some(&course.id.short_ref()), None)?;
    assert!(later.material.stored_path.starts_with("academic-years/aux/"));
    assert!(!root.join(&reserved_free).exists());
    connection_rewrite(&root, &reserved_free)?;
    let package = directory.path().join("annee.nemo-pack");
    export(&app, ExchangeScope::AcademicYear, "Aux", &package)?;
    let other = NemoApp::initialize(directory.path().join("destination"), None)?;
    let plan = other.plan_import(
        &package,
        &target(None, None),
        &ImportPackageOptions::default(),
        &mut |_| {},
    )?;
    other.apply_import(&plan.plan_id, false, &mut |_| {})?;
    let materials = other.list_materials(None, None)?;
    assert_eq!(materials.len(), 2);
    assert!(materials.iter().all(|item| item.stored_path.starts_with("academic-years/aux-")));
    assert!(other.vault().root().join(&materials[0].stored_path).is_file());
    Ok(())
}

#[test]
fn year_import_refuses_a_label_sharing_the_folder_of_a_local_year() -> TestResult {
    let directory = tempfile::tempdir()?;
    let app = NemoApp::initialize(directory.path().join("source"), None)?;
    let year = app.create_year("2025/2026", None, None, None)?;
    let package = directory.path().join("annee.nemo-pack");
    export(&app, ExchangeScope::AcademicYear, &year.label, &package)?;
    let other = NemoApp::initialize(directory.path().join("destination"), None)?;
    other.create_year("2025-2026", None, None, None)?;
    let refused = other
        .plan_import(&package, &target(None, None), &ImportPackageOptions::default(), &mut |_| {})
        .err()
        .map(|error| error.to_string())
        .unwrap_or_default();
    assert!(refused.contains("--into-year"), "{refused}");
    Ok(())
}

/// Les chemins déjà enregistrés pointent sous l'ancien dossier réservé.
fn connection_rewrite(root: &std::path::Path, from: &str) -> TestResult {
    let connection = rusqlite::Connection::open(root.join(".nemo/state.sqlite3"))?;
    connection.execute(
        "UPDATE materials SET stored_path = replace(stored_path, ?1, 'academic-years/aux/')",
        [from],
    )?;
    Ok(())
}

#[cfg(unix)]
#[test]
fn inspecting_a_package_reached_through_a_symbolic_link_works() -> TestResult {
    let directory = tempfile::tempdir()?;
    let source = populate(directory.path())?;
    let package = directory.path().join("cours.nemo-pack");
    export(&source.app, ExchangeScope::Course, &source.course_ref, &package)?;
    let link = directory.path().join("lien.nemo-pack");
    std::os::unix::fs::symlink(&package, &link)?;
    for verify in [false, true] {
        let inspection = source.app.inspect_package(
            &link,
            verify,
            &ImportPackageOptions::default(),
            &mut |_| {},
        )?;
        assert_eq!(inspection.scope, ExchangeScope::Course);
    }
    Ok(())
}

#[test]
fn package_labels_cannot_forge_lines_in_plan_or_outline() -> TestResult {
    let directory = tempfile::tempdir()?;
    let source = NemoApp::initialize(directory.path().join("source"), None)?;
    let year = source.create_year("2026-2027", None, None, None)?;
    let exported = directory.path().join("annee.nemo-pack");
    export(&source, ExchangeScope::AcademicYear, &year.label, &exported)?;
    // Un package fabriqué à la main peut porter un libellé que Nemo n'aurait pas écrit.
    let package = directory.path().join("forge.nemo-pack");
    repack_with_label(&exported, &package, Some("Ann\nDéjà présent : 99 forged"), &|_, _| {})?;

    let destination = NemoApp::initialize(directory.path().join("destination"), None)?;
    let report = destination.plan_import(&package, &target(None, None), &options(), &mut |_| {})?;
    let label = report.label.unwrap_or_default();
    assert!(!label.chars().any(char::is_control), "{label:?}");
    assert!(label.contains("forged"), "{label:?}");

    let inspection = destination.inspect_package(&package, false, &options(), &mut |_| {})?;
    for node in &inspection.contents {
        assert!(!node.label.chars().any(char::is_control), "{:?}", node.label);
    }
    Ok(())
}

#[test]
fn a_package_with_two_topics_of_the_same_slug_is_refused_at_the_plan() -> TestResult {
    let directory = tempfile::tempdir()?;
    let source = populate(directory.path())?;
    let package = directory.path().join("cours.nemo-pack");
    export(&source.app, ExchangeScope::Course, &source.course_ref, &package)?;
    let forged = directory.path().join("doublon.nemo-pack");
    repack(&package, &forged, &|records, _| {
        let Some(topic) = records.iter().find(|record| record.entity_type == "topic").cloned()
        else {
            return;
        };
        let other = "0190f0a0-0000-7000-8000-0000000000aa";
        let mut copy = topic;
        copy.id = nemo_package::record_id("topic", other);
        copy.origin_id = other.to_owned();
        copy.data["id"] = serde_json::Value::from(other);
        records.push(copy);
    })?;
    let destination = NemoApp::initialize(directory.path().join("destination"), None)?;
    destination.create_year("2026-2027", None, None, None)?;
    destination.use_year("2026-2027")?;
    let course = destination.create_course("Statistiques", None)?.id.short_ref();
    let message = destination
        .plan_import(&forged, &target(None, Some(&course)), &options(), &mut |_| {})
        .err()
        .ok_or_else(|| invalid("le doublon aurait dû être refusé au plan"))?
        .to_string();
    assert!(
        message.contains("package refusé") && message.contains("même nom simplifié"),
        "{message}"
    );
    assert!(!message.contains("UNIQUE"), "{message}");
    assert!(destination.list_import_plans()?.is_empty());
    Ok(())
}

#[test]
fn a_refusal_at_apply_names_the_way_out_of_the_planned_plan() {
    let refused = super::apply::with_abandon_hint(
        CoreError::Conflict("package refusé : doublon".to_owned()),
        "0190f0a0-0000-7000-8000-0000000000cc",
    )
    .to_string();
    assert!(refused.contains("nemo import abandon <plan>"), "{refused}");
    assert!(refused.contains("0190f0a0-0000-7000-8000-0000000000cc"), "{refused}");
    assert!(refused.contains("rien n'a été importé"), "{refused}");
    let other = super::apply::with_abandon_hint(CoreError::Persistence("disque".to_owned()), "x");
    assert!(matches!(other, CoreError::Persistence(_)));
}

#[test]
fn a_document_whose_original_was_edited_by_hand_is_not_exported() -> TestResult {
    let directory = tempfile::tempdir()?;
    let source = populate(directory.path())?;
    let original = source.app.vault().resolve_relative(Path::new(&source.material_path))?;
    std::fs::write(&original, "Texte réécrit à la main, plus long que l'original.")?;
    let package = directory.path().join("edite.nemo-pack");
    let message = export(&source.app, ExchangeScope::Document, &source.material_id, &package)
        .err()
        .ok_or_else(|| invalid("l'export aurait dû être refusé"))?
        .to_string();
    assert!(message.contains("a changé") && message.contains("support.txt"), "{message}");
    assert!(message.contains("nemo restore"), "{message}");
    assert!(!package.exists());
    Ok(())
}

#[test]
fn verifying_a_package_checks_each_original_against_its_card() -> TestResult {
    let directory = tempfile::tempdir()?;
    let source = populate(directory.path())?;
    let package = directory.path().join("document.nemo-pack");
    export(&source.app, ExchangeScope::Document, &source.material_id, &package)?;
    let forged = directory.path().join("fiche.nemo-pack");
    repack(&package, &forged, &|records, _| {
        if let Some(material) = record_of(records, "material") {
            material.data["size_bytes"] = serde_json::Value::from(1);
        }
    })?;
    let message = source
        .app
        .inspect_package(&forged, true, &ImportPackageOptions::default(), &mut |_| {})
        .err()
        .ok_or_else(|| invalid("la vérification aurait dû refuser la fiche"))?
        .to_string();
    assert!(message.contains("ne correspond pas à sa fiche"), "{message}");
    Ok(())
}

#[test]
fn names_that_differ_only_by_unicode_form_or_case_collide() {
    use super::portable::refuse_path_collisions;
    let composed = "a/\u{e9}.txt";
    let decomposed = "a/e\u{301}.txt";
    assert!(refuse_path_collisions([composed, decomposed].into_iter()).is_err());
    assert!(refuse_path_collisions([composed, "a/\u{c9}.txt"].into_iter()).is_err());
    assert!(refuse_path_collisions([composed, "a/e.txt"].into_iter()).is_ok());
}

#[test]
fn a_course_whose_name_is_taken_in_the_year_is_refused_even_with_another_slug() -> TestResult {
    let directory = tempfile::tempdir()?;
    let source = NemoApp::initialize(directory.path().join("source"), None)?;
    let year = source.create_year("2026-2027", None, None, None)?;
    source.use_year(&year.label)?;
    let course = source.create_course("Definition", None)?;
    let package = directory.path().join("cours.nemo-pack");
    export(&source, ExchangeScope::Course, &course.id.short_ref(), &package)?;
    // Le slug du package porte la référence d'origine, comme celui d'un cours d'un autre vault.
    let tagged = directory.path().join("cours-slug.nemo-pack");
    repack(&package, &tagged, &|records, _| {
        if let Some(record) = record_of(records, "course") {
            record.data["slug"] = serde_json::Value::from("definition-01a236d347f43d9e");
        }
    })?;
    let package = tagged;

    let destination = NemoApp::initialize(directory.path().join("destination"), None)?;
    let local_year = destination.create_year("2026-2027", None, None, None)?;
    destination.use_year(&local_year.label)?;
    let local = destination.create_course("Définition", None)?;
    assert_eq!(local.slug, "definition");
    let message = destination
        .plan_import(
            &package,
            &target(Some(&local_year.label), None),
            &ImportPackageOptions::default(),
            &mut |_| {},
        )
        .err()
        .ok_or_else(|| invalid("le nom déjà pris aurait dû être refusé au plan"))?
        .to_string();
    assert!(message.contains("--into-course"), "{message}");
    Ok(())
}

#[test]
fn a_year_import_merges_courses_and_topics_that_share_a_name_with_another_slug() -> TestResult {
    let directory = tempfile::tempdir()?;
    let source = populate(directory.path())?;
    let package = directory.path().join("annee.nemo-pack");
    export(&source.app, ExchangeScope::AcademicYear, &source.year_label, &package)?;
    let tagged = directory.path().join("annee-slugs.nemo-pack");
    repack(&package, &tagged, &|records, _| {
        if let Some(record) = record_of(records, "course") {
            record.data["slug"] = serde_json::Value::from("apprentissage-automatique-01a236d3");
        }
        if let Some(record) = record_of(records, "topic") {
            record.data["slug"] = serde_json::Value::from("regularisation-01a236d3");
        }
    })?;
    let package = tagged;

    let destination = NemoApp::initialize(directory.path().join("destination"), None)?;
    let year = destination.create_year("Cible", None, None, None)?;
    destination.use_year(&year.label)?;
    // Même nom que « Apprentissage automatique », sans accent ni majuscule : autre slug.
    let local = destination.create_course("APPRENTISSAGE AUTOMATIQUE", None)?;
    destination.create_topic(
        "Regularisation",
        Some(&local.id.short_ref()),
        None,
        Vec::new(),
        None,
    )?;
    let plan = destination.plan_import(
        &package,
        &target(Some(&year.label), None),
        &ImportPackageOptions::default(),
        &mut |_| {},
    )?;
    destination.apply_import(&plan.plan_id, false, &mut |_| {})?;
    assert_eq!(count(&destination, "courses")?, 1);
    assert_eq!(count(&destination, "topics")?, 1);
    Ok(())
}

#[test]
fn a_refused_check_code_shows_the_typed_code_in_plain_ascii() {
    let message = super::check_code_mismatch("AAAA\u{2011}BBBB\u{200b}", "CCCC-DDDD").to_string();
    assert!(message.contains(r"AAAA\u{2011}BBBB\u{200B}"), "{message}");
    assert!(message.contains("ne l'importe pas"), "{message}");
}
