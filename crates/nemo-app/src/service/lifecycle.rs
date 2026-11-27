//! Initialisation du vault, composition des adaptateurs et sauvegardes.

use super::*;

impl NemoApp {
    /// Initialise un vault et sa base sans écraser un vault existant.
    pub fn initialize(path: impl AsRef<Path>, timezone: Option<&str>) -> Result<Self, AppError> {
        nemo_config::initialize()?;

        let timezone = timezone.map(str::to_owned).unwrap_or_else(|| default_timezone().to_owned());

        let vault = Vault::initialize(path, &timezone)?;
        Self::from_vault(vault)
    }

    /// Ouvre un vault et applique les migrations nécessaires.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, AppError> {
        nemo_config::initialize()?;
        Self::from_vault(Vault::open(path)?)
    }

    pub(super) fn from_vault(vault: Vault) -> Result<Self, AppError> {
        Self::from_vault_with_engines(
            vault,
            Arc::new(FfmpegAudioEngine::new()),
            Arc::new(WhisperCliEngine::new()),
        )
    }

    #[cfg(test)]
    pub(super) fn from_vault_with_audio_engine(
        vault: Vault,
        audio_engine: Arc<dyn AudioEngine>,
    ) -> Result<Self, AppError> {
        Self::from_vault_with_engines(vault, audio_engine, Arc::new(WhisperCliEngine::new()))
    }

    pub(super) fn from_vault_with_engines(
        vault: Vault,
        audio_engine: Arc<dyn AudioEngine>,
        transcription_engine: Arc<dyn TranscriptionEngine>,
    ) -> Result<Self, AppError> {
        Self::from_vault_with_all_engines(
            vault,
            audio_engine,
            Arc::new(CpalAudioCaptureEngine::new()),
            transcription_engine,
        )
    }

    pub(super) fn from_vault_with_all_engines(
        vault: Vault,
        audio_engine: Arc<dyn AudioEngine>,
        audio_capture_engine: Arc<dyn AudioCaptureEngine>,
        transcription_engine: Arc<dyn TranscriptionEngine>,
    ) -> Result<Self, AppError> {
        nemo_config::initialize()?;
        let store = Arc::new(SqliteStore::open(vault.database_path())?);
        let repository: Arc<dyn NemoRepository> = store.clone();
        let search_repository: Arc<dyn SearchRepository> = store.clone();
        Ok(Self {
            vault,
            store,
            repository,
            search_repository,
            audio_engine,
            audio_capture_engine,
            transcription_engine,
        })
    }

    #[cfg(test)]
    pub(super) fn from_vault_with_capture_engine(
        vault: Vault,
        audio_capture_engine: Arc<dyn AudioCaptureEngine>,
    ) -> Result<Self, AppError> {
        Self::from_vault_with_all_engines(
            vault,
            Arc::new(FfmpegAudioEngine::new()),
            audio_capture_engine,
            Arc::new(WhisperCliEngine::new()),
        )
    }

    /// Vault actuellement ouvert.
    #[must_use]
    pub const fn vault(&self) -> &Vault {
        &self.vault
    }

    /// Configuration non secrète du vault.
    #[must_use]
    pub const fn config(&self) -> &VaultConfig {
        self.vault.config()
    }

    /// Prévalide ou restaure un snapshot vers un nouveau dossier sans ouvrir le vault courant.
    pub fn restore_backup_from_path(
        backup_path: impl AsRef<Path>,
        destination: impl AsRef<Path>,
        dry_run: bool,
    ) -> Result<crate::backup::BackupRestoreReport, AppError> {
        crate::backup::restore_backup(backup_path, destination, dry_run).map_err(AppError::from)
    }

    /// Crée une sauvegarde cohérente du vault et de sa base SQLite.
    pub fn create_backup(
        &self,
        options: crate::backup::BackupOptions,
    ) -> Result<crate::backup::BackupSummary, AppError> {
        let mut active_jobs = Vec::new();
        for state in [JobState::Queued, JobState::Running] {
            active_jobs.extend(
                self.repository
                    .list_processing_jobs(Some(state), 100)?
                    .into_iter()
                    .map(|job| format!("{} ({})", job.id.short_ref(), state.as_str())),
            );
        }
        crate::backup::create_backup(&self.vault, &self.store, options, &active_jobs)
            .map_err(AppError::from)
    }

    /// Liste les sauvegardes locales ; les empreintes des payloads ne sont pas recalculées.
    pub fn list_backups(&self) -> Result<Vec<crate::backup::BackupListEntry>, AppError> {
        crate::backup::list_backups(&self.vault).map_err(AppError::from)
    }

    /// Vérifie intégralement une sauvegarde locale désignée par son UUID ou un préfixe unique.
    pub fn verify_backup_reference(
        &self,
        reference: &str,
    ) -> Result<crate::backup::BackupVerification, AppError> {
        let path = crate::backup::resolve_backup_reference(&self.vault, reference)?;
        crate::backup::verify_backup(path).map_err(AppError::from)
    }

    /// Vérifie indépendamment le manifest et tous les fichiers d'une sauvegarde externe.
    pub fn verify_backup(
        &self,
        path: impl AsRef<Path>,
    ) -> Result<crate::backup::BackupVerification, AppError> {
        crate::backup::verify_backup(path).map_err(AppError::from)
    }

    /// Cas d'usage typé de consultation du catalogue de sauvegardes locales.
    #[tracing::instrument(skip_all, fields(operation = "backup.list"))]
    pub fn list_backups_use_case(
        &self,
        _input: &crate::ListBackupsInput,
    ) -> Result<ApplicationResult<Vec<crate::BackupListEntry>>, AppError> {
        self.list_backups().map(ApplicationResult::ok)
    }

    /// Cas d'usage typé de création d'une sauvegarde cohérente.
    #[tracing::instrument(skip_all, fields(operation = "backup.create"))]
    pub fn create_backup_use_case(
        &self,
        input: &crate::CreateBackupInput,
    ) -> Result<ApplicationResult<crate::BackupSummary>, AppError> {
        self.create_backup(crate::BackupOptions { exclude_media: input.exclude_media })
            .map(ApplicationResult::ok)
    }

    /// Cas d'usage typé de vérification d'une sauvegarde locale par référence.
    #[tracing::instrument(skip_all, fields(operation = "backup.verify"))]
    pub fn verify_backup_use_case(
        &self,
        input: &crate::VerifyBackupInput,
    ) -> Result<ApplicationResult<crate::BackupVerification>, AppError> {
        self.verify_backup_reference(&input.reference).map(ApplicationResult::ok)
    }

    /// Cas d'usage typé de vérification d'une sauvegarde externe par chemin.
    #[tracing::instrument(skip_all, fields(operation = "backup.verify_path"))]
    pub fn verify_backup_path_use_case(
        &self,
        input: &crate::VerifyBackupPathInput,
    ) -> Result<ApplicationResult<crate::BackupVerification>, AppError> {
        self.verify_backup(&input.path).map(ApplicationResult::ok)
    }

    /// Cas d'usage autonome de prévalidation ou restauration d'une sauvegarde.
    #[tracing::instrument(skip_all, fields(operation = "backup.restore"))]
    pub fn restore_backup_use_case(
        input: &crate::RestoreBackupInput,
    ) -> Result<ApplicationResult<crate::BackupRestoreReport>, AppError> {
        Self::restore_backup_from_path(&input.backup_path, &input.destination, input.dry_run)
            .map(ApplicationResult::ok)
    }

}
