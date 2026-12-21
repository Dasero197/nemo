use std::collections::BTreeSet;

use chrono::{DateTime, Duration, Utc};

use crate::{
    FirstRunOffer, GuideBlock, LaunchContext, OnboardingState, OnboardingStatus, OnboardingStep,
    first_run_offer, guide_pages,
};

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn now() -> DateTime<Utc> {
    DateTime::UNIX_EPOCH + Duration::days(20_807) + Duration::hours(10)
}

fn launch(command: &str) -> LaunchContext<'_> {
    LaunchContext {
        terminal: true,
        automated: false,
        assume_yes: false,
        onboarding_running: false,
        command,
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
    let mut state = OnboardingState::default();
    state.complete_step(OnboardingStep::Ai);
    state.downloads = downloads();

    let loaded = OnboardingState::parse(&state.to_toml()?)?;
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
fn an_unknown_state_file_is_rejected() {
    assert!(
        OnboardingState::parse("schema_version = 1\nstatus = \"completed\"\nsurprise = 1\n")
            .is_err()
    );
    assert!(OnboardingState::parse("schema_version = 9\n").is_err());
}

#[test]
fn the_schema_version_is_read_without_the_rest_of_the_file() {
    // Un fichier plus récent a des champs inconnus : seul l'en-tête compte.
    let newer = "schema_version = 9\nstatus = \"completed\"\nsurprise = 1\n";
    assert_eq!(OnboardingState::parse_schema_version(newer), Some(9));
    assert_eq!(OnboardingState::parse_schema_version("schema_version = 1\n"), Some(1));
    assert_eq!(OnboardingState::parse_schema_version("pas du toml ["), None);
    assert_eq!(OnboardingState::parse_schema_version("status = \"completed\"\n"), None);
    assert_eq!(OnboardingState::parse_schema_version("schema_version = \"neuf\"\n"), None);
}

#[test]
fn a_parse_error_fits_on_one_line() {
    let broken = "schema_version = 1\nstatus = \"completed\"\nsurprise = 1\n";
    let Err(error) = OnboardingState::parse(broken) else {
        panic!("un champ inconnu doit être refusé");
    };
    let text = error.to_string();
    assert!(!text.contains('\n'), "{text:?}");
    assert_eq!(text.matches("illisible").count(), 1, "{text:?}");
    let Err(syntax) = OnboardingState::parse("schema_version = [\n\n") else {
        panic!("une syntaxe cassée doit être refusée");
    };
    assert!(!syntax.to_string().contains('\n'), "{syntax}");
}

#[test]
fn the_offer_is_made_in_a_terminal_until_the_onboarding_has_run() {
    // Pas d'état : l'accueil n'a jamais tourné, que Nemo soit neuf ou déjà configuré.
    assert_eq!(first_run_offer(None, &launch("today")), FirstRunOffer::Offer);

    let piped = LaunchContext { terminal: false, ..launch("today") };
    assert_eq!(first_run_offer(None, &piped), FirstRunOffer::Skip);

    let automated = LaunchContext { automated: true, ..launch("today") };
    assert_eq!(first_run_offer(None, &automated), FirstRunOffer::Skip);

    // `--yes` : l'accord est donné d'avance, la commande part sans question.
    let yes = LaunchContext { assume_yes: true, ..launch("today") };
    assert_eq!(first_run_offer(None, &yes), FirstRunOffer::Skip);

    for quiet in ["setup", "init", "onboarding", "guide", "doctor", "discover", "upgrade", "help"] {
        assert_eq!(first_run_offer(None, &launch(quiet)), FirstRunOffer::Skip, "{quiet}");
    }
}

/// Le délai de « Plus tard » est celui qu'on passe, pas une durée fixe du crate.
#[test]
fn later_waits_exactly_the_delay_it_is_given() {
    for hours in [2, 72] {
        let mut state = OnboardingState::default();
        state.postpone(now(), Duration::hours(hours));
        assert_eq!(state.postponed_until, Some(now() + Duration::hours(hours)));
        let before = LaunchContext { now: now() + Duration::hours(hours - 1), ..launch("today") };
        let after = LaunchContext { now: now() + Duration::hours(hours + 1), ..launch("today") };
        assert_eq!(first_run_offer(Some(&state), &before), FirstRunOffer::Skip);
        assert_eq!(first_run_offer(Some(&state), &after), FirstRunOffer::Offer);
    }
}

#[test]
fn later_waits_a_day_and_never_stops_for_good() {
    let mut state = OnboardingState::default();
    state.postpone(now(), Duration::hours(24));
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
    state.postpone(now(), Duration::hours(24));
    let tomorrow = LaunchContext { now: now() + Duration::hours(25), ..launch("today") };
    assert_eq!(state.resume_step(), Some(OnboardingStep::Ai));
    assert_eq!(first_run_offer(Some(&state), &tomorrow), FirstRunOffer::Resume(OnboardingStep::Ai));
    assert_eq!(state.downloads.len(), 1);
}

#[test]
fn dismissing_a_resume_offer_keeps_the_progress() -> TestResult {
    let mut state = OnboardingState::default();
    state.complete_step(OnboardingStep::Guide);
    state.complete_step(OnboardingStep::Vault);
    state.downloads.push(vec!["deps".to_owned(), "tools".to_owned()]);
    state.dismiss();
    assert_eq!(state.resume_step(), Some(OnboardingStep::Ai));
    assert_eq!(state.downloads.len(), 1);
    let tomorrow = LaunchContext { now: now() + Duration::hours(25), ..launch("today") };
    assert_eq!(first_run_offer(Some(&state), &launch("today")), FirstRunOffer::Skip);
    assert_eq!(first_run_offer(Some(&state), &tomorrow), FirstRunOffer::Skip);
    let text = state.to_toml()?;
    let back = OnboardingState::parse(&text)?;
    assert_eq!(back, state);
    assert_eq!(back.resume_step(), Some(OnboardingStep::Ai));
    Ok(())
}

#[test]
fn dismissing_a_fresh_offer_resumes_nowhere() {
    let mut state = OnboardingState::default();
    state.dismiss();
    assert_eq!(state.resume_step(), None);
}

#[test]
fn assuming_yes_skips_every_state_including_a_resume() {
    let yes = LaunchContext { assume_yes: true, ..launch("today") };
    let mut interrupted = OnboardingState::default();
    interrupted.complete_step(OnboardingStep::Guide);
    assert!(matches!(
        first_run_offer(Some(&interrupted), &launch("today")),
        FirstRunOffer::Resume(_)
    ));
    assert_eq!(first_run_offer(Some(&interrupted), &yes), FirstRunOffer::Skip);

    let mut postponed = OnboardingState::default();
    postponed.postpone(now(), Duration::hours(24));
    let later = LaunchContext { now: now() + Duration::days(30), ..yes.clone() };
    assert_eq!(first_run_offer(Some(&postponed), &later), FirstRunOffer::Skip);
}

#[test]
fn an_onboarding_running_elsewhere_skips_the_offer_whatever_the_state_says() {
    let running = LaunchContext { onboarding_running: true, ..launch("today") };
    let in_progress = OnboardingState {
        status: OnboardingStatus::InProgress,
        step: Some(OnboardingStep::Ai),
        ..OnboardingState::default()
    };
    let mut expired = OnboardingState::default();
    expired.postpone(now() - Duration::hours(48), Duration::hours(24));
    // Sans le verrou, ces états proposent l'accueil ou sa reprise.
    for state in [None, Some(&in_progress), Some(&expired)] {
        assert_ne!(first_run_offer(state, &launch("today")), FirstRunOffer::Skip);
        assert_eq!(first_run_offer(state, &running), FirstRunOffer::Skip);
    }
}

#[test]
fn the_welcome_page_says_what_leaves_the_computer() {
    let pages = guide_pages();
    let welcome = pages.iter().find(|page| page.id == "bienvenue");
    assert!(welcome.is_some(), "page d'accueil absente");
    let welcome = welcome.map(|page| page.blocks.as_slice()).unwrap_or_default();
    let text: String = welcome
        .iter()
        .filter_map(|block| match block {
            GuideBlock::Paragraph(text) => Some(*text),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join(" ");
    for needle in [
        "le texte de tes sources",
        "l'audio",
        "nemo ingest add --upload --upload-tunnel",
        "Cloudflare",
        "nouvelle version",
        "update.check false",
    ] {
        assert!(text.contains(needle), "l'accueil ne dit pas : {needle}");
    }
    assert!(!text.contains("Tout reste"));
    assert!(!text.contains("Seules les fonctions"));
}
