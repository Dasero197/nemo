//! Compilation Typst d'un document approuvé en PDF : staging, polices, diagnostics et validation.

use nemo_fs::ReadablePath;
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    process::{Child, Command, ExitStatus, Stdio},
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail};
use nemo_export::{
    ApprovedDigestDocument, PdfTheme, TypstTemplateModules, render_typst_source,
    render_typst_template_modules, typst_template_entry_point,
};
use nemo_shutdown::process::{CapturePolicy, HeadTailCapture, failure_message};

use super::{
    manifest::build_export_manifest,
    publish::{
        ensure_output_absent, pdf_manifest_path, publish_without_overwrite, resolve_pdf_output,
        write_stage_file,
    },
    themes::{ThemeBundle, copy_optional_theme_assets, reject_package_imports},
};

pub(super) const COMPILE_TIMEOUT: Duration = Duration::from_secs(120);
const MAX_EXEC_BUSY_RETRIES: usize = 10;
const EXEC_BUSY_RETRY_DELAY: Duration = Duration::from_millis(10);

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

pub(super) fn compile_pdf_document_with_binary(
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
    ensure_glyph_coverage(document, custom_theme)?;
    let typst_version = typst_version(binary)?;
    ensure_minimum_typst_version(&typst_version)?;

    // Tout ce que la compilation écrit (polices, sources, PDF et manifeste provisoires) vit dans
    // un dossier de travail verrouillé du dossier de travail de l'utilisateur. Un arrêt brutal
    // le laisse ; la commande suivante le balaie et `nemo doctor` le signale. Les partiels de
    // publication d'un PDF tué, eux, restent dans le dossier de sortie : le prochain PDF
    // écrit là les retire.
    let _swept_publication = nemo_fs::scratch::partial::sweep_kind(&parent, "publish");
    let work_root = build_work_root(&parent);
    let _swept = nemo_fs::scratch::sweep(&work_root, nemo_fs::scratch::UNLOCKED_GROUP_MIN_AGE);
    let group = nemo_fs::scratch::ScratchGroup::create(&work_root).with_context(|| {
        format!("création du dossier de travail de la compilation Typst dans {}", parent.readable())
    })?;
    // Un second Ctrl+C arrête le processus sans rien détruire : le dossier part avec lui.
    let forced_exit_path = group.path().to_path_buf();
    nemo_shutdown::on_exit(move || {
        let _removed = fs::remove_dir_all(&forced_exit_path);
    });
    let result = compile_in_group(
        document,
        theme,
        custom_theme,
        &StagedOutput { group: group.path(), output: &output, manifest: &manifest_path },
        &typst_version,
        timeout,
        binary,
    );
    drop(group);
    nemo_fs::scratch::remove_root_if_empty(&work_root);
    result
}

/// Dossier de travail de repli, à côté du PDF : `.nemo-work`, déjà reconnu comme reste de Nemo
/// par les sauvegardes et les exports.
const WORK_DIRECTORY: &str = ".nemo-work";

/// Où compiler : `<données>/work/build`, balayé comme tout le dossier de travail de
/// l'utilisateur. À défaut de dossier de données (et dans les tests unitaires, qui ne
/// touchent jamais aux dossiers de l'utilisateur), `.nemo-work` à côté de la sortie.
fn build_work_root(output_directory: &Path) -> PathBuf {
    let fallback = || output_directory.join(WORK_DIRECTORY);
    if cfg!(test) {
        return fallback();
    }
    nemo_config::user_work_directory()
        .map_or_else(|_| fallback(), |directory| directory.join("build"))
}

/// Où compiler et où publier.
struct StagedOutput<'a> {
    group: &'a Path,
    output: &'a Path,
    manifest: &'a Path,
}

