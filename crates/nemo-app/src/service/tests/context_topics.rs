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
    assert!(message.contains("nemo course reopen ") && !message.contains("<cours>"), "{message}");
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
    // Pago Pago (UTC-11) et Tongatapu (UTC+13) ont exactement 24 h d'écart : toujours un jour.
    app.create_year("Ouest", None, None, Some("Pacific/Pago_Pago"))?;
    app.create_year("Est", None, None, Some("Pacific/Tongatapu"))?;
    let west = app.create_course("Cours ouest", Some("Ouest"))?;
    let east = app.create_course("Cours est", Some("Est"))?;
    let west_session = app.create_session(&west.name, None, None)?;
    let east_session = app.create_session(&east.name, None, None)?;
    assert_eq!(east_session.session_date, west_session.session_date + chrono::Days::new(1));
    // « today » garde le fuseau du vault.
    assert_eq!(app.today()?.date, app.vault.local_date());
    Ok(())
}

#[test]
fn detaching_a_topic_that_is_not_attached_names_the_topic_and_the_session() -> TestResult {
    let Fixture { app, .. } = fixture()?;
    let year = app.create_year("2025-2026", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Algèbre", None)?;
    let session = app.create_session(&course.name, None, Some("S1".into()))?;
    app.create_topic("Groupes", Some(&course.name), None, Vec::new(), None)?;

    let message = app
        .detach_topic_from_session("Groupes", &session.id.to_string())
        .err()
        .ok_or("refus attendu")?
        .to_string();
    assert!(message.contains("« Groupes »") && message.contains("« S1 »"), "{message}");
    assert!(message.contains("rien à retirer"), "{message}");
    assert!(!message.contains(&session.id.to_string()), "{message}");
    Ok(())
}

#[test]
fn detaching_a_topic_that_is_not_attached_names_the_topic_and_the_document() -> TestResult {
    let Fixture { _dir, app } = fixture()?;
    let year = app.create_year("2025-2026", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Algèbre", None)?;
    app.create_topic("Groupes", Some(&course.name), None, Vec::new(), None)?;
    let source = _dir.path().join("polycopie.txt");
    std::fs::write(&source, "Les groupes.")?;
    let imported = app.ingest_add(&source, "other", Some(&course.id.short_ref()), None)?;

    let message = app
        .detach_topic_from_material("Groupes", &imported.material.id.short_ref())
        .err()
        .ok_or("refus attendu")?
        .to_string();
    assert!(message.contains("« Groupes »") && message.contains("« polycopie.txt »"), "{message}");
    assert!(message.contains("rien à retirer"), "{message}");
    Ok(())
}

#[test]
fn a_session_outside_the_year_or_identical_to_another_is_created_with_a_warning() -> TestResult {
    let Fixture { app, .. } = fixture()?;
    let date = |text: &str| chrono::NaiveDate::parse_from_str(text, "%Y-%m-%d");
    let year =
        app.create_year("2025-2026", Some(date("2025-09-01")?), Some(date("2026-06-30")?), None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Algèbre", None)?;

    let (_, warnings) = app.create_session_in_context_reporting(
        Some(&course.name),
        Some(date("2025-10-02")?),
        Some("Cours 1".into()),
    )?;
    assert!(warnings.is_empty(), "{warnings:?}");
    let (_, warnings) = app.create_session_in_context_reporting(
        Some(&course.name),
        Some(date("2030-01-01")?),
        Some("Futur".into()),
    )?;
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("2030-01-01") && warnings[0].contains("2025-09-01"));
    let (_, warnings) = app.create_session_in_context_reporting(
        Some(&course.name),
        Some(date("2025-10-02")?),
        Some("cours 1".into()),
    )?;
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("existe déjà") && warnings[0].contains("nemo session rename"));
    assert_eq!(app.list_sessions(Some(&course.name))?.len(), 3);
    Ok(())
}

#[test]
fn renaming_a_topic_at_the_alias_cap_reports_the_dropped_aliases_and_alias_add_restores_one()
-> TestResult {
    let Fixture { app, .. } = fixture()?;
    let year = app.create_year("2025-2026", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Algèbre", None)?;
    let aliases = (0..32).map(|index| format!("alias-{index:02}")).collect::<Vec<_>>();
    app.create_topic("Groupes", Some(&course.name), None, aliases, None)?;

    let result = app.rename_topic_use_case(&crate::RenameTopicInput {
        topic_reference: "Groupes".to_owned(),
        name: "Groupes finis".to_owned(),
        course_reference: None,
    })?;
    assert_eq!(result.warnings.len(), 1, "{:?}", result.warnings);
    let warning = &result.warnings[0];
    assert!(warning.contains("« alias-00 »"), "{warning}");
    assert!(warning.contains("nemo topics alias add"), "{warning}");
    assert!(!result.data.aliases.iter().any(|alias| alias == "alias-00"));

    // Sous le plafond : pas d'avertissement.
    app.create_topic("Anneaux", Some(&course.name), None, Vec::new(), None)?;
    let quiet = app.rename_topic_use_case(&crate::RenameTopicInput {
        topic_reference: "Anneaux".to_owned(),
        name: "Anneaux commutatifs".to_owned(),
        course_reference: None,
    })?;
    assert!(quiet.warnings.is_empty());

    // Au plafond, l'ajout est refusé ; après un retrait, il passe.
    assert!(app.add_topic_alias("Groupes finis", "alias-00", None).is_err());
    app.remove_topic_alias("Groupes finis", "alias-05", None)?;
    let topic = app.add_topic_alias("Groupes finis", "alias-00", None)?;
    assert!(topic.aliases.iter().any(|alias| alias == "alias-00"));
    Ok(())
}

#[test]
fn recent_sessions_are_the_last_held_sessions_never_a_future_or_archived_one() -> TestResult {
    let Fixture { app, .. } = fixture()?;
    let year = app.create_year("2025-2026", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Algèbre", None)?;
    let today = app.vault.local_date();
    let past = app.create_session(&course.name, Some(today - chrono::Days::new(3)), None)?;
    let held = app.create_session(&course.name, Some(today), None)?;
    app.create_session(&course.name, Some(today + chrono::Days::new(400)), None)?;
    let archived = app.create_session(&course.name, Some(today - chrono::Days::new(1)), None)?;
    app.archive_session(&archived.id.to_string())?;

    let recent = app.today()?.recent_sessions;
    assert_eq!(
        recent.iter().map(|session| session.id).collect::<Vec<_>>(),
        vec![held.id, past.id],
        "séance future ou archivée dans les récentes : {recent:?}"
    );
    Ok(())
}
