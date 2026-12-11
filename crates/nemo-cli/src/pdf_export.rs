use std::{
    ffi::OsStr,
    fs::{self, File, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail};
use nemo_domain::digest::{
    DigestEvidence, DigestImportance, DigestItem, DigestItemKind, DigestItemPresentation,
    DigestPurpose, DigestReviewState,
};
use nemo_export::{
    ApprovedDigestDocument, DetailLevel, DocumentMetadata, PdfProfile, PdfTheme, ReviewState,
    ReviewedDigestItem, SelectionOptions, TypstTemplateModules, render_typst_source,
    render_typst_template_modules, typst_template_entry_point,
};
use serde::Serialize;
use sha2::{Digest, Sha256};
use tempfile::{Builder as TempFileBuilder, TempPath};

const MAX_TEMPLATE_BYTES: u64 = 1024 * 1024;
const MAX_THEME_ASSET_FILE_BYTES: u64 = 16 * 1024 * 1024;
const MAX_THEME_ASSET_TOTAL_BYTES: u64 = 64 * 1024 * 1024;
const MAX_THEME_ASSET_FILES: usize = 256;
const MAX_DIAGNOSTIC_BYTES: usize = 32 * 1024;
const COMPILE_TIMEOUT: Duration = Duration::from_secs(120);
const MAX_EXEC_BUSY_RETRIES: usize = 10;
const EXEC_BUSY_RETRY_DELAY: Duration = Duration::from_millis(10);

#[derive(Debug, Clone)]
pub struct ThemeBundle {
    pub theme: PdfTheme,
    pub template: String,
    directory: PathBuf,
    theme_source: Vec<u8>,
}

#[derive(Debug, Serialize)]
struct PdfExportManifest {
    schema_version: u32,
    artifact_kind: &'static str,
    generated_at: String,
    document: PdfManifestDocument,
    theme: PdfManifestTheme,
    template: PdfManifestTemplate,
    typst_version: String,
    assets: Vec<PdfManifestAsset>,
    pdf: PdfManifestFile,
}

#[derive(Debug, Serialize)]
struct PdfManifestDocument {
    title: String,
    course_title: Option<String>,
    session_title: Option<String>,
    session_date: Option<String>,
    digest_run_reference: String,
    digest_schema_version: u32,
    review_revision: u64,
    profile: String,
    detail_level: String,
    selected_categories: Vec<String>,
    source_resources: Vec<PdfManifestSource>,
}

#[derive(Debug, Serialize)]
struct PdfManifestSource {
    resource_id: String,
    resource_title: Option<String>,
}

#[derive(Debug, Serialize)]
struct PdfManifestTheme {
    name: String,
    version: u32,
    sha256: String,
}

#[derive(Debug, Serialize)]
struct PdfManifestTemplate {
    kind: &'static str,
    sha256: Option<String>,
}

#[derive(Debug, Serialize)]
struct PdfManifestAsset {
    path: String,
    sha256: String,
    size_bytes: u64,
}

#[derive(Debug, Serialize)]
struct PdfManifestFile {
    path: String,
    sha256: String,
    size_bytes: u64,
}

pub fn themes_directory(config_dir: &Path) -> PathBuf {
    config_dir.join("pdf").join("themes")
}

pub fn validate_theme_name(name: &str) -> Result<()> {
    if name.is_empty()
        || name.len() > 64
        || !name.bytes().enumerate().all(|(index, byte)| {
            byte.is_ascii_alphanumeric() || (index > 0 && matches!(byte, b'-' | b'_'))
        })
    {
        bail!(
            "nom de thème invalide : seuls les caractères ASCII alphanumériques, `-` et `_` sont admis"
        );
    }
    Ok(())
}

pub fn load_theme(directory: &Path, name: &str) -> Result<ThemeBundle> {
    validate_theme_name(name)?;
    let theme_dir = directory.join(name);
    ensure_plain_directory(&theme_dir)?;

    let theme_path = theme_dir.join("theme.toml");
    let theme_source = read_bounded_file(&theme_path, nemo_export::MAX_THEME_TOML_BYTES as u64)?;
    let theme = PdfTheme::from_toml(
        std::str::from_utf8(&theme_source)
            .with_context(|| format!("le thème {} doit être en UTF-8", theme_path.display()))?,
    )
    .with_context(|| format!("thème invalide {}", theme_path.display()))?;
    if theme.theme.name != name {
        bail!("le nom déclaré dans {} doit correspondre au dossier `{name}`", theme_path.display());
    }

    let template_path = theme_dir.join("template.typ");
    let template_bytes = read_bounded_file(&template_path, MAX_TEMPLATE_BYTES)?;
    let template = String::from_utf8(template_bytes)
        .with_context(|| format!("le template {} doit être en UTF-8", template_path.display()))?;
    reject_package_imports(&template)
        .with_context(|| format!("template Typst non autorisé {}", template_path.display()))?;

    let assets = theme_dir.join("assets");
    match fs::symlink_metadata(&assets) {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_dir() => {
            bail!("le répertoire assets doit être un dossier régulier : {}", assets.display());
        }
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(error).with_context(|| format!("lecture de {}", assets.display()));
        }
    }

    Ok(ThemeBundle { theme, template, directory: theme_dir, theme_source })
}