fn compile_in_group(
    document: &ApprovedDigestDocument,
    theme: &PdfTheme,
    custom_theme: Option<&ThemeBundle>,
    paths: &StagedOutput<'_>,
    typst_version: &str,
    timeout: Duration,
    binary: &Path,
) -> Result<PathBuf> {
    let StagedOutput { group, output, manifest: manifest_path } = *paths;
    let stage = group.join("stage");
    let stage = stage.as_path();
    nemo_fs::create_dir_private(stage)
        .with_context(|| format!("création du répertoire de staging {}", stage.readable()))?;
    nemo_fs::create_dir_private(stage.join("assets"))
        .with_context(|| format!("création du répertoire de staging {}", stage.readable()))?;
    write_bundled_fonts(&stage.join(BUNDLED_FONTS_DIRECTORY))?;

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

    // Créé vide et privé (0600) avant Typst, qui y écrit sans changer ses droits.
    let temporary_output = group.join("document.pdf");
    write_stage_file(temporary_output.clone(), b"")?;
    compile_typst(
        stage,
        &main_path,
        &temporary_output,
        creation_timestamp(&document.metadata),
        timeout,
        binary,
    )?;
    validate_pdf(&temporary_output)?;
    let manifest = build_export_manifest(
        document,
        theme,
        custom_theme,
        typst_version,
        assets,
        &temporary_output,
        output,
    )?;
    let manifest_bytes =
        serde_json::to_vec_pretty(&manifest).context("sérialisation du manifeste PDF")?;
    let temporary_manifest = group.join("document.manifest.json");
    write_stage_file(temporary_manifest.clone(), &manifest_bytes)?;
    publish_without_overwrite(&temporary_output, output)?;
    if let Err(error) = publish_without_overwrite(&temporary_manifest, manifest_path) {
        let cleanup = fs::remove_file(output);
        if let Err(cleanup_error) = cleanup {
            bail!(
                "{}; le PDF publié n'a pas pu être retiré après l'échec du manifeste {}: {cleanup_error}",
                crate::cli::error_text(&error),
                output.readable()
            );
        }
        return Err(error)
            .with_context(|| format!("publication du manifeste PDF {}", manifest_path.readable()));
    }
    Ok(manifest_path.to_path_buf())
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

/// Délai de la sonde `typst --version` : une réponse immédiate pour un Typst sain.
const VERSION_TIMEOUT: Duration = Duration::from_secs(20);

/// Lance Typst (réessaie `ETXTBSY`) ; un Typst absent ou non exécutable nomme la commande
/// qui le répare.
fn spawn_typst(command: &mut Command, binary: &Path) -> Result<Child> {
    let mut attempt = 0;
    loop {
        match command.spawn() {
            Ok(child) => return Ok(child),
            Err(error) if is_text_file_busy(&error) && attempt < MAX_EXEC_BUSY_RETRIES => {
                attempt += 1;
                thread::sleep(EXEC_BUSY_RETRY_DELAY);
            }
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::PermissionDenied
                ) =>
            {
                bail!("{}", typst_missing_message(binary, &error));
            }
            Err(error) => {
                return Err(error)
                    .with_context(|| format!("lancement de Typst depuis {}", binary.readable()));
            }
        }
    }
}

/// Issue de l'attente d'un Typst supervisé.
enum TypstWait {
    Exited(ExitStatus),
    TimedOut,
}

