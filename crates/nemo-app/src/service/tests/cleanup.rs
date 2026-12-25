//! Nettoyage automatique d'une transcription, du JSON brut à la quarantaine.

use super::*;

/// Moteur qui écrit un JSON brut donné, comme un moteur réel.
struct RawJsonEngine {
    raw: serde_json::Value,
}

impl TranscriptionEngine for RawJsonEngine {
    fn version(&self) -> CoreResult<String> {
        Ok("whisper-cli test 1.0".to_owned())
    }

    fn transcribe(
        &self,
        _input_audio: &Path,
        _model_path: &Path,
        output_json: &Path,
        _options: TranscriptionOptions,
    ) -> CoreResult<TranscriptionOutput> {
        let bytes = serde_json::to_vec(&self.raw).map_err(|error| CoreError::External {
            component: "fake-whisper",
            operation: "write_output",
            message: error.to_string(),
        })?;
        std::fs::write(output_json, &bytes).map_err(|error| CoreError::External {
            component: "fake-whisper",
            operation: "write_output",
            message: error.to_string(),
        })?;
        nemo_asr::parse_whisper_json(&bytes).map(|parsed| parsed.output)
    }
}

/// Transcrit une ressource de test dont le moteur écrit `raw`.
fn transcribe_raw(
    raw: serde_json::Value,
    options: TranscriptionOptions,
) -> Result<(tempfile::TempDir, NemoApp, TranscriptionOutcome), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let vault = Vault::initialize(dir.path().join("vault"), super::super::default_timezone())?;
    let app = NemoApp::from_vault_with_engines(
        vault,
        Arc::new(FakeAudioEngine),
        Arc::new(RawJsonEngine { raw }),
    )?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Bases de données", None)?;
    let source = dir.path().join("cours.m4a");
    std::fs::write(&source, b"\0\0\0\x18ftypM4A immutable source")?;
    let imported =
        app.ingest_add(&source, "professor_lecture", Some(&course.id.short_ref()), None)?;
    let model = dir.path().join("ggml-test.bin");
    std::fs::write(&model, b"test model bytes")?;
    let outcome = app.transcribe_audio_with_progress(
        &imported.material.id.short_ref(),
        &model,
        options,
        &mut |_| {},
    )?;
    Ok((dir, app, outcome))
}

/// Document de quarantaine écrit par le run.
fn quarantine_of(
    app: &NemoApp,
    outcome: &TranscriptionOutcome,
) -> Result<serde_json::Value, Box<dyn std::error::Error>> {
    let path = outcome.quarantine_path.as_deref().ok_or("quarantaine absente")?;
    let bytes = std::fs::read(app.vault().resolve_relative(Path::new(path))?)?;
    Ok(serde_json::from_slice(&bytes)?)
}

/// Réconcilie le document de quarantaine `quarantine` avec la transcription
/// principale telle que le run l'a produite.
fn reconcile(
    app: &NemoApp,
    outcome: &TranscriptionOutcome,
    quarantine: serde_json::Value,
) -> Result<crate::TranscriptionQuarantineReconciliationOutcome, Box<dyn std::error::Error>> {
    let draft = app
        .load_transcription_edit_draft(&outcome.job.id.short_ref(), &outcome.run.id.short_ref())?;
    let main_segments = draft.segments.clone();
    Ok(app.reconcile_transcription_quarantine(&draft, main_segments, quarantine)?)
}