pub fn initialize_theme(directory: &Path, name: &str) -> Result<()> {
    validate_theme_name(name)?;
    fs::create_dir_all(directory)
        .with_context(|| format!("création du répertoire des thèmes {}", directory.display()))?;
    let theme_dir = directory.join(name);
    fs::create_dir(&theme_dir).with_context(|| {
        format!(
            "création du thème {} (un thème existant ne sera pas remplacé)",
            theme_dir.display()
        )
    })?;

    let mut theme = PdfTheme::default();
    theme.theme.name = name.to_owned();
    let theme_source =
        toml::to_string_pretty(&theme).context("sérialisation du thème de départ")?;
    write_new_file(&theme_dir.join("theme.toml"), theme_source.as_bytes())?;
    write_new_file(&theme_dir.join("template.typ"), DEFAULT_TEMPLATE.as_bytes())?;
    fs::create_dir(theme_dir.join("assets"))
        .with_context(|| format!("création du répertoire assets de {}", theme_dir.display()))?;
    Ok(())
}

pub fn list_themes(directory: &Path) -> Result<Vec<String>> {
    let metadata = match fs::symlink_metadata(directory) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => {
            return Err(error).with_context(|| {
                format!("lecture du répertoire des thèmes {}", directory.display())
            });
        }
    };
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        bail!("le répertoire des thèmes doit être un dossier régulier : {}", directory.display());
    }

    let mut themes = Vec::new();
    for entry in fs::read_dir(directory)
        .with_context(|| format!("lecture du répertoire des thèmes {}", directory.display()))?
    {
        let entry = entry.context("lecture d'une entrée de thème")?;
        let metadata = fs::symlink_metadata(entry.path())
            .with_context(|| format!("lecture des métadonnées de {}", entry.path().display()))?;
        if metadata.file_type().is_symlink() {
            bail!(
                "un lien symbolique est interdit dans le répertoire des thèmes : {}",
                entry.path().display()
            );
        }
        if metadata.is_dir() {
            let name = entry.file_name().into_string().map_err(|_| {
                anyhow::anyhow!("un nom de thème contient des caractères non UTF-8")
            })?;
            validate_theme_name(&name)?;
            themes.push(name);
        }
    }
    themes.sort_unstable();
    Ok(themes)
}

pub fn validate_theme(directory: &Path, name: &str) -> Result<()> {
    let bundle = load_theme(directory, name)?;
    let document = demo_document()?;
    let output_directory =
        tempfile::tempdir().context("création du répertoire temporaire de validation")?;
    compile_pdf_document(
        &document,
        &bundle.theme,
        Some(&bundle),
        &output_directory.path().join("theme-validation.pdf"),
    )?;
    Ok(())
}

pub fn compile_pdf_document(
    document: &ApprovedDigestDocument,
    theme: &PdfTheme,
    custom_theme: Option<&ThemeBundle>,
    output: &Path,
) -> Result<PathBuf> {
    compile_pdf_document_with_binary(
        document,
        theme,
        custom_theme,
        output,
        &nemo_app::external_resources::program_path(nemo_deps::ResourceId::Typst),
        COMPILE_TIMEOUT,
    )
}

fn compile_pdf_document_with_binary(
    document: &ApprovedDigestDocument,
    theme: &PdfTheme,
    custom_theme: Option<&ThemeBundle>,
    output: &Path,
    binary: &Path,
    timeout: Duration,
) -> Result<PathBuf> {
    if let Some(bundle) = custom_theme {
        if bundle.theme != *theme {
            bail!("le thème et le template du dossier sélectionné ne correspondent pas");
        }
        reject_package_imports(&bundle.template)?;
    }
    let (output, parent) = resolve_pdf_output(output)?;
    ensure_output_absent(&output)?;
    let manifest_path = pdf_manifest_path(&output)?;
    ensure_output_absent(&manifest_path)?;
    let typst_version = typst_version(binary)?;

    let staging = tempfile::tempdir().context("création du répertoire de compilation Typst")?;
    let stage = staging.path();
    fs::create_dir(stage.join("assets"))
        .with_context(|| format!("création du répertoire de staging {}", stage.display()))?;

    let assets = if let Some(bundle) = custom_theme {
        let modules = render_typst_template_modules(document, theme)?;
        write_template_modules(stage, &modules)?;
        write_stage_file(stage.join("template.typ"), bundle.template.as_bytes())?;
        copy_optional_theme_assets(&bundle.directory.join("assets"), &stage.join("assets"))?
    } else {
        Vec::new()
    };
    let main_source = if custom_theme.is_some() {
        typst_template_entry_point().to_owned()
    } else {
        render_typst_source(document, theme)?
    };
    let main_path = stage.join("main.typ");
    write_stage_file(main_path.clone(), main_source.as_bytes())?;

    let temporary_output = TempFileBuilder::new()
        .prefix(".nemo-pdf-")
        .suffix(".pdf")
        .tempfile_in(&parent)
        .with_context(|| format!("création du fichier PDF temporaire dans {}", parent.display()))?
        .into_temp_path();
    compile_typst(stage, &main_path, &temporary_output, timeout, binary)?;
    validate_pdf(&temporary_output)?;
    let manifest = build_export_manifest(
        document,
        theme,
        custom_theme,
        &typst_version,
        assets,
        &temporary_output,
        &output,
    )?;
    let manifest_bytes =
        serde_json::to_vec_pretty(&manifest).context("sérialisation du manifeste PDF")?;
    let temporary_manifest = TempFileBuilder::new()
        .prefix(".nemo-manifest-")
        .suffix(".json")
        .tempfile_in(&parent)
        .with_context(|| format!("création du manifeste temporaire dans {}", parent.display()))?
        .into_temp_path();
    write_temp_path(&temporary_manifest, &manifest_bytes)?;
    publish_without_overwrite(temporary_output, &output)?;
    if let Err(error) = publish_without_overwrite(temporary_manifest, &manifest_path) {
        let cleanup = fs::remove_file(&output);
        if let Err(cleanup_error) = cleanup {
            bail!(
                "{error:#}; le PDF publié n'a pas pu être retiré après l'échec du manifeste {}: {cleanup_error}",
                output.display()
            );
        }
        return Err(error)
            .with_context(|| format!("publication du manifeste PDF {}", manifest_path.display()));
    }
    Ok(manifest_path)
}

