use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use super::*;

#[derive(Default)]
struct FakeSink {
    terminal: Mutex<Vec<String>>,
    system: Mutex<Vec<Notice>>,
    terminal_fails: bool,
}

impl Sink for FakeSink {
    fn write_terminal(&self, sequence: &str) -> std::io::Result<()> {
        if self.terminal_fails {
            return Err(std::io::Error::other("pas de terminal"));
        }
        self.terminal.lock().unwrap_or_else(PoisonError::into_inner).push(sequence.to_owned());
        Ok(())
    }

    fn show_system(&self, notice: &Notice) -> std::io::Result<()> {
        self.system.lock().unwrap_or_else(PoisonError::into_inner).push(notice.clone());
        Ok(())
    }
}

fn done() -> Notice {
    Notice::new(NoticeKind::TaskCompleted, "Nemo : digest run terminé", "Durée : 4 min 10 s")
}

#[test]
fn policy_respects_kind_duration_and_focus() {
    let policy = NotifyPolicy::default();
    let long = Some(Duration::from_secs(120));
    assert_eq!(policy.decide(NoticeKind::TaskCompleted, Focus::Unfocused, long), Ok(()));
    assert_eq!(policy.decide(NoticeKind::TaskCompleted, Focus::Unknown, long), Ok(()));
    assert_eq!(
        policy.decide(NoticeKind::TaskCompleted, Focus::Focused, long),
        Err(SkipReason::Focused)
    );
    assert_eq!(
        policy.decide(NoticeKind::TaskFailed, Focus::Unfocused, Some(Duration::from_secs(5))),
        Err(SkipReason::TooShort)
    );
    // La durée minimale ne concerne pas une question en attente.
    assert_eq!(policy.decide(NoticeKind::InputRequired, Focus::Unfocused, None), Ok(()));

    let strict = NotifyPolicy {
        when_focus_unknown: WhenFocusUnknown::Skip,
        kinds: [NoticeKind::TaskFailed].into_iter().collect(),
        ..NotifyPolicy::default()
    };
    assert_eq!(
        strict.decide(NoticeKind::TaskFailed, Focus::Unknown, long),
        Err(SkipReason::FocusUnknown)
    );
    assert_eq!(
        strict.decide(NoticeKind::TaskCompleted, Focus::Unfocused, long),
        Err(SkipReason::KindFiltered)
    );
    let off = NotifyPolicy { enabled: false, ..NotifyPolicy::default() };
    assert_eq!(
        off.decide(NoticeKind::TaskFailed, Focus::Unfocused, long),
        Err(SkipReason::Disabled)
    );
}

#[test]
fn focus_parser_handles_split_sequences_and_ignores_keystrokes() {
    let mut parser = focus::FocusParser::default();
    assert_eq!(parser.feed(b"abc\x1b[O"), Some(Focus::Unfocused));
    assert_eq!(parser.feed(b"\x1b"), None);
    assert_eq!(parser.feed(b"["), None);
    assert_eq!(parser.feed(b"I"), Some(Focus::Focused));
    assert_eq!(parser.feed(b"\x1b[A\x1b[Ozz\x1b[I"), Some(Focus::Focused), "le dernier gagne");
    assert_eq!(parser.feed(b"[I"), None, "sans ESC, ce n'est pas un rapport");
}

#[test]
fn notices_are_sanitized_and_bounded() {
    let notice =
        Notice::new(NoticeKind::InputRequired, "Titre\u{7}\u{1b}]0;piège", "x".repeat(500));
    assert!(!notice.title.chars().any(char::is_control));
    assert_eq!(notice.body.chars().count(), MAX_TEXT_CHARS);
    assert!(notice.body.ends_with('…'));
}

#[test]
fn terminal_sequences_follow_each_protocol() {
    let notice = Notice::new(NoticeKind::TaskFailed, "A;B", "C;D");
    assert_eq!(TerminalProtocol::Osc9.sequence(&notice), "\u{1b}]9;A;B — C;D\u{7}");
    assert_eq!(TerminalProtocol::Osc777.sequence(&notice), "\u{1b}]777;notify;A,B;C,D\u{7}");
    let kitty = TerminalProtocol::Osc99.sequence(&notice);
    assert!(kitty.contains("o=unfocused") && kitty.contains("p=title;A;B"));
}

#[test]
fn terminal_detection_uses_environment_markers() {
    let detect = |pairs: &[(&str, &str)]| {
        let env: HashMap<String, String> =
            pairs.iter().map(|(key, value)| ((*key).to_owned(), (*value).to_owned())).collect();
        TerminalProtocol::detect(|name| env.get(name).cloned())
    };
    assert_eq!(detect(&[("KITTY_WINDOW_ID", "1")]), Some(TerminalProtocol::Osc99));
    assert_eq!(detect(&[("TERM_PROGRAM", "iTerm.app")]), Some(TerminalProtocol::Osc9));
    assert_eq!(detect(&[("WT_SESSION", "x")]), Some(TerminalProtocol::Osc9));
    assert_eq!(detect(&[("VTE_VERSION", "7600")]), Some(TerminalProtocol::Osc777));
    assert_eq!(detect(&[("TERM", "foot")]), Some(TerminalProtocol::Osc777));
    assert_eq!(detect(&[("VTE_VERSION", "7600"), ("TMUX", "/tmp/s")]), None);
    assert_eq!(detect(&[("TERM", "xterm-256color")]), None);
    assert_eq!(detect(&[("TERM", "dumb"), ("VTE_VERSION", "7000")]), None);
    assert_eq!(detect(&[("TERM", "dumb"), ("KITTY_WINDOW_ID", "1")]), None);
    assert_eq!(
        detect(&[("TERM", "xterm-256color"), ("VTE_VERSION", "7000")]),
        Some(TerminalProtocol::Osc777)
    );
}

