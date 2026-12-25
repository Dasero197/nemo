//! Échange de données entre vaults : `nemo export` et `nemo import`.
//!
//! Le format et la lecture sûre appartiennent à `nemo-package` ; ce module choisit ce
//! qu'un package contient (fermeture des dépendances), prépare un plan d'import vérifiable
//! puis l'applique. Les identifiants UUIDv7 et les chemins relatifs d'origine sont
//! conservés ; seuls les rattachements au contexte cible (année, cours, séance) et les
//! documents déjà présents sous une autre identité (réancrage) sont réécrits. Le
//! comportement complet est décrit dans `docs/import-export.md`.

use nemo_fs::ReadablePath;
use std::collections::{BTreeMap, BTreeSet};

use nemo_core::{ExchangeRepository, ExchangeRow, ExchangeTable};
use nemo_package::{PackagePhase, PackageProgress};
use serde::{Deserialize, Serialize};

use super::resource_helpers::package_file_stem;
use super::*;

mod apply;
mod documents;
mod export;
mod plan;
mod portable;
mod select;

pub use documents::{
    DocumentsExportFormat, ExportDocumentsInput, ExportDocumentsReport, documents_by_folder,
};
pub use select::PackageOutlineNode;

#[cfg(test)]
mod tests;

/// Répertoire de travail des imports, relatif au vault.
const IMPORTS_DIRECTORY: &str = ".nemo/imports";

/// Taille maximale d'un plan ou d'un journal d'import relu depuis le vault.
const MAX_STORE_JSON_BYTES: u64 = 64 * 1024 * 1024;
/// Familles de données jamais exportées par défaut.
const EXCLUSIONS: &[&str] = &[
    "provider_credentials",
    "quiz_attempts",
    "quiz_plans",
    "question_reports",
    "pending_topic_suggestions",
    "review_iterations",
    "navigation_context",
    "logs",
    "archived_materials",
];

/// Chemin effectif d'un package exporté : l'utilisateur choisit le dossier et le nom, mais
/// l'extension `.nemo-pack` est toujours imposée. Un dossier existant reçoit un fichier nommé
/// d'après la portée exportée (sa référence courte quand le libellé n'a aucune lettre
/// latine), de même qu'un chemin terminé par un séparateur ; un nom sans
/// l'extension la reçoit en suffixe, sans rien retirer du nom choisi (`notes.v2` devient
/// `notes.v2.nemo-pack`).
pub(super) fn package_output_path(output: &Path, label: &str, root_id: &str) -> PathBuf {
    let names_a_directory = output.as_os_str().to_string_lossy().ends_with(std::path::is_separator);
    if names_a_directory || output.is_dir() {
        return output.join(format!(
            "{}.{}",
            package_file_stem(label, root_id),
            nemo_package::PACKAGE_EXTENSION
        ));
    }
    let has_extension = output
        .extension()
        .and_then(|value| value.to_str())
        .is_some_and(|value| value.eq_ignore_ascii_case(nemo_package::PACKAGE_EXTENSION));
    if has_extension {
        return output.to_path_buf();
    }
    let mut name = output.as_os_str().to_owned();
    name.push(".");
    name.push(nemo_package::PACKAGE_EXTENSION);
    PathBuf::from(name)
}

/// Portée d'un package.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExchangeScope {
    AcademicYear,
    Course,
    Session,
    Document,
}

impl ExchangeScope {
    /// Type de l'enregistrement racine dans le package.
    #[must_use]
    pub const fn entity_type(self) -> &'static str {
        match self {
            Self::AcademicYear => "academic_year",
            Self::Course => "course",
            Self::Session => "session",
            Self::Document => "material",
        }
    }

    /// Portée depuis le type d'enregistrement racine.
    #[must_use]
    pub fn from_entity_type(value: &str) -> Option<Self> {
        match value {
            "academic_year" => Some(Self::AcademicYear),
            "course" => Some(Self::Course),
            "session" => Some(Self::Session),
            "material" => Some(Self::Document),
            _ => None,
        }
    }

    /// Libellé lisible.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::AcademicYear => "année académique",
            Self::Course => "cours",
            Self::Session => "séance",
            Self::Document => "document",
        }
    }
}