/// Une boucle en fin de segment : les mots restent avec une occurrence et
/// leur horodatage ; les répétitions vont en quarantaine avec le texte exact
/// du JSON brut et, réintégrées, suivent le texte gardé.
#[test]
fn a_trailing_loop_is_quarantined_from_the_raw_text_and_reintegrates_in_order()
-> Result<(), Box<dyn std::error::Error>> {
    let words = (1..=40).map(|index| format!("mot{index}")).collect::<Vec<_>>().join(" ");
    let raw = serde_json::json!({"result": {"language": "fr"}, "transcription": [
        {"offsets": {"from": 0, "to": 1000}, "text": " Début du cours."},
        {"offsets": {"from": 1000, "to": 9000},
         "text": format!(" {words} {}", ["SGBD,"; 10].join(" "))},
        {"offsets": {"from": 9000, "to": 10000}, "text": " Suite."}
    ]});
    let (_dir, app, outcome) = transcribe_raw(raw, TranscriptionOptions::default())?;
    let texts = outcome
        .transcription
        .segments
        .iter()
        .map(|segment| segment.text.as_str())
        .collect::<Vec<_>>();
    let kept = format!("{words} SGBD,");
    assert_eq!(texts, ["Début du cours.", kept.as_str(), "Suite."]);
    assert_eq!(outcome.cleanup.as_ref().map(|report| report.loops_shortened), Some(1));

    let quarantine = quarantine_of(&app, &outcome)?;
    let entry = &quarantine["entries"][0];
    assert_eq!(entry["quarantine_id"], "source-segment-2-repetition-1");
    assert_eq!(entry["decision"], "discard");
    let repeated = ["SGBD,"; 9].join(" ");
    assert_eq!(entry["correction"]["text"], repeated.as_str());
    assert_eq!(entry["correction"]["start_ms"], 1_000);
    assert_eq!(entry["correction"]["end_ms"], 9_000);

    // Rejetées par défaut : rien ne revient.
    let discarded = reconcile(&app, &outcome, quarantine.clone())?;
    assert_eq!((discarded.imported_count, discarded.discarded_count), (0, 1));

    // Réintégrées : elles suivent le texte gardé, au même horodatage.
    let mut reintegrate = quarantine;
    reintegrate["entries"][0]["decision"] = serde_json::json!("reintegrate");
    let reintegrated = reconcile(&app, &outcome, reintegrate)?;
    let texts =
        reintegrated.segments.iter().map(|segment| segment.text.as_str()).collect::<Vec<_>>();
    assert_eq!(texts, ["Début du cours.", kept.as_str(), repeated.as_str(), "Suite."]);
    Ok(())
}

/// Un passage cité dans une autre écriture, au milieu d'un cours en
/// français : retiré, il attend une décision. `null` le laisse en attente,
/// `reintegrate` le remet à sa place.
#[test]
fn a_probable_defect_waits_for_a_decision() -> Result<(), Box<dyn std::error::Error>> {
    let raw = serde_json::json!({"result": {"language": "fr"}, "transcription": [
        {"offsets": {"from": 0, "to": 3000},
         "text": " Le professeur cite un proverbe russe pour illustrer la réplication."},
        {"offsets": {"from": 3000, "to": 5000}, "text": " Доверяй, но проверяй."},
        {"offsets": {"from": 5000, "to": 9000},
         "text": " Autrement dit, chaque copie se vérifie avant de lui faire confiance."}
    ]});
    let (_dir, app, outcome) = transcribe_raw(raw, TranscriptionOptions::default())?;
    assert_eq!(outcome.transcription.segments.len(), 2);
    assert_eq!(outcome.cleanup.as_ref().map(|report| report.pending_decision), Some(1));

    let quarantine = quarantine_of(&app, &outcome)?;
    let entry = &quarantine["entries"][0];
    assert_eq!(quarantine["schema_version"], 2);
    assert_eq!(entry["quarantine_id"], "source-segment-2");
    assert!(entry["decision"].is_null());
    assert_eq!(
        entry["proposal"],
        serde_json::json!({"action": "discard", "detector": "unexpected_script"})
    );

    let pending = reconcile(&app, &outcome, quarantine.clone())?;
    assert_eq!((pending.imported_count, pending.pending_decision_count), (0, 1));
    assert_eq!(pending.remaining_count, 1);
    assert_eq!(pending.quarantine["entries"][0]["status"], "pending_decision");
    assert_eq!(pending.segments.len(), 2);

    let mut decided = quarantine;
    decided["entries"][0]["decision"] = serde_json::json!("reintegrate");
    let reintegrated = reconcile(&app, &outcome, decided)?;
    assert_eq!((reintegrated.imported_count, reintegrated.remaining_count), (1, 0));
    assert_eq!(reintegrated.segments[1].text, "Доверяй, но проверяй.");
    Ok(())
}

