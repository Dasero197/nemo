//! Notifications affichées par le terminal lui-même (séquences OSC).
//!
//! C'est le meilleur canal quand il existe : le terminal sait quel onglet a émis
//! la séquence, et un clic y ramène.

use crate::Notice;

/// Séquence de notification comprise par le terminal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerminalProtocol {
    /// `OSC 9 ; texte` : iTerm2, WezTerm, Windows Terminal, Ghostty.
    Osc9,
    /// `OSC 777 ; notify ; titre ; corps` : VTE (GNOME Terminal, Ptyxis), foot,
    /// WezTerm, Ghostty.
    Osc777,
    /// `OSC 99` (protocole kitty), affichée seulement si la fenêtre n'a pas le focus.
    Osc99,
}

impl TerminalProtocol {
    /// Reconnaît le terminal à ses variables d'environnement. `None` : terminal
    /// sans notification connue (Konsole, Alacritty, xterm…), ou multiplexeur
    /// (tmux, screen) qui ne relaie pas ces séquences sans configuration.
    /// `TERM=dumb` annonce un terminal qui n'interprète aucune séquence : même si
    /// une variable de terminal graphique traîne dans l'environnement, rien n'est
    /// envoyé. Un `TERM` absent ou vide ne change rien (certains terminaux lancés
    /// depuis le bureau ne le posent pas).
    pub fn detect(env: impl Fn(&str) -> Option<String>) -> Option<Self> {
        let set = |name: &str| env(name).is_some_and(|value| !value.is_empty());
        if set("TMUX")
            || env("TERM").is_some_and(|term| term.starts_with("screen") || term == "dumb")
        {
            return None;
        }
        if set("KITTY_WINDOW_ID") {
            return Some(Self::Osc99);
        }
        let program = env("TERM_PROGRAM").unwrap_or_default();
        match program.as_str() {
            "iTerm.app" | "WezTerm" => return Some(Self::Osc9),
            "ghostty" => return Some(Self::Osc777),
            _ => {}
        }
        if set("WT_SESSION") {
            return Some(Self::Osc9);
        }
        if set("VTE_VERSION") || env("TERM").is_some_and(|term| term.starts_with("foot")) {
            return Some(Self::Osc777);
        }
        None
    }

    /// Nom court pour les diagnostics.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Osc9 => "osc9",
            Self::Osc777 => "osc777",
            Self::Osc99 => "osc99",
        }
    }

    /// Séquence complète pour `notice`. Titre et corps sont déjà assainis
    /// (aucun caractère de contrôle) ; `;` est remplacé là où il sépare les champs.
    #[must_use]
    pub fn sequence(self, notice: &Notice) -> String {
        const ESC: char = '\u{1b}';
        const BEL: char = '\u{7}';
        match self {
            Self::Osc9 => format!("{ESC}]9;{} — {}{BEL}", notice.title, notice.body),
            Self::Osc777 => format!(
                "{ESC}]777;notify;{};{}{BEL}",
                notice.title.replace(';', ","),
                notice.body.replace(';', ",")
            ),
            // i=identifiant commun, d=0 : le titre attend son corps ; o=unfocused :
            // kitty n'affiche rien si la fenêtre a déjà le focus.
            Self::Osc99 => format!(
                "{ESC}]99;i=nemo:d=0:o=unfocused:p=title;{}{ESC}\\{ESC}]99;i=nemo:d=1:o=unfocused:p=body;{}{ESC}\\",
                notice.title, notice.body
            ),
        }
    }
}