/// Profil de compression d'un export.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExportCompression {
    #[default]
    Maximum,
    Balanced,
    Fast,
}

impl ExportCompression {
    const fn profile(self) -> nemo_package::CompressionProfile {
        match self {
            Self::Maximum => nemo_package::CompressionProfile::Maximum,
            Self::Balanced => nemo_package::CompressionProfile::Balanced,
            Self::Fast => nemo_package::CompressionProfile::Fast,
        }
    }
}

/// Demande d'export.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExportPackageInput {
    /// Chiffrement par phrase secrète, facultatif ; jamais sérialisé.
    #[serde(skip)]
    pub passphrase: Option<nemo_package::SecretString>,
    pub scope: ExchangeScope,
    /// Référence de l'année, du cours, de la séance ou du document.
    pub reference: String,
    pub output: PathBuf,
    #[serde(default)]
    pub compression: ExportCompression,
    #[serde(default)]
    pub overwrite: bool,
    /// Inclut explicitement les originaux marqués confidentiels.
    #[serde(default)]
    pub include_sensitive: bool,
}

/// Bilan d'un export.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ExportPackageReport {
    pub path: String,
    pub package_id: String,
    pub scope: ExchangeScope,
    pub label: String,
    /// Enregistrements par type.
    pub records: BTreeMap<String, u64>,
    /// Contenus distincts stockés (originaux et dérivés).
    pub files: usize,
    /// Originaux confidentiels omis de l'archive.
    pub withheld_sensitive: usize,
    pub uncompressed_bytes: u64,
    pub compressed_bytes: u64,
    /// Taille de l'archive en pourcentage du volume non compressé.
    pub size_percent: u64,
    pub sha256: String,
    /// Code de contrôle à transmettre à l'importateur par un autre canal.
    pub check_code: String,
    pub encrypted: bool,
    pub compression: String,
    pub exclusions: Vec<String>,
}

/// Options de lecture d'un package reçu.
#[derive(Debug, Clone, Default)]
pub struct ImportPackageOptions {
    /// Phrase secrète d'un package chiffré.
    pub passphrase: Option<nemo_package::SecretString>,
    /// Code de contrôle annoncé par l'expéditeur ; l'import est refusé s'il diffère.
    pub expect_code: Option<String>,
}

/// Contexte de destination d'un import.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImportTargetInput {
    /// Année cible : destination d'un cours, ou année existante où fusionner une année.
    #[serde(default)]
    pub into_year: Option<String>,
    /// Cours cible : destination d'une séance ou d'un document, ou cours où fusionner.
    #[serde(default)]
    pub into_course: Option<String>,
    /// Séance où rattacher un document importé.
    #[serde(default)]
    pub into_session: Option<String>,
    /// Années, cours, séances ou documents du package à importer (références de
    /// `nemo import inspect`), avec leurs dépendances ; vide : tout le package.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub only: Vec<String>,
}

/// Import antérieur du même package.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreviousImport {
    pub import_id: String,
    pub imported_at: String,
    pub target_key: String,
}

/// Inspection d'un package sans modification du vault.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PackageInspection {
    pub path: String,
    pub package_id: String,
    pub format_version: String,
    pub scope: ExchangeScope,
    pub label: Option<String>,
    pub created_at: String,
    pub created_by: String,
    pub source_vault_id: String,
    pub records: BTreeMap<String, u64>,
    pub files: usize,
    pub uncompressed_bytes: u64,
    pub compressed_bytes: u64,
    pub exclusions: Vec<String>,
    pub origin_context: Option<serde_json::Value>,
    /// Vrai après une vérification complète (contenus et SHA-256).
    pub verified: bool,
    /// Package chiffré par phrase secrète.
    pub encrypted: bool,
    /// Code de contrôle du fichier, à comparer à celui annoncé par l'expéditeur.
    pub check_code: String,
    /// Le code annoncé (`--expect`) a été vérifié.
    pub check_code_confirmed: bool,
    pub previous_imports: Vec<PreviousImport>,
    /// Arborescence du package (années, cours, séances, documents) et références
    /// utilisables avec `--only`.
    pub contents: Vec<PackageOutlineNode>,
}