/// Attend la fin de Typst sans jamais dépasser `timeout` ni suspendre un arrêt demandé.
/// À l'expiration du délai ou à l'arrêt, tout le groupe de processus est terminé (un script
/// d'enveloppe ou un petit-enfant qui garde stderr ouvert ne retient pas la commande), puis
/// l'attente des lecteurs de flux reste bornée.
fn wait_for_typst(
    child: &mut Child,
    guard: &nemo_shutdown::process::ChildGuard,
    timeout: Duration,
    readers_finished: impl Fn() -> bool,
    activity: &str,
) -> Result<TypstWait> {
    use nemo_shutdown::process::{ReaderLimits, ReaderWait, wait_for_readers};
    let shutdown = nemo_shutdown::token();
    let started = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().context("attente de Typst")? {
            break status;
        }
        let stop = if shutdown.is_requested() {
            Some(false)
        } else if started.elapsed() >= timeout {
            Some(true)
        } else {
            None
        };
        if let Some(timed_out) = stop {
            guard.terminate();
            let _status = child.wait();
            let _readers = wait_for_readers(guard, &readers_finished, ReaderLimits::standard());
            if timed_out {
                return Ok(TypstWait::TimedOut);
            }
            bail!("arrêt demandé : {activity} interrompue");
        }
        thread::sleep(Duration::from_millis(25));
    };
    // Typst a fini, mais un descendant peut garder ses flux ouverts : attente bornée.
    match wait_for_readers(guard, &readers_finished, ReaderLimits::standard()) {
        ReaderWait::Finished => Ok(TypstWait::Exited(status)),
        ReaderWait::Interrupted => bail!("arrêt demandé : {activity} interrompue"),
        ReaderWait::TimedOut | ReaderWait::Abandoned => bail!(
            "un processus lancé par Typst garde sa sortie ouverte après sa fin ; vérifie le programme Typst installé (`nemo doctor` montre son état) ou réinstalle-le avec `nemo deps tools install typst`"
        ),
    }
}

/// Message commun quand Typst est absent ou inutilisable : il nomme la commande qui répare.
fn typst_missing_message(binary: &Path, cause: &std::io::Error) -> String {
    format!(
        "Typst est introuvable ou inutilisable ({} : {cause}) ; installe-le avec `nemo deps tools install typst` (`nemo doctor` montre son état)",
        binary.readable()
    )
}

pub(super) fn typst_version(binary: &Path) -> Result<String> {
    typst_version_within(binary, VERSION_TIMEOUT)
}

pub(super) fn typst_version_within(binary: &Path, timeout: Duration) -> Result<String> {
    let mut command = Command::new(binary);
    command.arg("--version").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    nemo_shutdown::process::isolate(&mut command);
    nemo_shutdown::process::scrub_secrets(&mut command);
    let mut child = spawn_typst(&mut command, binary)?;
    let guard = nemo_shutdown::process::supervise("sonde de version Typst", &child);
    let stdout = child.stdout.take().context("capture de la version Typst indisponible")?;
    let stderr = child.stderr.take().context("capture des diagnostics Typst indisponible")?;
    let stdout =
        nemo_shutdown::process::spawn_capture(stdout, CapturePolicy::Complete { max: 1024 });
    let stderr = nemo_shutdown::process::spawn_capture(stderr, CapturePolicy::Diagnostic);
    let status = match wait_for_typst(
        &mut child,
        &guard,
        timeout,
        || stdout.is_finished() && stderr.is_finished(),
        "lecture de la version Typst",
    )? {
        TypstWait::Exited(status) => status,
        TypstWait::TimedOut => bail!(
            "Typst ({}) ne répond pas : sa version n'est pas arrivée en {} ; réinstalle-le avec `nemo deps tools install typst` (`nemo doctor` montre son état)",
            binary.readable(),
            nemo_core::count_noun(timeout.as_secs(), "seconde", "secondes")
        ),
    };
    let join = |handle: thread::JoinHandle<std::io::Result<HeadTailCapture>>| {
        handle
            .join()
            .map_err(|_| anyhow::anyhow!("la lecture de la version Typst a échoué"))?
            .context("lecture de la version Typst")
    };
    let stdout = join(stdout)?;
    let stderr = join(stderr)?;
    if !status.success() {
        bail!(
            "Typst n'a pas pu fournir sa version ({}): {}",
            status,
            String::from_utf8_lossy(&stderr.bytes()).trim()
        );
    }
    if !stdout.is_complete() {
        bail!("la sortie de version Typst dépasse la limite autorisée");
    }
    let version = String::from_utf8(stdout.bytes())
        .context("la version Typst retournée n'est pas en UTF-8")?
        .trim()
        .to_owned();
    if version.is_empty() || version.chars().any(char::is_control) {
        bail!("Typst a retourné une version vide ou invalide");
    }
    Ok(version)
}

