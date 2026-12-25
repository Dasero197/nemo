use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
    str::FromStr,
    sync::{Mutex, MutexGuard},
    time::Duration,
};

use chrono::{DateTime, NaiveDate, Utc};
use nemo_core::{
    AcademicRepository, ContextRepository, CoreError, CoreResult, CurrentContext,
    MaterialLinkChanges, MaterialRegistration, MaterialRepository, ProcessingJobRepository,
    QuestionRepository, QuizRepository, SearchHit, SearchRepository, SelectedReference,
    TopicRepository,
};
use nemo_domain::{
    AcademicYear, Course, CourseId, CourseStatus, JobId, JobState, Material, MaterialId,
    ProcessingFailure, ProcessingJob, ProcessingJobType, ProcessingRun, ProcessingRunState,
    ProcessingStage, ProcessingTarget, QuestionId, QuestionPayload, QuestionState, QuestionVersion,
    QuestionVersionId, QuestionVersionReviewAction, QuestionVersionReviewActionKind,
    QuestionVersionState, QuizPlanId, QuizQuestion, QuizSessionId, ReviewIteration,
    ReviewIterationId, ReviewIterationState, Session, SessionId, Topic, TopicId, TopicRelation,
    TopicRelationKind, TopicSuggestion, TopicSuggestionEvidence, TopicSuggestionId,
    TopicSuggestionReviewAction, TopicSuggestionReviewActionKind, TopicSuggestionState, YearId,
};
use nemo_quiz::{
    GradedAnswer, QuestionPerformance, QuizAnswer, QuizHistorySnapshot, QuizPlan, QuizPlanRecord,
    QuizSession, QuizSessionDetails, QuizSessionState, TopicPerformance, grade_answer, grade_quiz,
};
use rusqlite::{
    Connection, Error as SqlError, OptionalExtension, Row, Transaction, TransactionBehavior,
    params, types::Type,
};

use self::topics::validate_topic_course_active;
use crate::StoreError;

/// Connexion SQLite protégée, suffisante pour le MVP mono-utilisateur.
pub struct SqliteStore {
    connection: Mutex<Connection>,
    path: PathBuf,
}