/// Fichier du package déjà présent localement avec un contenu différent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportConflict {
    pub path: String,
    pub reason: String,
}

/// Plan d'import lisible, calculé sans modifier le vault.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportPlanReport {
    pub plan_id: String,
    pub package_id: String,
    pub scope: ExchangeScope,
    pub label: Option<String>,
    /// Éléments choisis avec `--only` ; vide : tout le package.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub selection: Vec<String>,
    pub destination: String,
    /// Entités à créer, par type.
    pub creates: BTreeMap<String, u64>,
    /// Entités déjà présentes (même identifiant), laissées intactes.
    pub present: BTreeMap<String, u64>,
    /// Rapprochements avec des entités locales (fusion, doublon de contenu…).
    pub merges: Vec<String>,
    pub files_new: usize,
    pub files_new_bytes: u64,
    pub files_identical: usize,
    pub conflicts: Vec<ImportConflict>,
    /// Liens physiques vers un original local identique, sans copie.
    #[serde(default)]
    pub files_linked: usize,
    /// Fichiers dont les références ont été réécrites pour le réancrage.
    #[serde(default)]
    pub files_rewritten: usize,
    /// Documents déjà présents sous une autre identité : leurs dérivations importées
    /// sont rattachées au document local.
    #[serde(default)]
    pub reanchored_documents: usize,
    /// Package chiffré par phrase secrète.
    #[serde(default)]
    pub encrypted: bool,
    /// Code de contrôle du fichier importé.
    #[serde(default)]
    pub check_code: String,
    pub warnings: Vec<String>,
    pub previous_imports: Vec<PreviousImport>,
    /// `planned`, `applied` ou `abandoned`.
    pub state: String,
}

/// Résultat d'un import appliqué.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ImportOutcome {
    pub plan_id: String,
    pub import_id: String,
    pub inserted: usize,
    pub already_present: usize,
    pub files_written: usize,
    /// Fichiers créés comme liens physiques vers un original local identique.
    pub files_linked: usize,
    pub conflicts_kept: usize,
    /// Répertoire où sont conservées les versions importées en conflit.
    pub conflicts_directory: Option<String>,
}

/// Plan persistant dans `.nemo/imports/<plan>/plan.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct StoredPlan {
    plan_id: String,
    package_path: PathBuf,
    archive_sha256: String,
    compressed_bytes: u64,
    created_at: String,
    target: ImportTargetInput,
    fingerprint: String,
    report: ImportPlanReport,
    #[serde(default)]
    import_id: Option<String>,
}

fn imports_relative(plan_id: &str) -> PathBuf {
    Path::new(IMPORTS_DIRECTORY).join(plan_id)
}

/// Refus d'un package dont le code de contrôle n'est pas celui qui a été annoncé. Le code
/// saisi est écrit en ASCII (les autres caractères en `\u{...}`) : un caractère invisible
/// ou d'une autre forme se voit au lieu de laisser deux codes identiques à l'écran.
pub(super) fn check_code_mismatch(expected: &str, actual: &str) -> AppError {
    CoreError::Conflict(format!(
        "code de contrôle différent : attendu {}, package {actual}. Ce fichier n'est pas celui qui a été annoncé ; ne l'importe pas",
        nemo_package::displayable_code(expected)
    ))
    .into()
}

/// Texte d'une colonne de ligne portable.
fn column_text(row: &ExchangeRow, column: &str) -> Option<String> {
    row.get(column).and_then(serde_json::Value::as_str).map(str::to_owned)
}

