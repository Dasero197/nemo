//! Tests de la compilation PDF avec un faux compilateur Typst.

#![allow(clippy::expect_used)]

use std::{
    fs::{self, OpenOptions},
    io::Write,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Command,
    thread,
    time::Duration,
};

use nemo_export::{ApprovedDigestDocument, ElementCategory, PdfTheme};

#[cfg(target_os = "linux")]
use super::compile::typst_version;
use super::{
    compile::{
        COMPILE_TIMEOUT, TypstDiagnostics, compile_pdf_document_with_binary, theme_font_coverage,
        typst_version_within,
    },
    demo::validation_fixture,
    manifest::sha256_hex,
    publish::{pdf_manifest_path, resolve_pdf_output},
    themes::{ThemeBundle, copy_theme_assets, validate_theme_name},
    *,
};

fn test_document() -> ApprovedDigestDocument {
    validation_fixture().expect("document de test")
}

fn fake_typst(directory: &Path, contents: &str) -> PathBuf {
    let path = directory.join("typst");
    let contents = contents.strip_prefix("#!/bin/sh\n").expect("shebang du faux compilateur");
    let temporary = directory.join("typst.fixture-tmp");
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)
        .expect("création du faux compilateur temporaire");
    file.write_all(
        format!(
            "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then printf 'typst 0.15.1\\n'; exit 0; fi\n{contents}"
        ).as_bytes(),
    )
    .expect("écriture du faux compilateur");
    file.sync_all().expect("synchronisation du faux compilateur");
    let mut permissions = file.metadata().expect("métadonnées").permissions();
    permissions.set_mode(0o700);
    file.set_permissions(permissions).expect("permissions exécutables");
    drop(file);
    fs::rename(&temporary, &path).expect("publication atomique du faux compilateur");
    path
}

#[cfg(target_os = "linux")]
#[test]
fn typst_version_retries_transient_text_file_busy() {
    let root = tempfile::tempdir().expect("répertoire temporaire");
    let binary = fake_typst(root.path(), "#!/bin/sh\necho 'PDF fixture' > \"$2\"\n");
    let writer =
        OpenOptions::new().write(true).open(&binary).expect("ouverture d'écriture du binaire");
    let releaser = thread::spawn(move || {
        thread::sleep(Duration::from_millis(75));
        drop(writer);
    });
    let version = typst_version(&binary);
    assert!(releaser.join().is_ok(), "le thread de libération doit se terminer");
    assert_eq!(version.expect("la sonde Typst doit réessayer ETXTBSY"), "typst 0.15.1");
}

#[test]
fn initializes_lists_and_loads_a_named_theme_without_overwriting() {
    let root = tempfile::tempdir().expect("répertoire temporaire");
    let themes = root.path().join("themes");
    initialize_theme(&themes, "academic").expect("initialisation du thème");
    let bundle = load_theme(&themes, "academic").expect("chargement du thème");
    assert_eq!(bundle.theme.theme.name, "academic");
    assert!(bundle.template.contains("kit.render_item"));
    assert_eq!(list_themes(&themes).expect("liste des thèmes").themes, ["academic"]);
    assert!(initialize_theme(&themes, "academic").is_err());
}

#[test]
fn a_stray_directory_or_link_does_not_block_the_theme_list() {
    let directory = tempfile::tempdir().expect("répertoire temporaire");
    let themes = directory.path().join("themes");
    initialize_theme(&themes, "academic").expect("thème");
    fs::create_dir(themes.join(".git")).expect("dossier caché");
    fs::create_dir(themes.join("mon theme")).expect("nom inadmissible");
    std::os::unix::fs::symlink(themes.join("academic"), themes.join("lnk")).expect("lien");
    let listing = list_themes(&themes).expect("liste");
    assert_eq!(listing.themes, ["academic"]);
    assert_eq!(listing.ignored, [themes.join("lnk"), themes.join("mon theme")]);
}

#[test]
fn a_directory_without_theme_toml_is_reported_and_refused_with_a_remedy() {
    let directory = tempfile::tempdir().expect("répertoire temporaire");
    let themes = directory.path().join("themes");
    initialize_theme(&themes, "academic").expect("thème");
    fs::create_dir(themes.join("stray")).expect("dossier vide");
    let listing = list_themes(&themes).expect("liste");
    assert_eq!(listing.themes, ["academic"]);
    assert_eq!(listing.incomplete, [themes.join("stray")]);
    let message = format!("{:#}", load_theme(&themes, "stray").expect_err("refus"));
    assert!(message.contains("incomplet") && message.contains("theme.toml"), "{message}");
    assert!(message.contains("nemo config pdf theme init stray"), "{message}");
    assert!(!message.contains("os error"), "{message}");
}