/// Refuse un Typst plus ancien que le minimum du catalogue : sa compilation échouerait avec
/// une erreur brute, sans dire comment obtenir une version utilisable.
fn ensure_minimum_typst_version(version: &str) -> Result<()> {
    let Some(minimum) =
        nemo_deps::find(nemo_deps::ResourceId::Typst).and_then(|spec| spec.minimum_version)
    else {
        return Ok(());
    };
    nemo_deps::model::check_minimum_version(version, minimum).map_err(|reason| {
        anyhow::anyhow!(
            "Typst ({version}) est inutilisable ({reason}) : installe une version récente avec `nemo deps tools install typst`"
        )
    })
}

/// Refuse un document dont un texte contient un caractère qu'aucune police disponible ne
/// dessine : Typst n'avertit pas, et le PDF afficherait une case vide à sa place.
fn ensure_glyph_coverage(
    document: &ApprovedDigestDocument,
    custom_theme: Option<&ThemeBundle>,
) -> Result<()> {
    let mut coverage = nemo_export::FontCoverage::bundled().clone();
    let mut unreadable = Vec::new();
    if let Some(bundle) = custom_theme {
        let fonts = theme_font_coverage(&bundle.directory.join("assets"));
        coverage.extend(&fonts.coverage);
        unreadable = fonts.unreadable;
    }
    let uncovered = nemo_export::uncovered_text(document, &coverage);
    if uncovered.is_empty() {
        return Ok(());
    }
    const MAX_LISTED_TEXTS: usize = 8;
    let describe = |text: &nemo_export::UncoveredText| {
        let location = match &text.location {
            nemo_export::TextLocation::Document(field) => (*field).to_owned(),
            nemo_export::TextLocation::Section(title) => format!("section « {title} »"),
            nemo_export::TextLocation::Item { id, field } => format!("élément {id} ({field})"),
        };
        let characters = text
            .characters
            .iter()
            .take(12)
            .map(|character| format!("« {character} » (U+{:04X})", u32::from(*character)))
            .collect::<Vec<_>>()
            .join(", ");
        let more = text.characters.len().saturating_sub(12);
        if more > 0 {
            format!("{location} : {characters} et {more} autre(s)")
        } else {
            format!("{location} : {characters}")
        }
    };
    let mut listed =
        uncovered.iter().take(MAX_LISTED_TEXTS).map(describe).collect::<Vec<_>>().join(" ; ");
    if uncovered.len() > MAX_LISTED_TEXTS {
        listed.push_str(&format!(" ; et {} autre(s) texte(s)", uncovered.len() - MAX_LISTED_TEXTS));
    }
    let edit = crate::cli::hints::review(
        &document.metadata.digest_run_ref,
        crate::cli::hints::ReviewStep::Edit,
    );
    let unreadable = if unreadable.is_empty() {
        String::new()
    } else {
        format!(
            " Nemo n'a pas pu lire ces polices du thème, qui ne couvrent donc rien dans ce contrôle : {}. Remplace-les par des fichiers de police valides.",
            unreadable.join(", ")
        )
    };
    bail!(
        "PDF refusé : des caractères ne sont dessinés par aucune police disponible, le PDF afficherait des cases vides à leur place. {listed}.{unreadable} \
         Nemo fournit Inter et DejaVu (latin, grec, cyrillique, arabe, hébreu, symboles mathématiques), pas le chinois, le japonais, le coréen, le devanagari ni la plupart des emojis composés. \
         Remplace ces caractères dans l'élément avec `{edit}` ou dans le titre avec `nemo session rename <session> <titre>` ou `nemo course rename <course> <nom>`, \
         ou ajoute au dossier assets/ d'un thème (`nemo config pdf theme init <nom>`, puis `--theme <nom>`) une police qui les couvre"
    )
}

