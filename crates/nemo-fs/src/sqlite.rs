//! Traduction des erreurs SQLite en phrases françaises qui disent quoi faire.
//!
//! Toutes les crates qui ouvrent une base SQLite passent par [`explain`] : un
//! texte de `rusqlite` ne parvient jamais tel quel à l'utilisateur. Le texte
//! d'origine reste dans le journal, jamais dans le message.

use std::path::Path;

use rusqlite::{Error, ErrorCode, ffi};

/// Active le journal WAL d'une base, en réessayant tant qu'une autre connexion tient le
/// verrou (au plus quelques secondes).
///
/// Sur un fichier neuf, le passage en WAL peut rendre `SQLITE_BUSY` sans consulter le
/// délai d'occupation de la connexion quand un autre processus crée le fichier au même
/// instant : deux commandes lancées ensemble à la toute première utilisation
/// échouaient alors sans raison.
///
/// # Errors
///
/// Renvoie l'erreur SQLite d'origine si elle n'est pas une occupation transitoire, ou si
/// la base reste occupée au-delà du délai.
pub fn enable_wal(connection: &rusqlite::Connection) -> rusqlite::Result<()> {
    const ATTEMPTS: u32 = 200;
    const PAUSE: std::time::Duration = std::time::Duration::from_millis(25);
    let mut attempt = 0;
    loop {
        match connection.pragma_update(None, "journal_mode", "WAL") {
            Ok(()) => return Ok(()),
            Err(error) if kind_of(&error) == Kind::Busy && attempt < ATTEMPTS => {
                attempt += 1;
                std::thread::sleep(PAUSE);
            }
            Err(error) => return Err(error),
        }
    }
}

/// Valeur enregistrée illisible, avec la table et la ligne où elle se trouve.
#[derive(Debug)]
pub struct StoredValueError {
    table: &'static str,
    row: Option<String>,
    source: Box<dyn std::error::Error + Send + Sync>,
}

impl StoredValueError {
    /// Associe la cause de conversion à la table et à la ligne concernées.
    #[must_use]
    pub fn new(
        table: &'static str,
        row: Option<String>,
        source: Box<dyn std::error::Error + Send + Sync>,
    ) -> Self {
        Self { table, row, source }
    }
}

impl std::fmt::Display for StoredValueError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "valeur illisible dans `{}`: {}", self.table, self.source)
    }
}

impl std::error::Error for StoredValueError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(self.source.as_ref())
    }
}

/// Nature d'une erreur SQLite, pour les appelants qui réagissent selon la cause.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Une autre commande Nemo tient la base.
    Busy,
    /// La base ou son dossier ne sont pas inscriptibles.
    ReadOnly,
    /// Le disque est plein.
    DiskFull,
    /// Le fichier n'est pas une base SQLite, ou elle est endommagée.
    Unreadable,
    /// La base ne peut pas être ouverte (droits, chemin).
    CannotOpen,
    /// Une contrainte d'unicité ou de clé refuse l'écriture.
    Constraint,
    /// Une valeur enregistrée ne se lit plus.
    Conversion,
    /// Toute autre erreur.
    Other,
}

/// Rôle du fichier : la base du vault se restaure, un fichier auxiliaire se recrée.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// `state.sqlite3` du vault.
    VaultDatabase,
    /// Catalogue ou registre que Nemo recrée vide s'il disparaît.
    Disposable,
}

/// Cause et message français d'une erreur SQLite.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Explained {
    /// Nature de l'erreur.
    pub kind: Kind,
    /// Phrase française, avec la commande qui résout le problème.
    pub message: String,
}

/// Classe une erreur SQLite sans la formuler.
#[must_use]
pub fn kind_of(error: &Error) -> Kind {
    match error {
        Error::SqliteFailure(failure, _) => match failure.code {
            ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked => Kind::Busy,
            ErrorCode::ReadOnly => Kind::ReadOnly,
            ErrorCode::DiskFull => Kind::DiskFull,
            ErrorCode::NotADatabase | ErrorCode::DatabaseCorrupt => Kind::Unreadable,
            ErrorCode::CannotOpen
            | ErrorCode::PermissionDenied
            | ErrorCode::AuthorizationForStatementDenied => Kind::CannotOpen,
            ErrorCode::ConstraintViolation => Kind::Constraint,
            _ => Kind::Other,
        },
        Error::FromSqlConversionFailure(..)
        | Error::InvalidColumnType(..)
        | Error::IntegralValueOutOfRange(..)
        | Error::Utf8Error(..) => Kind::Conversion,
        _ => Kind::Other,
    }
}

