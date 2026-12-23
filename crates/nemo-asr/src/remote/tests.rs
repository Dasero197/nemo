use std::{
    io::Cursor,
    sync::{Arc, Mutex},
};

use super::*;
use super::{
    audio::{Piece, SAMPLE_RATE, plan_pieces},
    merge::{SEGMENT_MAX_MS, group_words, merge_pieces, primary_language},
};
use nemo_ai::TranscribedWord;

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn word(text: &str, start_ms: u64, end_ms: u64) -> TranscribedWord {
    TranscribedWord { text: text.to_owned(), start_ms, end_ms }
}

/// WAV normalisé dont chaque seconde porte son numéro dans ses échantillons.
fn numbered_wav(path: &Path, seconds: u32) -> TestResult {
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: SAMPLE_RATE,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut writer = hound::WavWriter::create(path, spec)?;
    for second in 0..seconds {
        let value = i16::try_from(second)?;
        for _ in 0..SAMPLE_RATE {
            writer.write_sample(value)?;
        }
    }
    writer.finalize()?;
    Ok(())
}

/// Faux fournisseur : un mot `s<N>` par seconde complète du morceau, où N
/// est le numéro lu dans l'audio. Peut échouer une fois sur un morceau donné.
struct NumberedService {
    calls: Mutex<Vec<u64>>,
    fail_once_on_call: Mutex<Option<usize>>,
}

impl NumberedService {
    fn new(fail_once_on_call: Option<usize>) -> Self {
        Self { calls: Mutex::new(Vec::new()), fail_once_on_call: Mutex::new(fail_once_on_call) }
    }

    fn calls(&self) -> Vec<u64> {
        self.calls.lock().map(|calls| calls.clone()).unwrap_or_default()
    }
}

impl RemoteTranscriptionService for NumberedService {
    fn identity(&self) -> CoreResult<RemoteModelIdentity> {
        Ok(RemoteModelIdentity {
            profile_id: "gemini-asr".to_owned(),
            provider_kind: "gemini".to_owned(),
            model: "gemini-transcribe-1".to_owned(),
        })
    }

    fn transcribe_piece(
        &self,
        request: RemotePieceRequest<'_>,
    ) -> CoreResult<RemotePieceTranscript> {
        let mut reader = hound::WavReader::new(Cursor::new(request.wav))
            .map_err(|error| remote_error("test", error.to_string()))?;
        let samples = reader
            .samples::<i16>()
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| remote_error("test", error.to_string()))?;
        let mut calls = self.calls.lock().map_err(|_| remote_error("test", "verrou"))?;
        let first = samples.first().copied().unwrap_or_default();
        calls.push(u64::try_from(first).unwrap_or_default());
        let mut fail = self.fail_once_on_call.lock().map_err(|_| remote_error("test", "verrou"))?;
        if *fail == Some(calls.len()) {
            *fail = None;
            return Err(remote_error("transcribe", "quota épuisé"));
        }
        let rate = usize::try_from(SAMPLE_RATE).unwrap_or(usize::MAX);
        let words = samples
            .chunks(rate)
            .enumerate()
            .filter(|(_, chunk)| chunk.len() == rate)
            .map(|(offset, chunk)| {
                let offset = u64::try_from(offset).unwrap_or_default();
                let number = chunk.first().copied().unwrap_or_default();
                word(&format!("s{number}"), offset * 1_000 + 100, offset * 1_000 + 600)
            })
            .collect::<Vec<_>>();
        Ok(RemotePieceTranscript {
            text: words.iter().map(|word| word.text.as_str()).collect::<Vec<_>>().join(" "),
            words,
            detected_language: Some("fr-FR".to_owned()),
            operation_id: Some(format!("op-{}", calls.len())),
        })
    }
}

fn options() -> TranscriptionOptions {
    TranscriptionOptions {
        language: "auto".to_owned(),
        language_override: None,
        replace_initial_prompt: false,
        replace_lexicon: false,
        threads: 1,
        initial_prompt: None,
        lexicon_terms: vec!["Nemo".to_owned()],
    }
}