/// Polices du dossier `assets/` d'un thème, telles que le contrôle de glyphes les lit.
#[derive(Default)]
pub(super) struct ThemeFonts {
    /// Union des caractères des polices lisibles.
    pub(super) coverage: nemo_export::FontCoverage,
    /// Fichiers de police que Nemo n'a pas su lire : ils ne couvrent rien dans le calcul, et
    /// un refus les nomme pour qu'on les remplace.
    pub(super) unreadable: Vec<String>,
}

/// Extensions des polices que Typst charge, collections comprises.
const FONT_EXTENSIONS: [&str; 4] = ["ttf", "otf", "ttc", "otc"];

/// Plus grande police lue pour le contrôle.
const MAX_FONT_BYTES: u64 = 16 * 1024 * 1024;

/// Nombre maximal d'entrées parcourues dans `assets/`.
const MAX_ASSET_ENTRIES: usize = 1024;

/// Couverture des polices (`.ttf`, `.otf`, `.ttc`, `.otc`) du dossier `assets/` d'un thème.
/// Un fichier illisible, trop gros ou au-delà de la limite d'entrées n'annule jamais le
/// contrôle : il est ignoré dans l'union (il ne couvre rien) et signalé.
pub(super) fn theme_font_coverage(assets: &Path) -> ThemeFonts {
    let mut fonts = ThemeFonts::default();
    let mut pending = vec![assets.to_path_buf()];
    let mut visited = 0_usize;
    while let Some(directory) = pending.pop() {
        let Ok(entries) = fs::read_dir(&directory) else { continue };
        for entry in entries.flatten() {
            visited += 1;
            if visited > MAX_ASSET_ENTRIES {
                fonts.unreadable.push(format!(
                    "{} (au-delà de {MAX_ASSET_ENTRIES} entrées, la suite n'est pas lue)",
                    assets.readable()
                ));
                return fonts;
            }
            let path = entry.path();
            let Ok(metadata) = fs::symlink_metadata(&path) else { continue };
            if metadata.is_dir() {
                pending.push(path);
            } else if metadata.is_file()
                && FONT_EXTENSIONS
                    .iter()
                    .any(|extension| super::publish::has_extension(&path, extension))
            {
                let name = path.strip_prefix(assets).unwrap_or(&path).readable();
                if metadata.len() > MAX_FONT_BYTES {
                    fonts.unreadable.push(format!("{name} (plus de 16 Mio)"));
                    continue;
                }
                let covered = fs::read(&path)
                    .ok()
                    .and_then(|bytes| nemo_export::FontCoverage::from_font_bytes(&bytes));
                match covered {
                    Some(covered) => fonts.coverage.extend(&covered),
                    None => fonts.unreadable.push(name),
                }
            }
        }
    }
    fonts.unreadable.sort();
    fonts
}

/// Dossier de compilation des polices fournies par Nemo.
const BUNDLED_FONTS_DIRECTORY: &str = "fonts";

fn write_bundled_fonts(directory: &Path) -> Result<()> {
    for font in nemo_export::BUNDLED_FONTS {
        let path = directory.join(font.path);
        if let Some(parent) = path.parent() {
            nemo_fs::create_dir_all_private(parent).with_context(|| {
                format!("création du répertoire des polices {}", parent.readable())
            })?;
        }
        write_stage_file(path, font.bytes)?;
    }
    Ok(())
}

/// Refuse un PDF composé avec une police de remplacement : Typst ne fait
/// qu'avertir quand une police demandée est introuvable.
/// Diagnostics de Typst (stderr). Le début et la fin servent à expliquer un
/// échec ; les polices inconnues sont relevées ligne à ligne sur le flux entier,
/// pour qu'aucun avertissement ne se perde dans la partie omise.
pub(super) struct TypstDiagnostics {
    capture: HeadTailCapture,
    unknown_fonts: std::collections::BTreeSet<String>,
    line: Vec<u8>,
}

