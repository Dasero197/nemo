//! Thèmes PDF utilisateur : chargement, initialisation, listage, validation et assets.

use nemo_fs::ReadablePath;
use std::{
    ffi::OsStr,
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail};
use nemo_export::PdfTheme;

use super::{
    compile::compile_pdf_document,
    demo::demo_document,
    manifest::{PdfManifestAsset, sha256_hex},
    publish::{write_new_file, write_stage_file},
};

const MAX_TEMPLATE_BYTES: u64 = 1024 * 1024;
const MAX_THEME_ASSET_FILE_BYTES: u64 = 16 * 1024 * 1024;
const MAX_THEME_ASSET_TOTAL_BYTES: u64 = 64 * 1024 * 1024;
const MAX_THEME_ASSET_FILES: usize = 256;

#[derive(Debug, Clone)]
pub struct ThemeBundle {
    pub theme: PdfTheme,
    pub template: String,
    pub(super) directory: PathBuf,
    pub(super) theme_source: Vec<u8>,
}

pub fn themes_directory(config_dir: &Path) -> PathBuf {
    config_dir.join("pdf").join("themes")
}

pub(super) fn validate_theme_name(name: &str) -> Result<()> {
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
    match fs::symlink_metadata(&theme_dir) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => bail!(
            "thème `{name}` introuvable dans {} ; liste les thèmes installés avec `{}`, ou crée-le avec `{}`",
            directory.readable(),
            crate::cli::hints::pdf_theme_list(),
            crate::cli::hints::pdf_theme_init(name)
        ),
        _ => {}
    }
    ensure_plain_directory(&theme_dir)?;

    let theme_path = theme_dir.join("theme.toml");
    if matches!(fs::symlink_metadata(&theme_path),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound)
    {
        bail!(
            "thème `{name}` incomplet : {} est absent ; supprime le dossier {} puis recrée le thème avec `{}`",
            theme_path.readable(),
            theme_dir.readable(),
            crate::cli::hints::pdf_theme_init(name)
        );
    }
    let theme_source = read_bounded_file(&theme_path, nemo_export::MAX_THEME_TOML_BYTES as u64)?;
    let theme = PdfTheme::from_toml(
        std::str::from_utf8(&theme_source)
            .with_context(|| format!("le thème {} doit être en UTF-8", theme_path.readable()))?,
    )
    .with_context(|| format!("thème invalide {}", theme_path.readable()))?;
    if theme.theme.name != name {
        bail!(
            "le nom déclaré dans {} doit correspondre au dossier `{name}`",
            theme_path.readable()
        );
    }

    let template_path = theme_dir.join("template.typ");
    let template_bytes = read_bounded_file(&template_path, MAX_TEMPLATE_BYTES)?;
    let template = String::from_utf8(template_bytes)
        .with_context(|| format!("le template {} doit être en UTF-8", template_path.readable()))?;
    reject_package_imports(&template)
        .with_context(|| format!("template Typst non autorisé {}", template_path.readable()))?;

    let assets = theme_dir.join("assets");
    match fs::symlink_metadata(&assets) {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_dir() => {
            bail!("le répertoire assets doit être un dossier régulier : {}", assets.readable());
        }
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(error).with_context(|| format!("lecture de {}", assets.readable()));
        }
    }

    Ok(ThemeBundle { theme, template, directory: theme_dir, theme_source })
}

pub fn initialize_theme(directory: &Path, name: &str) -> Result<()> {
    validate_theme_name(name)?;
    nemo_fs::create_dir_all_private(directory)
        .with_context(|| format!("création du répertoire des thèmes {}", directory.readable()))?;
    let theme_dir = directory.join(name);
    nemo_fs::create_dir_private(&theme_dir).with_context(|| {
        format!(
            "création du thème {} (un thème existant ne sera pas remplacé)",
            theme_dir.readable()
        )
    })?;

    let mut theme = PdfTheme::default();
    theme.theme.name = name.to_owned();
    let theme_source =
        toml::to_string_pretty(&theme).context("sérialisation du thème de départ")?;
    write_new_file(&theme_dir.join("theme.toml"), theme_source.as_bytes())?;
    write_new_file(&theme_dir.join("template.typ"), DEFAULT_TEMPLATE.as_bytes())?;
    nemo_fs::create_dir_private(theme_dir.join("assets"))
        .with_context(|| format!("création du répertoire assets de {}", theme_dir.readable()))?;
    Ok(())
}