#[test]
fn an_existing_output_is_refused_with_a_way_out() {
    let directory = tempfile::tempdir().expect("répertoire temporaire");
    let existing = directory.path().join("lab.pdf.manifest.json");
    fs::write(&existing, b"x").expect("fichier");
    let message =
        format!("{:#}", super::publish::ensure_output_absent(&existing).expect_err("refus"));
    assert!(message.contains("existe déjà"), "{message}");
    assert!(message.contains("--output") && message.contains(".manifest.json"), "{message}");
}

#[test]
fn rejects_theme_path_traversal_links_and_remote_package_imports() {
    let root = tempfile::tempdir().expect("répertoire temporaire");
    let themes = root.path().join("themes");
    initialize_theme(&themes, "academic").expect("initialisation du thème");
    fs::write(
        themes.join("academic").join("template.typ"),
        "#import \"@preview/example:1.0.0\": thing",
    )
    .expect("écriture du template");
    assert!(load_theme(&themes, "academic").is_err());
    assert!(validate_theme_name("../outside").is_err());
}

#[test]
fn refuses_symbolic_theme_assets_and_invalid_pdf_destinations() {
    let root = tempfile::tempdir().expect("répertoire temporaire");
    let themes = root.path().join("themes");
    initialize_theme(&themes, "academic").expect("initialisation du thème");
    let assets = themes.join("academic").join("assets");
    let outside = root.path().join("outside.png");
    fs::write(&outside, b"image").expect("asset externe");
    std::os::unix::fs::symlink(&outside, assets.join("linked.png")).expect("lien d'asset");
    let destination = tempfile::tempdir().expect("répertoire de staging");
    fs::create_dir(destination.path().join("assets")).expect("dossier assets");
    assert!(copy_theme_assets(&assets, &destination.path().join("assets")).is_err());

    assert!(resolve_pdf_output(&root.path().join("output.typ")).is_err());
}

#[test]
fn typst_only_sees_the_fonts_shipped_with_nemo() {
    let root = tempfile::tempdir().expect("répertoire temporaire");
    // Le faux Typst échoue si une option manque ou si Inter n'a pas été
    // écrite dans le dossier de polices qu'on lui désigne.
    let fake = fake_typst(
        root.path(),
        "#!/bin/sh\nseen=0\nfonts=\"\"\nprevious=\"\"\nfor argument do\n  case \"$argument\" in --ignore-system-fonts|--ignore-embedded-fonts) seen=$((seen + 1)) ;; esac\n  if [ \"$previous\" = \"--font-path\" ] && [ -z \"$fonts\" ]; then fonts=\"$argument\"; fi\n  previous=\"$argument\"\n  output=\"$argument\"\ndone\n[ \"$seen\" = 2 ] || exit 3\n[ -f \"$fonts/inter/Inter-Regular.ttf\" ] || exit 4\nprintf '%%PDF-1.7\\n%%%%EOF\\n' > \"$output\"\n",
    );
    compile_pdf_document_with_binary(
        &test_document(),
        &PdfTheme::default(),
        None,
        &root.path().join("isolated.pdf"),
        &fake,
        COMPILE_TIMEOUT,
    )
    .expect("compilation isolée des polices système");
}

fn diagnostics(chunks: &[&[u8]]) -> TypstDiagnostics {
    let mut diagnostics = TypstDiagnostics::new();
    for chunk in chunks {
        diagnostics.push(chunk);
    }
    diagnostics.finish()
}

#[test]
fn an_unknown_font_is_an_error_not_a_silent_substitution() {
    assert!(diagnostics(&[b"warning: something else\n"]).reject_unknown_fonts().is_ok());
    let error = diagnostics(&[
        "warning: unknown font family: arial\n  ┌─ main.typ:1:16\nwarning: unknown font family: arial"
            .as_bytes(),
    ])
    .reject_unknown_fonts()
    .expect_err("police inconnue refusée")
    .to_string();
    assert!(error.contains("police introuvable : arial."));
    assert!(error.contains("Inter"));
}

/// Un avertissement de police au milieu d'une longue sortie, coupé entre deux
/// lectures, est relevé même si cette partie n'est pas gardée.
#[test]
fn an_unknown_font_amid_a_long_output_is_still_found() {
    let noise = "warning: unused variable\n".repeat(4_000);
    let error = diagnostics(&[
        noise.as_bytes(),
        b"warning: unknown font fam",
        b"ily: comic\n",
        noise.as_bytes(),
    ])
    .reject_unknown_fonts()
    .expect_err("police inconnue refusée")
    .to_string();
    assert!(error.contains("police introuvable : comic."), "{error}");
}

