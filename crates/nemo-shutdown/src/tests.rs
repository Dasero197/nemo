use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll, Wake, Waker};
use std::time::{Duration, Instant};

use super::*;

struct FakeUi {
    answer: bool,
    asked: AtomicUsize,
    notices: Mutex<Vec<ShutdownNotice>>,
}

impl FakeUi {
    fn new(answer: bool) -> Self {
        Self { answer, asked: AtomicUsize::new(0), notices: Mutex::new(Vec::new()) }
    }

    fn notices(&self) -> Vec<ShutdownNotice> {
        self.notices.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }
}

impl ShutdownUi for FakeUi {
    fn confirm_exit(&self, _in_progress: &ExitRequest) -> bool {
        self.asked.fetch_add(1, Ordering::SeqCst);
        self.answer
    }

    fn report(&self, notice: &ShutdownNotice) {
        self.notices.lock().unwrap_or_else(PoisonError::into_inner).push(notice.clone());
    }
}

fn policy() -> ShutdownPolicy {
    ShutdownPolicy {
        confirm_interrupt: true,
        protection_timeout: Duration::from_secs(5),
        activity_grace: Duration::from_millis(300),
    }
}

#[test]
fn guards_register_and_release_their_labels() {
    let controller = Controller::new();
    let protection = controller.protect("écriture");
    let activity = controller.activity("digest");
    assert_eq!(
        controller.in_progress(),
        ExitRequest {
            protections: vec!["écriture".to_owned()],
            activities: vec!["digest".to_owned()]
        }
    );
    drop(protection);
    drop(activity);
    assert!(controller.in_progress().is_empty());
}

#[test]
fn interrupt_with_nothing_in_progress_exits_without_asking() {
    let controller = Controller::new();
    let ui = FakeUi::new(false);
    assert_eq!(controller.handle(Signal::Interrupt, &policy(), &ui), Decision::Exit(130));
    assert_eq!(ui.asked.load(Ordering::SeqCst), 0);
    assert!(!controller.is_requested());
}

#[test]
fn declined_confirmation_keeps_working_and_resets_the_interrupt_count() {
    let controller = Controller::new();
    let _activity = controller.activity("digest");
    let ui = FakeUi::new(false);
    assert_eq!(controller.on_signal(Signal::Interrupt), Immediate::Forward);
    assert_eq!(controller.handle(Signal::Interrupt, &policy(), &ui), Decision::Continue);
    assert!(!controller.is_requested());
    assert_eq!(ui.notices(), vec![ShutdownNotice::Declined]);
    // Après un refus, un nouveau Ctrl+C redemande au lieu de forcer.
    assert_eq!(controller.on_signal(Signal::Interrupt), Immediate::Forward);
}

#[test]
fn confirmed_interrupt_requests_stop_and_waits_for_the_protection() {
    let controller = Controller::new();
    let protection = controller.protect("commit");
    let token = controller.token();
    let notified = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&notified);
    let _subscription = token.on_request(move || flag.store(true, Ordering::SeqCst));
    let ui = FakeUi::new(true);

    let releaser = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(150));
        drop(protection);
    });
    let started = Instant::now();
    assert_eq!(controller.handle(Signal::Interrupt, &policy(), &ui), Decision::Exit(130));
    assert!(started.elapsed() >= Duration::from_millis(100), "l'arrêt doit attendre la protection");
    assert!(releaser.join().is_ok());
    assert!(token.is_requested());
    assert!(notified.load(Ordering::SeqCst));
    let notices = ui.notices();
    assert!(matches!(notices.first(), Some(ShutdownNotice::Stopping { .. })));
    assert_eq!(notices.last(), Some(&ShutdownNotice::Exiting { code: 130 }));
    assert!(!notices.iter().any(|notice| matches!(notice, ShutdownNotice::TimedOut { .. })));
}