#[test]
fn pieces_cover_the_audio_with_a_fixed_overlap() {
    assert_eq!(
        plan_pieces(1_500_000, 600_000),
        [
            Piece { start_ms: 0, end_ms: 600_000 },
            Piece { start_ms: 598_000, end_ms: 1_198_000 },
            Piece { start_ms: 1_196_000, end_ms: 1_500_000 },
        ]
    );
    assert_eq!(plan_pieces(30_000, 600_000), [Piece { start_ms: 0, end_ms: 30_000 }]);
}

#[test]
fn words_are_grouped_at_sentence_ends_pauses_and_length() {
    let words = [
        word("Bonjour", 0, 400),
        word(",", 400, 410),
        word("Nemo", 450, 800),
        word(".", 800, 810),
        word("Ensuite", 1_000, 1_400),
        word("pause", 3_000, 3_400),
        word("courte", 3_500, 3_900),
    ];
    let segments = group_words(&words);
    let texts = segments.iter().map(|segment| segment.text.as_str()).collect::<Vec<_>>();
    assert_eq!(texts, ["Bonjour, Nemo.", "Ensuite", "pause courte"]);
    assert_eq!(segments.first().map(|segment| (segment.start_ms, segment.end_ms)), Some((0, 810)));

    // Parole continue sans ponctuation : des segments de 30 s au plus.
    let continuous =
        (0..200_u64).map(|index| word("mot", index * 400, index * 400 + 350)).collect::<Vec<_>>();
    let segments = group_words(&continuous);
    assert!(segments.len() >= 3);
    assert!(segments.iter().all(|segment| segment.end_ms - segment.start_ms <= SEGMENT_MAX_MS));
    assert_eq!(segments.iter().map(|segment| segment.text.split(' ').count()).sum::<usize>(), 200);
}

#[test]
fn a_transcript_without_word_timestamps_is_refused() {
    let pieces = [Piece { start_ms: 0, end_ms: 10_000 }];
    let transcripts = [RemotePieceTranscript {
        text: "du texte".to_owned(),
        words: Vec::new(),
        detected_language: None,
        operation_id: None,
    }];
    assert!(merge_pieces(&pieces, &transcripts).is_err());
}

#[test]
fn a_word_timestamped_after_the_end_of_its_piece_is_dropped_even_for_the_last_piece() {
    let transcript = |words: Vec<TranscribedWord>| RemotePieceTranscript {
        text: "x".to_owned(),
        words,
        detected_language: None,
        operation_id: None,
    };
    let pieces = [Piece { start_ms: 0, end_ms: 10_000 }];
    let merged = merge_pieces(
        &pieces,
        &[transcript(vec![
            word("fin", 9_000, 9_900),
            word("arrondi", 10_100, 10_300),
            word("tail", 15_000, 15_300),
        ])],
    );
    let texts: Vec<String> = merged.unwrap_or_default().into_iter().map(|word| word.text).collect();
    assert_eq!(texts, ["fin", "arrondi"]);
}

#[test]
fn bcp47_languages_keep_their_primary_subtag() {
    assert_eq!(primary_language("fr-FR"), Some("fr".to_owned()));
    assert_eq!(primary_language("en"), Some("en".to_owned()));
    assert_eq!(primary_language("x"), None);
}