pub fn pdf_manifest_path(output: &Path) -> Result<PathBuf> {
    let (output, _) = resolve_pdf_output(output)?;
    let mut manifest_name =
        output.file_name().context("le chemin PDF doit désigner un fichier")?.to_os_string();
    manifest_name.push(".manifest.json");
    Ok(output.with_file_name(manifest_name))
}

fn ensure_output_absent(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(_) => bail!("le fichier existe déjà et ne sera pas écrasé : {}", path.display()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => {
            Err(error).with_context(|| format!("vérification du fichier {}", path.display()))
        }
    }
}

fn build_export_manifest(
    document: &ApprovedDigestDocument,
    theme: &PdfTheme,
    custom_theme: Option<&ThemeBundle>,
    typst_version: &str,
    assets: Vec<PdfManifestAsset>,
    pdf_path: &Path,
    output_path: &Path,
) -> Result<PdfExportManifest> {
    let theme_source = match custom_theme {
        Some(bundle) => bundle.theme_source.clone(),
        None => toml::to_string(theme)
            .context("sérialisation du thème intégré pour le manifeste")?
            .into_bytes(),
    };
    let source_resources = document
        .sections
        .iter()
        .flat_map(|section| &section.items)
        .flat_map(|item| &item.evidence)
        .map(|evidence| (evidence.resource_id.clone(), evidence.resource_title.clone()))
        .collect::<std::collections::BTreeMap<_, _>>()
        .into_iter()
        .map(|(resource_id, resource_title)| PdfManifestSource { resource_id, resource_title })
        .collect();
    let pdf_metadata = fs::metadata(pdf_path)
        .with_context(|| format!("lecture des métadonnées PDF {}", pdf_path.display()))?;
    let pdf_file_name = output_path
        .file_name()
        .and_then(OsStr::to_str)
        .context("le nom du PDF doit être en UTF-8 pour figurer dans le manifeste")?;
    Ok(PdfExportManifest {
        schema_version: 1,
        artifact_kind: "pdf_export_manifest",
        generated_at: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        document: PdfManifestDocument {
            title: document.metadata.title.clone(),
            course_title: document.metadata.course_title.clone(),
            session_title: document.metadata.session_title.clone(),
            session_date: document.metadata.session_date.clone(),
            digest_run_reference: document.metadata.digest_run_ref.clone(),
            digest_schema_version: document.metadata.digest_schema_version,
            review_revision: document.metadata.review_revision,
            profile: document.profile.as_str().to_owned(),
            detail_level: detail_level_name(document.detail_level).to_owned(),
            selected_categories: document
                .selected_categories
                .iter()
                .map(|category| category.as_str().to_owned())
                .collect(),
            source_resources,
        },
        theme: PdfManifestTheme {
            name: theme.theme.name.clone(),
            version: theme.theme.version,
            sha256: sha256_hex(&theme_source),
        },
        template: PdfManifestTemplate {
            kind: if custom_theme.is_some() { "custom" } else { "built_in" },
            sha256: custom_theme.map(|bundle| sha256_hex(bundle.template.as_bytes())),
        },
        typst_version: typst_version.to_owned(),
        assets,
        pdf: PdfManifestFile {
            path: pdf_file_name.to_owned(),
            sha256: fingerprint_file(pdf_path)?,
            size_bytes: pdf_metadata.len(),
        },
    })
}

fn detail_level_name(level: DetailLevel) -> &'static str {
    match level {
        DetailLevel::Compact => "compact",
        DetailLevel::Standard => "standard",
        DetailLevel::Detailed => "detailed",
    }
}

