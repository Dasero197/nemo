use std::collections::BTreeSet;

use chrono::{DateTime, Duration, Utc};

use crate::{
    FirstRunOffer, GuideBlock, LaunchContext, OnboardingState, OnboardingStatus, OnboardingStep,
    Shell, first_run_offer, guide_pages, quote_argument, render_final_command,
};

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn now() -> DateTime<Utc> {
    DateTime::UNIX_EPOCH + Duration::days(20_807) + Duration::hours(10)
}

fn launch(command: &str) -> LaunchContext<'_> {
    LaunchContext {
        terminal: true,
        automated: false,
        command,
        already_configured: false,
        now: now(),
    }
}

fn downloads() -> Vec<Vec<String>> {
    vec![
        vec!["deps", "tools", "install", "--needed", "--yes"],
        vec!["deps", "asr-models", "download", "large-v3", "--engine", "whisper-cpp", "--yes"],
    ]
    .into_iter()
    .map(|command| command.into_iter().map(str::to_owned).collect())
    .collect()
}

#[test]
fn guide_pages_are_short_and_have_unique_ids() {
    let pages = guide_pages();
    assert!(pages.len() >= 5);
    let ids: BTreeSet<_> = pages.iter().map(|page| page.id).collect();
    assert_eq!(ids.len(), pages.len());
    for page in &pages {
        assert!(!page.title.is_empty());
        assert!(!page.blocks.is_empty() && page.blocks.len() <= 4, "page {}", page.id);
        for block in &page.blocks {
            if let GuideBlock::Commands(commands) = block {
                assert!(commands.iter().all(|(command, _)| command.starts_with("nemo ")));
            }
        }
    }
    assert_eq!(pages.last().map(|page| page.id), Some("aide"));
}

#[test]
fn steps_follow_the_guide_then_setup_then_downloads() {
    assert_eq!(OnboardingStep::ALL.first(), Some(&OnboardingStep::Guide));
    assert_eq!(OnboardingStep::ALL.last(), Some(&OnboardingStep::Downloads));
    assert_eq!(OnboardingStep::Guide.next(), Some(OnboardingStep::Vault));
    assert_eq!(OnboardingStep::Downloads.next(), None);
    assert_eq!(OnboardingStep::Vault.number(), 2);
    for pair in OnboardingStep::SETUP.windows(2) {
        assert_eq!(pair[0].next(), Some(pair[1]));
    }
}

#[test]
fn the_state_survives_a_round_trip_and_resumes_at_the_next_step() -> TestResult {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("nemo").join(crate::ONBOARDING_STATE_FILE);
    assert_eq!(OnboardingState::load(&path)?, None);

    let mut state = OnboardingState::default();
    state.complete_step(OnboardingStep::Ai);
    state.downloads = downloads();
    state.save(&path)?;

    let loaded = OnboardingState::load(&path)?.ok_or("état absent")?;
    assert_eq!(loaded, state);
    assert_eq!(loaded.status, OnboardingStatus::InProgress);
    assert_eq!(loaded.step, Some(OnboardingStep::Transcription));
    assert_eq!(
        first_run_offer(Some(&loaded), &launch("today")),
        FirstRunOffer::Resume(OnboardingStep::Transcription)
    );

    state.complete_step(OnboardingStep::Downloads);
    assert_eq!(state.status, OnboardingStatus::Completed);
    assert_eq!(state.step, None);
    Ok(())
}

#[test]
fn an_unknown_state_file_is_rejected() -> TestResult {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join(crate::ONBOARDING_STATE_FILE);
    std::fs::write(&path, "schema_version = 1\nstatus = \"completed\"\nsurprise = 1\n")?;
    assert!(OnboardingState::load(&path).is_err());
    std::fs::write(&path, "schema_version = 9\n")?;
    assert!(OnboardingState::load(&path).is_err());
    Ok(())
}

#[test]
fn the_offer_is_made_only_to_a_new_user_in_a_terminal() {
    assert_eq!(first_run_offer(None, &launch("today")), FirstRunOffer::Offer);

    let configured = LaunchContext { already_configured: true, ..launch("today") };
    assert_eq!(first_run_offer(None, &configured), FirstRunOffer::Skip);

    let piped = LaunchContext { terminal: false, ..launch("today") };
    assert_eq!(first_run_offer(None, &piped), FirstRunOffer::Skip);

    let automated = LaunchContext { automated: true, ..launch("today") };
    assert_eq!(first_run_offer(None, &automated), FirstRunOffer::Skip);

    for quiet in ["setup", "onboarding", "guide", "doctor", "discover", "help"] {
        assert_eq!(first_run_offer(None, &launch(quiet)), FirstRunOffer::Skip, "{quiet}");
    }
}