#[test]
fn pieces_are_retimed_without_duplicates_and_written_like_whisper_cpp() -> TestResult {
    let directory = tempfile::tempdir()?;
    let audio = directory.path().join("audio.wav");
    numbered_wav(&audio, 150)?;
    let service = Arc::new(NumberedService::new(None));
    let engine = RemoteAsrEngine::new(service.clone(), 60, directory.path().join("work"));
    let output = directory.path().join("whisper-output.json");
    let mut events = Vec::new();
    let transcription = engine.transcribe_with_progress(
        &audio,
        Path::new(""),
        &output,
        options(),
        &mut |event| events.push(event),
    )?;

    assert_eq!(service.calls(), [0, 58, 116], "trois morceaux de 60 s recouvrants");
    let text = transcription
        .segments
        .iter()
        .map(|segment| segment.text.as_str())
        .collect::<Vec<_>>()
        .join(" ");
    let expected = (0..150).map(|second| format!("s{second}")).collect::<Vec<_>>().join(" ");
    assert_eq!(text, expected, "chaque seconde une seule fois, dans l'ordre");
    let starts = transcription.segments.iter().map(|segment| segment.start_ms).collect::<Vec<_>>();
    assert!(starts.windows(2).all(|pair| pair.first() < pair.get(1)));
    assert_eq!(transcription.segments.first().map(|segment| segment.start_ms), Some(100));
    assert_eq!(transcription.detected_language.as_deref(), Some("fr"));
    assert!(events.iter().any(|event| event.percent == Some(100)));

    let raw: serde_json::Value = serde_json::from_slice(&fs::read(&output)?)?;
    assert_eq!(raw["nemo_remote"]["model"], "gemini-transcribe-1");
    assert_eq!(raw["nemo_remote"]["pieces"].as_array().map(Vec::len), Some(3));
    assert!(raw["transcription"][0]["offsets"]["from"].is_u64());
    assert!(
        fs::read_dir(directory.path().join("work"))?.next().is_none(),
        "les morceaux sont supprimés une fois la sortie écrite"
    );
    Ok(())
}

#[test]
fn an_interrupted_transcription_resumes_at_the_missing_piece() -> TestResult {
    let directory = tempfile::tempdir()?;
    let audio = directory.path().join("audio.wav");
    numbered_wav(&audio, 150)?;
    let service = Arc::new(NumberedService::new(Some(2)));
    let engine = RemoteAsrEngine::new(service.clone(), 60, directory.path().join("work"));

    let failed =
        engine.transcribe(&audio, Path::new(""), &directory.path().join("first.json"), options());
    assert!(failed.is_err());
    assert!(!directory.path().join("first.json").exists(), "aucune sortie partielle");
    assert_eq!(service.calls(), [0, 58]);

    let resumed = engine.transcribe(
        &audio,
        Path::new(""),
        &directory.path().join("second.json"),
        options(),
    )?;
    assert_eq!(service.calls(), [0, 58, 58, 116], "le premier morceau est réutilisé");
    assert!(!resumed.segments.is_empty());
    Ok(())
}

