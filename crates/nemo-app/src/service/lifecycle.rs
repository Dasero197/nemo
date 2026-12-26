//! Initialisation du vault, composition des adaptateurs et sauvegardes.

use super::*;
use nemo_fs::ReadablePath;

/// Répertoires utilisateur (configuration, cache) d'une instance. Une instance
/// construite pour les tests (ceux du crate, ou ceux d'un autre crate par la
/// fonctionnalité `test-support`) reçoit à la place un dossier voisin du vault,
/// détruit avec lui : aucun test ne lit, ne migre ni n'écrit la configuration,
/// le cache ou les ressources réels, verrous de modèles compris.
fn user_directories(vault_root: &Path, sandboxed: bool) -> Result<(PathBuf, PathBuf), AppError> {
    if !sandboxed {
        return Ok((nemo_config::user_config_directory()?, nemo_config::user_cache_directory()?));
    }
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
fn asr_models_root(cache_directory: &Path, sandboxed: bool) -> Result<PathBuf, AppError> {
    if sandboxed {
        return Ok(cache_directory.join("models").join("asr"));
    }
    match nemo_asr::migrate_legacy_models() {
        Ok(nemo_asr::LegacyModels::Moved { from, to }) => {
            tracing::info!(from = %from.readable(), to = %to.readable(), "modèles ASR déplacés");
        }
        Ok(_) => {}
        Err(error) => tracing::warn!(%error, "déplacement des anciens modèles ASR impossible"),
    }
    Ok(nemo_asr::models_root()?)
}

#[cfg(test)]
fn resolved_asr_preferences() -> Result<AsrPreferences, AppError> {
    let builtin_defaults = nemo_config::initialize()?;
    AsrPreferences::from_layers(&builtin_defaults.user_defaults, &BTreeMap::new())
        .map_err(|error| CoreError::InvalidArgument(error.to_string()).into())
}

#[cfg(not(test))]
fn resolved_asr_preferences() -> Result<AsrPreferences, AppError> {
    let config_directory = nemo_config::user_config_directory()?;
    let defaults_path = config_directory.join("defaults.toml");
    // Syntaxe d'abord : la migration relit le fichier et nommerait mal une faute.
    nemo_config::check_user_defaults_syntax(&defaults_path)
        .map_err(nemo_config::DefaultsError::from)?;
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
            "ancienne référence de modèle conservée mais inactive ; choisis un ID du catalogue avec `nemo config asr local set-model`"
        );
    }
    AsrPreferences::from_layers(defaults, &overrides)
        .map_err(|error| CoreError::InvalidArgument(error.to_string()).into())
}

