//! Manifeste JSON d'un export PDF : structures sérialisées, empreintes et construction.

use nemo_fs::ReadablePath;
use std::{
    ffi::OsStr,
    fs::{self, File},
    io::Read,
    path::Path,
};

use anyhow::{Context, Result};
use nemo_export::{ApprovedDigestDocument, DetailLevel, PdfTheme};
use serde::Serialize;
use sha2::{Digest, Sha256};

use super::themes::ThemeBundle;

#[derive(Debug, Serialize)]
pub(super) struct PdfExportManifest {
    schema_version: u32,
    artifact_kind: &'static str,
    generated_at: String,
    document: PdfManifestDocument,
    theme: PdfManifestTheme,
    template: PdfManifestTemplate,
    typst_version: String,
    assets: Vec<PdfManifestAsset>,
    /// Polices fournies par Nemo, seules utilisées avec celles du thème.
    fonts: Vec<PdfManifestAsset>,
    pdf: PdfManifestFile,
}

#[derive(Debug, Serialize)]
pub(super) struct PdfManifestDocument {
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
pub(super) struct PdfManifestSource {
    resource_id: String,
    resource_title: Option<String>,
}

#[derive(Debug, Serialize)]
pub(super) struct PdfManifestTheme {
    name: String,
    version: u32,
    sha256: String,
}

#[derive(Debug, Serialize)]
pub(super) struct PdfManifestTemplate {
    kind: &'static str,
    sha256: Option<String>,
}

#[derive(Debug, Serialize)]
pub(super) struct PdfManifestAsset {
    pub(super) path: String,
    pub(super) sha256: String,
    pub(super) size_bytes: u64,
}

#[derive(Debug, Serialize)]
pub(super) struct PdfManifestFile {
    path: String,
    sha256: String,
    size_bytes: u64,
}

pub(super) fn build_export_manifest(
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
        .with_context(|| format!("lecture des métadonnées PDF {}", pdf_path.readable()))?;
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
        fonts: nemo_export::BUNDLED_FONTS
            .iter()
            .map(|font| PdfManifestAsset {
                path: font.path.to_owned(),
                sha256: sha256_hex(font.bytes),
                size_bytes: u64::try_from(font.bytes.len()).unwrap_or(u64::MAX),
            })
            .collect(),
        pdf: PdfManifestFile {
            path: pdf_file_name.to_owned(),
            sha256: fingerprint_file(pdf_path)?,
            size_bytes: pdf_metadata.len(),
        },
    })
}

pub(super) fn detail_level_name(level: DetailLevel) -> &'static str {
    match level {
        DetailLevel::Compact => "compact",
        DetailLevel::Standard => "standard",
        DetailLevel::Detailed => "detailed",
    }
}

pub(super) fn fingerprint_file(path: &Path) -> Result<String> {
    let mut file = File::open(path)
        .with_context(|| format!("ouverture du fichier à empreinter {}", path.readable()))?;
    let mut hasher = Sha256::new();
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        let count = file
            .read(&mut buffer)
            .with_context(|| format!("lecture du fichier à empreinter {}", path.readable()))?;
        if count == 0 {
            break;
        }
        hasher.update(&buffer[..count]);
    }
    Ok(hex::encode(hasher.finalize()))
}

pub(super) fn sha256_hex(contents: &[u8]) -> String {
    hex::encode(Sha256::digest(contents))
}