#[test]
fn terminate_never_asks_and_abandons_a_slow_activity_after_the_grace_period() {
    let controller = Controller::new();
    let _activity = controller.activity("transcription");
    let ui = FakeUi::new(false);
    let started = Instant::now();
    assert_eq!(controller.handle(Signal::Terminate, &policy(), &ui), Decision::Exit(143));
    assert_eq!(ui.asked.load(Ordering::SeqCst), 0);
    assert!(started.elapsed() >= Duration::from_millis(250));
    assert!(ui.notices().iter().any(|notice| matches!(
        notice,
        ShutdownNotice::TimedOut { in_progress } if in_progress.activities == ["transcription"]
    )));
}

#[test]
fn non_interactive_policy_stops_without_confirmation() {
    let controller = Controller::new();
    let _activity = controller.activity("digest");
    let ui = FakeUi::new(false);
    let policy = ShutdownPolicy { confirm_interrupt: false, ..policy() };
    assert_eq!(controller.handle(Signal::Hangup, &policy, &ui), Decision::Exit(129));
    assert_eq!(ui.asked.load(Ordering::SeqCst), 0);
}

#[test]
fn second_interrupt_forces_only_while_confirming_or_draining() {
    let controller = Controller::new();
    let _activity = controller.activity("digest");
    assert_eq!(controller.on_signal(Signal::Interrupt), Immediate::Forward);
    assert_eq!(controller.on_signal(Signal::Interrupt), Immediate::Forward, "phase inactive");

    // Pendant la confirmation, le second Ctrl+C force l'arrêt.
    struct Reentrant(Arc<Controller>, Mutex<Option<Immediate>>);
    impl ShutdownUi for Reentrant {
        fn confirm_exit(&self, _in_progress: &ExitRequest) -> bool {
            *self.1.lock().unwrap_or_else(PoisonError::into_inner) =
                Some(self.0.on_signal(Signal::Interrupt));
            false
        }
        fn report(&self, _notice: &ShutdownNotice) {}
    }
    let fresh = Controller::new();
    let _work = fresh.activity("digest");
    let ui = Reentrant(Arc::clone(&fresh), Mutex::new(None));
    assert_eq!(fresh.on_signal(Signal::Interrupt), Immediate::Forward);
    assert_eq!(fresh.handle(Signal::Interrupt, &policy(), &ui), Decision::Continue);
    assert_eq!(*ui.1.lock().unwrap_or_else(PoisonError::into_inner), Some(Immediate::Force(130)));
}

#[test]
fn a_second_interrupt_during_the_drain_forces_the_exit_and_a_first_one_does_not() {
    let controller = Controller::new();
    let protection = controller.protect("commit");
    let slow = ShutdownPolicy {
        confirm_interrupt: false,
        protection_timeout: Duration::from_secs(30),
        activity_grace: Duration::from_secs(30),
    };
    // Le premier Ctrl+C est transmis au superviseur, qui entre dans l'attente.
    assert_eq!(controller.on_signal(Signal::Interrupt), Immediate::Forward);
    let supervisor = {
        let controller = Arc::clone(&controller);
        std::thread::spawn(move || controller.handle(Signal::Interrupt, &slow, &FakeUi::new(false)))
    };
    let deadline = Instant::now() + Duration::from_secs(10);
    while !controller.is_requested() {
        assert!(Instant::now() < deadline, "le superviseur n'est pas entré dans l'attente");
        std::thread::sleep(Duration::from_millis(5));
    }
    std::thread::sleep(Duration::from_millis(50));
    assert!(!supervisor.is_finished(), "un seul Ctrl+C n'abandonne pas la protection");
    // Le second Ctrl+C pendant l'attente force la sortie, sans attendre la protection.
    assert_eq!(controller.on_signal(Signal::Interrupt), Immediate::Force(130));
    drop(protection);
    assert_eq!(supervisor.join().ok(), Some(Decision::Exit(130)));
}