/// Texte d'une colonne destinée à une ligne du compte rendu : un nom venu d'un
/// package ne peut pas y glisser de saut de ligne ni de caractère de contrôle,
/// il ne forge donc pas de ligne du plan (« Déjà présent », « Fichiers »…).
fn column_label(row: &ExchangeRow, column: &str) -> Option<String> {
    column_text(row, column).map(|text| display_line(&text))
}

/// Une seule ligne : chaque suite de caractères de contrôle devient une espace.
pub(super) fn display_line(text: &str) -> String {
    text.split(char::is_control)
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// Pourcentage entier borné.
fn percent(done: u64, total: u64) -> u8 {
    if total == 0 {
        return 100;
    }
    u8::try_from(done.saturating_mul(100) / total).unwrap_or(100).min(100)
}

/// Taille lisible en unités binaires, avec la virgule du français (`12,3 Mio`) : le
/// format commun de `nemo-core`.
#[must_use]
pub fn human_bytes(bytes: u64) -> String {
    nemo_core::format_size_bytes(bytes)
}

/// Traduit l'avancement du package en progression applicative ; retourne `false` si un
/// arrêt a été demandé.
fn relay_package_progress(
    progress: &mut ProgressCallback<'_>,
    shutdown: &nemo_shutdown::ShutdownToken,
    event: PackageProgress,
) -> bool {
    let verb = match event.phase {
        PackagePhase::Hashing => "Empreintes",
        PackagePhase::Writing => "Compression",
        PackagePhase::Verifying => "Vérification",
        PackagePhase::Extracting => "Extraction vérifiée",
    };
    progress(ExecutionProgress::percentage(
        percent(event.done_bytes, event.total_bytes),
        format!(
            "{verb} : {} sur {}",
            human_bytes(event.done_bytes),
            human_bytes(event.total_bytes)
        ),
    ));
    !shutdown.is_requested()
}

/// Vérifie la destination d'un export avant toute saisie de phrase secrète : le
/// fichier existant sans `--force`, ou un dossier parent absent. Les droits d'écriture
/// ne sont pas devinés d'après les attributs du dossier (peu fiables, surtout sous Windows) :
/// un refus du système est traduit à l'écriture par `package_write_error`.
/// Quand `output` désigne un dossier, le nom du fichier dépend du libellé de la
/// portée, inconnu ici : seul le dossier est contrôlé ; `check_export_destination`
/// complète avec le fichier.
pub fn check_export_output(output: &Path, overwrite: bool) -> Result<(), AppError> {
    let names_a_directory = output.as_os_str().to_string_lossy().ends_with(std::path::is_separator);
    let target = if names_a_directory || output.is_dir() {
        output.to_path_buf()
    } else {
        package_output_path(output, "package", "")
    };
    if names_a_directory && !target.is_dir() {
        return Err(missing_output_directory(output, &target));
    }
    let directory = if target.is_dir() {
        target.clone()
    } else {
        match target.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => parent.to_path_buf(),
            _ => PathBuf::from("."),
        }
    };
    if !directory.is_dir() {
        return Err(missing_output_directory(output, &directory));
    }
    if !(names_a_directory || output.is_dir()) && target.exists() && !overwrite {
        return Err(output_exists(&target));
    }
    Ok(())
}

fn missing_output_directory(output: &Path, directory: &Path) -> AppError {
    AppError::Refused(format!(
        "impossible d'écrire `{}` : le dossier `{}` n'existe pas ; crée-le ou choisis un autre --output",
        output.readable(),
        directory.readable()
    ))
}

pub(super) fn output_exists(target: &Path) -> AppError {
    AppError::Refused(format!(
        "le fichier `{}` existe déjà ; ajoute --force pour le remplacer ou choisis un autre nom avec --output",
        target.readable()
    ))
}