/// Un document v1 garde son sens : `null` réintègre la correction. En v2,
/// une décision inconnue est refusée.
#[test]
fn quarantine_versions_keep_their_meaning() -> Result<(), Box<dyn std::error::Error>> {
    let raw = serde_json::json!({"result": {"language": "fr"}, "transcription": [
        {"offsets": {"from": 0, "to": 1000}, "text": " Début."},
        {"offsets": {"from": 2000, "to": 2000}, "text": " Passage à replacer."},
        {"offsets": {"from": 3000, "to": 4000}, "text": " Fin."}
    ]});
    let (_dir, app, outcome) = transcribe_raw(raw, TranscriptionOptions::default())?;
    let mut quarantine = quarantine_of(&app, &outcome)?;
    assert_eq!(quarantine["entries"][0]["decision"], "reintegrate");
    quarantine["entries"][0]["correction"]["end_ms"] = serde_json::json!(2_500);

    let mut version_1 = quarantine.clone();
    version_1["schema_version"] = serde_json::json!(1);
    version_1["entries"][0]["decision"] = serde_json::Value::Null;
    assert_eq!(reconcile(&app, &outcome, version_1)?.imported_count, 1);

    let mut unknown = quarantine;
    unknown["entries"][0]["decision"] = serde_json::json!("keep");
    let error = reconcile(&app, &outcome, unknown).err().ok_or("décision inconnue acceptée")?;
    assert!(error.to_string().contains("`reintegrate`, `discard` ou `null`"), "{error}");
    Ok(())
}

/// Trop de défauts probables : tout reste dans le transcript, signalé, et la
/// quarantaine n'a aucune entrée à réintégrer.
#[test]
fn a_suspended_cleanup_keeps_everything_and_quarantines_nothing()
-> Result<(), Box<dyn std::error::Error>> {
    let mut segments = (0..6)
        .map(|part| {
            format!(
                " Partie {part}. Le professeur explique la réplication des données entre \
                 plusieurs serveurs et la façon de garder chaque copie cohérente."
            )
        })
        .collect::<Vec<_>>();
    segments.extend(std::iter::repeat_n(" Доверяй, но проверяй.".to_owned(), 4));
    let transcription = segments
        .iter()
        .enumerate()
        .map(|(index, text)| {
            serde_json::json!({
                "offsets": {"from": index * 1_000, "to": index * 1_000 + 1_000},
                "text": text
            })
        })
        .collect::<Vec<_>>();
    let raw = serde_json::json!({"result": {"language": "fr"}, "transcription": transcription});
    let (_dir, app, outcome) = transcribe_raw(raw, TranscriptionOptions::default())?;
    assert_eq!(outcome.transcription.segments.len(), 10);
    let report = outcome.cleanup.as_ref().ok_or("bilan du nettoyage absent")?;
    assert!(report.suspended);
    assert_eq!(report.flagged, 4);

    let quarantine = quarantine_of(&app, &outcome)?;
    assert_eq!(quarantine["entries"].as_array().map(Vec::len), Some(0));
    assert!(
        quarantine["global_issues"]
            .as_array()
            .is_some_and(|issues| issues.iter().any(|issue| issue["code"] == "cleanup_suspended"))
    );
    Ok(())
}

/// Des segments retirés attendent une décision : valider les laisserait de
/// côté sans le dire. La révision est refusée tant que l'appelant ne l'a pas
/// fait confirmer, puis ils comptent comme laissés hors de la révision.
#[test]
fn validation_waits_for_pending_removals_unless_confirmed() -> Result<(), Box<dyn std::error::Error>>
{
    let raw = serde_json::json!({"result": {"language": "fr"}, "transcription": [
        {"offsets": {"from": 0, "to": 3000},
         "text": " Le professeur cite un proverbe russe pour illustrer la réplication."},
        {"offsets": {"from": 3000, "to": 5000}, "text": " Доверяй, но проверяй."}
    ]});
    let (_dir, app, outcome) = transcribe_raw(raw, TranscriptionOptions::default())?;
    let draft = app
        .load_transcription_edit_draft(&outcome.job.id.short_ref(), &outcome.run.id.short_ref())?;
    let pending = app.pending_transcription_removals(&draft)?;
    assert_eq!(pending.total, 1);
    assert_eq!(pending.summary(), "écriture inattendue : 1");

    let edits = draft.segments.clone();
    let refused = app
        .save_transcription_revision(&draft, edits.clone(), false)
        .err()
        .ok_or("révision créée malgré une décision en attente")?;
    assert!(refused.to_string().contains("1 segment(s) retiré(s) automatiquement"), "{refused}");

    let revision = app.save_transcription_revision(&draft, edits, true)?;
    assert_eq!(revision.segment_count, 1);
    Ok(())
}