#[test]
fn compilation_publishes_a_valid_pdf_without_overwriting() {
    let root = tempfile::tempdir().expect("répertoire temporaire");
    let fake = fake_typst(
        root.path(),
        "#!/bin/sh\nfor output do :; done\nprintf '%%PDF-1.7\\n%%%%EOF\\n' > \"$output\"\n",
    );
    let output = root.path().join("result.pdf");
    let theme = PdfTheme::default();
    compile_pdf_document_with_binary(
        &test_document(),
        &theme,
        None,
        &output,
        &fake,
        COMPILE_TIMEOUT,
    )
    .expect("génération du PDF");
    assert!(fs::read(&output).expect("PDF").starts_with(b"%PDF-"));
    let manifest_path = pdf_manifest_path(&output).expect("chemin du manifeste");
    let manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(&manifest_path).expect("manifeste PDF"))
            .expect("JSON du manifeste");
    assert_eq!(manifest["artifact_kind"], "pdf_export_manifest");
    assert_eq!(manifest["schema_version"], 1);
    assert_eq!(manifest["document"]["digest_run_reference"], "fixture");
    assert_eq!(manifest["document"]["review_revision"], 1);
    assert_eq!(manifest["document"]["profile"], "understanding");
    assert_eq!(manifest["document"]["selected_categories"], serde_json::json!(["definition"]));
    assert_eq!(
        manifest["document"]["source_resources"],
        serde_json::json!([{"resource_id": "fixture", "resource_title": null}])
    );
    assert_eq!(manifest["typst_version"], "typst 0.15.1");
    assert_eq!(manifest["template"]["kind"], "built_in");
    assert_eq!(manifest["assets"], serde_json::json!([]));
    assert_eq!(manifest["fonts"].as_array().map(Vec::len), Some(nemo_export::BUNDLED_FONTS.len()));
    assert_eq!(manifest["pdf"]["sha256"], sha256_hex(&fs::read(&output).expect("contenu PDF")));
    assert_eq!(
        manifest["pdf"]["size_bytes"],
        fs::metadata(&output).expect("métadonnées PDF").len()
    );
    assert!(
        compile_pdf_document_with_binary(
            &test_document(),
            &theme,
            None,
            &output,
            &fake,
            COMPILE_TIMEOUT,
        )
        .is_err()
    );

    let conflicting_output = root.path().join("reserved.pdf");
    fs::write(
        pdf_manifest_path(&conflicting_output).expect("chemin du manifeste"),
        b"existing manifest",
    )
    .expect("manifeste préexistant");
    assert!(
        compile_pdf_document_with_binary(
            &test_document(),
            &theme,
            None,
            &conflicting_output,
            &fake,
            COMPILE_TIMEOUT,
        )
        .is_err()
    );
    assert!(!conflicting_output.exists());
}

#[test]
fn custom_manifest_records_theme_template_and_asset_hashes() {
    let root = tempfile::tempdir().expect("répertoire temporaire");
    let fake = fake_typst(
        root.path(),
        "#!/bin/sh\nfor output do :; done\nprintf '%%PDF-1.7\\n%%%%EOF\\n' > \"$output\"\n",
    );
    let themes = root.path().join("themes");
    initialize_theme(&themes, "academic").expect("initialisation du thème");
    let asset_path = themes.join("academic").join("assets").join("logo.png");
    fs::write(&asset_path, b"fake-png-content").expect("asset de thème");
    let bundle = load_theme(&themes, "academic").expect("chargement du thème");
    let output = root.path().join("custom.pdf");
    let mut document = test_document();
    document.sections[0].items[0].evidence[0].resource_title =
        Some("Cours de mathématiques.pdf".to_owned());
    let manifest_path = compile_pdf_document_with_binary(
        &document,
        &bundle.theme,
        Some(&bundle),
        &output,
        &fake,
        COMPILE_TIMEOUT,
    )
    .expect("génération PDF et manifeste");
    let manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(manifest_path).expect("manifeste PDF"))
            .expect("JSON du manifeste");
    assert_eq!(manifest["template"]["kind"], "custom");
    assert_eq!(manifest["template"]["sha256"], sha256_hex(bundle.template.as_bytes()));
    assert_eq!(manifest["theme"]["sha256"], sha256_hex(&bundle.theme_source));
    assert_eq!(
        manifest["document"]["source_resources"],
        serde_json::json!([{
            "resource_id": "fixture",
            "resource_title": "Cours de mathématiques.pdf"
        }])
    );
    assert_eq!(manifest["assets"][0]["path"], "logo.png");
    assert_eq!(
        manifest["assets"][0]["sha256"],
        sha256_hex(&fs::read(asset_path).expect("contenu asset"))
    );
}