#[test]
fn a_non_normalized_wav_is_refused_before_any_call() -> TestResult {
    let directory = tempfile::tempdir()?;
    let audio = directory.path().join("stereo.wav");
    let spec = hound::WavSpec {
        channels: 2,
        sample_rate: 44_100,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut writer = hound::WavWriter::create(&audio, spec)?;
    writer.write_sample(0_i16)?;
    writer.write_sample(0_i16)?;
    writer.finalize()?;
    let service = Arc::new(NumberedService::new(None));
    let engine = RemoteAsrEngine::new(service.clone(), 60, directory.path().join("work"));
    assert!(
        engine
            .transcribe(&audio, Path::new(""), &directory.path().join("out.json"), options())
            .is_err()
    );
    assert!(service.calls().is_empty());
    Ok(())
}

/// Fournisseur qui déclenche `nemo jobs cancel` pendant le premier morceau.
struct CancelledDuringFirstPiece {
    inner: NumberedService,
    cancel_requested: Arc<std::sync::atomic::AtomicBool>,
}

impl RemoteTranscriptionService for CancelledDuringFirstPiece {
    fn identity(&self) -> CoreResult<RemoteModelIdentity> {
        self.inner.identity()
    }

    fn transcribe_piece(
        &self,
        request: RemotePieceRequest<'_>,
    ) -> CoreResult<RemotePieceTranscript> {
        self.cancel_requested.store(true, std::sync::atomic::Ordering::SeqCst);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !request.cancellation.is_cancelled() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        self.inner.transcribe_piece(request)
    }
}

#[test]
fn a_cancelled_job_asks_for_no_further_piece_and_keeps_the_received_ones() -> TestResult {
    let directory = tempfile::tempdir()?;
    let audio = directory.path().join("audio.wav");
    numbered_wav(&audio, 150)?;
    let cancel_requested = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let service = Arc::new(CancelledDuringFirstPiece {
        inner: NumberedService::new(None),
        cancel_requested: Arc::clone(&cancel_requested),
    });
    let engine = RemoteAsrEngine::new(service.clone(), 60, directory.path().join("work"));
    let probe_flag = Arc::clone(&cancel_requested);
    let _watch = nemo_shutdown::task::watch(std::time::Duration::from_millis(2), move || {
        probe_flag.load(std::sync::atomic::Ordering::SeqCst)
    });

    let result =
        engine.transcribe(&audio, Path::new(""), &directory.path().join("out.json"), options());
    let message = result.err().ok_or("la transcription annulée doit échouer")?.to_string();
    assert!(message.contains("interrompue"), "{message}");
    assert_eq!(service.inner.calls(), [0], "aucun autre morceau n'est demandé");
    assert!(!directory.path().join("out.json").exists());
    Ok(())
}

#[cfg(unix)]
fn assert_private_tree(root: &Path) -> TestResult {
    use std::os::unix::fs::PermissionsExt;
    let mut pending = vec![root.to_path_buf()];
    while let Some(path) = pending.pop() {
        let metadata = fs::symlink_metadata(&path)?;
        assert_eq!(
            metadata.permissions().mode() & 0o077,
            0,
            "{} est lisible par d'autres comptes",
            path.display()
        );
        if metadata.is_dir() {
            for entry in fs::read_dir(&path)? {
                pending.push(entry?.path());
            }
        }
    }
    Ok(())
}

#[cfg(unix)]
#[test]
fn the_raw_output_and_the_resume_lock_are_private() -> TestResult {
    let directory = tempfile::tempdir()?;
    let audio = directory.path().join("audio.wav");
    numbered_wav(&audio, 150)?;
    let work = directory.path().join("work");

    // Une reprise interrompue laisse le dossier de reprise et son verrou.
    let interrupted =
        RemoteAsrEngine::new(Arc::new(NumberedService::new(Some(2))), 60, work.clone());
    assert!(
        interrupted
            .transcribe(&audio, Path::new(""), &directory.path().join("first.json"), options())
            .is_err()
    );
    assert!(
        fs::read_dir(&work)?
            .flatten()
            .any(|entry| entry.path().extension().is_some_and(|e| e == "lock")),
        "le verrou de reprise existe"
    );
    assert_private_tree(&work)?;

    let engine = RemoteAsrEngine::new(Arc::new(NumberedService::new(None)), 60, work);
    let output = directory.path().join("whisper-output.json");
    engine.transcribe(&audio, Path::new(""), &output, options())?;
    assert_private_tree(&output)?;
    Ok(())
}

#[test]
fn an_abandoned_lock_without_its_checkpoint_folder_is_purged_but_a_held_one_is_kept() -> TestResult
{
    let root = tempfile::tempdir()?;
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(15 * 24 * 3_600);
    let age = |path: &Path| -> std::io::Result<()> {
        std::fs::File::options().write(true).open(path)?.set_modified(old)
    };
    let orphan = root.path().join("aaaa.lock");
    std::fs::write(&orphan, b"")?;
    age(&orphan)?;
    let held = root.path().join("bbbb.lock");
    std::fs::write(&held, b"")?;
    age(&held)?;
    let guard = nemo_fs::lock::try_exclusive(&held)?.ok_or("verrou libre attendu")?;
    let recent = root.path().join("cccc.lock");
    std::fs::write(&recent, b"")?;

    purge_stale_remote_work(root.path());

    assert!(!orphan.exists(), "un verrou orphelin ancien est retiré");
    assert!(held.exists(), "un verrou tenu n'est jamais touché");
    assert!(recent.exists(), "un verrou récent reste");
    drop(guard);
    Ok(())
}
