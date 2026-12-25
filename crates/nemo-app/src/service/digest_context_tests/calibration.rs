//! Mesure de la charge d'un digest selon la fenêtre du modèle et la taille du
//! cours. Ce test est ignoré par défaut : il produit le tableau de
//! `docs/digest-adaptive-budget.md`, avec les ratios de budget par défaut.
//!
//! `NEMO_CALIBRATION_OUT=/chemin/tableau.csv cargo test -p nemo-app digest_workload_calibration -- --ignored`

use super::support::*;
use super::*;

/// Texte français déterministe d'environ `target_bytes` octets, sans répétition
/// exacte de phrases, pour que le comptage de jetons reste réaliste.
fn course_text(seed: u64, target_bytes: usize) -> String {
    const SYLLABLES: [&str; 24] = [
        "ma", "ti", "ro", "ne", "ca", "lu", "vi", "so", "de", "pa", "ri", "mon", "tre", "lan",
        "qui", "bel", "fon", "du", "gra", "ple", "ix", "ent", "ou", "ai",
    ];
    let mut state = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
    let mut next = move || {
        state =
            state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        usize::try_from(state >> 33).unwrap_or(0)
    };
    let mut text = String::with_capacity(target_bytes + 200);
    while text.len() < target_bytes {
        let words = 8 + next() % 10;
        for index in 0..words {
            let syllables = 1 + next() % 3;
            let mut word = String::new();
            for _ in 0..syllables {
                word.push_str(SYLLABLES[next() % SYLLABLES.len()]);
            }
            if index == 0 {
                word = word.replace(&word[..1], &word[..1].to_uppercase());
            }
            text.push_str(&word);
            text.push(if index + 1 == words { '.' } else { ' ' });
        }
        text.push(' ');
        if next() % 7 == 0 {
            text.push('\n');
        }
    }
    text
}

/// Plan du digest de `packet` avec une fenêtre et une capacité de sortie données,
/// les budgets étant ceux par défaut (enveloppe réelle du digest).
fn plan_at_window(
    app: &NemoApp,
    session: &nemo_domain::Session,
    packet: &crate::DigestPreparedPacket,
    window: u32,
    output: u32,
) -> Result<crate::DigestPlanningReport, crate::AppError> {
    plan_at_window_with(app, session, packet, window, output, false)
}

/// Comme `plan_at_window`; `verbose_model` simule un modèle dont la réponse est
/// aussi longue que l'entrée.
fn plan_at_window_with(
    app: &NemoApp,
    session: &nemo_domain::Session,
    packet: &crate::DigestPreparedPacket,
    window: u32,
    output: u32,
    verbose_model: bool,
) -> Result<crate::DigestPlanningReport, crate::AppError> {
    let provider = MapReduceDigestProvider {
        prompt_versions: std::sync::Mutex::new(Vec::new()),
        max_context_tokens: window,
    };
    let mut profile = ProviderProfile::new(
        "calibration".to_owned(),
        ProviderKind::OpenAiCompatible,
        "calibration-model".to_owned(),
    );
    profile.max_context_tokens = Some(window);
    profile.max_supported_output_tokens = Some(output);
    profile.base_url = Some("http://127.0.0.1:1234/v1".to_owned());
    if verbose_model {
        profile.model_contract.output_estimation.expected_output_percent_of_input = 100;
    }
    app.inspect_digest_plan(
        &crate::InspectDigestPlanInput {
            session_reference: session.id.short_ref(),
            packet_reference: Some(packet.packet_id.clone()),
            user_instructions: None,
            detail_level: crate::DigestDetailLevel::Detailed,
            enrich: false,
            thresholds: crate::WorkloadThresholds::default(),
        },
        digest_route(&profile, &provider),
    )
}

/// Cours de `documents` fichiers texte de `bytes_per_document` octets chacun.
fn course_with_documents(
    directory: &std::path::Path,
    documents: usize,
    bytes_per_document: usize,
) -> Result<(NemoApp, nemo_domain::Session, crate::DigestPreparedPacket), Box<dyn std::error::Error>>
{
    let app = NemoApp::initialize(directory.join("vault"), None)?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Calibration", None)?;
    let session = app.create_session(&course.id.short_ref(), None, None)?;
    for index in 0..documents {
        let path = directory.join(format!("support-{index}.txt"));
        std::fs::write(
            &path,
            course_text(u64::try_from(index).unwrap_or(0) + 1, bytes_per_document),
        )?;
        app.ingest_add(
            &path,
            "professor_material",
            Some(&course.id.short_ref()),
            Some(&session.id.short_ref()),
        )?;
    }
    let packet = app.prepare_digest_context(&session.id.short_ref(), false, "fra+eng", &[])?;
    Ok((app, session, packet))
}

