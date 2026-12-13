use std::{
    fs,
    io::Write,
    os::unix::fs::{PermissionsExt, symlink},
    path::Path,
    time::Duration,
};

use nemo_core::{ExecutionProgress, TranscriptionEngine, TranscriptionOptions};

use super::WhisperCliEngine;
use crate::{
    process::parse_whisper_progress,
    whisper_json::{parse_whisper_json, parse_whisper_json_with_diagnostics},
};

const WHISPER_JSON: &str = r#"{
    "result": {"language": "fr"},
    "transcription": [
        {"timestamps": {"from": "00:00:00.000", "to": "00:00:01.500"}, "offsets": {"from": 0, "to": 1500}, "text": " Bonjour Nemo."},
        {"timestamps": {"from": "00:00:01.500", "to": "00:00:02.300"}, "offsets": {"from": 1500, "to": 2300}, "text": " La transcription fonctionne."}
    ]
}"#;

fn write_executable(path: &Path, contents: &str) -> Result<(), Box<dyn std::error::Error>> {
    // Publish the script only after its contents and executable bit are ready.
    // This avoids a transient ETXTBSY when tests launch freshly-written scripts
    // on filesystems that expose the destination while it is still being created.
    let staging_path = path.with_extension("tmp");
    let mut file = fs::OpenOptions::new().write(true).create_new(true).open(&staging_path)?;
    file.write_all(contents.as_bytes())?;
    file.sync_all()?;
    let mut permissions = file.metadata()?.permissions();
    permissions.set_mode(0o755);
    file.set_permissions(permissions)?;
    drop(file);
    fs::rename(staging_path, path)?;
    Ok(())
}

#[test]
fn parses_official_json_offsets_as_milliseconds() -> Result<(), Box<dyn std::error::Error>> {
    let output = parse_whisper_json(WHISPER_JSON.as_bytes())?;
    assert_eq!(output.detected_language.as_deref(), Some("fr"));
    assert_eq!(output.segments.len(), 2);
    assert_eq!(output.segments[0].start_ms, 0);
    assert_eq!(output.segments[0].end_ms, 1_500);
    assert_eq!(output.segments[1].start_ms, 1_500);
    assert_eq!(output.segments[1].end_ms, 2_300);
    assert_eq!(output.segments[0].text, "Bonjour Nemo.");
    Ok(())
}

#[test]
fn accepts_a_valid_empty_transcription_for_silence() -> Result<(), Box<dyn std::error::Error>> {
    let output = parse_whisper_json(br#"{"result":{"language":"fr"},"transcription":[]}"#)?;
    assert!(output.segments.is_empty());
    Ok(())
}

#[test]
fn repairs_isolated_unicode_surrogates_in_whisper_text() -> Result<(), Box<dyn std::error::Error>> {
    let malformed = r#"{"result":{"language":"fr"},"transcription":[{"offsets":{"from":0,"to":1000},"text":"Début \uD800 fin \uDC00"}]}"#.as_bytes();
    let (output, repaired) = parse_whisper_json_with_diagnostics(malformed)?;
    assert!(repaired);
    assert_eq!(output.segments[0].text, "Début � fin �");
    Ok(())
}

#[test]
fn preserves_valid_unicode_surrogate_pairs() -> Result<(), Box<dyn std::error::Error>> {
    let valid = r#"{"result":{"language":"fr"},"transcription":[{"offsets":{"from":0,"to":1000},"text":"visage \uD83D\uDE00"}]}"#.as_bytes();
    let (output, repaired) = parse_whisper_json_with_diagnostics(valid)?;
    assert!(!repaired);
    assert_eq!(output.segments[0].text, "visage 😀");
    Ok(())
}

#[test]
fn replaces_invalid_utf8_inside_whisper_text() -> Result<(), Box<dyn std::error::Error>> {
    let mut malformed = br#"{"result":{"language":"fr"},"transcription":[{"offsets":{"from":0,"to":1000},"text":"mot "# .to_vec();
    malformed.push(0xFF);
    malformed.extend_from_slice(br#" fin"}]}"#);
    let (output, repaired) = parse_whisper_json_with_diagnostics(&malformed)?;
    assert!(repaired);
    assert_eq!(output.segments[0].text, "mot � fin");
    Ok(())
}

#[test]
fn version_probe_emits_a_heartbeat_when_the_external_command_is_slow()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let executable = dir.path().join("slow-whisper-version");
    write_executable(
        &executable,
        "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then sleep 1.2; echo 'whisper-cli test 1.0'; exit 0; fi\nexit 1\n",
    )?;
    let engine =
        WhisperCliEngine::with_program(executable.into_os_string(), Duration::from_secs(4));
    let mut events = Vec::new();
    let version = {
        let mut callback = |event| events.push(event);
        engine.version_with_progress(&mut callback)?
    };
    assert_eq!(version, "whisper-cli test 1.0");
    assert!(
        events
            .iter()
            .any(|event| event.percent.is_none() && event.message.contains("toujours actif"))
    );
    Ok(())
}

#[cfg(target_os = "linux")]
#[test]
fn version_probe_retries_transient_etxtbsy() -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let executable = dir.path().join("temporarily-busy-whisper");
    write_executable(&executable, "#!/bin/sh\necho 'whisper-cli retry 1.0'\n")?;

    // Linux interdit l'exécution tant qu'un descripteur d'écriture est ouvert.
    // Le second thread le ferme pendant que le lanceur effectue ses retries.
    let writer = fs::OpenOptions::new().write(true).open(&executable)?;
    let releaser = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(75));
        drop(writer);
    });
    let engine =
        WhisperCliEngine::with_program(executable.into_os_string(), Duration::from_secs(2));
    let version = engine.version();
    assert!(releaser.join().is_ok(), "le thread de libération du fichier doit se terminer");

    assert_eq!(version?, "whisper-cli retry 1.0");
    Ok(())
}