/// Erreur d'écriture d'un package vers `output` : le chemin et l'action, jamais
/// le « fichier absent » réservé à la lecture.
fn package_write_error(error: nemo_package::PackageError, output: &Path) -> AppError {
    match error {
        nemo_package::PackageError::Io(io) if io.kind() == std::io::ErrorKind::AlreadyExists => {
            output_exists(output)
        }
        nemo_package::PackageError::Io(io) if io.kind() == std::io::ErrorKind::NotFound => {
            let parent = output.parent().map_or_else(PathBuf::new, Path::to_path_buf);
            missing_output_directory(output, &parent)
        }
        nemo_package::PackageError::Io(io) if io.kind() == std::io::ErrorKind::PermissionDenied => {
            let parent = output.parent().map_or_else(PathBuf::new, Path::to_path_buf);
            AppError::Refused(format!(
                "impossible d'écrire dans `{}` : accès refusé ; choisis un autre dossier avec --output",
                parent.readable()
            ))
        }
        other => package_error(other),
    }
}

fn package_error(error: nemo_package::PackageError) -> AppError {
    match error {
        nemo_package::PackageError::Source { path, error } => AppError::Refused(format!(
            "impossible de lire `{}` pour l'exporter ({error}) ; restaure ce document du vault (sauvegarde) ou retire-le, puis relance l'export",
            path.readable()
        )),
        nemo_package::PackageError::PassphraseRequired => CoreError::InvalidArgument(
            "ce package est chiffré : indique sa phrase secrète (--passphrase-stdin, ou saisie interactive)".to_owned(),
        )
        .into(),
        nemo_package::PackageError::WrongPassphrase => AppError::Refused(
            "phrase secrète incorrecte pour ce package, ou en-tête du package altéré (le chiffrement ne distingue pas les deux) ; relance la même commande avec la bonne phrase secrète (ou fournis-la avec --passphrase-stdin) ; si elle est sûre, compare le code de contrôle donné par l'auteur avec --expect pour savoir si le fichier a changé"
                .to_owned(),
        ),
        nemo_package::PackageError::Cancelled => {
            CoreError::Conflict("arrêt demandé : opération sur le package interrompue".to_owned())
                .into()
        }
        nemo_package::PackageError::Io(error) => match error.kind() {
            std::io::ErrorKind::NotFound => {
                CoreError::NotFound { entity: "package", reference: "fichier absent".to_owned() }
                    .into()
            }
            // Les erreurs du décodeur zstd ou de tar arrivent comme erreurs d'E/S génériques.
            std::io::ErrorKind::Other
            | std::io::ErrorKind::InvalidData
            | std::io::ErrorKind::InvalidInput
            | std::io::ErrorKind::UnexpectedEof => CoreError::InvalidArgument(format!(
                "ce fichier n'est pas un package Nemo lisible ou il est tronqué ({error})"
            ))
            .into(),
            _ => CoreError::Persistence(format!("package : {error}")).into(),
        },
        // Le fichier fourni est invalide, endommagé ou hors limites : rien ne contredit l'état
        // du vault, c'est la demande qui est à corriger.
        other => CoreError::InvalidArgument(other.to_string()).into(),
    }
}

fn record_counts(records: &[nemo_package::PackageRecord]) -> BTreeMap<String, u64> {
    let mut counts = BTreeMap::new();
    for record in records {
        let count = counts.entry(record.entity_type.clone()).or_insert(0_u64);
        *count = count.saturating_add(1);
    }
    counts
}

impl NemoApp {
    fn exchange(&self) -> &dyn ExchangeRepository {
        self.store.as_ref()
    }

    /// Imports déjà enregistrés pour un package.
    fn previous_imports(&self, package_id: &str) -> Result<Vec<PreviousImport>, AppError> {
        Ok(self
            .exchange()
            .imported_packages(package_id)?
            .into_iter()
            .map(|import| PreviousImport {
                import_id: import.import_id,
                imported_at: import.imported_at,
                target_key: import.target_key,
            })
            .collect())
    }