impl SqliteStore {
    /// Ouvre une base qui doit déjà exister : un fichier absent ou vide est refusé
    /// avec [`StoreError::MissingDatabase`], jamais recréé en silence.
    ///
    /// Seules l'initialisation d'un vault et la restauration créent une base
    /// (voir [`Self::open_or_create`]).
    pub fn open_existing(path: impl AsRef<Path>) -> Result<Self, StoreError> {
        let path = path.as_ref();
        match fs::metadata(path) {
            Ok(metadata) if metadata.len() > 0 => Self::open_or_create(path),
            Ok(_) => Err(StoreError::MissingDatabase { path: path.to_path_buf(), empty: true }),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                Err(StoreError::MissingDatabase { path: path.to_path_buf(), empty: false })
            }
            Err(source) => Err(StoreError::Io { path: path.to_path_buf(), cause: source }),
        }
    }

    /// Ouvre la base, la crée si elle manque, active les garde-fous et applique
    /// les migrations. Réservé à l'initialisation d'un vault, à la restauration et
    /// aux tests : une commande ordinaire passe par [`Self::open_existing`].
    pub fn open_or_create(path: impl AsRef<Path>) -> Result<Self, StoreError> {
        let path = path.as_ref().to_path_buf();
        if let Some(parent) = path.parent() {
            nemo_fs::create_dir_all_private(parent)
                .map_err(|source| StoreError::Io { path: parent.to_path_buf(), cause: source })?;
        }
        // La base est privée dès sa création ; SQLite donne à `-wal` et `-shm` les
        // droits du fichier principal.
        nemo_fs::ensure_private_file(&path)
            .map_err(|source| StoreError::Io { path: path.clone(), cause: source })?;
        let connection =
            Connection::open(&path).map_err(|error| StoreError::from(error).at(&path))?;
        let prepare = |connection: &Connection| -> Result<(), StoreError> {
            connection.busy_timeout(Duration::from_secs(5))?;
            connection.pragma_update(None, "foreign_keys", "ON")?;
            nemo_fs::sqlite::enable_wal(connection)?;
            connection.pragma_update(None, "synchronous", "NORMAL")?;
            migrations::migrate(connection)
        };
        prepare(&connection).map_err(|error| error.at(&path))?;
        search::refresh_stale_fold_index(&connection);
        Ok(Self { connection: Mutex::new(connection), path })
    }

    /// Chemin actif de la base.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Crée une copie cohérente de la base avec l'API Backup SQLite.
    ///
    /// La destination doit ne pas exister : une sauvegarde ne remplace jamais
    /// silencieusement un fichier antérieur. La connexion source reste protégée
    /// pendant la copie afin de sérialiser les opérations d'écriture de ce store.
    pub fn backup_to(&self, destination: impl AsRef<Path>) -> Result<(), StoreError> {
        let destination = destination.as_ref();
        if let Some(parent) = destination.parent() {
            // La copie de la base est privée comme la base elle-même (D2).
            nemo_fs::create_dir_all_private(parent)
                .map_err(|source| StoreError::Io { path: parent.to_path_buf(), cause: source })?;
        }

        nemo_fs::private_create_new()
            .open(destination)
            .map_err(|source| StoreError::Io { path: destination.to_path_buf(), cause: source })?;

        let result = (|| {
            let source = self.lock_store().map_err(StoreError::Migration)?;
            let mut target = Connection::open(destination)?;
            {
                let backup = rusqlite::backup::Backup::new(&source, &mut target)?;
                backup.run_to_completion(64, Duration::from_millis(25), None)?;
            }

            let integrity: String =
                target.query_row("PRAGMA integrity_check", [], |row| row.get(0))?;
            if integrity != "ok" {
                return Err(StoreError::Migration(format!(
                    "intégrité de la sauvegarde SQLite invalide : {integrity}"
                )));
            }

            let mut statement = target.prepare("PRAGMA foreign_key_check")?;
            let mut rows = statement.query([])?;
            if rows.next()?.is_some() {
                return Err(StoreError::Migration(
                    "la sauvegarde SQLite contient des violations de clés étrangères".to_owned(),
                ));
            }
            drop(rows);
            drop(statement);
            target.pragma_update(None, "journal_mode", "DELETE")?;
            Ok(())
        })();

        if result.is_err() {
            let _ = fs::remove_file(destination);
            for suffix in ["-journal", "-wal", "-shm"] {
                let mut sidecar = destination.as_os_str().to_os_string();
                sidecar.push(suffix);
                let _ = fs::remove_file(PathBuf::from(sidecar));
            }
        }
        result
    }

    /// Chemins (relatifs au vault) des fichiers d'origine des documents actifs que
    /// référence une base, lue en lecture seule (un document retiré n'a plus de fichier). Sert à vérifier qu'une copie de la base et celle des fichiers
    /// du vault décrivent le même état.
    pub fn referenced_material_paths(
        database: impl AsRef<Path>,
    ) -> Result<Vec<String>, StoreError> {
        let connection = Connection::open_with_flags(
            database.as_ref(),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        let mut statement = connection.prepare(
            "SELECT stored_path FROM materials WHERE archived_at IS NULL AND original_removed=0",
        )?;
        let paths = statement.query_map([], |row| row.get::<_, String>(0))?;
        Ok(paths.collect::<Result<Vec<_>, _>>()?)
    }

    /// Chemins et types des originaux sensibles, pour les sauvegardes qui les excluent.
    pub fn sensitive_material_paths(
        database: impl AsRef<Path>,
    ) -> Result<Vec<(String, String)>, StoreError> {
        let connection = Connection::open_with_flags(
            database.as_ref(),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        let mut statement = connection.prepare(
            "SELECT stored_path,media_kind FROM materials WHERE sensitive=1 AND original_removed=0",
        )?;
        let paths = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(paths.collect::<Result<Vec<_>, _>>()?)
    }

    /// Marque comme retirés dans une copie de sauvegarde les originaux sensibles exclus.
    pub fn mark_sensitive_originals_removed(&self) -> Result<(), StoreError> {
        let connection = self.lock_store().map_err(StoreError::Migration)?;
        connection.pragma_update(None, "journal_mode", "DELETE")?;
        connection.execute(
            "UPDATE materials SET original_removed=1 WHERE sensitive=1 AND original_removed=0",
            [],
        )?;
        Ok(())
    }

    /// Version de migration courante.
    pub fn migration_version(&self) -> Result<i64, StoreError> {
        let connection = self.lock_store().map_err(StoreError::Migration)?;
        Ok(connection.query_row(
            "SELECT COALESCE(MAX(version), 0) FROM schema_migrations",
            [],
            |row| row.get(0),
        )?)
    }

    /// Vérifie `PRAGMA integrity_check`.
    pub fn integrity_check(&self) -> Result<String, StoreError> {
        let connection = self.lock_store().map_err(StoreError::Migration)?;
        Ok(connection.query_row("PRAGMA integrity_check", [], |row| row.get(0))?)
    }

    /// Compte les violations de clés étrangères.
    pub fn foreign_key_violations(&self) -> Result<usize, StoreError> {
        let connection = self.lock_store().map_err(StoreError::Migration)?;
        let mut statement = connection.prepare("PRAGMA foreign_key_check")?;
        let rows = statement.query_map([], |_| Ok(()))?;
        let mut count = 0_usize;
        for row in rows {
            row?;
            count += 1;
        }
        Ok(count)
    }

    /// Vérifie que le moteur SQLite lié expose FTS5.
    pub fn fts5_available(&self) -> Result<bool, StoreError> {
        let connection = self.lock_store().map_err(StoreError::Migration)?;
        match connection.execute_batch(
            "CREATE VIRTUAL TABLE temp.nemo_fts_probe USING fts5(content); DROP TABLE temp.nemo_fts_probe;",
        ) {
            Ok(()) => Ok(true),
            Err(SqlError::SqliteFailure(_, _)) => Ok(false),
            Err(error) => Err(StoreError::Sqlite(error)),
        }
    }

    fn lock_store(&self) -> Result<MutexGuard<'_, Connection>, String> {
        self.connection.lock().map_err(|_| "verrou SQLite empoisonné".to_owned())
    }
}

mod migrations;
#[cfg(test)]
use self::migrations::{
    MIGRATION_1, MIGRATION_2, MIGRATION_3, MIGRATION_4, MIGRATION_5, MIGRATION_6, MIGRATION_7,
};
mod row_mapping;
use self::row_mapping::*;
mod academic;
mod context;
mod exchange;
mod materials;
mod processing_jobs;
mod questions;
mod quiz;
mod review_iterations;
mod search;
mod topic_redirects;
mod topics;
use self::topic_redirects::*;

#[cfg(test)]
mod tests;