/// Thèmes installés, et entrées du répertoire qui ne peuvent pas en être un.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThemeListing {
    pub themes: Vec<String>,
    /// Dossiers au nom inadmissible, liens symboliques : jamais chargés, signalés.
    pub ignored: Vec<PathBuf>,
    /// Dossiers au nom valide mais sans `theme.toml` régulier (dossier vide,
    /// reste d'une suppression partielle) : ni listés comme thèmes, ni chargés.
    pub incomplete: Vec<PathBuf>,
}

/// Liste les thèmes. Une entrée qui n'est pas un thème utilisable (dossier caché
/// comme `.git`, nom hors `[A-Za-z0-9_-]`, lien symbolique) n'empêche pas de
/// lister les autres : les dossiers cachés sont passés sous silence, le reste
/// est rendu dans `ignored` pour que l'appelant le signale.
pub fn list_themes(directory: &Path) -> Result<ThemeListing> {
    let metadata = match fs::symlink_metadata(directory) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(ThemeListing {
                themes: Vec::new(),
                ignored: Vec::new(),
                incomplete: Vec::new(),
            });
        }
        Err(error) => {
            return Err(error).with_context(|| {
                format!("lecture du répertoire des thèmes {}", directory.readable())
            });
        }
    };
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        bail!("le répertoire des thèmes doit être un dossier régulier : {}", directory.readable());
    }

    let mut themes = Vec::new();
    let mut ignored = Vec::new();
    let mut incomplete = Vec::new();
    for entry in fs::read_dir(directory)
        .with_context(|| format!("lecture du répertoire des thèmes {}", directory.readable()))?
    {
        let entry = entry.context("lecture d'une entrée de thème")?;
        let metadata = fs::symlink_metadata(entry.path())
            .with_context(|| format!("lecture des métadonnées de {}", entry.path().readable()))?;
        let name = entry.file_name().into_string().ok();
        if name.as_deref().is_some_and(|name| name.starts_with('.')) {
            continue;
        }
        if metadata.file_type().is_symlink() {
            ignored.push(entry.path());
            continue;
        }
        if metadata.is_dir() {
            match name {
                Some(name) if validate_theme_name(&name).is_ok() => {
                    let manifest = fs::symlink_metadata(entry.path().join("theme.toml"));
                    if manifest.is_ok_and(|manifest| manifest.is_file()) {
                        themes.push(name);
                    } else {
                        incomplete.push(entry.path());
                    }
                }
                _ => ignored.push(entry.path()),
            }
        }
    }
    themes.sort_unstable();
    ignored.sort_unstable();
    incomplete.sort_unstable();
    Ok(ThemeListing { themes, ignored, incomplete })
}

/// Dossier de sortie fixe de la validation, à côté du dossier des thèmes : le
/// dossier de compilation vit dans le dossier de travail de l'utilisateur, et
/// le prochain PDF écrit ici balaie les partiels qu'un arrêt brutal y a laissés
/// (un dossier temporaire du système ne serait jamais balayé).
const VALIDATION_DIRECTORY: &str = "validation";