    /// Lit le manifeste d'un package (rapide) ou le vérifie entièrement (`verify`).
    pub fn inspect_package(
        &self,
        path: &Path,
        verify: bool,
        options: &ImportPackageOptions,
        progress: &mut ProgressCallback<'_>,
    ) -> Result<PackageInspection, AppError> {
        if !path.is_file() {
            return Err(
                CoreError::NotFound { entity: "package", reference: path.readable() }.into()
            );
        }
        // Comme `plan_import` : un lien symbolique est résolu ici, le lecteur refuse
        // toujours un lien qui apparaîtrait après coup.
        let resolved = fs::canonicalize(path)
            .map_err(|_| CoreError::NotFound { entity: "package", reference: path.readable() })?;
        let path = resolved.as_path();
        let (archive_sha256, _) = nemo_package::sha256_file(path)
            .map_err(|error| package_error(nemo_package::PackageError::Io(error)))?;
        let check_code = nemo_package::check_code(&archive_sha256);
        let check_code_confirmed = match &options.expect_code {
            Some(expected) if nemo_package::check_code_matches(expected, &check_code) => true,
            Some(expected) => {
                return Err(check_code_mismatch(expected, &check_code));
            }
            None => false,
        };
        let reader = nemo_package::PackageReader::open(path)
            .map_err(package_error)?
            .with_passphrase(options.passphrase.clone());
        let encrypted = reader.is_encrypted().map_err(package_error)?;
        let (manifest, records, compressed_bytes, verified) = if verify {
            let _activity = nemo_shutdown::activity("vérification du package");
            let shutdown = nemo_shutdown::token();
            let mut relay = |event| relay_package_progress(progress, &shutdown, event);
            let package = reader.verify(&mut relay).map_err(package_error)?;
            // Le code de contrôle et le contenu vérifié doivent venir du même fichier.
            if package.sha256 != archive_sha256 {
                return Err(CoreError::Conflict(
                    "le package a changé pendant sa lecture ; relance la vérification".to_owned(),
                )
                .into());
            }
            // La fiche d'un document doit décrire son original : un package que l'import
            // refuserait n'est pas déclaré valide.
            for record in package.records.iter().filter(|record| record.entity_type == "material") {
                plan::check_material_original(record, package.manifest.format_version.minor)?;
            }
            (package.manifest, Some(package.records), package.compressed_bytes, true)
        } else {
            let size = fs::metadata(path)
                .map_err(|error| CoreError::Persistence(format!("package illisible : {error}")))?
                .len();
            // Seuls le manifeste et les enregistrements sont lus : ils précèdent les contenus.
            let (manifest, records) = reader.records().map_err(package_error)?;
            (manifest, Some(records), size, false)
        };
        let scope = ExchangeScope::from_entity_type(&manifest.scope.kind).ok_or_else(|| {
            CoreError::Conflict(format!("portée de package inconnue : {}", manifest.scope.kind))
        })?;
        let records = records.unwrap_or_default();
        let contents = select::outline(&records);
        let records = record_counts(&records);
        Ok(PackageInspection {
            path: path.readable(),
            package_id: manifest.package_id.clone(),
            format_version: format!(
                "{}.{}",
                manifest.format_version.major, manifest.format_version.minor
            ),
            scope,
            label: manifest.scope.label.as_deref().map(display_line),
            created_at: manifest.created_at.to_rfc3339(),
            created_by: format!(
                "{} {}",
                manifest.created_by.application, manifest.created_by.version
            ),
            source_vault_id: manifest.source_vault_id.clone(),
            records,
            files: manifest.blobs.len(),
            uncompressed_bytes: manifest.uncompressed_bytes(),
            compressed_bytes,
            exclusions: manifest.exclusions.clone(),
            origin_context: manifest.origin_context.clone(),
            verified,
            encrypted,
            check_code,
            check_code_confirmed,
            previous_imports: self.previous_imports(&manifest.package_id)?,
            contents,
        })
    }