fn fingerprint_file(path: &Path) -> Result<String> {
    let mut file = File::open(path)
        .with_context(|| format!("ouverture du fichier à empreinter {}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        let count = file
            .read(&mut buffer)
            .with_context(|| format!("lecture du fichier à empreinter {}", path.display()))?;
        if count == 0 {
            break;
        }
        hasher.update(&buffer[..count]);
    }
    Ok(hex::encode(hasher.finalize()))
}

fn sha256_hex(contents: &[u8]) -> String {
    hex::encode(Sha256::digest(contents))
}

fn is_text_file_busy(error: &std::io::Error) -> bool {
    #[cfg(unix)]
    {
        error.raw_os_error() == Some(26)
    }
    #[cfg(not(unix))]
    {
        let _ = error;
        false
    }
}

fn typst_version_output(binary: &Path) -> std::io::Result<std::process::Output> {
    let mut attempt = 0;
    loop {
        match Command::new(binary).arg("--version").output() {
            Ok(output) => return Ok(output),
            Err(error) if is_text_file_busy(&error) && attempt < MAX_EXEC_BUSY_RETRIES => {
                attempt += 1;
                thread::sleep(EXEC_BUSY_RETRY_DELAY);
            }
            Err(error) => return Err(error),
        }
    }
}

fn typst_version(binary: &Path) -> Result<String> {
    let output = typst_version_output(binary)
        .with_context(|| format!("lecture de la version Typst depuis {}", binary.display()))?;
    if !output.status.success() {
        bail!(
            "Typst n'a pas pu fournir sa version ({}): {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    if output.stdout.len() > 1024 {
        bail!("la sortie de version Typst dépasse la limite autorisée");
    }
    let version = String::from_utf8(output.stdout)
        .context("la version Typst retournée n'est pas en UTF-8")?
        .trim()
        .to_owned();
    if version.is_empty() || version.chars().any(char::is_control) {
        bail!("Typst a retourné une version vide ou invalide");
    }
    Ok(version)
}

fn write_temp_path(path: &TempPath, contents: &[u8]) -> Result<()> {
    let mut file = OpenOptions::new()
        .write(true)
        .truncate(true)
        .open(path)
        .with_context(|| format!("ouverture du manifeste temporaire {}", path.display()))?;
    file.write_all(contents)
        .and_then(|()| file.sync_all())
        .with_context(|| format!("écriture du manifeste temporaire {}", path.display()))?;
    Ok(())
}

fn resolve_pdf_output(path: &Path) -> Result<(PathBuf, PathBuf)> {
    if path.extension().and_then(OsStr::to_str) != Some("pdf") {
        bail!("le fichier de sortie PDF doit porter l'extension .pdf");
    }
    let file_name = path.file_name().context("le chemin de sortie PDF doit désigner un fichier")?;
    let parent =
        path.parent().filter(|parent| !parent.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let parent = parent
        .canonicalize()
        .with_context(|| format!("répertoire de sortie introuvable : {}", parent.display()))?;
    if !parent.is_dir() {
        bail!("le répertoire de sortie PDF n'est pas un dossier : {}", parent.display());
    }
    Ok((parent.join(file_name), parent))
}

fn compile_typst(
    stage: &Path,
    input: &Path,
    output: &Path,
    timeout: Duration,
    binary: &Path,
) -> Result<()> {
    let packages = stage.join("packages");
    fs::create_dir(&packages).with_context(|| {
        format!("création du répertoire des packages Typst {}", packages.display())
    })?;
    let mut command = Command::new(binary);
    command
        .arg("compile")
        .arg("--root")
        .arg(stage)
        .arg("--font-path")
        .arg(stage.join("assets"))
        .arg("--package-path")
        .arg(&packages)
        .arg("--package-cache-path")
        .arg(&packages)
        .arg(input)
        .arg(output)
        .current_dir(stage)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    // Ctrl+C n'atteint pas Typst directement : Nemo décide de l'arrêter.
    nemo_shutdown::process::isolate(&mut command);
    let mut child = {
        let mut attempt = 0;
        loop {
            match command.spawn() {
                Ok(child) => break child,
                Err(error) if is_text_file_busy(&error) && attempt < MAX_EXEC_BUSY_RETRIES => {
                    attempt += 1;
                    thread::sleep(EXEC_BUSY_RETRY_DELAY);
                }
                Err(error) => return Err(error)
                    .context("impossible de lancer Typst ; installez le compilateur Typst et vérifiez qu'il est dans PATH"),
            }
        }
    };
    let guard = nemo_shutdown::process::supervise("compilation Typst", &child);
    let shutdown = nemo_shutdown::token();
    let stderr = child.stderr.take().context("capture des diagnostics Typst indisponible")?;
    let diagnostics = thread::spawn(move || read_diagnostics(stderr));
    let started = Instant::now();
    let status = loop {
        match child.try_wait().context("attente du compilateur Typst")? {
            Some(status) => break status,
            None if shutdown.is_requested() => {
                guard.terminate();
                let _status = child.wait();
                let _diagnostics = diagnostics.join();
                bail!("arrêt demandé : compilation Typst interrompue");
            }
            None if started.elapsed() >= timeout => {
                child.kill().context("arrêt du compilateur Typst après expiration du délai")?;
                child.wait().context("attente de l'arrêt du compilateur Typst")?;
                diagnostics
                    .join()
                    .map_err(|_| anyhow::anyhow!("la lecture des diagnostics Typst a échoué"))?
                    .context("lecture des diagnostics Typst")?;
                bail!("la compilation Typst a dépassé le délai de {} secondes", timeout.as_secs());
            }
            None => thread::sleep(Duration::from_millis(25)),
        }
    };
    let diagnostic_bytes = diagnostics
        .join()
        .map_err(|_| anyhow::anyhow!("la lecture des diagnostics Typst a échoué"))?
        .context("lecture des diagnostics Typst")?;
    if !status.success() {
        let diagnostics = String::from_utf8_lossy(&diagnostic_bytes);
        bail!("la compilation Typst a échoué ({}): {}", status, diagnostics.trim());
    }
    Ok(())
}

fn read_diagnostics(mut stderr: impl Read) -> std::io::Result<Vec<u8>> {
    let mut diagnostics = Vec::new();
    let mut buffer = [0_u8; 4096];
    loop {
        let count = stderr.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        let remaining = MAX_DIAGNOSTIC_BYTES.saturating_sub(diagnostics.len());
        diagnostics.extend_from_slice(&buffer[..count.min(remaining)]);
    }
    Ok(diagnostics)
}

fn validate_pdf(path: &Path) -> Result<()> {
    let metadata = fs::symlink_metadata(path)
        .with_context(|| format!("lecture des métadonnées du PDF compilé {}", path.display()))?;
    if metadata.file_type().is_symlink() || !metadata.is_file() || metadata.len() < 12 {
        bail!("Typst n'a pas produit un fichier PDF régulier non vide");
    }
    let mut file =
        File::open(path).with_context(|| format!("ouverture du PDF compilé {}", path.display()))?;
    let mut header = [0_u8; 5];
    file.read_exact(&mut header).context("lecture de l'en-tête du PDF compilé")?;
    if &header != b"%PDF-" {
        bail!("le fichier généré ne possède pas un en-tête PDF valide");
    }
    let tail_length = metadata.len().min(1024);
    file.seek(SeekFrom::End(-(i64::try_from(tail_length).context("taille PDF hors limites")?)))
        .context("lecture de la fin du PDF compilé")?;
    let mut tail = Vec::with_capacity(tail_length as usize);
    file.read_to_end(&mut tail).context("lecture de la fin du PDF compilé")?;
    if !tail.windows(5).any(|window| window == b"%%EOF") {
        bail!("le PDF compilé ne contient pas de marqueur de fin valide");
    }
    OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .with_context(|| {
            format!("ouverture du PDF compilé pour synchronisation {}", path.display())
        })?
        .sync_all()
        .context("synchronisation du PDF compilé")?;
    Ok(())
}

fn publish_without_overwrite(temporary: TempPath, output: &Path) -> Result<()> {
    temporary
        .persist_noclobber(output)
        .map_err(|error| error.error)
        .with_context(|| format!("publication atomique du PDF {}", output.display()))?;
    #[cfg(unix)]
    File::open(output.parent().unwrap_or(Path::new(".")))
        .and_then(|directory| directory.sync_all())
        .with_context(|| format!("synchronisation du répertoire {}", output.display()))?;
    Ok(())
}

fn write_template_modules(stage: &Path, modules: &TypstTemplateModules) -> Result<()> {
    write_stage_file(stage.join("document_data.typ"), modules.document_data.as_bytes())?;
    write_stage_file(stage.join("theme_data.typ"), modules.theme_data.as_bytes())?;
    write_stage_file(stage.join("nemo_kit.typ"), modules.nemo_kit.as_bytes())?;
    Ok(())
}

fn write_stage_file(path: PathBuf, contents: &[u8]) -> Result<()> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options
        .open(&path)
        .with_context(|| format!("création du fichier de staging {}", path.display()))?;
    file.write_all(contents)
        .and_then(|()| file.sync_all())
        .with_context(|| format!("écriture du fichier de staging {}", path.display()))?;
    Ok(())
}

fn read_bounded_file(path: &Path, max_bytes: u64) -> Result<Vec<u8>> {
    let metadata = fs::symlink_metadata(path)
        .with_context(|| format!("lecture des métadonnées de {}", path.display()))?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        bail!(
            "un fichier de thème doit être un fichier régulier, pas un lien symbolique : {}",
            path.display()
        );
    }
    if metadata.len() > max_bytes {
        bail!("le fichier {} dépasse la limite de {max_bytes} octets", path.display());
    }
    let file = File::open(path).with_context(|| format!("lecture de {}", path.display()))?;
    let mut bytes = Vec::new();
    file.take(max_bytes + 1)
        .read_to_end(&mut bytes)
        .with_context(|| format!("lecture de {}", path.display()))?;
    if bytes.len() as u64 > max_bytes {
        bail!("le fichier {} dépasse la limite de {max_bytes} octets", path.display());
    }
    Ok(bytes)
}

fn ensure_plain_directory(path: &Path) -> Result<()> {
    let metadata = fs::symlink_metadata(path)
        .with_context(|| format!("lecture des métadonnées de {}", path.display()))?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        bail!(
            "un répertoire de thème doit être un dossier régulier, pas un lien symbolique : {}",
            path.display()
        );
    }
    Ok(())
}