#[test]
fn subscriptions_are_removed_when_dropped_and_late_ones_fire_immediately() {
    let controller = Controller::new();
    let token = controller.token();
    let calls = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&calls);
    let subscription = token.on_request(move || {
        counter.fetch_add(1, Ordering::SeqCst);
    });
    drop(subscription);
    controller.request();
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    let counter = Arc::clone(&calls);
    let _late = token.on_request(move || {
        counter.fetch_add(1, Ordering::SeqCst);
    });
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[test]
fn requested_future_completes_after_the_request() {
    struct Flag(AtomicBool);
    impl Wake for Flag {
        fn wake(self: Arc<Self>) {
            self.0.store(true, Ordering::SeqCst);
        }
    }
    let controller = Controller::new();
    let flag = Arc::new(Flag(AtomicBool::new(false)));
    let waker = Waker::from(Arc::clone(&flag));
    let mut context = Context::from_waker(&waker);
    let mut future = Box::pin(controller.token().requested());
    assert_eq!(future.as_mut().poll(&mut context), Poll::Pending);
    controller.request();
    assert!(flag.0.load(Ordering::SeqCst), "la demande d'arrêt doit réveiller la future");
    assert_eq!(future.as_mut().poll(&mut context), Poll::Ready(()));
}

#[test]
fn global_helpers_protect_blocks_and_futures() {
    let value = protected("bloc", || {
        assert!(global().in_progress().protections.contains(&"bloc".to_owned()));
        7
    });
    assert_eq!(value, 7);
    assert!(!global().in_progress().protections.contains(&"bloc".to_owned()));

    let mut future = Box::pin(protected_async("future", async { 3 }));
    let waker = Waker::noop();
    let mut context = Context::from_waker(waker);
    assert_eq!(future.as_mut().poll(&mut context), Poll::Ready(3));
}

#[test]
fn graceful_activity_stops_on_interrupt_without_asking() {
    let controller = Controller::new();
    let capture = controller.graceful_activity("capture audio");
    let token = controller.token();
    let releaser = std::thread::spawn(move || {
        while !token.is_requested() {
            std::thread::sleep(Duration::from_millis(5));
        }
        drop(capture);
    });
    let ui = FakeUi::new(false);
    assert_eq!(controller.handle(Signal::Interrupt, &policy(), &ui), Decision::Exit(130));
    assert_eq!(ui.asked.load(Ordering::SeqCst), 0, "aucune question pour une activité gracieuse");
    assert!(releaser.join().is_ok());
    assert!(!ui.notices().iter().any(|notice| matches!(notice, ShutdownNotice::TimedOut { .. })));
}

#[test]
fn a_confirming_activity_still_asks_next_to_a_graceful_one() {
    let controller = Controller::new();
    let _capture = controller.graceful_activity("capture audio");
    let _digest = controller.activity("digest");
    let ui = FakeUi::new(false);
    assert_eq!(controller.handle(Signal::Interrupt, &policy(), &ui), Decision::Continue);
    assert_eq!(ui.asked.load(Ordering::SeqCst), 1);
}

#[cfg(unix)]
#[test]
fn supervised_child_counts_as_activity_and_its_group_is_terminated()
-> Result<(), Box<dyn std::error::Error>> {
    use std::process::{Command, Stdio};

    let controller = Controller::new();
    // `sh` lance un petit-enfant : tout le groupe doit disparaître.
    let mut command = Command::new("sh");
    command.args(["-c", "sleep 30 & wait"]).stdin(Stdio::null());
    process::isolate(&mut command);
    let mut child = command.spawn()?;
    let guard = controller.supervise("worker de test", &child);
    assert_eq!(controller.in_progress().activities, ["worker de test"]);

    let started = Instant::now();
    controller.terminate_children();
    let status = child.wait()?;
    assert!(!status.success());
    assert!(started.elapsed() < Duration::from_secs(5));

    drop(guard);
    assert!(controller.in_progress().is_empty());
    Ok(())
}

#[cfg(unix)]
fn shell(script: &str) -> std::process::Command {
    let mut command = std::process::Command::new("sh");
    command.args(["-c", script]).stdin(std::process::Stdio::null());
    command
}