#[test]
fn notifier_prefers_the_terminal_then_falls_back_to_the_system() {
    let sink = Arc::new(FakeSink::default());
    let notifier =
        Notifier::new(NotifyPolicy::default(), Some(TerminalProtocol::Osc777), sink.clone());
    let long = Some(Duration::from_secs(60));
    assert_eq!(
        notifier.notify_with_focus(&done(), Focus::Unfocused, long),
        Delivery::Terminal(TerminalProtocol::Osc777)
    );
    assert_eq!(
        notifier.notify_with_focus(&done(), Focus::Focused, long),
        Delivery::Skipped(SkipReason::Focused)
    );

    let failing = Arc::new(FakeSink { terminal_fails: true, ..FakeSink::default() });
    let notifier =
        Notifier::new(NotifyPolicy::default(), Some(TerminalProtocol::Osc9), failing.clone());
    assert_eq!(notifier.notify_with_focus(&done(), Focus::Unknown, long), Delivery::System);
    assert_eq!(failing.system.lock().unwrap_or_else(PoisonError::into_inner).len(), 1);

    let terminal_only = Notifier::new(
        NotifyPolicy { backend: Backend::Terminal, ..NotifyPolicy::default() },
        None,
        Arc::new(FakeSink::default()),
    );
    assert_eq!(
        terminal_only.notify_with_focus(&done(), Focus::Unfocused, long),
        Delivery::Skipped(SkipReason::NoBackend)
    );
}

#[test]
fn input_reminder_fires_only_while_the_question_waits() {
    let sink = Arc::new(FakeSink::default());
    install(Notifier::new(
        NotifyPolicy { input_wait: Duration::from_millis(50), ..NotifyPolicy::default() },
        Some(TerminalProtocol::Osc9),
        sink.clone(),
    ));
    focus::set_current(Focus::Unfocused);
    let answered = awaiting_input("Réponse rapide ?");
    drop(answered);
    let waiting = awaiting_input("Valider le digest ?");
    std::thread::sleep(Duration::from_millis(400));
    drop(waiting);
    let sent = sink.terminal.lock().unwrap_or_else(PoisonError::into_inner).clone();
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert!(sent[0].contains("Valider le digest ?"));
    assert!(user_time() >= Duration::from_millis(350));

    // Questions imbriquées (un prompt qui en appelle un autre) : un seul rappel,
    // celui de la question externe, et un temps compté une fois.
    let before = user_time();
    let outer = awaiting_input("Choisir un fournisseur ?");
    let inner = awaiting_input("Fournisseur [1-6] >");
    std::thread::sleep(Duration::from_millis(400));
    drop(inner);
    drop(outer);
    let counted = user_time().saturating_sub(before);
    let sent = sink.terminal.lock().unwrap_or_else(PoisonError::into_inner).clone();
    assert_eq!(sent.len(), 2, "{sent:?}");
    assert!(sent[1].contains("Choisir un fournisseur ?"));
    assert!(counted >= Duration::from_millis(400) && counted < Duration::from_millis(790));

    // Deux fils qui attendent en même temps (prompt et question de Ctrl+C) :
    // le temps commun n'est compté qu'une fois.
    let before = user_time();
    let main_prompt = interaction();
    let other = std::thread::spawn(|| {
        let _confirm = interaction();
        std::thread::sleep(Duration::from_millis(300));
    });
    std::thread::sleep(Duration::from_millis(100));
    let _joined = other.join();
    drop(main_prompt);
    let counted = user_time().saturating_sub(before);
    assert!(counted >= Duration::from_millis(300) && counted < Duration::from_millis(590));
}

#[test]
fn system_command_escaping_keeps_quotes_literal() {
    assert_eq!(system::applescript_escape(r#"a "b" \c"#), r#"a \"b\" \\c"#);
}

#[test]
fn durations_are_human_readable() {
    assert_eq!(format_duration(Duration::from_secs(45)), "45 s");
    assert_eq!(format_duration(Duration::from_secs(250)), "4 min 10 s");
    assert_eq!(format_duration(Duration::from_secs(3_900)), "1 h 05 min");
}

#[cfg(unix)]
#[test]
fn the_system_command_is_prepared_before_it_is_launched() {
    use std::sync::atomic::{AtomicBool, Ordering};
    static PREPARED: AtomicBool = AtomicBool::new(false);
    fn prepare(command: &mut std::process::Command) {
        PREPARED.store(true, Ordering::SeqCst);
        // Aucun programme n'est trouvé : le test n'affiche rien.
        command.env("PATH", "/nonexistent");
    }
    let notice = Notice::new(NoticeKind::TaskCompleted, "titre", "corps");
    assert!(system::show(&notice, Some(prepare)).is_err());
    assert!(PREPARED.load(Ordering::SeqCst));
}