impl TypstDiagnostics {
    /// Ligne la plus longue examinée ; au-delà, elle est tronquée.
    const MAX_LINE_BYTES: usize = 4 * 1024;

    pub(super) fn new() -> Self {
        Self {
            capture: HeadTailCapture::new(CapturePolicy::Diagnostic),
            unknown_fonts: std::collections::BTreeSet::new(),
            line: Vec::new(),
        }
    }

    pub(super) fn push(&mut self, bytes: &[u8]) {
        self.capture.push(bytes);
        for byte in bytes {
            if *byte == b'\n' {
                self.scan_line();
            } else if self.line.len() < Self::MAX_LINE_BYTES {
                self.line.push(*byte);
            }
        }
    }

    /// Examine la dernière ligne, si le flux ne finit pas par un saut de ligne.
    pub(super) fn finish(mut self) -> Self {
        self.scan_line();
        self
    }

    fn scan_line(&mut self) {
        let line = String::from_utf8_lossy(&self.line);
        if let Some(family) = line.trim().strip_prefix("warning: unknown font family:") {
            self.unknown_fonts.insert(family.trim().to_owned());
        }
        self.line.clear();
    }

    /// Une police inconnue est une erreur, pas une substitution silencieuse.
    pub(super) fn reject_unknown_fonts(&self) -> Result<()> {
        if self.unknown_fonts.is_empty() {
            return Ok(());
        }
        bail!(
            "police introuvable : {}. Les PDF n'utilisent que les polices fournies par Nemo ({}) et \
             celles placées dans le dossier assets/ du thème : ajoute le fichier de police au thème \
             ou choisis l'une de ces polices",
            self.unknown_fonts.iter().map(String::as_str).collect::<Vec<_>>().join(", "),
            nemo_export::BUNDLED_FONT_FAMILIES.join(", ")
        )
    }
}

