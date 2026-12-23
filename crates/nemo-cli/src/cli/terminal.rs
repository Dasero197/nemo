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

/// Retire les séquences d'écran des flux console qui n'ont pas accepté le traitement des
/// séquences virtuelles : mieux vaut un texte sans couleur ni réécriture de ligne que des
/// `←[1;32m` à l'écran. Décision pure, pour rester testable sur toutes les plateformes.
///
/// `accepted` est la réponse à la demande, qui active la sortie standard d'abord, puis la
/// sortie d'erreur, et s'arrête au premier flux qui n'est pas une console :
/// - acceptée : rien à retirer ;
/// - refusée, sortie standard console, sortie d'erreur redirigée : la sortie standard a été
///   activée avant l'échec, elle garde ses couleurs ;
/// - refusée, sortie standard redirigée, sortie d'erreur console : la demande ne l'a pas
///   atteinte, seule la sortie d'erreur (couleurs et réécriture de ligne) est retirée ;
/// - refusée, deux consoles : tout est retiré, par prudence.
pub(crate) fn without_screen_sequences(
    capabilities: TerminalCapabilities,
    accepted: bool,
    stdout_console: bool,
    stderr_console: bool,
) -> TerminalCapabilities {
    if accepted {
        return capabilities;
    }
    match (stdout_console, stderr_console) {
        (true, false) | (false, false) => capabilities,
        (false, true) => {
            TerminalCapabilities { stderr_color: false, cursor_control: false, ..capabilities }
        }
        (true, true) => TerminalCapabilities {
            stdout_color: false,
            stderr_color: false,
            cursor_control: false,
            ..capabilities
        },
    }
}

/// Sous Windows, une console sans `TERM` ne traite les séquences d'écran qu'une fois
/// `ENABLE_VIRTUAL_TERMINAL_PROCESSING` demandé ; Windows Terminal l'a déjà fait (il
/// positionne `WT_SESSION`). Fait une seule fois par processus ; `true` ailleurs.
///
/// La demande porte sur les deux flux d'un coup et échoue dès que l'un est redirigé
/// (`nemo x > sortie.txt`) : elle est donc toujours faite dès qu'un flux est une console,
/// et [`without_screen_sequences`] décide flux par flux de ce que le refus retire.
fn screen_sequences_supported() -> bool {
    #[cfg(windows)]
    {
        use std::sync::OnceLock;
        static SUPPORTED: OnceLock<bool> = OnceLock::new();
        *SUPPORTED.get_or_init(|| {
            if env::var_os("TERM").is_some() {
                return true;
            }
            anstyle_query::windows::enable_ansi_colors().unwrap_or(true)
                || env::var_os("WT_SESSION").is_some()
        })
    }
    #[cfg(not(windows))]
    {
        true
    }
}

/// Lit `TERM`, `NO_COLOR` et les terminaux du processus.
pub(crate) fn detect() -> TerminalCapabilities {
    let term = current_term();
    let no_color = env::var("NO_COLOR").ok();
    let capabilities = terminal_capabilities(
        term.as_deref(),
        no_color.as_deref(),
        io::stdin().is_terminal(),
        io::stdout().is_terminal(),
        io::stderr().is_terminal(),
    );
    let stdout_console = io::stdout().is_terminal();
    let stderr_console = io::stderr().is_terminal();
    if !stdout_console && !stderr_console {
        return capabilities;
    }
    without_screen_sequences(
        capabilities,
        screen_sequences_supported(),
        stdout_console,
        stderr_console,
    )
}

#[cfg(test)]
mod tests {
    use super::{is_dumb, no_color_requested, terminal_capabilities, without_screen_sequences};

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

    #[test]
    fn two_consoles_refusing_virtual_terminal_processing_lose_colors_and_cursor_control() {
        let got = without_screen_sequences(
            terminal_capabilities(Some("windows"), None, true, true, true),
            false,
            true,
            true,
        );
        assert!(!got.stdout_color && !got.stderr_color && !got.cursor_control);
        assert!(got.raw_keys, "la lecture touche par touche ne dépend pas des séquences");
    }

    #[test]
    fn a_redirected_stdout_only_strips_the_stderr_console() {
        let got = without_screen_sequences(
            terminal_capabilities(Some("windows"), None, true, false, true),
            false,
            false,
            true,
        );
        assert!(!got.stderr_color && !got.cursor_control);
    }

    #[test]
    fn a_redirected_stderr_keeps_the_stdout_console_the_request_activated() {
        let caps = terminal_capabilities(Some("windows"), None, true, true, false);
        let got = without_screen_sequences(caps, false, true, false);
        assert_eq!(got, caps);
        assert!(got.stdout_color);
    }

    #[test]
    fn an_accepted_request_changes_nothing() {
        let caps = terminal_capabilities(Some("windows"), None, true, true, true);
        assert_eq!(without_screen_sequences(caps, true, true, true), caps);
    }
}