pub fn validate_theme(directory: &Path, name: &str) -> Result<()> {
    let bundle = load_theme(directory, name)?;
    let document = demo_document()?;
    let output_directory = directory.parent().unwrap_or(directory).join(VALIDATION_DIRECTORY);
    nemo_fs::create_dir_all_private(&output_directory).with_context(|| {
        format!("création du dossier de validation {}", output_directory.readable())
    })?;
    let output = output_directory.join("theme-validation.pdf");
    let manifest = super::publish::pdf_manifest_path(&output)?;
    // Le PDF et son manifeste ne servent qu'à vérifier la compilation : retirés
    // avant (reste d'un arrêt brutal) et après.
    let remove_outputs = || {
        let _removed = fs::remove_file(&output);
        let _removed = fs::remove_file(&manifest);
    };
    remove_outputs();
    let result = compile_pdf_document(&document, &bundle.theme, Some(&bundle), &output);
    remove_outputs();
    result?;
    Ok(())
}

fn read_bounded_file(path: &Path, max_bytes: u64) -> Result<Vec<u8>> {
    let metadata = fs::symlink_metadata(path)
        .with_context(|| format!("lecture des métadonnées de {}", path.readable()))?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        bail!(
            "un fichier de thème doit être un fichier régulier, pas un lien symbolique : {}",
            path.readable()
        );
    }
    if metadata.len() > max_bytes {
        bail!("le fichier {} dépasse la limite de {max_bytes} octets", path.readable());
    }
    let file = File::open(path).with_context(|| format!("lecture de {}", path.readable()))?;
    let mut bytes = Vec::new();
    file.take(max_bytes + 1)
        .read_to_end(&mut bytes)
        .with_context(|| format!("lecture de {}", path.readable()))?;
    if bytes.len() as u64 > max_bytes {
        bail!("le fichier {} dépasse la limite de {max_bytes} octets", path.readable());
    }
    Ok(bytes)
}

fn ensure_plain_directory(path: &Path) -> Result<()> {
    let metadata = fs::symlink_metadata(path)
        .with_context(|| format!("lecture des métadonnées de {}", path.readable()))?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        bail!(
            "un répertoire de thème doit être un dossier régulier, pas un lien symbolique : {}",
            path.readable()
        );
    }
    Ok(())
}

pub(super) fn copy_theme_assets(
    source: &Path,
    destination: &Path,
) -> Result<Vec<PdfManifestAsset>> {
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

pub(super) fn copy_optional_theme_assets(
    source: &Path,
    destination: &Path,
) -> Result<Vec<PdfManifestAsset>> {
    match fs::symlink_metadata(source) {
        Ok(_) => copy_theme_assets(source, destination),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(error).with_context(|| format!("lecture de {}", source.readable())),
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
        fs::read_dir(source).with_context(|| format!("lecture des assets {}", source.readable()))?
    {
        let entry = entry.context("lecture d'une entrée d'asset")?;
        let source_path = entry.path();
        let metadata = fs::symlink_metadata(&source_path)
            .with_context(|| format!("lecture des métadonnées de {}", source_path.readable()))?;
        if metadata.file_type().is_symlink() {
            bail!("un asset ne peut pas être un lien symbolique : {}", source_path.readable());
        }
        let destination_path = destination.join(entry.file_name());
        let relative_asset_path = relative_path.join(entry.file_name());
        if metadata.is_dir() {
            nemo_fs::create_dir_private(&destination_path).with_context(|| {
                format!("création du dossier d'assets {}", destination_path.readable())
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
            bail!("type d'asset non pris en charge : {}", source_path.readable());
        }
        let extension = source_path
            .extension()
            .and_then(OsStr::to_str)
            .unwrap_or_default()
            .to_ascii_lowercase();
        if !matches!(
            extension.as_str(),
            "png" | "jpg" | "jpeg" | "svg" | "ttf" | "otf" | "ttc" | "otc"
        ) {
            bail!("extension d'asset non prise en charge : {}", source_path.readable());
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

pub(super) fn reject_package_imports(source: &str) -> Result<()> {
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
                "les imports de packages Typst (`@namespace/name`) sont désactivés ; utilise uniquement les modules locaux du thème"
            );
        }
    }
    Ok(())
}

const DEFAULT_TEMPLATE: &str = include_str!("../../../../templates/default.typ");