/// Une base absente ou vide dans un vault qui contient des données est un accident
/// (fichier supprimé ou tronqué) : l'ouvrir en la recréant ferait passer le vault
/// pour vide. Seul `nemo init` crée une base ; un vault dont la base n'a jamais été
/// créée (initialisation interrompue) peut encore la recréer.
fn refuse_missing_database(vault: &Vault) -> Result<(), AppError> {
    let database = vault.database_path();
    let empty = match std::fs::metadata(&database) {
        Ok(metadata) if metadata.len() > 0 => return Ok(()),
        Ok(_) => true,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
        Err(source) => {
            return Err(nemo_store::StoreError::Io { path: database, cause: source }.into());
        }
    };
    if vault.holds_content()? {
        return Err(nemo_store::StoreError::MissingDatabase { path: database, empty }.into());
    }
    Ok(())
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
    ///
    /// Les restes d'un arrêt brutal sont retirés ; le parcours de tout le vault n'a lieu
    /// qu'à intervalle (voir [`Vault::sweep_crash_leftovers_if_due`]) pour ne pas coûter
    /// à chaque commande sur un gros vault.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, AppError> {
        Self::open_sweeping(path, false)
    }

    /// Comme [`NemoApp::open`], mais le parcours de tout le vault a toujours lieu :
    /// pour `nemo doctor`, qui rend compte de ce qui a été retiré.
    pub fn open_with_full_sweep(path: impl AsRef<Path>) -> Result<Self, AppError> {
        Self::open_sweeping(path, true)
    }

    fn open_sweeping(path: impl AsRef<Path>, full_sweep: bool) -> Result<Self, AppError> {
        nemo_config::initialize()?;
        let vault = Vault::open(path)?;
        refuse_missing_database(&vault)?;
        // Un arrêt brutal (kill -9, coupure) laisse des fichiers de travail dont l'auteur est
        // mort : la commande suivante les retire, `nemo doctor` en rend compte.
        let swept = if full_sweep {
            vault.sweep_crash_leftovers()
        } else {
            vault.sweep_crash_leftovers_if_due()
        };
        if swept.removed > 0 {
            tracing::info!(
                target: "nemo::vault",
                removed = swept.removed,
                bytes = swept.bytes,
                "restes d'un arrêt brutal retirés"
            );
        }
        // Les points de reprise d'une transcription distante abandonnée portent du texte
        // transcrit : ils ne survivent pas à leur délai, même sans nouvelle transcription.
        nemo_asr::purge_stale_remote_work(&vault.root().join(".nemo").join("asr-remote"));
        let mut app = Self::from_vault(vault)?;
        app.swept_crash_leftovers = swept;
        Ok(app)
    }

    pub(super) fn from_vault(vault: Vault) -> Result<Self, AppError> {
        // Les fichiers de travail de la normalisation vivent sous `.nemo/work`,
        // hors des dossiers de ressources que sauvegardes et exports parcourent.
        let audio_engine = FfmpegAudioEngine::new().with_work_root(vault.scratch_root("audio"));
        Self::from_vault_with_asr_runtime(
            vault,
            Arc::new(audio_engine),
            Arc::new(CpalAudioCaptureEngine::new()),
            None,
        )
    }

    #[cfg(test)]
    pub(super) fn from_vault_with_audio_engine(
        vault: Vault,
        audio_engine: Arc<dyn AudioEngine>,
    ) -> Result<Self, AppError> {
        Self::from_vault_with_engines(vault, audio_engine, Arc::new(WhisperCliEngine::new()))
    }

    #[cfg(any(test, feature = "test-support"))]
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

    #[cfg(any(test, feature = "test-support"))]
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

    #[cfg(any(test, feature = "test-support"))]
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
        // change le profil technique actif et rend les tests dépendants de l'environnement.
        // La migration réelle est couverte séparément dans nemo-asr::migration.
        let builtin_defaults = nemo_config::initialize()?;
        let mut preferences =
            AsrPreferences::from_layers(&builtin_defaults.user_defaults, &BTreeMap::new())
                .map_err(|error| CoreError::InvalidArgument(error.to_string()))?;
        // L'adaptateur injecté remplace le binaire externe, sans modifier les contrats
        // de modèle, de set ou de persistance du moteur choisi par le test.
        preferences.default_engine = engine_id;
        Self::from_vault_with_asr_runtime(
            vault,
            audio_engine,
            audio_capture_engine,
            Some((preferences, transcription_engine)),
        )
    }

    /// `injected` fixe d'emblée les préférences et le moteur (tests) ; sinon le runtime
    /// ASR est résolu à la première utilisation, par [`Self::asr`].
    fn from_vault_with_asr_runtime(
        vault: Vault,
        audio_engine: Arc<dyn AudioEngine>,
        audio_capture_engine: Arc<dyn AudioCaptureEngine>,
        injected: Option<(AsrPreferences, Arc<dyn TranscriptionEngine>)>,
    ) -> Result<Self, AppError> {
        nemo_config::initialize()?;
        let store = Arc::new(SqliteStore::open_or_create(vault.database_path())?);
        // Les années et les cours n'existent que dans la base : ce témoin permet
        // de reconnaître plus tard un vault dont la base a disparu.
        if let Err(error) = vault.record_database_witness() {
            tracing::warn!(target: "nemo::vault", "témoin de base non écrit : {error}");
        }
        let repository: Arc<dyn NemoRepository> = store.clone();
        let search_repository: Arc<dyn SearchRepository> = store.clone();
        let (user_config_directory, user_cache_directory) =
            user_directories(vault.root(), cfg!(test) || injected.is_some())?;
        let asr_preflight_token = Uuid::now_v7();
        let app = Self {
            vault,
            store,
            repository,
            search_repository,
            audio_engine,
            audio_capture_engine,
            asr_runtime: std::sync::OnceLock::new(),
            user_cache_directory,
            user_config_directory,
            asr_preflight_token,
            context_usage: std::sync::Mutex::default(),
            context_observer: std::sync::Mutex::new(None),
            pdf_page_counter: poppler_page_counter(),
            swept_crash_leftovers: nemo_fs::scratch::SweepReport::default(),
            spoken_hesitations: std::sync::RwLock::new(compaction::shipped_spoken_hesitations()),
        };
        if let Some((preferences, engine)) = injected {
            let runtime = app.build_asr_runtime(preferences, Some(engine))?;
            app.asr_runtime.get_or_init(|| runtime);
        }
        Ok(app)
    }

    fn build_asr_runtime(
        &self,
        preferences: AsrPreferences,
        engine: Option<Arc<dyn TranscriptionEngine>>,
    ) -> Result<AsrRuntime, AppError> {
        preferences.validate().map_err(|error| CoreError::InvalidArgument(error.to_string()))?;
        let model_cache_root =
            asr_models_root(&self.user_cache_directory, cfg!(test) || engine.is_some())?;
        let engine = engine.unwrap_or_else(|| {
            // Morceaux déjà transcrits par le moteur distant, pour la reprise.
            let remote_work_root = self.vault.root().join(".nemo").join("asr-remote");
            AsrEngineFactory::create(&preferences, &remote_work_root, &model_cache_root)
        });
        let (transcribe_sets, set_upgrades) = TranscribeSetStore::open(&self.user_config_directory);
        Ok(AsrRuntime {
            preferences,
            engine,
            model_cache_root,
            transcribe_sets,
            set_upgrades,
            set_upgrades_announced: std::sync::atomic::AtomicBool::new(false),
        })
    }

    /// Runtime ASR de l'instance. Les préférences sont lues, migrées et validées au
    /// premier appel ; un échec n'est pas mémorisé.
    pub(super) fn asr(&self) -> Result<&AsrRuntime, AppError> {
        if let Some(runtime) = self.asr_runtime.get() {
            return Ok(runtime);
        }
        let runtime = self.build_asr_runtime(resolved_asr_preferences()?, None)?;
        Ok(self.asr_runtime.get_or_init(|| runtime))
    }

    /// Utilise un autre moteur ASR pour cette instance seulement (une commande),
    /// sans toucher à la configuration. À appeler avant tout autre emploi de
    /// l'ASR : le runtime est alors construit avec ce moteur, et toutes les
    /// vérifications (préflight, verrous de modèle, profil technique) portent
    /// sur lui. Retourne le moteur retenu.
    pub fn use_asr_engine_for_this_run(
        &self,
        request: nemo_core::AsrEngineRequest,
    ) -> Result<AsrEngineId, AppError> {
        if let Some(runtime) = self.asr_runtime.get() {
            let engine = runtime.preferences.engine_for(request);
            if engine == runtime.preferences.default_engine {
                return Ok(engine);
            }
            return Err(CoreError::Conflict(format!(
                "le moteur ASR de cette commande est déjà initialisé ({}) ; {engine} ne peut plus être choisi",
                runtime.preferences.default_engine
            ))
            .into());
        }
        let configured = resolved_asr_preferences()?;
        let engine = configured.engine_for(request);
        let runtime = self.build_asr_runtime(configured.with_engine(engine), None)?;
        if self.asr_runtime.set(runtime).is_err() {
            return Err(CoreError::Conflict(
                "le moteur ASR de cette commande a été initialisé en parallèle".to_owned(),
            )
            .into());
        }
        Ok(engine)
    }

    /// Préférences ASR effectivement chargées pour cette instance de NemoApp.
    pub fn asr_preferences(&self) -> Result<&AsrPreferences, AppError> {
        Ok(&self.asr()?.preferences)
    }

    /// Charge le profil technique par défaut et valide sa compatibilité moteur.
    pub fn default_transcribe_set(&self) -> Result<TranscribeSet, AppError> {
        let runtime = self.asr()?;
        runtime
            .transcribe_sets
            .load(&runtime.preferences.default_transcribe_set)
            .map_err(|error| CoreError::InvalidArgument(error.to_string()).into())
    }

    /// Résout un ID logique du catalogue vers le fichier GGML ou le répertoire CTranslate2 attendu.
    pub fn resolve_asr_model_path(&self, model: AsrModelId) -> Result<PathBuf, AppError> {
        let default_engine = self.asr()?.preferences.default_engine;
        let descriptor = artifact_for(default_engine, model).ok_or_else(|| {
            CoreError::Conflict(format!(
                "aucun artefact n'est catalogué pour {} / {model}",
                default_engine,
            ))
        })?;
        let path = match descriptor.resolve_path(&self.asr()?.model_cache_root) {
            nemo_core::ResolvedModelArtifact::File { path, .. }
            | nemo_core::ResolvedModelArtifact::Directory { path, .. } => path,
        };
        descriptor.validate_path(&path).map_err(|error| {
            let download = format!("nemo deps asr-models download {model}");
            let remove = format!("nemo deps asr-models remove {model}");
            if std::fs::symlink_metadata(&path)
                .is_err_and(|io| io.kind() == std::io::ErrorKind::NotFound)
            {
                return CoreError::Conflict(format!(
                    "le modèle `{model}` n'est pas installé ; Nemo ne le télécharge jamais automatiquement : lance `{download}`."
                ));
            }
            // `validate_path` renvoie déjà un conflit : on reprend son message, sans le préfixer deux fois.
            let detail = match error {
                CoreError::Conflict(message) => message,
                other => other.to_string(),
            };
            CoreError::Conflict(format!(
                "{detail} ; le modèle `{model}` est incomplet ou altéré : retire-le avec `{remove}`, puis télécharge-le de nouveau avec `{download}`."
            ))
        })?;
        Ok(path)
    }

    pub(super) fn engine_for(
        &self,
        engine: AsrEngineId,
    ) -> Result<Arc<dyn TranscriptionEngine>, AppError> {
        if engine != self.asr()?.preferences.default_engine {
            return Err(CoreError::Conflict(format!(
                "le moteur demandé ({engine}) ne correspond pas au moteur initialisé ({})",
                self.asr()?.preferences.default_engine,
            ))
            .into());
        }
        Ok(Arc::clone(&self.asr()?.engine))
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

    /// Liste les sauvegardes d'un vault sans ouvrir sa base : le catalogue doit rester
    /// consultable quand la base manque ou est abîmée, c'est lui qui permet de restaurer.
    pub fn list_backups_at(
        vault_path: impl AsRef<Path>,
    ) -> Result<Vec<crate::backup::BackupListEntry>, AppError> {
        let vault = Vault::open(vault_path)?;
        crate::backup::list_backups(&vault).map_err(AppError::from)
    }

    /// Vérifie une sauvegarde locale (UUID ou préfixe) sans ouvrir la base du vault.
    pub fn verify_backup_reference_at(
        vault_path: impl AsRef<Path>,
        reference: &str,
    ) -> Result<crate::backup::BackupVerification, AppError> {
        let vault = Vault::open(vault_path)?;
        let path = crate::backup::resolve_backup_reference(&vault, reference)?;
        crate::backup::verify_backup(path).map_err(AppError::from)
    }

    /// Prévisualise ou applique la rétention des sauvegardes ; garde au moins la plus récente vérifiée.
    pub fn prune_backups_at(
        vault_path: impl AsRef<Path>,
        keep_verified: usize,
        apply: bool,
    ) -> Result<crate::BackupPruneReport, AppError> {
        let _guard = apply.then(|| nemo_shutdown::protect("purge des sauvegardes"));
        let vault = Vault::open(vault_path)?;
        crate::backup::prune_backups(&vault, keep_verified, apply).map_err(AppError::from)
    }

    /// Retire une sauvegarde locale après avoir vérifié que la dernière copie saine reste présente.
    pub fn remove_backup_at(
        vault_path: impl AsRef<Path>,
        reference: &str,
        apply: bool,
    ) -> Result<crate::BackupRemoveReport, AppError> {
        let _guard = apply.then(|| nemo_shutdown::protect("suppression d'une sauvegarde"));
        let vault = Vault::open(vault_path)?;
        crate::backup::remove_backup(&vault, reference, apply).map_err(AppError::from)
    }

    /// Chemin de la sauvegarde locale désignée par son UUID ou un préfixe unique, sans
    /// ouvrir la base du vault.
    pub fn resolve_backup_path_at(
        vault_path: impl AsRef<Path>,
        reference: &str,
    ) -> Result<PathBuf, AppError> {
        let vault = Vault::open(vault_path)?;
        crate::backup::resolve_backup_reference(&vault, reference).map_err(AppError::from)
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
        self.create_backup(crate::BackupOptions {
            exclude_media: input.exclude_media,
            exclude_sensitive: input.exclude_sensitive,
        })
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

#[cfg(test)]
impl NemoApp {
    /// Remplace le compteur de pages PDF (tests sans Poppler).
    pub(crate) fn set_pdf_page_counter(&mut self, counter: PdfPageCounter) {
        self.pdf_page_counter = counter;
    }
}