/// Date de création inscrite dans le PDF : l'instant du run digest qui a produit le contenu,
/// à défaut la date de la séance à minuit UTC, à défaut l'époque Unix. Jamais l'heure courante :
/// le même document donne le même PDF.
fn creation_timestamp(metadata: &nemo_export::DocumentMetadata) -> i64 {
    if let Some(run) = metadata.digest_created_at.as_deref()
        && let Ok(instant) = chrono::DateTime::parse_from_rfc3339(run)
    {
        return instant.timestamp();
    }
    metadata
        .session_date
        .as_deref()
        .and_then(|date| chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d").ok())
        .and_then(|date| date.and_hms_opt(0, 0, 0))
        .map_or(0, |midnight| midnight.and_utc().timestamp())
}

fn compile_typst(
    stage: &Path,
    input: &Path,
    output: &Path,
    creation_timestamp: i64,
    timeout: Duration,
    binary: &Path,
) -> Result<()> {
    let packages = stage.join("packages");
    nemo_fs::create_dir_private(&packages).with_context(|| {
        format!("création du répertoire des packages Typst {}", packages.readable())
    })?;
    let mut command = Command::new(binary);
    command
        .arg("compile")
        .arg("--root")
        .arg(stage)
        // Uniquement les polices fournies par Nemo et le thème : le même
        // document donne le même PDF sur toutes les machines.
        .arg("--ignore-system-fonts")
        .arg("--ignore-embedded-fonts")
        .arg("--font-path")
        .arg(stage.join(BUNDLED_FONTS_DIRECTORY))
        .arg("--font-path")
        .arg(stage.join("assets"))
        .arg("--package-path")
        .arg(&packages)
        .arg("--package-cache-path")
        .arg(&packages)
        .arg("--creation-timestamp")
        .arg(creation_timestamp.to_string())
        .arg(input)
        .arg(output)
        .current_dir(stage)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    // Le filtre textuel des imports `@namespace/…` se contourne (échappements, chaînes
    // calculées) : un proxy injoignable empêche en plus tout téléchargement de package.
    for variable in
        ["HTTPS_PROXY", "https_proxy", "HTTP_PROXY", "http_proxy", "ALL_PROXY", "all_proxy"]
    {
        command.env(variable, UNREACHABLE_PROXY);
    }
    command.env_remove("NO_PROXY").env_remove("no_proxy");
    // La date du PDF vient du document, jamais de l'environnement de l'utilisateur.
    command.env_remove("SOURCE_DATE_EPOCH");
    // Ctrl+C n'atteint pas Typst directement : Nemo décide de l'arrêter.
    nemo_shutdown::process::isolate(&mut command);
    nemo_shutdown::process::scrub_secrets(&mut command);
    let mut child = spawn_typst(&mut command, binary)?;
    let guard = nemo_shutdown::process::supervise("compilation Typst", &child);
    let stderr = child.stderr.take().context("capture des diagnostics Typst indisponible")?;
    let diagnostics = thread::spawn(move || read_diagnostics(stderr));
    let status = match wait_for_typst(
        &mut child,
        &guard,
        timeout,
        || diagnostics.is_finished(),
        "compilation Typst",
    )? {
        TypstWait::Exited(status) => status,
        TypstWait::TimedOut => bail!(
            "la compilation Typst a dépassé le délai de {}",
            nemo_core::count_noun(timeout.as_secs(), "seconde", "secondes")
        ),
    };
    let diagnostics = diagnostics
        .join()
        .map_err(|_| anyhow::anyhow!("la lecture des diagnostics Typst a échoué"))?
        .context("lecture des diagnostics Typst")?;
    if !status.success() {
        bail!("{}", failure_message("Typst", status, &diagnostics.capture));
    }
    // Dernier barrage : un package arrivé dans le cache, quelle qu'en soit la voie, rend le
    // document dépendant du réseau ; il est refusé.
    let packages_used = fs::read_dir(&packages)
        .with_context(|| format!("lecture des packages Typst {}", packages.readable()))?
        .next()
        .is_some();
    if packages_used {
        bail!(
            "le thème importe un package Typst externe ; seuls les fichiers du thème et de Nemo sont autorisés"
        );
    }
    diagnostics.reject_unknown_fonts()
}

/// Adresse locale sans service (port discard) : toute connexion de Typst échoue aussitôt.
const UNREACHABLE_PROXY: &str = "http://127.0.0.1:9";

/// Draine stderr jusqu'au bout : Typst ne reste jamais bloqué sur un tube plein.
fn read_diagnostics(mut stderr: impl Read) -> std::io::Result<TypstDiagnostics> {
    let mut diagnostics = TypstDiagnostics::new();
    let mut buffer = [0_u8; 4096];
    loop {
        match stderr.read(&mut buffer) {
            Ok(0) => return Ok(diagnostics.finish()),
            Ok(count) => diagnostics.push(&buffer[..count]),
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
}

fn validate_pdf(path: &Path) -> Result<()> {
    let metadata = fs::symlink_metadata(path)
        .with_context(|| format!("lecture des métadonnées du PDF compilé {}", path.readable()))?;
    if metadata.file_type().is_symlink() || !metadata.is_file() || metadata.len() < 12 {
        bail!("Typst n'a pas produit un fichier PDF régulier non vide");
    }
    let mut file = File::open(path)
        .with_context(|| format!("ouverture du PDF compilé {}", path.readable()))?;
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
            format!("ouverture du PDF compilé pour synchronisation {}", path.readable())
        })?
        .sync_all()
        .context("synchronisation du PDF compilé")?;
    Ok(())
}

fn write_template_modules(stage: &Path, modules: &TypstTemplateModules) -> Result<()> {
    write_stage_file(stage.join("document_data.typ"), modules.document_data.as_bytes())?;
    write_stage_file(stage.join("theme_data.typ"), modules.theme_data.as_bytes())?;
    write_stage_file(stage.join("nemo_kit.typ"), modules.nemo_kit.as_bytes())?;
    Ok(())
}