    /// Plans d'import enregistrés, du plus récent au plus ancien.
    pub fn list_import_plans(&self) -> Result<Vec<ImportPlanReport>, AppError> {
        let directory = self.vault.resolve_relative(IMPORTS_DIRECTORY)?;
        let Ok(entries) = fs::read_dir(&directory) else {
            return Ok(Vec::new());
        };
        let mut plans = Vec::new();
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if let Ok(plan) = self.load_plan(&name) {
                plans.push(plan.report);
            }
        }
        plans.sort_by(|left, right| right.plan_id.cmp(&left.plan_id));
        Ok(plans)
    }

    fn load_plan(&self, plan_id: &str) -> Result<StoredPlan, AppError> {
        if uuid::Uuid::parse_str(plan_id).is_err() {
            return Err(CoreError::NotFound {
                entity: "plan d'import",
                reference: plan_id.to_owned(),
            }
            .into());
        }
        let path = self.vault.resolve_relative(imports_relative(plan_id).join("plan.json"))?;
        let bytes = nemo_fs::read_bounded_required(&path, MAX_STORE_JSON_BYTES).map_err(
            |error| match error.kind() {
                std::io::ErrorKind::NotFound => {
                    CoreError::NotFound { entity: "plan d'import", reference: plan_id.to_owned() }
                }
                _ => CoreError::Persistence(format!("plan d'import illisible : {error}")),
            },
        )?;
        serde_json::from_slice(&bytes).map_err(|error| {
            CoreError::Persistence(format!("plan d'import illisible : {error}")).into()
        })
    }

    fn save_plan(&self, plan: &StoredPlan) -> Result<(), AppError> {
        let bytes = serde_json::to_vec_pretty(plan)
            .map_err(|error| CoreError::Persistence(error.to_string()))?;
        self.vault.write_atomic(imports_relative(&plan.plan_id).join("plan.json"), &bytes)?;
        Ok(())
    }

    /// Résout un plan par identifiant complet, préfixe ou référence courte (celle de
    /// `nemo import list`) ; une référence qui en désigne plusieurs est refusée.
    fn resolve_plan_id(&self, reference: &str) -> Result<String, AppError> {
        let reference = reference.trim();
        let plans = self.list_import_plans()?;
        let matches = plans
            .iter()
            .filter(|plan| {
                plan.plan_id == reference
                    || crate::reference_match::id_matches(&plan.plan_id, reference)
            })
            .map(|plan| plan.plan_id.clone())
            .collect::<Vec<_>>();
        match matches.as_slice() {
            [one] => Ok(one.clone()),
            [] => Err(CoreError::NotFound {
                entity: "plan d'import",
                reference: reference.to_owned(),
            }
            .into()),
            _ => {
                let matches = matches
                    .into_iter()
                    .map(|id| nemo_domain::short_ref_from_str(&id).unwrap_or(id))
                    .collect();
                Err(CoreError::AmbiguousReference { reference: reference.to_owned(), matches }
                    .into())
            }
        }
    }

    /// Le plan d'import que désigne une référence (identifiant, préfixe ou référence courte).
    pub fn find_import_plan(&self, reference: &str) -> Result<ImportPlanReport, AppError> {
        let plan_id = self.resolve_plan_id(reference)?;
        Ok(self.load_plan(&plan_id)?.report)
    }

    /// Abandonne un plan non appliqué et libère son extraction de travail.
    pub fn abandon_import(&self, reference: &str) -> Result<ImportPlanReport, AppError> {
        let plan_id = self.resolve_plan_id(reference)?;
        let _lock = self.acquire_import_lock()?;
        self.recover_imports_except_unreadable(Some(&plan_id), &mut |_| {})?;
        let mut plan = self.load_plan(&plan_id)?;
        if plan.report.state == "applied" {
            return Err(CoreError::Conflict(
                "ce plan a déjà été appliqué ; il n'y a rien à abandonner".to_owned(),
            )
            .into());
        }
        self.clear_plan_workspace(&plan_id)?;
        plan.report.state = "abandoned".to_owned();
        self.save_plan(&plan)?;
        Ok(plan.report)
    }
}