#[test]
fn preserves_partial_json_when_whisper_process_fails() -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let input = dir.path().join("audio.wav");
    let model = dir.path().join("model.bin");
    let output_json = dir.path().join("transcript.json");
    let executable = dir.path().join("fake-whisper-failure");
    fs::write(&input, b"RIFF test WAV")?;
    fs::write(&model, b"model fixture")?;
    write_executable(
        &executable,
        r#"#!/bin/sh
out=
while [ "$#" -gt 0 ]; do
  case "$1" in
--output-file) out="$2"; shift 2 ;;
*) shift ;;
  esac
done
printf '%s' '{"transcription":[{"offsets":{"from":0,"to":1000},"text":"Bonjour"},{' > "${out}.json"
exit 17
"#,
    )?;
    let engine =
        WhisperCliEngine::with_program(executable.into_os_string(), Duration::from_secs(3));

    let result = engine.transcribe(&input, &model, &output_json, TranscriptionOptions::default());

    assert!(result.is_err());
    assert!(output_json.is_file());
    let preserved = fs::read_to_string(output_json)?;
    assert!(preserved.contains("Bonjour"));
    assert!(preserved.ends_with("{"));
    Ok(())
}

#[test]
fn parses_native_whisper_progress_without_accepting_invalid_values() {
    assert_eq!(
        parse_whisper_progress("whisper_print_progress_callback: progress =  45%"),
        Some(45),
    );
    assert_eq!(parse_whisper_progress("progress = 100%"), Some(100));
    assert_eq!(parse_whisper_progress("progress = 101%"), None);
    assert_eq!(parse_whisper_progress("unrelated diagnostic"), None);
}

#[test]
fn reports_native_whisper_progress_and_process_heartbeats() -> Result<(), Box<dyn std::error::Error>>
{
    let dir = tempfile::tempdir()?;
    let input = dir.path().join("audio.wav");
    let model = dir.path().join("model.bin");
    let output_json = dir.path().join("transcript.json");
    let executable = dir.path().join("fake-whisper-progress");
    fs::write(&input, b"RIFF test WAV")?;
    fs::write(&model, b"model fixture")?;
    write_executable(
        &executable,
        &format!(
            "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then echo 'whisper-cli test 1.0'; exit 0; fi\nout=\nprint_progress=0\nno_prints=0\nwhile [ \"$#\" -gt 0 ]; do\n  case \"$1\" in\n    --output-file) out=\"$2\"; shift 2 ;;\n    --print-progress) print_progress=1; shift ;;\n    --no-prints) no_prints=1; shift ;;\n    *) shift ;;\n  esac\ndone\n[ \"$print_progress\" -eq 1 ] || exit 8\n[ \"$no_prints\" -eq 1 ] || exit 9\nprintf 'whisper_print_progress_callback: progress =  25%%\n' >&2\nsleep 2.5\nprintf 'whisper_print_progress_callback: progress =  75%%\n' >&2\ncat > \"${{out}}.json\" <<'JSON'\n{WHISPER_JSON}\nJSON\n"
        ),
    )?;
    let engine =
        WhisperCliEngine::with_program(executable.into_os_string(), Duration::from_secs(8));
    let mut events: Vec<ExecutionProgress> = Vec::new();
    let output = {
        let mut callback = |event| events.push(event);
        engine.transcribe_with_progress(
            &input,
            &model,
            &output_json,
            TranscriptionOptions::default(),
            &mut callback,
        )?
    };
    assert_eq!(output.segments.len(), 2);
    assert!(events.iter().any(|event| event.percent == Some(25)));
    assert!(events.iter().any(|event| event.percent == Some(75)));
    assert!(
        events
            .iter()
            .any(|event| event.percent.is_none() && event.message.contains("toujours actif"))
    );
    Ok(())
}