#[test]
fn compilation_errors_are_reported_and_timeout_is_enforced() {
    let root = tempfile::tempdir().expect("répertoire temporaire");
    let corrupt = fake_typst(
        root.path(),
        "#!/bin/sh\nfor output do :; done\nprintf 'not a valid pdf\\n' > \"$output\"\n",
    );
    let corrupt_output = root.path().join("corrupt.pdf");
    assert!(
        compile_pdf_document_with_binary(
            &test_document(),
            &PdfTheme::default(),
            None,
            &corrupt_output,
            &corrupt,
            COMPILE_TIMEOUT,
        )
        .expect_err("un fichier invalide doit être refusé")
        .to_string()
        .contains("en-tête PDF")
    );
    assert!(!corrupt_output.exists());

    let failing = fake_typst(root.path(), "#!/bin/sh\necho 'fixture failure' >&2\nexit 1\n");
    let output = root.path().join("failure.pdf");
    let result = compile_pdf_document_with_binary(
        &test_document(),
        &PdfTheme::default(),
        None,
        &output,
        &failing,
        COMPILE_TIMEOUT,
    );
    assert!(
        result.expect_err("l'échec doit être rapporté").to_string().contains("fixture failure")
    );

    let slow = fake_typst(root.path(), "#!/bin/sh\nsleep 1\n");
    let result = compile_pdf_document_with_binary(
        &test_document(),
        &PdfTheme::default(),
        None,
        &root.path().join("timeout.pdf"),
        &slow,
        Duration::from_millis(10),
    );
    assert!(
        result.expect_err("le délai doit être appliqué").to_string().contains("dépassé le délai")
    );
}

fn names_in(directory: &Path) -> Vec<String> {
    let mut names = fs::read_dir(directory)
        .expect("lecture du dossier")
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect::<Vec<_>>();
    names.sort();
    names
}

#[test]
fn a_build_leaves_nothing_but_the_pdf_and_its_manifest_and_keeps_the_pdf_private() {
    let root = tempfile::tempdir().expect("répertoire temporaire");
    let out = root.path().join("out");
    fs::create_dir(&out).expect("dossier de sortie");
    let fake = fake_typst(
        root.path(),
        "#!/bin/sh\nfor output do :; done\nprintf '%%PDF-1.7\\n%%%%EOF\\n' > \"$output\"\n",
    );
    compile_pdf_document_with_binary(
        &test_document(),
        &PdfTheme::default(),
        None,
        &out.join("a.pdf"),
        &fake,
        COMPILE_TIMEOUT,
    )
    .expect("génération du PDF");
    assert_eq!(names_in(&out), vec!["a.pdf".to_owned(), "a.pdf.manifest.json".to_owned()]);
    let mode = fs::metadata(out.join("a.pdf")).expect("métadonnées").permissions().mode();
    assert_eq!(mode & 0o777, 0o600, "le PDF reste privé");

    let failing = fake_typst(root.path(), "#!/bin/sh\necho 'échec' >&2\nexit 1\n");
    assert!(
        compile_pdf_document_with_binary(
            &test_document(),
            &PdfTheme::default(),
            None,
            &out.join("b.pdf"),
            &failing,
            COMPILE_TIMEOUT,
        )
        .is_err()
    );
    assert_eq!(
        names_in(&out),
        vec!["a.pdf".to_owned(), "a.pdf.manifest.json".to_owned()],
        "un échec ne laisse ni polices ni PDF provisoire"
    );
}

#[test]
fn the_next_build_sweeps_the_work_left_by_a_killed_one_and_spares_a_live_build() {
    let root = tempfile::tempdir().expect("répertoire temporaire");
    let out = root.path().join("out");
    let work = out.join(".nemo-work");
    // Un build tué : dossier de travail, fichier de verrou libre, polices et PDF provisoire.
    let dead = work.join("0198-dead");
    fs::create_dir_all(dead.join("stage/fonts")).expect("dossier d'un build tué");
    fs::write(dead.join("lock"), b"").expect("verrou libre");
    fs::write(dead.join("stage/fonts/Inter.ttf"), vec![0_u8; 1024]).expect("polices");
    fs::write(dead.join("document.pdf"), b"").expect("PDF provisoire");
    let live = nemo_fs::scratch::ScratchGroup::create(&work).expect("build vivant");
    let fake = fake_typst(
        root.path(),
        "#!/bin/sh\nfor output do :; done\nprintf '%%PDF-1.7\\n%%%%EOF\\n' > \"$output\"\n",
    );

    compile_pdf_document_with_binary(
        &test_document(),
        &PdfTheme::default(),
        None,
        &out.join("a.pdf"),
        &fake,
        COMPILE_TIMEOUT,
    )
    .expect("génération du PDF");

    assert!(!dead.exists(), "le travail d'un build tué est balayé");
    assert!(live.path().exists(), "le travail d'un build vivant est gardé");
    assert!(out.join("a.pdf").exists());
    drop(live);
}

/// Faux Typst qui consigne ses arguments dans `log` puis publie un PDF minimal.
fn recording_typst(root: &Path, version: &str, log: &Path) -> PathBuf {
    let path = root.join("typst");
    let script = format!(
        "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then printf '{version}\\n'; exit 0; fi\nprintf '%s\\n' \"$@\" > '{}'\nprintf '%s\\n' \"${{SOURCE_DATE_EPOCH-absent}}\" > '{}.env'\nfor argument do output=\"$argument\"; done\nprintf '%%PDF-1.7\\n%%%%EOF\\n' > \"$output\"\n",
        log.display(),
        log.display()
    );
    fs::write(&path, script).expect("écriture du faux compilateur");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).expect("permissions");
    path
}

