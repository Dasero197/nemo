//! Initialisation du vault, composition des adaptateurs et sauvegardes.

use super::*;

/// Répertoires utilisateur (configuration, cache) d'une instance. Pendant les tests du
/// crate, ils sont remplacés par un dossier voisin du vault du test, détruit avec lui :
/// aucun test ne lit, ne migre ni n'écrit la configuration ou le cache réels.
#[cfg(not(test))]
fn user_directories(_vault_root: &Path) -> Result<(PathBuf, PathBuf), AppError> {
    Ok((nemo_config::user_config_directory()?, nemo_config::user_cache_directory()?))
}

#[cfg(test)]
fn user_directories(vault_root: &Path) -> Result<(PathBuf, PathBuf), AppError> {
    let name =
        vault_root.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    let sandbox = vault_root
        .parent()
        .map(|parent| parent.join(format!("{name}.test-user")))
        .ok_or_else(|| CoreError::Conflict("vault de test sans dossier parent".to_owned()))?;
    Ok((sandbox.join("config"), sandbox.join("cache")))
}

/// Racine des modèles ASR, dans le magasin de ressources de l'utilisateur.
/// Les modèles d'un ancien cache y sont déplacés une fois ; un échec (autre
/// volume) n'empêche pas d'ouvrir le vault et reste signalé par `nemo doctor`.
#[cfg(not(test))]
fn asr_models_root(_cache_directory: &Path) -> Result<PathBuf, AppError> {
    match nemo_asr::migrate_legacy_models() {
        Ok(nemo_asr::LegacyModels::Moved { from, to }) => {
            tracing::info!(from = %from.display(), to = %to.display(), "modèles ASR déplacés");
        }
        Ok(_) => {}
        Err(error) => tracing::warn!(%error, "déplacement des anciens modèles ASR impossible"),
    }
    Ok(nemo_asr::models_root()?)
}

#[cfg(test)]
fn asr_models_root(cache_directory: &Path) -> Result<PathBuf, AppError> {
    Ok(cache_directory.join("models").join("asr"))
}

#[cfg(test)]
fn resolved_asr_preferences() -> Result<AsrPreferences, AppError> {
    let builtin_defaults = nemo_config::initialize()?;
    AsrPreferences::from_layers(&builtin_defaults.user_defaults, &BTreeMap::new())
        .map_err(|error| CoreError::Conflict(error.to_string()).into())
}

#[cfg(not(test))]
fn resolved_asr_preferences() -> Result<AsrPreferences, AppError> {
    let config_directory = nemo_config::user_config_directory()?;
    let defaults_path = config_directory.join("defaults.toml");
    let migration = nemo_asr::migrate_legacy_configuration(&config_directory, &defaults_path)
        .map_err(|error| CoreError::Persistence(format!("migration ASR : {error}")))?;
    for field in migration.migrated_fields {
        tracing::info!(target: "nemo::asr::migration", field = %field, "préférence ASR historique migrée");
    }
    let defaults = &nemo_config::defaults().user_defaults;
    let overrides = nemo_config::load_user_default_overrides()?;
    if migration.legacy_model_reference.is_some()
        || overrides.contains_key("asr.legacy_model_reference")
    {
        tracing::warn!(
            target: "nemo::asr::migration",
            "ancienne référence de modèle conservée mais inactive ; choisis un ID du catalogue avec `nemo config asr model set-default`"
        );
    }
    AsrPreferences::from_layers(defaults, &overrides)
        .map_err(|error| CoreError::Conflict(error.to_string()).into())
}

impl NemoApp {
    /// Initialise un vault et sa base sans écraser un vault existant.
    pub fn initialize(path: impl AsRef<Path>, timezone: Option<&str>) -> Result<Self, AppError> {
        nemo_config::initialize()?;
        // Valide/migre les préférences avant de créer le vault : une ancienne configuration
        // invalide ne doit pas laisser un nouveau vault partiellement initialisé.
        let _validated_asr_preferences = resolved_asr_preferences()?;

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
        let preferences = resolved_asr_preferences()?;
        Self::from_vault_with_asr_runtime(
            vault,
            Arc::new(FfmpegAudioEngine::new()),
            Arc::new(CpalAudioCaptureEngine::new()),
            None,
            preferences,
        )
    }

    #[cfg(test)]
    pub(super) fn from_vault_with_audio_engine(
        vault: Vault,
        audio_engine: Arc<dyn AudioEngine>,
    ) -> Result<Self, AppError> {
        Self::from_vault_with_engines(vault, audio_engine, Arc::new(WhisperCliEngine::new()))
    }

    #[cfg(test)]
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