/// Formule une erreur SQLite en français, avec la commande qui la résout.
///
/// `file` est la base concernée quand l'appelant la connaît ; elle est nommée
/// dans le message.
#[must_use]
pub fn explain(error: &Error, file: Option<&Path>, role: Role) -> Explained {
    let kind = kind_of(error);
    tracing::debug!(%error, ?kind, "erreur SQLite d'origine");
    let named = file.map_or_else(String::new, |path| format!(" `{}`", path.display()));
    let message = match kind {
        Kind::Busy => "la base est occupée : une autre commande Nemo y écrit ; \
             réessaie dans quelques secondes"
            .to_owned(),
        Kind::ReadOnly => format!(
            "la base{named} est en lecture seule ; rends le fichier et son dossier \
             inscriptibles (droits d'accès), puis relance la commande"
        ),
        Kind::DiskFull => {
            "le disque est plein ; libère de la place, puis relance la commande".to_owned()
        }
        Kind::Unreadable => match role {
            Role::VaultDatabase => format!(
                "la base{named} est illisible ou endommagée ; `nemo doctor` le confirme, \
                 `nemo backup list` montre les sauvegardes et \
                 `nemo restore <sauvegarde> --to <dossier>` en restaure une"
            ),
            Role::Disposable => format!(
                "le fichier{named} est illisible ou endommagé ; supprime-le : Nemo en recrée \
                 un vide à la prochaine commande (son historique est perdu)"
            ),
        },
        Kind::CannotOpen => format!(
            "impossible d'ouvrir la base{named} ; vérifie qu'elle existe et que tu peux \
             la lire et l'écrire (droits du fichier et du dossier)"
        ),
        Kind::Constraint => constraint_message(error),
        Kind::Conversion => {
            let place = conversion_place(error);
            format!(
                "une valeur enregistrée dans la base{named} est illisible{place} ; \
                 `nemo doctor` ne la détecte pas : restaure une sauvegarde saine avec \
                 `nemo backup list` et `nemo restore <sauvegarde> --to <dossier>`"
            )
        }
        Kind::Other => format!(
            "erreur inattendue de la base{named} ({}) ; relance la commande, puis lance \
             `nemo doctor` si elle persiste",
            technical_detail(error)
        ),
    };
    Explained { kind, message }
}

/// Emplacement de la valeur illisible : table et ligne si connues, sinon colonne.
fn conversion_place(error: &Error) -> String {
    match error {
        Error::FromSqlConversionFailure(index, _, source) => {
            if let Some(located) = source.downcast_ref::<StoredValueError>() {
                let row =
                    located.row.as_ref().map_or_else(String::new, |id| format!(", ligne `{id}`"));
                format!(" (table `{}`{row}, colonne {})", located.table, index + 1)
            } else {
                format!(" (colonne {})", index + 1)
            }
        }
        Error::InvalidColumnType(index, ..) | Error::IntegralValueOutOfRange(index, ..) => {
            format!(" (colonne {})", index + 1)
        }
        _ => String::new(),
    }
}

/// Table et colonnes d'un « UNIQUE constraint failed: table.col, table.col ».
#[must_use]
pub fn unique_constraint_columns(error: &Error) -> Option<Vec<String>> {
    let Error::SqliteFailure(failure, Some(message)) = error else {
        return None;
    };
    if failure.code != ErrorCode::ConstraintViolation {
        return None;
    }
    let detail = message.strip_prefix("UNIQUE constraint failed: ")?;
    Some(detail.split(',').map(|column| column.trim().to_owned()).collect())
}

fn constraint_message(error: &Error) -> String {
    let detail = match error {
        Error::SqliteFailure(failure, _)
            if failure.extended_code.get() == ffi::SQLITE_CONSTRAINT_FOREIGNKEY =>
        {
            "une référence vers un élément absent ou encore utilisé".to_owned()
        }
        _ => unique_constraint_columns(error).map_or_else(
            || "contrainte d'intégrité".to_owned(),
            |columns| format!("doublon sur {}", columns.join(", ")),
        ),
    };
    format!(
        "la base refuse cette écriture ({detail}) ; relance `nemo doctor` pour contrôler \
         la base, puis reprends la commande"
    )
}

