//! Capacités du terminal : une seule décision pour les couleurs, les touches de fonction et
//! les lignes réécrites sur place.
//!
//! Un terminal `dumb` (ou sans `TERM`, comme un shell Emacs ou une console d'éditeur) ne sait
//! interpréter ni les séquences d'échappement ni la lecture touche par touche. `NO_COLOR`
//! (valeur non vide, voir <https://no-color.org>) retire les couleurs seulement. La décision
//! est une fonction pure ; seule `detect` lit l'environnement et les terminaux.
use std::{
    env,
    io::{self, IsTerminal},
};

/// Ce que le terminal courant sait faire.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TerminalCapabilities {
    /// Lecture touche par touche (F1–F12) : sinon, les choix se font au numéro.
    pub(crate) raw_keys: bool,
    /// Couleurs et styles sur la sortie standard.
    pub(crate) stdout_color: bool,
    /// Couleurs et styles sur la sortie d'erreur.
    pub(crate) stderr_color: bool,
    /// Lignes réécrites sur place (`\r` + effacement) sur la sortie d'erreur.
    pub(crate) cursor_control: bool,
}

/// `TERM` absent, vide ou égal à `dumb` : le terminal ne comprend pas les séquences d'écran.
pub(crate) fn is_dumb(term: Option<&str>) -> bool {
    term.is_none_or(|value| value.is_empty() || value.eq_ignore_ascii_case("dumb"))
}

/// `NO_COLOR` ne compte que s'il est non vide.
pub(crate) fn no_color_requested(no_color: Option<&str>) -> bool {
    no_color.is_some_and(|value| !value.is_empty())
}

/// Décision pure à partir de l'environnement et des terminaux ouverts.
pub(crate) fn terminal_capabilities(
    term: Option<&str>,
    no_color: Option<&str>,
    stdin_tty: bool,
    stdout_tty: bool,
    stderr_tty: bool,
) -> TerminalCapabilities {
    let dumb = is_dumb(term);
    let color_allowed = !dumb && !no_color_requested(no_color);
    TerminalCapabilities {
        raw_keys: stdin_tty && stdout_tty && !dumb,
        stdout_color: stdout_tty && color_allowed,
        stderr_color: stderr_tty && color_allowed,
        cursor_control: stderr_tty && !dumb,
    }
}

/// `TERM` du processus ; absent, il est normal sous Windows, où la console
/// gère les séquences.
fn current_term() -> Option<String> {
    let term = env::var("TERM").ok();
    if cfg!(windows) && term.is_none() { Some("windows".to_owned()) } else { term }
}

/// Le terminal du processus ne comprend pas les séquences d'écran (voir [`is_dumb`]).
pub(crate) fn detected_dumb() -> bool {
    is_dumb(current_term().as_deref())
}

/// Lit `TERM`, `NO_COLOR` et les terminaux du processus.
pub(crate) fn detect() -> TerminalCapabilities {
    let term = current_term();
    let no_color = env::var("NO_COLOR").ok();
    terminal_capabilities(
        term.as_deref(),
        no_color.as_deref(),
        io::stdin().is_terminal(),
        io::stdout().is_terminal(),
        io::stderr().is_terminal(),
    )
}

#[cfg(test)]
mod tests {
    use super::{is_dumb, no_color_requested, terminal_capabilities};

    #[test]
    fn dumb_terminals_are_detected_whatever_the_case() {
        for term in [None, Some(""), Some("dumb"), Some("DUMB"), Some("Dumb")] {
            assert!(is_dumb(term), "{term:?}");
        }
        for term in ["xterm-256color", "linux", "screen"] {
            assert!(!is_dumb(Some(term)), "{term}");
        }
    }

    #[test]
    fn no_color_counts_only_when_not_empty() {
        assert!(!no_color_requested(None));
        assert!(!no_color_requested(Some("")));
        assert!(no_color_requested(Some("1")));
    }

    #[test]
    fn capabilities_follow_term_no_color_and_ttys() {
        for term in [None, Some(""), Some("dumb"), Some("DUMB"), Some("xterm-256color")] {
            for no_color in [None, Some(""), Some("1")] {
                for bits in 0..8_u8 {
                    let (stdin, stdout, stderr) = (bits & 1 != 0, bits & 2 != 0, bits & 4 != 0);
                    let got = terminal_capabilities(term, no_color, stdin, stdout, stderr);
                    let dumb = is_dumb(term);
                    let off = no_color == Some("1");
                    assert_eq!(got.raw_keys, stdin && stdout && !dumb);
                    assert_eq!(got.stdout_color, stdout && !dumb && !off);
                    assert_eq!(got.stderr_color, stderr && !dumb && !off);
                    assert_eq!(got.cursor_control, stderr && !dumb);
                }
            }
        }
    }

    #[test]
    fn no_color_keeps_keys_and_cursor_control() {
        let got = terminal_capabilities(Some("xterm"), Some("1"), true, true, true);
        assert!(got.raw_keys && got.cursor_control);
        assert!(!got.stdout_color && !got.stderr_color);
    }
}