#[test]
fn quarantines_invalid_segments_and_keeps_valid_neighbors() -> Result<(), Box<dyn std::error::Error>>
{
    let output = parse_whisper_json(
        r#"{"result":{"language":"fr"},"transcription":[{"offsets":{"from":0,"to":1000},"text":"début"},{"offsets":{"from":2000,"to":2000},"text":"segment sans durée"},{"offsets":{"from":3000,"to":4000},"text":"fin"}]}"#.as_bytes(),
    )?;
    assert_eq!(output.segments.len(), 2);
    assert_eq!(output.segments[0].text, "début");
    assert_eq!(output.segments[1].text, "fin");
    assert_eq!(output.diagnostics.len(), 1);
    assert_eq!(output.diagnostics[0].code, "invalid_segment_duration");
    assert_eq!(output.diagnostics[0].text.as_deref(), Some("segment sans durée"));
    Ok(())
}

#[test]
fn diagnoses_empty_and_non_text_segments_without_discarding_neighbors()
-> Result<(), Box<dyn std::error::Error>> {
    let input = r#"{
        "transcription": [
            {"offsets":{"from":0,"to":1000},"text":"début"},
            {"offsets":{"from":1000,"to":1500},"text":"  "},
            {"offsets":{"from":1500,"to":2000},"text":42},
            {"offsets":{"from":2000,"to":3000},"text":"fin"}
        ]
    }"#;
    let output = parse_whisper_json(input.as_bytes())?;

    assert_eq!(output.segments.len(), 2);
    assert_eq!(output.segments[0].text, "début");
    assert_eq!(output.segments[1].text, "fin");
    assert!(output.diagnostics.iter().any(|item| item.code == "empty_segment_text"));
    assert!(output.diagnostics.iter().any(|item| item.code == "invalid_segment_text_type"));
    Ok(())
}

#[test]
fn invalid_detected_language_does_not_discard_valid_segments()
-> Result<(), Box<dyn std::error::Error>> {
    let input = r#"{
        "result":{"language":"français"},
        "transcription":[{"offsets":{"from":0,"to":1000},"text":"Bonjour"}]
    }"#;
    let output = parse_whisper_json(input.as_bytes())?;

    assert_eq!(output.detected_language, None);
    assert_eq!(output.segments.len(), 1);
    assert!(output.diagnostics.iter().any(|item| item.code == "invalid_detected_language"));
    Ok(())
}

#[test]
fn quarantines_control_characters_without_losing_neighboring_segments()
-> Result<(), Box<dyn std::error::Error>> {
    let input = r#"{
        "transcription": [
            {"offsets":{"from":0,"to":1000},"text":"début"},
            {"offsets":{"from":1000,"to":2000},"text":"texte\u0007corrompu"},
            {"offsets":{"from":2000,"to":3000},"text":"fin"}
        ]
    }"#;
    let output = parse_whisper_json(input.as_bytes())?;

    assert_eq!(output.segments.len(), 2);
    assert_eq!(output.segments[0].text, "début");
    assert_eq!(output.segments[1].text, "fin");
    let diagnostic = output
        .diagnostics
        .iter()
        .find(|item| item.code == "invalid_segment_text")
        .ok_or("diagnostic du segment malformé absent")?;
    assert_eq!(diagnostic.source_segment_index, 2);
    assert_eq!(diagnostic.text.as_deref(), Some("texte\u{0007}corrompu"));
    Ok(())
}