/// Code SQLite, sans le texte anglais d'origine.
fn technical_detail(error: &Error) -> String {
    match error {
        Error::SqliteFailure(failure, _) => format!("code SQLite {}", failure.extended_code.get()),
        _ => "erreur de lecture ou d'écriture".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CHILD_VARIABLE: &str = "NEMO_FS_TEST_WAL_CHILD";

    /// Corps des processus enfants du test ci-dessous ; sans variable, il ne fait rien.
    #[test]
    fn wal_child_process() -> rusqlite::Result<()> {
        let Some(path) = std::env::var_os(CHILD_VARIABLE) else {
            return Ok(());
        };
        let connection = rusqlite::Connection::open(path)?;
        connection.busy_timeout(std::time::Duration::from_secs(10))?;
        enable_wal(&connection)
    }

    #[test]
    fn concurrent_first_creations_in_separate_processes_all_reach_wal_mode()
    -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let executable = std::env::current_exe()?;
        for round in 0..3 {
            let path = directory.path().join(format!("registry-{round}.sqlite3"));
            let mut children = Vec::new();
            for _ in 0..8 {
                children.push(
                    std::process::Command::new(&executable)
                        .args(["--exact", "sqlite::tests::wal_child_process", "--test-threads=1"])
                        .env(CHILD_VARIABLE, &path)
                        .stdout(std::process::Stdio::null())
                        .stderr(std::process::Stdio::null())
                        .spawn()?,
                );
            }
            for mut child in children {
                assert!(child.wait()?.success(), "un processus a échoué");
            }
        }
        Ok(())
    }

    fn failure(code: i32, message: &str) -> Error {
        Error::SqliteFailure(ffi::Error::new(code), Some(message.to_owned()))
    }

    #[test]
    fn every_known_cause_gets_a_french_sentence_with_a_next_step() {
        let path = Path::new("/vault/.nemo/state.sqlite3");
        let cases = [
            (failure(ffi::SQLITE_BUSY, "database is locked"), Kind::Busy, "réessaie"),
            (
                failure(ffi::SQLITE_READONLY, "attempt to write a readonly database"),
                Kind::ReadOnly,
                "droits",
            ),
            (failure(ffi::SQLITE_FULL, "database or disk is full"), Kind::DiskFull, "libère"),
            (
                failure(ffi::SQLITE_NOTADB, "file is not a database"),
                Kind::Unreadable,
                "nemo restore",
            ),
            (
                failure(ffi::SQLITE_CORRUPT, "database disk image is malformed"),
                Kind::Unreadable,
                "nemo backup list",
            ),
            (
                failure(ffi::SQLITE_CANTOPEN, "unable to open database file"),
                Kind::CannotOpen,
                "droits",
            ),
            (
                Error::FromSqlConversionFailure(2, rusqlite::types::Type::Text, "x".into()),
                Kind::Conversion,
                "nemo doctor",
            ),
        ];
        for (error, kind, advice) in cases {
            let explained = explain(&error, Some(path), Role::VaultDatabase);
            assert_eq!(explained.kind, kind);
            assert!(explained.message.contains(advice), "{}", explained.message);
            for english in ["database", "is locked", "not a database", "malformed", "Error code"] {
                assert!(!explained.message.contains(english), "{}", explained.message);
            }
        }
    }

    #[test]
    fn a_disposable_file_is_recreated_not_restored() {
        let error = failure(ffi::SQLITE_NOTADB, "file is not a database");
        let explained = explain(&error, Some(Path::new("/cfg/usage.sqlite3")), Role::Disposable);
        assert!(explained.message.contains("supprime-le"), "{}", explained.message);
        assert!(explained.message.contains("/cfg/usage.sqlite3"));
        assert!(!explained.message.contains("nemo restore"));
    }

    #[test]
    fn unique_constraints_expose_their_columns_and_never_the_sqlite_text() {
        let error = failure(
            ffi::SQLITE_CONSTRAINT_UNIQUE,
            "UNIQUE constraint failed: courses.academic_year_id, courses.slug",
        );
        assert_eq!(
            unique_constraint_columns(&error),
            Some(vec!["courses.academic_year_id".to_owned(), "courses.slug".to_owned()])
        );
        let explained = explain(&error, None, Role::VaultDatabase);
        assert_eq!(explained.kind, Kind::Constraint);
        assert!(!explained.message.contains("UNIQUE constraint failed"));
    }

    #[test]
    fn a_located_conversion_error_names_table_and_row_and_not_doctor() {
        let source = StoredValueError::new("sessions", Some("abc-1".to_owned()), "date".into());
        let error =
            Error::FromSqlConversionFailure(2, rusqlite::types::Type::Text, Box::new(source));
        let message = explain(&error, None, Role::VaultDatabase).message;
        assert!(message.contains("table `sessions`, ligne `abc-1`, colonne 3"), "{message}");
        assert!(message.contains("nemo restore"), "{message}");
        assert!(!message.contains("lance `nemo doctor`"), "{message}");
    }
}
