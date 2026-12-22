//! Sélection groupée du contexte, taxonomie (alias, relations, cours archivé) et dates de séance.

use super::*;

type TestResult = Result<(), Box<dyn std::error::Error>>;

struct Fixture {
    _dir: tempfile::TempDir,
    app: NemoApp,
}

fn fixture() -> Result<Fixture, Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let app = NemoApp::initialize(dir.path().join("vault"), None)?;
    Ok(Fixture { _dir: dir, app })
}

#[test]
fn set_context_refuses_a_missing_reference_without_changing_anything() -> TestResult {
    let Fixture { app, .. } = fixture()?;
    let first = app.create_year("2025-2026", None, None, None)?;
    let second = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&second.label)?;
    let before = app.current_context()?;

    let error = app.set_context(Some(&first.label), Some("introuvable"), None);
    assert!(error.is_err());
    assert_eq!(app.current_context()?, before);
    assert_eq!(app.repository.active_year()?.map(|year| year.id), Some(second.id));
    Ok(())
}

#[test]
fn set_context_checks_kinds_and_consistency_then_writes_once() -> TestResult {
    let Fixture { app, .. } = fixture()?;
    let first = app.create_year("2025-2026", None, None, None)?;
    let second = app.create_year("2026-2027", None, None, None)?;
    let algebra = app.create_course("Algèbre", Some(&first.label))?;
    let other = app.create_course("Analyse", Some(&second.label))?;
    let algebra_session =
        app.create_session(&algebra.name, NaiveDate::from_ymd_opt(2026, 1, 5), Some("SA".into()))?;
    let other_session =
        app.create_session(&other.name, NaiveDate::from_ymd_opt(2026, 1, 6), Some("SB".into()))?;

    // `--course` ne prend pas une séance, `--session` ne prend pas un cours.
    let message = app.set_context(None, Some("SB"), None).err().ok_or("refus attendu")?.to_string();
    assert!(message.contains("séance et non un cours"), "{message}");
    let message =
        app.set_context(None, None, Some("Analyse")).err().ok_or("refus attendu")?.to_string();
    assert!(message.contains("cours et non une séance"), "{message}");
    // Année et cours contradictoires : refusé, les deux sont nommés.
    let message = app
        .set_context(Some(&first.label), Some(&other.name), None)
        .err()
        .ok_or("refus attendu")?
        .to_string();
    assert!(message.contains("Analyse") && message.contains("2025-2026"), "{message}");
    // Cours et séance contradictoires : refusé.
    let message = app
        .set_context(None, Some(&algebra.name), Some("SB"))
        .err()
        .ok_or("refus attendu")?
        .to_string();
    assert!(message.contains("SB") && message.contains("Algèbre"), "{message}");
    assert_eq!(app.current_context()?.course_id, None);

    let context = app.set_context(Some(&second.label), Some(&other.name), Some("SB"))?;
    assert_eq!(context.academic_year_id, Some(second.id));
    assert_eq!(context.course_id, Some(other.id));
    assert_eq!(context.session_id, Some(other_session.id));
    let context = app.set_context(Some(&first.label), None, None)?;
    assert_eq!(context.academic_year_id, Some(first.id));
    assert_eq!(context.course_id, None);
    let context = app.set_context(None, None, Some(&algebra_session.id.to_string()))?;
    assert_eq!(context.course_id, Some(algebra.id));
    Ok(())
}

#[test]
fn detaching_a_topic_stays_possible_in_an_archived_course() -> TestResult {
    let Fixture { app, .. } = fixture()?;
    let year = app.create_year("2025-2026", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Algèbre", None)?;
    let session = app.create_session(&course.name, None, Some("S1".into()))?;
    app.create_topic("Groupes", Some(&course.name), None, Vec::new(), None)?;
    app.attach_topic_to_session("Groupes", &session.id.to_string())?;
    app.archive_course(&course.name)?;

    app.detach_topic_from_session("Groupes", &session.id.to_string())?;
    // Créer ou rattacher reste refusé, et le message dit comment rouvrir le cours.
    let message = app
        .attach_topic_to_session("Groupes", &session.id.to_string())
        .err()
        .ok_or("refus attendu")?
        .to_string();
    assert!(message.contains("nemo course reopen <cours>"), "{message}");
    Ok(())
}

#[test]
fn relations_and_aliases_can_be_removed() -> TestResult {
    let Fixture { app, .. } = fixture()?;
    let year = app.create_year("2025-2026", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Algèbre", None)?;
    app.create_topic("Groupes", Some(&course.name), None, vec!["G".to_owned()], None)?;
    app.create_topic("Anneaux", Some(&course.name), None, Vec::new(), None)?;
    app.relate_topics("Groupes", "Anneaux", "prerequisite_of", None)?;

    // Mauvais sens ou mauvais type : introuvable.
    let Err(error) = app.unrelate_topics("Anneaux", "Groupes", "prerequisite_of", None) else {
        return Err("la relation inverse n'existe pas".into());
    };
    let message = error.to_string();
    assert!(message.contains("« Anneaux » vers « Groupes »"), "{message}");
    assert!(message.contains("nemo topics relations"), "{message}");
    assert!(app.unrelate_topics("Groupes", "Anneaux", "part_of", None).is_err());
    app.unrelate_topics("Groupes", "Anneaux", "prerequisite_of", None)?;
    assert!(app.list_topic_relations("Groupes", None)?.is_empty());

    let topic = app.remove_topic_alias("Groupes", "g", None)?;
    assert!(topic.aliases.is_empty());
    assert!(app.remove_topic_alias("Groupes", "g", None).is_err());
    Ok(())
}

#[test]
fn renaming_a_topic_many_times_never_gets_stuck() -> TestResult {
    let Fixture { app, .. } = fixture()?;
    let year = app.create_year("2025-2026", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Algèbre", None)?;
    app.create_topic("Nom 0", Some(&course.name), None, Vec::new(), None)?;
    let mut current = "Nom 0".to_owned();
    for index in 1..=40 {
        let next = format!("Nom {index}");
        app.rename_topic(&current, &next, None)?;
        current = next;
    }
    let topics = app.list_topics(None)?;
    assert_eq!(topics[0].aliases.len(), 32);
    Ok(())
}

#[test]
fn a_session_without_date_takes_the_date_of_its_year_time_zone() -> TestResult {
    let Fixture { app, .. } = fixture()?;
    // Pago Pago (UTC-11) et Kiritimati (UTC+14) ont toujours un jour d'écart.
    app.create_year("Ouest", None, None, Some("Pacific/Pago_Pago"))?;
    app.create_year("Est", None, None, Some("Pacific/Kiritimati"))?;
    let west = app.create_course("Cours ouest", Some("Ouest"))?;
    let east = app.create_course("Cours est", Some("Est"))?;
    let west_session = app.create_session(&west.name, None, None)?;
    let east_session = app.create_session(&east.name, None, None)?;
    assert_eq!(east_session.session_date, west_session.session_date + chrono::Days::new(1));
    // « today » garde le fuseau du vault.
    assert_eq!(app.today()?.date, app.vault.local_date());
    Ok(())
}