/// Codes `snake_case` écrits en littéraux, avec leur position.
fn snake_literals(source: &str) -> Vec<(usize, String)> {
    let mut found = Vec::new();
    let mut position = 0;
    while let Some(offset) = source[position..].find('"') {
        let start = position + offset + 1;
        let token: String =
            source[start..].chars().take_while(|c| c.is_ascii_lowercase() || *c == '_').collect();
        let end = start + token.len();
        if source[end..].starts_with('"')
            && token.contains('_')
            && !token.starts_with('_')
            && !token.ends_with('_')
        {
            found.push((start - 1, token));
            position = end + 1;
        } else {
            position = start;
        }
    }
    found
}

/// Partie d'un fichier source hors de son module de tests.
fn production_source(relative: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").join(relative);
    let source = std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("{} illisible : {error}", path.display()));
    match source.find("#[cfg(test)]") {
        Some(end) => source[..end].to_owned(),
        None => source,
    }
}

/// Tout code de diagnostic qu'une transcription peut porter figure dans la
/// table de `docs/transcription-quality-pipeline.md`. Les codes sont relevés
/// dans le code lui-même : un nouveau code non documenté fait échouer le test.
#[test]
fn every_transcription_diagnostic_code_is_documented() {
    let mut codes = std::collections::BTreeSet::new();
    // Analyse structurelle : tout littéral `snake_case` est un code, sauf le
    // nom d'opération d'une erreur fatale (`external_error("parse_output", …)`).
    let parser = production_source("crates/nemo-asr/src/whisper_json.rs");
    for (position, code) in snake_literals(&parser) {
        if !parser[..position].trim_end().ends_with("external_error(") {
            codes.insert(code);
        }
    }
    // Nettoyage : ces fichiers n'écrivent que des codes.
    for file in ["certain.rs", "probable.rs"] {
        let source = production_source(&format!("crates/nemo-asr/src/transcript_cleanup/{file}"));
        codes.extend(snake_literals(&source).into_iter().map(|(_, code)| code));
    }
    // Bornes audio et JSON tronqué : premier argument de `isolated(` et
    // valeurs du champ `code:` d'un diagnostic construit sur place.
    let recovery = production_source("crates/nemo-app/src/service/audio_recovery.rs");
    for (position, _) in recovery.match_indices("isolated(") {
        if let Some((_, code)) = snake_literals(&recovery[position..]).into_iter().next() {
            codes.insert(code);
        }
    }
    for (position, _) in recovery.match_indices("code: if ") {
        let field = &recovery[position..];
        let field = &field[..field.find("source_segment_index").unwrap_or(field.len())];
        codes.extend(snake_literals(field).into_iter().map(|(_, code)| code));
    }
    for expected in [
        "invalid_segment_offsets",
        "segment_limit_exceeded",
        "repeated_phrase_in_segment",
        "suspect_detected_language",
        "timestamp_out_of_audio_range",
        "truncated_json_containers_closed",
    ] {
        assert!(codes.contains(expected), "relevé incomplet : {expected} manque");
    }

    let documentation = production_source("docs/transcription-quality-pipeline.md");
    let missing: Vec<_> =
        codes.iter().filter(|code| !documentation.contains(&format!("| `{code}` |"))).collect();
    assert!(
        missing.is_empty(),
        "codes absents de la table de docs/transcription-quality-pipeline.md : {missing:?}"
    );
    // Et la table ne garde pas un code que plus rien ne produit.
    let stale: Vec<_> = documentation
        .lines()
        .filter_map(|line| line.strip_prefix("| `")?.split_once("` |").map(|(code, _)| code))
        .filter(|code| !codes.contains(*code))
        .collect();
    assert!(stale.is_empty(), "codes documentés que plus rien ne produit : {stale:?}");
}