    #[cfg(test)]
    pub(super) fn from_vault_with_all_engines(
        vault: Vault,
        audio_engine: Arc<dyn AudioEngine>,
        audio_capture_engine: Arc<dyn AudioCaptureEngine>,
        transcription_engine: Arc<dyn TranscriptionEngine>,
    ) -> Result<Self, AppError> {
        Self::from_vault_with_test_asr_engine(
            vault,
            audio_engine,
            audio_capture_engine,
            AsrEngineId::WhisperCpp,
            transcription_engine,
        )
    }

    #[cfg(test)]
    pub(super) fn from_vault_with_test_asr_engine(
        vault: Vault,
        audio_engine: Arc<dyn AudioEngine>,
        audio_capture_engine: Arc<dyn AudioCaptureEngine>,
        engine_id: AsrEngineId,
        transcription_engine: Arc<dyn TranscriptionEngine>,
    ) -> Result<Self, AppError> {
        // Les constructeurs réservés aux tests ne doivent ni lire ni migrer la
        // configuration de l'utilisateur sur la machine qui exécute la suite.
        // Sinon une ancienne préférence réelle (par exemple transcription.threads=8)
        // change le Transcribe Set actif et rend les tests dépendants de l'environnement.
        // La migration réelle est couverte séparément dans nemo-asr::migration.
        let builtin_defaults = nemo_config::initialize()?;
        let mut preferences =
            AsrPreferences::from_layers(&builtin_defaults.user_defaults, &BTreeMap::new())
                .map_err(|error| CoreError::Conflict(error.to_string()))?;
        // L'adaptateur injecté remplace le binaire externe, sans modifier les contrats
        // de modèle, de set ou de persistance du moteur choisi par le test.
        preferences.default_engine = engine_id;
        Self::from_vault_with_asr_runtime(
            vault,
            audio_engine,
            audio_capture_engine,
            Some(transcription_engine),
            preferences,
        )
    }

    fn from_vault_with_asr_runtime(
        vault: Vault,
        audio_engine: Arc<dyn AudioEngine>,
        audio_capture_engine: Arc<dyn AudioCaptureEngine>,
        transcription_engine: Option<Arc<dyn TranscriptionEngine>>,
        asr_preferences: AsrPreferences,
    ) -> Result<Self, AppError> {
        nemo_config::initialize()?;
        asr_preferences.validate().map_err(|error| CoreError::Conflict(error.to_string()))?;
        let transcription_engine = transcription_engine.unwrap_or_else(|| {
            AsrEngineFactory::create(
                asr_preferences.default_engine,
                Duration::from_secs(asr_preferences.timeout_seconds),
                &asr_preferences.whisper_cpp_program,
            )
        });
        let store = Arc::new(SqliteStore::open(vault.database_path())?);
        let repository: Arc<dyn NemoRepository> = store.clone();
        let search_repository: Arc<dyn SearchRepository> = store.clone();
        let (config_directory, cache_directory) = user_directories(vault.root())?;
        let asr_model_cache_root = asr_models_root(&cache_directory)?;
        let transcribe_set_store =
            TranscribeSetStore::new(config_directory.join("transcribe-sets"));
        let asr_preflight_token = Uuid::now_v7();
        Ok(Self {
            vault,
            store,
            repository,
            search_repository,
            audio_engine,
            audio_capture_engine,
            transcription_engine,
            asr_preferences,
            asr_model_cache_root,
            transcribe_set_store,
            asr_preflight_token,
        })
    }

    /// Préférences ASR effectivement chargées pour cette instance de NemoApp.
    #[must_use]
    pub const fn asr_preferences(&self) -> &AsrPreferences {
        &self.asr_preferences
    }

    /// Charge le Transcribe Set par défaut et valide sa compatibilité moteur.
    pub fn default_transcribe_set(&self) -> Result<TranscribeSet, AppError> {
        self.transcribe_set_store
            .load(&self.asr_preferences.default_transcribe_set)
            .map_err(|error| CoreError::Conflict(error.to_string()).into())
    }

    /// Résout un ID logique du catalogue vers le fichier GGML ou le répertoire CTranslate2 attendu.
    pub fn resolve_asr_model_path(&self, model: AsrModelId) -> Result<PathBuf, AppError> {
        let descriptor =
            artifact_for(self.asr_preferences.default_engine, model).ok_or_else(|| {
                CoreError::Conflict(format!(
                    "aucun artefact n'est catalogué pour {} / {model}",
                    self.asr_preferences.default_engine,
                ))
            })?;
        let path = match descriptor.resolve_path(&self.asr_model_cache_root) {
            nemo_core::ResolvedModelArtifact::File { path, .. }
            | nemo_core::ResolvedModelArtifact::Directory { path, .. } => path,
        };
        descriptor.validate_path(&path).map_err(|error| {
            CoreError::Conflict(format!(
                "{error} ; le modèle `{model}` doit être installé ; Nemo ne le télécharge jamais automatiquement : lance `nemo config asr model download {model}`."
            ))
        })?;
        Ok(path)
    }

