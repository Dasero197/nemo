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
        io::ErrorKind::NotADirectory => "n'est pas un dossier".to_owned(),
        io::ErrorKind::IsADirectory => "est un dossier".to_owned(),
        io::ErrorKind::AlreadyExists => "existe déjà".to_owned(),
        io::ErrorKind::DirectoryNotEmpty => "dossier non vide".to_owned(),
        io::ErrorKind::TimedOut => "délai dépassé".to_owned(),
        io::ErrorKind::Interrupted => "interrompu".to_owned(),
        io::ErrorKind::InvalidInput | io::ErrorKind::InvalidData => {
            "contenu ou paramètre invalide".to_owned()
        }
        // Texte du système (anglais) : jamais montré tel quel quand le code d'erreur est connu.
        _ => match error.raw_os_error() {
            Some(code) => format!("erreur du système (code {code})"),
            None => error.to_string(),
        },
    }
}

/// Remplace, dans un message déjà composé, le texte anglais d'une erreur du système
/// (« No such file or directory (os error 2) ») par sa cause en français. Beaucoup de
/// messages (`thiserror`, bibliothèques tierces) recopient le texte de l'erreur
/// d'entrée-sortie dans leur propre libellé : c'est le seul endroit où les rattraper tous.
#[must_use]
pub fn localize_os_errors(text: &str) -> String {
    const MARK: &str = " (os error ";
    if !text.contains(MARK) {
        return text.to_owned();
    }
    let mut output = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(position) = rest.find(MARK) {
        let after = &rest[position + MARK.len()..];
        let digits: String = after.chars().take_while(char::is_ascii_digit).collect();
        let closed = after[digits.len()..].starts_with(')');
        let code = digits.parse::<i32>().ok().filter(|_| closed);
        let Some(code) = code else {
            output.push_str(&rest[..position + MARK.len()]);
            rest = after;
            continue;
        };
        let system = io::Error::from_raw_os_error(code).to_string();
        let end = position + MARK.len() + digits.len() + 1;
        let head = &rest[..position + MARK.len() + digits.len() + 1];
        // Le texte du système est celui qui précède « (os error N) » : on le remplace s'il y est.
        match head.strip_suffix(system.as_str()) {
            Some(before) => {
                output.push_str(before);
                output.push_str(&io_cause(&io::Error::from_raw_os_error(code)));
            }
            None => output.push_str(head),
        }
        rest = &rest[end..];
    }
    output.push_str(rest);
    output
}

#[cfg(test)]
mod tests {
    use super::{io_cause, localize_os_errors};
    use std::io;

    #[test]
    fn common_causes_are_french_and_others_keep_the_system_text() {
        assert_eq!(
            io_cause(&io::Error::from(io::ErrorKind::PermissionDenied)),
            "droits insuffisants"
        );
        assert_eq!(io_cause(&io::Error::other("boum")), "boum");
    }

    #[test]
    fn system_texts_are_replaced_wherever_a_message_copied_them() {
        let enoent = io::Error::from_raw_os_error(2).to_string();
        assert_eq!(
            localize_os_errors(&format!("système de fichiers (`x`): {enoent}")),
            "système de fichiers (`x`): introuvable"
        );
        #[cfg(unix)]
        let permission_code = 13;
        #[cfg(windows)]
        let permission_code = 5;
        let eacces = io::Error::from_raw_os_error(permission_code).to_string();
        assert_eq!(
            localize_os_errors(&format!("a : {eacces} ; b : {enoent}.")),
            "a : droits insuffisants ; b : introuvable."
        );
        assert_eq!(
            localize_os_errors("rien à changer (os error x)"),
            "rien à changer (os error x)"
        );
        assert!(
            !localize_os_errors(&io::Error::from_raw_os_error(112).to_string())
                .contains("os error")
        );
    }
}