#[test]
fn typst_receives_a_creation_date_derived_from_the_document() {
    let root = tempfile::tempdir().expect("répertoire temporaire");
    let log = root.path().join("arguments.log");
    let fake = recording_typst(root.path(), "typst 0.15.1", &log);
    let mut document = test_document();
    document.metadata.digest_created_at = Some("2026-11-28T10:30:00+01:00".to_owned());
    compile_pdf_document_with_binary(
        &document,
        &PdfTheme::default(),
        None,
        &root.path().join("run-date.pdf"),
        &fake,
        COMPILE_TIMEOUT,
    )
    .expect("compilation");
    let arguments = fs::read_to_string(&log).expect("arguments consignés");
    let lines = arguments.lines().collect::<Vec<_>>();
    let position = lines.iter().position(|line| *line == "--creation-timestamp");
    // 2026-11-28T09:30:00Z
    assert_eq!(position.map(|index| lines[index + 1]), Some("1795858200"));

    // Sans instant de run, la date de la séance à minuit UTC sert de repli, jamais l'heure courante.
    document.metadata.digest_created_at = None;
    document.metadata.session_date = Some("2026-01-01".to_owned());
    compile_pdf_document_with_binary(
        &document,
        &PdfTheme::default(),
        None,
        &root.path().join("session-date.pdf"),
        &fake,
        COMPILE_TIMEOUT,
    )
    .expect("compilation");
    let arguments = fs::read_to_string(&log).expect("arguments consignés");
    let lines = arguments.lines().collect::<Vec<_>>();
    let position = lines.iter().position(|line| *line == "--creation-timestamp");
    assert_eq!(position.map(|index| lines[index + 1]), Some("1767225600"));
}

/// Le fils relancé par le test ci-dessous : il hérite d'une `SOURCE_DATE_EPOCH` posée par le parent.
#[test]
fn typst_child_never_inherits_source_date_epoch() {
    let Some(dir) = std::env::var_os("NEMO_TEST_EPOCH_DIR") else {
        // Lancé seul, le test relance son propre binaire avec la variable héritée.
        let root = tempfile::tempdir().expect("répertoire temporaire");
        let status = Command::new(std::env::current_exe().expect("binaire de test"))
            .args(["--exact", "pdf_export::tests::typst_child_never_inherits_source_date_epoch"])
            .env("NEMO_TEST_EPOCH_DIR", root.path())
            .env("SOURCE_DATE_EPOCH", "1000000000")
            .status()
            .expect("relance du test");
        assert!(status.success(), "le fils de test a échoué");
        return;
    };
    let dir = PathBuf::from(dir);
    assert_eq!(std::env::var("SOURCE_DATE_EPOCH").as_deref(), Ok("1000000000"));
    let log = dir.join("arguments.log");
    let fake = recording_typst(&dir, "typst 0.15.1", &log);
    compile_pdf_document_with_binary(
        &test_document(),
        &PdfTheme::default(),
        None,
        &dir.join("epoch.pdf"),
        &fake,
        COMPILE_TIMEOUT,
    )
    .expect("compilation");
    let seen = fs::read_to_string(dir.join("arguments.log.env")).expect("environnement consigné");
    assert_eq!(seen.trim(), "absent");
}

#[test]
fn a_missing_typst_names_the_install_command() {
    let root = tempfile::tempdir().expect("répertoire temporaire");
    let error = compile_pdf_document_with_binary(
        &test_document(),
        &PdfTheme::default(),
        None,
        &root.path().join("missing.pdf"),
        &root.path().join("absent"),
        COMPILE_TIMEOUT,
    )
    .expect_err("Typst absent");
    let message = format!("{error:#}");
    assert!(message.contains("nemo deps tools install typst"), "{message}");
    assert!(message.contains("nemo doctor"), "{message}");
    assert!(!root.path().join("missing.pdf").exists());
}

#[test]
fn a_typst_older_than_the_minimum_is_refused_before_compiling() {
    let root = tempfile::tempdir().expect("répertoire temporaire");
    let log = root.path().join("arguments.log");
    let fake = recording_typst(root.path(), "typst 0.9.0", &log);
    let error = compile_pdf_document_with_binary(
        &test_document(),
        &PdfTheme::default(),
        None,
        &root.path().join("old.pdf"),
        &fake,
        COMPILE_TIMEOUT,
    )
    .expect_err("Typst trop ancien");
    let message = format!("{error:#}");
    assert!(message.contains("0.14.0"), "{message}");
    assert!(message.contains("nemo deps tools install typst"), "{message}");
    assert!(!log.exists(), "la compilation ne doit pas être lancée");
}