#[test]
fn repeated_sequence_detection_does_not_bridge_a_quarantined_segment()
-> Result<(), Box<dyn std::error::Error>> {
    let before = (0..3)
        .map(|index| {
            format!(
                r#"{{"offsets":{{"from":{},"to":{}}},"text":"Phrase répétée"}}"#,
                index * 1_000,
                index * 1_000 + 800,
            )
        })
        .collect::<Vec<_>>()
        .join(",");
    let invalid = r#"{"offsets":{"from":3000,"to":3000},"text":"segment à isoler"}"#;
    let after = (0..3)
        .map(|index| {
            format!(
                r#"{{"offsets":{{"from":{},"to":{}}},"text":"Phrase répétée"}}"#,
                4_000 + index * 1_000,
                4_800 + index * 1_000,
            )
        })
        .collect::<Vec<_>>()
        .join(",");
    let input = format!(r#"{{"transcription":[{before},{invalid},{after}]}}"#);
    let output = parse_whisper_json(input.as_bytes())?;

    assert_eq!(output.segments.len(), 6);
    assert!(output.diagnostics.iter().any(|item| item.code == "invalid_segment_duration"));
    assert!(!output.diagnostics.iter().any(|item| item.code == "repeated_segment_sequence"));
    Ok(())
}

#[test]
fn bounds_segment_parsing_and_reports_the_unprocessed_tail()
-> Result<(), Box<dyn std::error::Error>> {
    let segments = (0..250_001_usize)
        .map(|index| {
            format!(
                r#"{{"offsets":{{"from":{},"to":{}}},"text":"segment {index}"}}"#,
                index * 2,
                index * 2 + 1,
            )
        })
        .collect::<Vec<_>>()
        .join(",");
    let input = format!(r#"{{"transcription":[{segments}]}}"#);
    let output = parse_whisper_json(input.as_bytes())?;

    assert_eq!(output.segments.len(), 250_000);
    let diagnostic = output
        .diagnostics
        .iter()
        .find(|item| item.code == "segment_limit_exceeded")
        .ok_or("diagnostic de dépassement absent")?;
    assert_eq!(diagnostic.source_segment_index, 250_001);
    assert_eq!(diagnostic.source_segment_end_index, Some(250_001));
    Ok(())
}

#[test]
fn repeated_sequence_diagnostic_keeps_original_whisper_segment_indices()
-> Result<(), Box<dyn std::error::Error>> {
    let invalid = r#"{"offsets":{"from":500,"to":500},"text":"segment à isoler"}"#;
    let repeated = (0..5)
        .map(|index| {
            format!(
                r#"{{"offsets":{{"from":{} ,"to":{}}},"text":"Phrase répétée"}}"#,
                1_000 + index * 1_000,
                1_800 + index * 1_000
            )
        })
        .collect::<Vec<_>>()
        .join(",");
    let json = format!(r#"{{"transcription":[{invalid},{repeated}]}}"#);
    let output = parse_whisper_json(json.as_bytes())?;
    let diagnostic = output
        .diagnostics
        .iter()
        .find(|item| item.code == "repeated_segment_sequence")
        .ok_or("diagnostic de répétition absent")?;
    assert_eq!(diagnostic.source_segment_index, 2);
    assert_eq!(diagnostic.source_segment_end_index, Some(6));
    Ok(())
}

#[test]
fn warns_about_repeated_segments_without_deleting_them() -> Result<(), Box<dyn std::error::Error>> {
    let repeated = (0..6)
        .map(|index| {
            format!(
                r#"{{"offsets":{{"from":{},"to":{}}},"text":"Même phrase"}}"#,
                index * 1_000,
                index * 1_000 + 900
            )
        })
        .collect::<Vec<_>>()
        .join(",");
    let json = format!(r#"{{"transcription":[{repeated}]}}"#);
    let output = parse_whisper_json(json.as_bytes())?;
    assert_eq!(output.segments.len(), 6);
    assert!(output.diagnostics.iter().any(|item| item.code == "repeated_segment_sequence"));
    Ok(())
}

#[test]
fn invokes_whisper_without_a_shell_and_persists_raw_json() -> Result<(), Box<dyn std::error::Error>>
{
    let dir = tempfile::tempdir()?;
    let input = dir.path().join("audio avec espaces; $source.wav");
    let model = dir.path().join("ggml-small-q5_1.bin");
    fs::write(&input, b"RIFF test WAV")?;
    fs::write(&model, b"model fixture")?;
    let executable = dir.path().join("fake-whisper-cli");
    write_executable(
        &executable,
        &format!(
            "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then echo 'whisper-cli test 1.0'; exit 0; fi\ni=0\nwhile [ \"$i\" -lt 20000 ]; do printf '%s\\n' 'long stdout transcript line'; i=$((i + 1)); done\nout=\nprompt=\nwhile [ \"$#\" -gt 0 ]; do\n  case \"$1\" in\n    --output-file) out=\"$2\"; shift 2 ;;\n    --prompt) prompt=\"$2\"; shift 2 ;;\n    *) shift ;;\n  esac\ndone\n[ \"$prompt\" = 'Sécurité réseaux. Noms propres et termes techniques : QoS, VoIP' ] || {{ echo 'prompt initial absent ou incorrect' >&2; exit 9; }}\ncat > \"${{out}}.json\" <<'JSON'\n{WHISPER_JSON}\nJSON\n"
        ),
    )?;
    let engine =
        WhisperCliEngine::with_program(executable.into_os_string(), Duration::from_secs(10));
    assert_eq!(engine.version()?, "whisper-cli test 1.0");
    let output_json = dir.path().join("run with spaces/transcript.json");
    fs::create_dir_all(output_json.parent().ok_or("parent absent")?)?;
    let output = engine.transcribe(
        &input,
        &model,
        &output_json,
        TranscriptionOptions {
            language: "auto".to_owned(),
            language_override: None,
            replace_initial_prompt: false,
            replace_lexicon: false,
            threads: 2,
            initial_prompt: Some("Sécurité réseaux".to_owned()),
            lexicon_terms: vec!["QoS".to_owned(), "VoIP".to_owned()],
        },
    )?;
    assert_eq!(output.segments.len(), 2);
    assert!(output_json.is_file());
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&fs::read(output_json)?)?["result"]["language"],
        "fr"
    );
    Ok(())
}

#[test]
fn rejects_symlink_input_and_existing_output() -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let real_input = dir.path().join("real.wav");
    let input_link = dir.path().join("linked.wav");
    let model = dir.path().join("model.bin");
    let executable = dir.path().join("unused-whisper-cli");
    fs::write(&real_input, b"audio")?;
    fs::write(&model, b"model")?;
    write_executable(&executable, "#!/bin/sh\nexit 0\n")?;
    symlink(&real_input, &input_link)?;
    let engine =
        WhisperCliEngine::with_program(executable.into_os_string(), Duration::from_secs(1));
    assert!(
        engine
            .transcribe(
                &input_link,
                &model,
                &dir.path().join("result.json"),
                TranscriptionOptions::default(),
            )
            .is_err()
    );
    let output = dir.path().join("exists.json");
    fs::write(&output, b"existing")?;
    assert!(
        engine.transcribe(&real_input, &model, &output, TranscriptionOptions::default(),).is_err()
    );
    assert_eq!(fs::read(output)?, b"existing");
    Ok(())
}

#[test]
fn reports_process_failure_and_timeout() -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let input = dir.path().join("input.wav");
    let model = dir.path().join("model.bin");
    fs::write(&input, b"audio")?;
    fs::write(&model, b"model")?;
    let failing = dir.path().join("failing-whisper-cli");
    write_executable(&failing, "#!/bin/sh\necho 'model load failed' >&2\nexit 7\n")?;
    let failing_engine =
        WhisperCliEngine::with_program(failing.into_os_string(), Duration::from_secs(1));
    let failed_output = dir.path().join("failed.json");
    let failure =
        failing_engine.transcribe(&input, &model, &failed_output, TranscriptionOptions::default());
    assert!(failure.is_err());
    assert!(!failed_output.exists());

    let slow = dir.path().join("slow-whisper-cli");
    write_executable(&slow, "#!/bin/sh\nwhile :; do :; done\n")?;
    let slow_engine =
        WhisperCliEngine::with_program(slow.into_os_string(), Duration::from_millis(80));
    assert!(
        slow_engine
            .transcribe(
                &input,
                &model,
                &dir.path().join("timeout.json"),
                TranscriptionOptions::default(),
            )
            .is_err()
    );
    Ok(())
}