#[cfg(unix)]
#[test]
fn foreground_child_outcomes_follow_the_exit_status() -> Result<(), Box<dyn std::error::Error>> {
    use process::ChildOutcome;
    let controller = Controller::new();
    assert_eq!(controller.foreground_child("ok", &mut shell("exit 0"))?, ChildOutcome::Success);
    assert_eq!(
        controller.foreground_child("échec", &mut shell("exit 3"))?,
        ChildOutcome::Failed(3)
    );
    // Tué par SIGINT, ou sorti avec le code 130 : interrompu.
    assert_eq!(
        controller.foreground_child("ctrl-c", &mut shell("kill -INT $$"))?,
        ChildOutcome::Interrupted
    );
    assert_eq!(
        controller.foreground_child("130", &mut shell("exit 130"))?,
        ChildOutcome::Interrupted
    );
    assert!(controller.in_progress().is_empty());
    Ok(())
}

/// Ctrl+C pendant un enfant au premier plan : Nemo ne réagit pas (ni question,
/// ni sortie) et l'enfant, qui l'a reçu du terminal, décide. S'il intercepte le
/// signal et sort avec un autre code, l'issue reste une interruption.
#[cfg(unix)]
#[test]
fn ctrl_c_during_a_foreground_child_is_left_to_the_child() -> Result<(), Box<dyn std::error::Error>>
{
    use process::ChildOutcome;
    let controller = Controller::new();
    let signals = Arc::clone(&controller);
    let observer = std::thread::spawn(move || {
        // Attend que l'enfant soit au premier plan, puis simule Ctrl+C.
        let started = Instant::now();
        while signals.in_progress().is_empty() && started.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(5));
        }
        signals.on_signal(Signal::Interrupt)
    });
    let outcome = controller.foreground_child("installateur", &mut shell("sleep 0.3; exit 1"))?;
    let immediate = observer.join().map_err(|_| "observateur interrompu")?;
    assert_eq!(immediate, Immediate::Ignore);
    assert_eq!(outcome, ChildOutcome::Interrupted);
    // Sans enfant au premier plan, Ctrl+C reprend son traitement habituel.
    assert_eq!(controller.on_signal(Signal::Interrupt), Immediate::Forward);
    Ok(())
}

/// Une demande d'arrêt (SIGTERM, fermeture du terminal) est transmise à l'enfant,
/// et plus rien n'est lancé ensuite.
#[cfg(unix)]
#[test]
fn a_shutdown_request_is_forwarded_to_the_foreground_child()
-> Result<(), Box<dyn std::error::Error>> {
    use process::ChildOutcome;
    let controller = Controller::new();
    let requester = Arc::clone(&controller);
    let request = std::thread::spawn(move || {
        let started = Instant::now();
        while requester.in_progress().is_empty() && started.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(5));
        }
        requester.request();
    });
    let started = Instant::now();
    let outcome = controller.foreground_child("long", &mut shell("exec sleep 30"))?;
    request.join().map_err(|_| "demandeur interrompu")?;
    assert_eq!(outcome, ChildOutcome::Interrupted);
    assert!(started.elapsed() < Duration::from_secs(10), "SIGTERM non transmis");
    assert_eq!(
        controller.foreground_child("suivant", &mut shell("exit 0"))?,
        ChildOutcome::Interrupted
    );
    Ok(())
}

#[test]
fn an_interruption_is_found_through_its_causes() {
    #[derive(Debug, thiserror::Error)]
    #[error("téléchargement")]
    struct Wrapper(#[source] Interrupted);
    assert!(Interrupted::is_cause_of(&Wrapper(Interrupted)));
    assert!(!Interrupted::is_cause_of(&ShutdownError::AlreadyInstalled));
    assert_eq!(Interrupted::EXIT_CODE, 130);
}

#[test]
fn resume_advice_is_reported_once_then_forgotten() {
    let _ = take_resume_advice_given();
    assert!(!take_resume_advice_given());
    note_resume_advice_given();
    assert!(take_resume_advice_given());
    assert!(!take_resume_advice_given());
}