    /// Prévalide le Transcribe Set, l'artefact du modèle catalogue et le moteur avant toute transformation audio.
    #[tracing::instrument(skip_all, fields(operation = "audio.transcribe.preflight"))]
    pub fn preflight_transcription(
        &self,
        explicit_model_id: Option<&str>,
        progress: &mut ProgressCallback<'_>,
    ) -> Result<AsrPreflight, AppError> {
        let model = match explicit_model_id {
            Some(value) => AsrModelId::from_str(value.trim()).map_err(|error| {
                CoreError::Conflict(format!(
                    "modèle ASR ponctuel invalide `{value}` : {error}. Utilise un ID logique du catalogue (`tiny`, `base`, `small`, `medium` ou `large-v3`), pas un chemin de fichier."
                ))
            })?,
            None => self.asr_preferences.default_model,
        };
        let model_path = self.resolve_asr_model_path(model)?;
        self.preflight_transcription_with_resolved_model(model, model_path, progress)
    }

    /// Chemin interne réservé aux workflows applicatifs et tests qui injectent un artefact local.
    /// La CLI publique n'accepte que des IDs logiques du catalogue.
    pub(super) fn preflight_transcription_with_explicit_path(
        &self,
        path: &Path,
        progress: &mut ProgressCallback<'_>,
    ) -> Result<AsrPreflight, AppError> {
        let model = self.asr_preferences.default_model;
        let descriptor =
            artifact_for(self.asr_preferences.default_engine, model).ok_or_else(|| {
                CoreError::Conflict(format!(
                    "aucun artefact n'est catalogué pour {} / {model}",
                    self.asr_preferences.default_engine,
                ))
            })?;
        descriptor.validate_path(path).map_err(|error| CoreError::Conflict(error.to_string()))?;
        self.preflight_transcription_with_resolved_model(model, path.to_path_buf(), progress)
    }

    fn preflight_transcription_with_resolved_model(
        &self,
        model: AsrModelId,
        model_path: PathBuf,
        progress: &mut ProgressCallback<'_>,
    ) -> Result<AsrPreflight, AppError> {
        progress(ExecutionProgress::activity("Validation de la configuration ASR"));
        let transcribe_set = self.default_transcribe_set()?;
        transcribe_set
            .validate_for_engine(self.asr_preferences.default_engine)
            .map_err(|error| CoreError::Conflict(error.to_string()))?;
        let engine_options = transcribe_set
            .engine_options(self.asr_preferences.default_engine)
            .map_err(|error| CoreError::Conflict(error.to_string()))?;
        let engine = self.engine_for(self.asr_preferences.default_engine)?;
        let engine_version = engine.version_with_progress(progress)?;
        progress(ExecutionProgress::activity("Calcul de l'empreinte du modèle ASR local"));
        let model_fingerprint = super::audio::fingerprint_model_artifact(&model_path)?;
        progress(ExecutionProgress::activity(format!(
            "Prévalidation terminée : {} · modèle {} · set {}",
            self.asr_preferences.default_engine, model, transcribe_set.id,
        )));
        let mut effective_preferences = self.asr_preferences.clone();
        effective_preferences.default_model = model;
        Ok(AsrPreflight {
            preferences: effective_preferences,
            transcribe_set,
            engine_options,
            model_path,
            model_sha256: model_fingerprint.sha256,
            model_size_bytes: model_fingerprint.size_bytes,
            engine_version,
            preflight_token: self.asr_preflight_token,
        })
    }

    pub(super) fn engine_for(
        &self,
        engine: AsrEngineId,
    ) -> Result<Arc<dyn TranscriptionEngine>, AppError> {
        if engine != self.asr_preferences.default_engine {
            return Err(CoreError::Conflict(format!(
                "le moteur demandé ({engine}) ne correspond pas au moteur initialisé ({})",
                self.asr_preferences.default_engine,
            ))
            .into());
        }
        Ok(Arc::clone(&self.transcription_engine))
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
        let _guard = (!dry_run).then(|| nemo_shutdown::protect("restauration du vault"));
        crate::backup::restore_backup(backup_path, destination, dry_run).map_err(AppError::from)
    }

    /// Crée une sauvegarde cohérente du vault et de sa base SQLite.
    pub fn create_backup(
        &self,
        options: crate::backup::BackupOptions,
    ) -> Result<crate::backup::BackupSummary, AppError> {
        let _guard = nemo_shutdown::protect("sauvegarde du vault");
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