#[test]
fn typst_cli_builds_the_same_pdf_twice_byte_for_byte() {
    let Ok(version) = Command::new("typst").arg("--version").output() else {
        return;
    };
    assert!(version.status.success());
    let root = tempfile::tempdir().expect("répertoire temporaire");
    let document = demo_document().expect("dataset Typst complet");
    let theme = PdfTheme::default();
    compile_pdf_document(&document, &theme, None, &root.path().join("one.pdf"))
        .expect("première compilation");
    thread::sleep(Duration::from_millis(2100));
    compile_pdf_document(&document, &theme, None, &root.path().join("two.pdf"))
        .expect("seconde compilation");
    assert_eq!(
        fs::read(root.path().join("one.pdf")).expect("premier PDF"),
        fs::read(root.path().join("two.pdf")).expect("second PDF"),
    );
}

#[test]
fn typst_cli_compiles_builtin_and_custom_template_when_available() {
    let version = Command::new("typst").arg("--version").output();
    let Ok(version) = version else {
        return;
    };
    assert!(version.status.success());

    let root = tempfile::tempdir().expect("répertoire temporaire");
    let document = demo_document().expect("dataset Typst complet");
    let theme = PdfTheme::default();
    compile_pdf_document(&document, &theme, None, &root.path().join("builtin.pdf"))
        .expect("compilation intégrée");

    let themes = root.path().join("themes");
    initialize_theme(&themes, "academic").expect("initialisation du thème");
    let theme_dir = themes.join("academic");
    let mut custom_theme = PdfTheme::default();
    custom_theme.theme.name = "academic".to_owned();
    custom_theme.elements.insert(
        ElementCategory::Definition,
        nemo_export::ElementTheme {
            layout: nemo_export::ElementLayout::CodeBlock,
            ..nemo_export::ElementTheme::default()
        },
    );
    fs::write(
        theme_dir.join("theme.toml"),
        toml::to_string_pretty(&custom_theme).expect("sérialisation du thème"),
    )
    .expect("écriture du thème personnalisé");
    let bundle = load_theme(&themes, "academic").expect("chargement du thème");
    validate_theme(&themes, "academic").expect("validation et compilation du thème");
    compile_pdf_document(&document, &bundle.theme, Some(&bundle), &root.path().join("custom.pdf"))
        .expect("compilation du template personnalisé");

    let kit_bundle = ThemeBundle {
        template: r##"#let render(doc, theme, kit) = {
  (kit.title_page)(doc.metadata)
  (kit.table_of_contents)(doc.sections)
  for section in doc.sections {
(kit.section_heading)(section.title)
(kit.glossary_table)(section.items)
for item in section.items {
  (kit.definition_card)(item)
  (kit.essential_note)(item)
  (kit.formula_block)(item)
  (kit.example_block)(item)
  (kit.exercise_block)(item)
  (kit.question_block)(item)
  (kit.command_block)(item)
}
  }
}
"##
        .to_owned(),
        ..bundle.clone()
    };
    compile_pdf_document(
        &document,
        &kit_bundle.theme,
        Some(&kit_bundle),
        &root.path().join("kit.pdf"),
    )
    .expect("compilation de tous les composants du kit");

    let hostile_bundle = ThemeBundle {
        template: "#let render(doc, theme, kit) = read(\"/etc/passwd\")".to_owned(),
        ..bundle
    };
    assert!(
        compile_pdf_document(
            &document,
            &hostile_bundle.theme,
            Some(&hostile_bundle),
            &root.path().join("outside-root.pdf"),
        )
        .is_err()
    );
}

#[test]
fn an_unknown_theme_names_the_commands_that_list_or_create_it() {
    let root = tempfile::tempdir().expect("répertoire temporaire");
    let themes = root.path().join("themes");
    let error = format!("{:#}", load_theme(&themes, "zzz").expect_err("thème absent"));
    assert!(error.contains("thème `zzz` introuvable"), "{error}");
    assert!(error.contains("`nemo config pdf theme list`"), "{error}");
    assert!(error.contains("`nemo config pdf theme init zzz`"), "{error}");
    assert!(!error.contains("os error"), "{error}");
}

#[test]
fn the_pdf_extension_is_accepted_in_any_case() {
    let root = tempfile::tempdir().expect("répertoire temporaire");
    for name in ["Cours.PDF", "cours.Pdf", "cours.pdf"] {
        assert!(resolve_pdf_output(&root.path().join(name)).is_ok(), "{name}");
    }
    assert!(resolve_pdf_output(&root.path().join("cours.pdfx")).is_err());
    assert!(has_extension(Path::new("a/Source.TYP"), "typ"));
    assert!(!has_extension(Path::new("a/source"), "typ"));
}