fn write_new_file(path: &Path, contents: &[u8]) -> Result<()> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file =
        options.open(path).with_context(|| format!("création du fichier {}", path.display()))?;
    file.write_all(contents)
        .and_then(|()| file.sync_all())
        .with_context(|| format!("écriture du fichier {}", path.display()))?;
    Ok(())
}

fn copy_theme_assets(source: &Path, destination: &Path) -> Result<Vec<PdfManifestAsset>> {
    ensure_plain_directory(source)?;
    let mut total_bytes = 0_u64;
    let mut file_count = 0_usize;
    let mut assets = Vec::new();
    copy_asset_directory(
        source,
        destination,
        &mut total_bytes,
        &mut file_count,
        Path::new(""),
        &mut assets,
        0,
    )?;
    assets.sort_by(|left, right| left.path.cmp(&right.path));
    Ok(assets)
}

fn copy_optional_theme_assets(source: &Path, destination: &Path) -> Result<Vec<PdfManifestAsset>> {
    match fs::symlink_metadata(source) {
        Ok(_) => copy_theme_assets(source, destination),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(error).with_context(|| format!("lecture de {}", source.display())),
    }
}

fn copy_asset_directory(
    source: &Path,
    destination: &Path,
    total_bytes: &mut u64,
    file_count: &mut usize,
    relative_path: &Path,
    assets: &mut Vec<PdfManifestAsset>,
    depth: usize,
) -> Result<()> {
    if depth > 8 {
        bail!("les assets de thème ne peuvent pas dépasser 8 niveaux de dossiers");
    }
    for entry in
        fs::read_dir(source).with_context(|| format!("lecture des assets {}", source.display()))?
    {
        let entry = entry.context("lecture d'une entrée d'asset")?;
        let source_path = entry.path();
        let metadata = fs::symlink_metadata(&source_path)
            .with_context(|| format!("lecture des métadonnées de {}", source_path.display()))?;
        if metadata.file_type().is_symlink() {
            bail!("un asset ne peut pas être un lien symbolique : {}", source_path.display());
        }
        let destination_path = destination.join(entry.file_name());
        let relative_asset_path = relative_path.join(entry.file_name());
        if metadata.is_dir() {
            fs::create_dir(&destination_path).with_context(|| {
                format!("création du dossier d'assets {}", destination_path.display())
            })?;
            copy_asset_directory(
                &source_path,
                &destination_path,
                total_bytes,
                file_count,
                &relative_asset_path,
                assets,
                depth + 1,
            )?;
            continue;
        }
        if !metadata.is_file() {
            bail!("type d'asset non pris en charge : {}", source_path.display());
        }
        let extension = source_path
            .extension()
            .and_then(OsStr::to_str)
            .unwrap_or_default()
            .to_ascii_lowercase();
        if !matches!(extension.as_str(), "png" | "jpg" | "jpeg" | "svg" | "ttf" | "otf") {
            bail!("extension d'asset non prise en charge : {}", source_path.display());
        }
        *file_count = file_count.saturating_add(1);
        if *file_count > MAX_THEME_ASSET_FILES || metadata.len() > MAX_THEME_ASSET_FILE_BYTES {
            bail!("les assets du thème dépassent les limites autorisées");
        }
        let contents = read_bounded_file(&source_path, MAX_THEME_ASSET_FILE_BYTES)?;
        let asset_size = u64::try_from(contents.len()).context("taille d'asset hors limites")?;
        *total_bytes = total_bytes.saturating_add(asset_size);
        if *total_bytes > MAX_THEME_ASSET_TOTAL_BYTES {
            bail!("les assets du thème dépassent les limites autorisées");
        }
        write_stage_file(destination_path, &contents)?;
        let asset_path = relative_asset_path
            .to_str()
            .context("un chemin d'asset non UTF-8 ne peut pas figurer dans le manifeste")?
            .replace('\\', "/");
        assets.push(PdfManifestAsset {
            path: asset_path,
            sha256: sha256_hex(&contents),
            size_bytes: asset_size,
        });
    }
    Ok(())
}