#[test]
fn later_waits_a_day_and_never_stops_for_good() {
    let mut state = OnboardingState::default();
    state.postpone(now());
    assert_eq!(first_run_offer(Some(&state), &launch("today")), FirstRunOffer::Skip);
    let tomorrow = LaunchContext { now: now() + Duration::hours(25), ..launch("today") };
    assert_eq!(first_run_offer(Some(&state), &tomorrow), FirstRunOffer::Offer);

    state.dismiss();
    assert_eq!(first_run_offer(Some(&state), &tomorrow), FirstRunOffer::Skip);

    let mut done = OnboardingState::default();
    done.finish();
    assert_eq!(first_run_offer(Some(&done), &launch("today")), FirstRunOffer::Skip);
}

#[test]
fn later_on_an_interrupted_onboarding_keeps_its_step() {
    let mut state = OnboardingState::default();
    state.complete_step(OnboardingStep::Guide);
    state.complete_step(OnboardingStep::Vault);
    state.downloads.push(vec!["deps".to_owned(), "tools".to_owned()]);
    state.postpone(now());
    let tomorrow = LaunchContext { now: now() + Duration::hours(25), ..launch("today") };
    assert_eq!(state.resume_step(), Some(OnboardingStep::Ai));
    assert_eq!(first_run_offer(Some(&state), &tomorrow), FirstRunOffer::Resume(OnboardingStep::Ai));
    // L'accueil interrompu a créé le vault : il reste proposé.
    let configured = LaunchContext { already_configured: true, ..tomorrow };
    assert_eq!(
        first_run_offer(Some(&state), &configured),
        FirstRunOffer::Resume(OnboardingStep::Ai)
    );
    assert_eq!(state.downloads.len(), 1);
}

#[test]
fn a_configuration_made_by_hand_after_later_ends_the_offer() {
    let mut state = OnboardingState::default();
    state.postpone(now());
    assert!(state.never_started());
    let tomorrow = LaunchContext {
        now: now() + Duration::hours(25),
        already_configured: true,
        ..launch("today")
    };
    assert_eq!(first_run_offer(Some(&state), &tomorrow), FirstRunOffer::Skip);
}

#[test]
fn the_final_command_chains_downloads_then_always_runs_doctor() {
    let downloads = downloads();
    assert_eq!(
        render_final_command(&downloads, Shell::Posix),
        "nemo deps tools install --needed --yes && nemo deps asr-models download large-v3 --engine whisper-cpp --yes; nemo doctor"
    );
    assert_eq!(
        render_final_command(&downloads, Shell::Cmd),
        "nemo deps tools install --needed --yes && nemo deps asr-models download large-v3 --engine whisper-cpp --yes & nemo doctor"
    );
    let powershell = render_final_command(&downloads, Shell::PowerShell);
    assert_eq!(
        powershell,
        "nemo deps tools install --needed --yes; if ($?) { nemo deps asr-models download large-v3 --engine whisper-cpp --yes }; nemo doctor"
    );
    assert!(!powershell.contains("&&"));
    assert_eq!(render_final_command(&[], Shell::PowerShell), "nemo doctor");
}

#[test]
fn the_final_command_quotes_arguments_for_each_shell() {
    let downloads = vec![vec!["deps".to_owned(), "it's here".to_owned()]];
    assert_eq!(
        render_final_command(&downloads, Shell::Posix),
        "nemo deps 'it'\\''s here'; nemo doctor"
    );
    assert_eq!(
        render_final_command(&downloads, Shell::PowerShell),
        "nemo deps 'it''s here'; nemo doctor"
    );
    assert_eq!(
        render_final_command(&downloads, Shell::Cmd),
        "nemo deps \"it's here\" & nemo doctor"
    );
    assert_eq!(Shell::detect(true), Shell::PowerShell);
    assert_eq!(Shell::detect(false), Shell::Posix);
}

#[test]
fn arguments_the_shell_would_interpret_are_quoted() {
    for shell in Shell::ALL {
        assert_eq!(quote_argument("gemini-2.5-flash", shell), "gemini-2.5-flash");
        assert_ne!(quote_argument("cours $X", shell), "cours $X");
        assert_ne!(quote_argument("`date`", shell), "`date`");
        assert_ne!(quote_argument("", shell), "");
    }
    assert_eq!(quote_argument("a,b", Shell::Posix), "a,b");
    assert_eq!(quote_argument("a,b", Shell::PowerShell), "'a,b'");
    assert_eq!(quote_argument("@profil", Shell::PowerShell), "'@profil'");
    assert_eq!(quote_argument("c++", Shell::PowerShell), "'c++'");
    assert_eq!(quote_argument("$HOME", Shell::Posix), "'$HOME'");
    assert_eq!(quote_argument("$HOME", Shell::PowerShell), "'$HOME'");
}