fn document_with_text(title: &str, content: &str) -> ApprovedDigestDocument {
    let mut document = test_document();
    document.metadata.session_title = Some(title.to_owned());
    document.sections[0].items[0].content = content.to_owned();
    document
}

#[test]
fn a_character_no_font_covers_refuses_the_build_instead_of_drawing_empty_boxes() {
    let root = tempfile::tempdir().expect("répertoire temporaire");
    // Un faux Typst qui réussirait : seul le contrôle de couverture peut refuser.
    let fake = fake_typst(
        root.path(),
        "#!/bin/sh\nfor a do output=\"$a\"; done\nprintf '%%PDF-1.7\\n%%%%EOF\\n' > \"$output\"\n",
    );
    let document = document_with_text("Séance 中文", "Famille 👨\u{200d}👩 et हिन्दी");
    let output = root.path().join("refuse.pdf");
    let error = format!(
        "{:#}",
        compile_pdf_document_with_binary(
            &document,
            &PdfTheme::default(),
            None,
            &output,
            &fake,
            COMPILE_TIMEOUT,
        )
        .expect_err("caractères non couverts refusés")
    );
    assert!(error.contains("titre de la séance : « 中 » (U+4E2D), « 文 » (U+6587)"), "{error}");
    assert!(error.contains("élément theme-validation (contenu)"), "{error}");
    assert!(error.contains("U+1F468") && error.contains("U+0939"), "{error}");
    assert!(error.contains("`nemo review "), "{error}");
    assert!(error.contains("nemo session rename <session> <titre>"), "{error}");
    assert!(!output.exists());

    let covered = document_with_text("Séance ∀ε", "Un ensemble ℝ et 😀.");
    compile_pdf_document_with_binary(
        &covered,
        &PdfTheme::default(),
        None,
        &root.path().join("ok.pdf"),
        &fake,
        COMPILE_TIMEOUT,
    )
    .expect("texte couvert accepté");
}

fn succeeding_typst(directory: &Path) -> PathBuf {
    fake_typst(
        directory,
        "#!/bin/sh\nfor a do output=\"$a\"; done\nprintf '%%PDF-1.7\\n%%%%EOF\\n' > \"$output\"\n",
    )
}

#[test]
fn a_theme_font_that_cannot_be_read_never_disables_the_glyph_check() {
    let root = tempfile::tempdir().expect("répertoire temporaire");
    let themes = root.path().join("themes");
    initialize_theme(&themes, "wide").expect("thème");
    fs::write(themes.join("wide/assets/Custom.ttf"), b"not a font").expect("police illisible");
    let bundle = load_theme(&themes, "wide").expect("chargement");
    let fake = succeeding_typst(root.path());
    let build = |document: &ApprovedDigestDocument, name: &str| {
        compile_pdf_document_with_binary(
            document,
            &bundle.theme,
            Some(&bundle),
            &root.path().join(name),
            &fake,
            COMPILE_TIMEOUT,
        )
    };
    let error = format!(
        "{:#}",
        build(&document_with_text("Séance 中文", "texte"), "wide.pdf").expect_err("refus")
    );
    assert!(error.contains("PDF refusé") && error.contains("U+4E2D"), "{error}");
    assert!(error.contains("Custom.ttf"), "le fichier illisible est nommé : {error}");
    // Un texte entièrement couvert reste accepté malgré le fichier illisible.
    build(&document_with_text("Séance ∀ε", "texte"), "ok.pdf").expect("texte couvert");
}

/// Enveloppe une police TrueType dans une collection `ttcf` d'une seule police.
fn single_font_collection(font: &[u8]) -> Vec<u8> {
    const HEADER: u32 = 16;
    let mut collection = b"ttcf".to_vec();
    collection.extend_from_slice(&0x0001_0000_u32.to_be_bytes());
    collection.extend_from_slice(&1_u32.to_be_bytes());
    collection.extend_from_slice(&HEADER.to_be_bytes());
    collection.extend_from_slice(font);
    let tables = usize::from(u16::from_be_bytes([font[4], font[5]]));
    for index in 0..tables {
        let at = HEADER as usize + 12 + index * 16 + 8;
        let offset = u32::from_be_bytes(collection[at..at + 4].try_into().expect("décalage"));
        collection[at..at + 4].copy_from_slice(&(offset + HEADER).to_be_bytes());
    }
    collection
}

