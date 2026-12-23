//! Cause d'une erreur d'entrée-sortie en une expression française courte.

use std::io;

/// Cause de `error` en français, sans le texte du système (anglais selon la
/// langue du système, avec un numéro d'erreur) pour les causes courantes ; le texte
/// du système n'est repris que pour les autres.
#[must_use]
pub fn io_cause(error: &io::Error) -> String {
    match error.kind() {
        io::ErrorKind::PermissionDenied => "droits insuffisants".to_owned(),
        io::ErrorKind::NotFound => "introuvable".to_owned(),
        io::ErrorKind::ReadOnlyFilesystem => "volume en lecture seule".to_owned(),
        io::ErrorKind::StorageFull => "volume plein".to_owned(),
        _ => error.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::io_cause;
    use std::io;

    #[test]
    fn common_causes_are_french_and_others_keep_the_system_text() {
        assert_eq!(
            io_cause(&io::Error::from(io::ErrorKind::PermissionDenied)),
            "droits insuffisants"
        );
        assert_eq!(io_cause(&io::Error::other("boum")), "boum");
    }
}