/// Fenêtres de 8k à 16k : l'enveloppe fixe du digest ne laisse pas de place utile
/// aux sources, le plan est refusé avec le moyen d'y remédier. À 24k, il existe mais
/// demande l'accord ; à 128k, il ne dit rien. Mesuré sur un cours de 8 500 jetons.
#[test]
fn small_windows_are_refused_or_need_consent_with_the_real_digest_envelope()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let (app, session, packet) = course_with_documents(directory.path(), 1, 34_000)?;
    for (window, output) in [(8_192, 2_048), (12_288, 2_048), (16_384, 4_096)] {
        let refusal = plan_at_window(&app, &session, &packet, window, output)
            .err()
            .ok_or_else(|| format!("la fenêtre de {window} jetons devait être refusée"))?
            .to_string();
        assert!(refusal.contains("set-model-limits"), "{window} : {refusal}");
        assert!(refusal.contains("--provider"), "{window} : {refusal}");
    }
    let small = plan_at_window(&app, &session, &packet, 24_576, 4_096)?;
    assert_eq!(small.assessment.level, crate::WorkloadLevel::ConfirmationRequired);
    assert!(small.workload.total_calls >= 200, "{:?}", small.workload);
    let large = plan_at_window(&app, &session, &packet, 131_072, 16_384)?;
    assert_ne!(large.assessment.level, crate::WorkloadLevel::ConfirmationRequired);
    assert!(large.workload.total_calls < small.workload.total_calls);
    Ok(())
}

#[test]
#[ignore = "mesure de calibration, lancée à la main"]
fn digest_workload_calibration() -> Result<(), Box<dyn std::error::Error>> {
    let windows: [(u32, u32); 6] = [
        (16_384, 4_096),
        (24_576, 4_096),
        (32_768, 4_096),
        (65_536, 8_192),
        (131_072, 16_384),
        (200_000, 16_384),
    ];
    let mut rows = vec![
        "cours_jetons;fenetre;mode;map;reduce;questions;appels;entree;rapport;niveau".to_owned(),
    ];
    for (documents, bytes_per_document) in [(2_usize, 34_000_usize), (6, 37_000), (12, 56_000)] {
        let directory = tempfile::tempdir()?;
        let (app, session, packet) =
            course_with_documents(directory.path(), documents, bytes_per_document)?;
        let source_tokens_hint = documents * bytes_per_document / 4;
        for (window, output) in windows {
            let result = plan_at_window(&app, &session, &packet, window, output);
            match result {
                Ok(report) => {
                    let workload = &report.workload;
                    rows.push(format!(
                        "{};{};{:?};{};{};{};{};{};{}.{};{}",
                        workload.source_tokens,
                        window,
                        report.plan.mode,
                        workload.map_calls,
                        workload.reduce_calls,
                        workload.source_questions_calls,
                        workload.total_calls,
                        workload.planned_input_tokens,
                        workload.amplification_tenths / 10,
                        workload.amplification_tenths % 10,
                        report.assessment.level.as_str(),
                    ));
                }
                Err(error) => rows.push(format!(
                    "{source_tokens_hint};{window};refus;;;;;;;{}",
                    error.to_string().chars().take(60).collect::<String>()
                )),
            }
        }
    }
    if let Ok(path) = std::env::var("NEMO_CALIBRATION_OUT") {
        std::fs::write(path, rows.join("\n"))?;
    }
    Ok(())
}

/// Grande fenêtre mais capacité de sortie déclarée très basse : le refus nomme la
/// capacité de sortie (pas la fenêtre) et `digest run` ne laisse aucun run.
#[test]
fn a_tiny_output_capacity_is_refused_by_name_and_leaves_no_run()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let app = NemoApp::initialize(directory.path().join("vault"), None)?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Sortie étroite", None)?;
    let session = app.create_session(&course.id.short_ref(), None, None)?;
    let paragraphs = (1..=60).map(|seed| course_text(seed, 1_137)).collect::<Vec<_>>();
    let path = directory.path().join("cours.txt");
    std::fs::write(&path, paragraphs.join("\n\n"))?;
    app.ingest_add(
        &path,
        "professor_material",
        Some(&course.id.short_ref()),
        Some(&session.id.short_ref()),
    )?;
    let packet = app.prepare_digest_context(&session.id.short_ref(), false, "fra+eng", &[])?;
    let refusal = plan_at_window_with(&app, &session, &packet, 128_000, 2_048, true)
        .err()
        .ok_or("la capacité de sortie de 2 048 jetons devait être refusée")?
        .to_string();
    assert!(refusal.contains("capacité de sortie"), "{refusal}");
    assert!(refusal.contains("--max-output-capacity-tokens"), "{refusal}");
    assert!(!refusal.contains("--max-context-tokens"), "{refusal}");

    let provider = MapReduceDigestProvider {
        prompt_versions: std::sync::Mutex::new(Vec::new()),
        max_context_tokens: 128_000,
    };
    let mut profile = ProviderProfile::new(
        "calibration".to_owned(),
        ProviderKind::OpenAiCompatible,
        "calibration-model".to_owned(),
    );
    profile.max_context_tokens = Some(128_000);
    profile.max_supported_output_tokens = Some(2_048);
    profile.base_url = Some("http://127.0.0.1:1234/v1".to_owned());
    profile.model_contract.output_estimation.expected_output_percent_of_input = 100;
    let error = app
        .run_digest(
            &session.id.short_ref(),
            Some(&packet.packet_id),
            digest_route(&profile, &provider),
        )
        .err()
        .ok_or("le digest devait être refusé")?
        .to_string();
    assert!(error.contains("--max-output-capacity-tokens"), "{error}");
    assert!(app.list_processing_jobs(None, 10)?.is_empty(), "aucune tâche ne doit rester");
    Ok(())
}