fn reject_package_imports(source: &str) -> Result<()> {
    let bytes = source.as_bytes();
    for (index, byte) in bytes.iter().enumerate() {
        if *byte != b'@' {
            continue;
        }
        let mut cursor = index + 1;
        while bytes
            .get(cursor)
            .is_some_and(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
        {
            cursor += 1;
        }
        if bytes.get(cursor) != Some(&b'/') {
            continue;
        }
        cursor += 1;
        if bytes.get(cursor).is_some_and(u8::is_ascii_alphanumeric) {
            bail!(
                "les imports de packages Typst (`@namespace/name`) sont désactivés ; utilisez uniquement les modules locaux du thème"
            );
        }
    }
    Ok(())
}

/// Document synthétique exhaustif destiné à prévisualiser un template Typst
/// sans vault, digest réel ni fournisseur IA.
pub fn demo_document() -> Result<ApprovedDigestDocument> {
    let samples = [
        (
            DigestItemKind::CourseOutline,
            "Plan du cours : bases, méthodes, applications et évaluation.",
            "Vue d'ensemble des objectifs et de la progression du cours.",
            None,
        ),
        (
            DigestItemKind::Section,
            "Partie I — Construire et interpréter un modèle statistique.",
            "Cette section présente les étapes de formalisation d'un problème.",
            None,
        ),
        (
            DigestItemKind::Summary,
            "Un modèle relie des variables observées à une question mesurable.",
            "Le résumé rassemble les idées nécessaires avant les exercices.",
            None,
        ),
        (
            DigestItemKind::Definition,
            "Une variable aléatoire associe une valeur numérique à chaque issue d'une expérience.",
            "La définition distingue l'expérience, l'ensemble des issues et la valeur mesurée.",
            None,
        ),
        (
            DigestItemKind::Formula,
            "Espérance d'une variable discrète : somme des valeurs pondérées par leurs probabilités.",
            "La formule montre une expression mathématique et son explication associée.",
            Some(r"\mathbb{E}[X] = \sum_{i=1}^{n} x_i \cdot p_i"),
        ),
        (
            DigestItemKind::Example,
            "Pour un dé équilibré, la probabilité d'obtenir un nombre pair est 3/6, soit 1/2.",
            "Exemple numérique avec données, calcul intermédiaire et résultat interprétable.",
            None,
        ),
        (
            DigestItemKind::Exercise,
            "Un échantillon contient 12, 14, 14, 16 et 19. Calculer la moyenne et la médiane.",
            "Énoncé autonome destiné à vérifier la compréhension des indicateurs.",
            None,
        ),
        (
            DigestItemKind::ProfessorEmphasis,
            "Toujours préciser les hypothèses avant d'utiliser une formule.",
            "Point explicitement souligné pendant le cours, à conserver dans le support.",
            None,
        ),
        (
            DigestItemKind::Uncertainty,
            "Le cours ne précise pas si la variance est calculée sur la population ou l'échantillon.",
            "Exemple de contenu incertain à distinguer visuellement sans le transformer en fait.",
            None,
        ),
        (
            DigestItemKind::GlossaryEntry,
            "Écart-type",
            "Racine carrée positive de la variance ; il s'exprime dans l'unité de la variable.",
            None,
        ),
        (
            DigestItemKind::FlashcardDraft,
            "Question : que mesure la médiane ? Réponse : la valeur centrale d'une série ordonnée.",
            "Carte proposée avec un recto interrogatif et une réponse concise.",
            None,
        ),
        (
            DigestItemKind::QuestionDraft,
            "Quelle propriété distingue une médiane d'une moyenne arithmétique ?",
            "Question de révision proposée ; elle n'est pas présentée comme une évaluation validée.",
            None,
        ),
        (
            DigestItemKind::EssentialPoint,
            "Une corrélation n'établit pas, à elle seule, un lien de causalité.",
            "Point essentiel à mémoriser et à mobiliser dans l'interprétation des résultats.",
            None,
        ),
        (
            DigestItemKind::ComprehensionQuestion,
            "Pourquoi une valeur extrême influence-t-elle davantage la moyenne que la médiane ?",
            "Question destinée à vérifier la compréhension du comportement des indicateurs.",
            None,
        ),
        (
            DigestItemKind::Application,
            "Choisir un indicateur robuste pour décrire le temps d'attente lorsque quelques retards sont très élevés.",
            "Situation d'application contextualisée qui demande de justifier un choix.",
            None,
        ),
        (
            DigestItemKind::KeyCommand,
            "nemo digest run --session analyse-01 --profile complete",
            "Exemple de commande à présenter comme code, sans interprétation typographique.",
            None,
        ),
        (
            DigestItemKind::Comparison,
            "Moyenne : sensible aux valeurs extrêmes. Médiane : robuste aux observations éloignées.",
            "Comparaison de deux notions, avec des formulations parallèles et leurs différences.",
            None,
        ),
        (
            DigestItemKind::ExamGuidance,
            "Pour une question de calcul, présenter la formule, les valeurs substituées, le résultat et l'unité.",
            "Conseil de méthode pour structurer une réponse à une évaluation.",
            None,
        ),
        (
            DigestItemKind::RevisionChecklist,
            "Savoir définir la population, l'échantillon, la moyenne, la médiane et l'écart-type.",
            "Élément de checklist destiné à être coché pendant une séance de révision.",
            None,
        ),
    ];

    let items = samples
        .into_iter()
        .enumerate()
        .map(|(index, (kind, content, explanation, latex))| {
            let (resource_id, page_number, start_ms, end_ms) = if index == 18 {
                ("demo-unresolved-source", None, None, None)
            } else if index % 2 == 0 {
                ("demo-course-handout", Some(u32::try_from(index + 1).unwrap_or(1)), None, None)
            } else {
                let start = u64::try_from(index).unwrap_or(0) * 12_000;
                ("demo-lecture-recording", None, Some(start), Some(start + 8_500))
            };
            let importance = match index % 3 {
                0 => DigestImportance::Essential,
                1 => DigestImportance::Important,
                _ => DigestImportance::Supplementary,
            };
            let purpose = match index % 5 {
                0 => DigestPurpose::Memorize,
                1 => DigestPurpose::Understand,
                2 => DigestPurpose::Apply,
                3 => DigestPurpose::Revise,
                _ => DigestPurpose::PrepareExam,
            };
            let id = format!("typst-demo-{:02}", index + 1);
            let mut evidence = vec![DigestEvidence {
                resource_id: resource_id.to_owned(),
                session_id: (index != 18).then(|| "demo-session-01".to_owned()),
                page_number,
                start_ms,
                end_ms,
                quote_or_excerpt: (index != 18)
                    .then(|| format!("Extrait de démonstration pour l'élément {}.", index + 1)),
            }];
            if index == 4 {
                evidence.push(DigestEvidence {
                    resource_id: "demo-lecture-recording".to_owned(),
                    session_id: Some("demo-session-01".to_owned()),
                    page_number: None,
                    start_ms: Some(92_000),
                    end_ms: Some(108_000),
                    quote_or_excerpt: Some(
                        "Deuxième preuve pour illustrer plusieurs sources.".to_owned(),
                    ),
                });
            }
            let item = DigestItem {
                id,
                kind,
                subtype: None,
                content: content.to_owned(),
                review_state: DigestReviewState::NeedsReview,
                topic_ids: if index == 18 {
                    Vec::new()
                } else {
                    vec![
                        "typst-demo-statistics".to_owned(),
                        format!("typst-demo-topic-{:02}", index + 1),
                    ]
                },
                evidence,
                latex: latex.map(str::to_owned),
                explanation: (index != 18).then(|| explanation.to_owned()),
                purposes: if index == 18 {
                    Vec::new()
                } else if index == 4 {
                    vec![purpose, DigestPurpose::Apply]
                } else {
                    vec![purpose]
                },
                importance: (index != 18).then_some(importance),
                presentation: (index != 18).then(|| DigestItemPresentation {
                    compact: Some(format!("Version courte : {}", content)),
                    detailed: Some(content.to_owned()),
                }),
                origin: None,
            };
            ReviewedDigestItem { item, review_state: ReviewState::Approved }
        })
        .collect::<Vec<_>>();

    let mut document = ApprovedDigestDocument::build(
        DocumentMetadata {
            title: "Démonstration complète des templates Typst Nemo".to_owned(),
            course_title: Some("Méthodes quantitatives — dataset de démonstration".to_owned()),
            session_title: Some("Séance fictive — toutes les catégories".to_owned()),
            session_date: Some("2026-11-28".to_owned()),
            digest_run_ref: "typst-demo-full-dataset".to_owned(),
            digest_schema_version: 2,
            review_revision: 42,
        },
        &items,
        &SelectionOptions {
            profile: PdfProfile::Complete,
            include: None,
            exclude: None,
            detail_level: DetailLevel::Detailed,
        },
    )?;

    for section in &mut document.sections {
        for item in &mut section.items {
            for evidence in &mut item.evidence {
                evidence.resource_title = match evidence.resource_id.as_str() {
                    "demo-course-handout" => {
                        Some("Support de cours — démonstration.pdf".to_owned())
                    }
                    "demo-lecture-recording" => {
                        Some("Enregistrement du cours — démonstration.wav".to_owned())
                    }
                    _ => None,
                };
            }
        }
    }
    Ok(document)
}

#[cfg(all(test, unix))]
fn validation_fixture() -> Result<ApprovedDigestDocument> {
    use nemo_export::ElementCategory;

    let item = DigestItem {
        id: "theme-validation".to_owned(),
        kind: DigestItemKind::Definition,
        subtype: None,
        content: "Contenu de validation du thème.".to_owned(),
        review_state: DigestReviewState::NeedsReview,
        topic_ids: Vec::new(),
        evidence: vec![DigestEvidence {
            resource_id: "fixture".to_owned(),
            session_id: None,
            page_number: Some(1),
            start_ms: None,
            end_ms: None,
            quote_or_excerpt: None,
        }],
        latex: None,
        explanation: Some("Vérification du contrat de rendu.".to_owned()),
        purposes: vec![DigestPurpose::Understand],
        importance: Some(DigestImportance::Essential),
        presentation: None,
        origin: None,
    };
    ApprovedDigestDocument::build(
        DocumentMetadata {
            title: "Validation du thème".to_owned(),
            course_title: Some("Cours de démonstration".to_owned()),
            session_title: Some("Séance de test".to_owned()),
            session_date: Some("2026-01-01".to_owned()),
            digest_run_ref: "fixture".to_owned(),
            digest_schema_version: 2,
            review_revision: 1,
        },
        &[ReviewedDigestItem { item, review_state: ReviewState::Approved }],
        &SelectionOptions {
            profile: PdfProfile::Understanding,
            include: Some(vec![ElementCategory::Definition]),
            exclude: None,
            detail_level: DetailLevel::Standard,
        },
    )
    .context("construction du document de validation")
}

const DEFAULT_TEMPLATE: &str = include_str!("../../../templates/default.typ");

#[cfg(all(test, unix))]
mod tests {
    #![allow(clippy::expect_used)]

    use nemo_export::ElementCategory;

    use super::*;
    use std::os::unix::fs::PermissionsExt;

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
        assert_eq!(list_themes(&themes).expect("liste des thèmes"), ["academic"]);
        assert!(initialize_theme(&themes, "academic").is_err());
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
            result
                .expect_err("le délai doit être appliqué")
                .to_string()
                .contains("dépassé le délai")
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
        compile_pdf_document(
            &document,
            &bundle.theme,
            Some(&bundle),
            &root.path().join("custom.pdf"),
        )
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
}

#[cfg(test)]
mod demo_tests {
    #![allow(clippy::expect_used)]

    use super::*;

    #[test]
    fn typst_demo_dataset_covers_every_category_and_optional_data_field() {
        let document = demo_document().expect("dataset de démonstration complet");
        let items = document.sections.iter().flat_map(|section| &section.items).collect::<Vec<_>>();
        assert_eq!(document.selected_categories.len(), 19);
        assert_eq!(document.sections.len(), 19);
        assert_eq!(items.len(), 19);
        assert!(items.iter().all(|item| !item.id.is_empty()));
        assert!(items.iter().all(|item| !item.content.is_empty()));
        assert!(items.iter().all(|item| !item.canonical_content.is_empty()));
        assert!(items.iter().any(|item| item.explanation.is_some()));
        assert!(items.iter().any(|item| item.explanation.is_none()));
        assert!(items.iter().any(|item| !item.purposes.is_empty()));
        assert!(items.iter().any(|item| item.purposes.is_empty()));
        assert!(items.iter().any(|item| item.purposes.len() > 1));
        assert!(items.iter().any(|item| item.importance == Some(DigestImportance::Essential)));
        assert!(items.iter().any(|item| item.importance == Some(DigestImportance::Important)));
        assert!(items.iter().any(|item| item.importance == Some(DigestImportance::Supplementary)));
        assert!(items.iter().any(|item| item.importance.is_none()));
        for purpose in [
            DigestPurpose::Memorize,
            DigestPurpose::Understand,
            DigestPurpose::Apply,
            DigestPurpose::Revise,
            DigestPurpose::PrepareExam,
        ] {
            assert!(items.iter().any(|item| item.purposes.contains(&purpose)));
        }
        assert!(items.iter().any(|item| !item.topic_ids.is_empty()));
        assert!(items.iter().any(|item| item.topic_ids.is_empty()));
        assert!(items.iter().all(|item| !item.evidence.is_empty()));
        assert!(items.iter().any(|item| item.evidence.iter().any(|evidence| {
            evidence.resource_title.is_some()
                && evidence.session_id.is_some()
                && evidence.quote_or_excerpt.is_some()
        })));
        assert!(items.iter().any(|item| item.evidence.iter().any(|evidence| {
            evidence.resource_title.is_none()
                && evidence.session_id.is_none()
                && evidence.quote_or_excerpt.is_none()
        })));
        assert!(items.iter().any(|item| item.latex.is_some()));
        assert!(
            items
                .iter()
                .any(|item| item.evidence.iter().any(|evidence| evidence.page_number.is_some()))
        );
        assert!(items.iter().any(|item| {
            item.evidence
                .iter()
                .any(|evidence| evidence.start_ms.is_some() && evidence.end_ms.is_some())
        }));
        assert!(items.iter().any(|item| item.evidence.len() > 1));
        assert!(items.iter().any(|item| item.explanation.is_some()));
        assert!(items.iter().all(|item| !item.content.contains("Détail complémentaire")));
        assert!(items.iter().any(|item| item.content == item.canonical_content));
        assert!(items.iter().any(|item| item.evidence.iter().any(|evidence| {
            evidence.page_number.is_none()
                && evidence.start_ms.is_none()
                && evidence.end_ms.is_none()
                && evidence.session_id.is_none()
                && evidence.resource_title.is_none()
                && evidence.quote_or_excerpt.is_none()
        })));
        assert_eq!(document.profile, PdfProfile::Complete);
        assert_eq!(document.detail_level, DetailLevel::Detailed);
    }
}