#[test]
fn font_collections_of_a_theme_are_read_and_copied_like_other_fonts() {
    let root = tempfile::tempdir().expect("répertoire temporaire");
    let themes = root.path().join("themes");
    initialize_theme(&themes, "wide").expect("thème");
    let font = nemo_export::BUNDLED_FONTS
        .iter()
        .find(|font| font.path.ends_with(".ttf"))
        .expect("police fournie")
        .bytes;
    let assets = themes.join("wide/assets");
    fs::write(assets.join("Wide.TTC"), single_font_collection(font)).expect("collection");
    fs::write(assets.join("Wide.otc"), b"pas une police").expect("collection abîmée");
    let fonts = theme_font_coverage(&assets);
    assert_eq!(
        Some(fonts.coverage.clone()),
        nemo_export::FontCoverage::from_font_bytes(font),
        "la collection couvre ce que couvre sa police"
    );
    assert_eq!(fonts.unreadable, vec!["Wide.otc".to_owned()]);
    // Le staging accepte les collections : Typst les charge.
    let staged = root.path().join("staged");
    fs::create_dir(&staged).expect("dossier");
    copy_theme_assets(&assets, &staged).expect("les collections sont des assets valides");
    assert!(staged.join("Wide.TTC").is_file());
}

fn raw_script(directory: &Path, name: &str, body: &str) -> PathBuf {
    let path = directory.join(name);
    fs::write(&path, format!("#!/bin/sh\n{body}")).expect("script");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).expect("droits");
    path
}

#[cfg(unix)]
#[test]
fn a_typst_wrapper_whose_child_keeps_stderr_open_still_hits_the_deadline() {
    let root = tempfile::tempdir().expect("répertoire temporaire");
    // Comme un shim asdf ou nix : le compilateur lance un petit-enfant qui garde stderr.
    let fake = fake_typst(root.path(), "#!/bin/sh\nsleep 300 &\nwait\n");
    let started = std::time::Instant::now();
    let error = compile_pdf_document_with_binary(
        &test_document(),
        &PdfTheme::default(),
        None,
        &root.path().join("wrapper.pdf"),
        &fake,
        Duration::from_millis(300),
    )
    .expect_err("le délai doit être tenu");
    assert!(format!("{error:#}").contains("dépassé le délai"), "{error:#}");
    assert!(started.elapsed() < Duration::from_secs(20), "{:?}", started.elapsed());
}

#[cfg(unix)]
#[test]
fn a_typst_that_never_answers_the_version_probe_is_cut_off_with_a_repair_command() {
    let root = tempfile::tempdir().expect("répertoire temporaire");
    let hanging = raw_script(root.path(), "typst", "sleep 300 &\nwait\necho typst 0.15.1\n");
    let started = std::time::Instant::now();
    let error = format!(
        "{:#}",
        typst_version_within(&hanging, Duration::from_millis(300)).expect_err("délai")
    );
    assert!(error.contains("ne répond pas"), "{error}");
    assert!(error.contains("`nemo deps tools install typst`"), "{error}");
    assert!(started.elapsed() < Duration::from_secs(20), "{:?}", started.elapsed());
}

#[test]
fn code_blocks_keep_their_text_while_long_prose_words_get_break_points() {
    let Ok(version) = Command::new("typst").arg("--version").output() else {
        return;
    };
    assert!(version.status.success());
    let probe = root_pdftotext_available();
    if !probe {
        return;
    }
    let root = tempfile::tempdir().expect("répertoire temporaire");
    let word = "abcdefghijklmnopqrstuvwxyz0123456789ABCD";
    let mut document = demo_document().expect("dataset complet");
    for item in document.sections.iter_mut().flat_map(|section| &mut section.items) {
        match item.category {
            ElementCategory::Definition => {
                item.content = format!("Prose {word}");
                item.canonical_content.clone_from(&item.content);
            }
            ElementCategory::KeyCommand => {
                item.content = format!("echo {word}");
                item.canonical_content.clone_from(&item.content);
            }
            ElementCategory::Formula => item.latex = Some(format!("f(x)\\,dx={word}")),
            _ => {}
        }
    }

    let themes = root.path().join("themes");
    initialize_theme(&themes, "kit").expect("thème");
    let bundle = load_theme(&themes, "kit").expect("chargement");
    for (name, custom) in [("builtin.pdf", None), ("custom.pdf", Some(&bundle))] {
        let theme = custom.map_or_else(PdfTheme::default, |bundle| bundle.theme.clone());
        let output = root.path().join(name);
        compile_pdf_document(&document, &theme, custom, &output).expect("compilation");
        let text = pdf_text(&output);
        let zws = '\u{200b}';
        assert!(text.contains(&format!("echo {word}")), "{name} : commande intacte : {text:?}");
        assert!(text.contains(&format!("dx={word}")), "{name} : formule intacte : {text:?}");
        assert!(
            text.lines().any(|line| line.starts_with("Prose") && line.contains(zws)),
            "{name} : la prose garde ses points de coupe : {text:?}"
        );
    }
}

fn root_pdftotext_available() -> bool {
    Command::new("pdftotext").arg("-v").output().is_ok()
}

fn pdf_text(path: &Path) -> String {
    let output = Command::new("pdftotext").arg(path).arg("-").output().expect("pdftotext");
    String::from_utf8_lossy(&output.stdout).into_owned()
}
