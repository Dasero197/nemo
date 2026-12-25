use super::*;

use chrono::{NaiveDate, Utc};
use nemo_core::{
    AudioCaptureEngine, AudioCaptureOptions, AudioCaptureResult, AudioCaptureSession, AudioEngine,
    AudioInputConfiguration, AudioInputDevice, AudioInspection, AudioNormalizationOptions,
    AudioNormalizationResult, AudioStreamInfo, AudioToolchainVersion, CoreError, CoreResult,
    CurrentContext, SelectedReference, TranscriptionDiagnostic, TranscriptionEngine,
    TranscriptionOptions, TranscriptionOutput, TranscriptionSegment,
};
use nemo_domain::{
    QuestionEvidence, QuestionOption, QuestionPayload, QuestionState, QuestionType,
    QuestionVersionState, TopicRelationKind,
};
use nemo_vault::Vault;
use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};

#[derive(Debug)]
struct FakeAudioEngine;

impl AudioEngine for FakeAudioEngine {
    fn versions(&self) -> CoreResult<AudioToolchainVersion> {
        Ok(AudioToolchainVersion {
            ffmpeg: "ffmpeg test 1.0".to_owned(),
            ffprobe: "ffprobe test 1.0".to_owned(),
        })
    }

    fn inspect(&self, input: &Path) -> CoreResult<AudioInspection> {
        let metadata = std::fs::metadata(input).map_err(|error| CoreError::External {
            component: "fake-audio",
            operation: "inspect",
            message: error.to_string(),
        })?;
        Ok(AudioInspection {
            format_name: "mov,mp4,m4a".to_owned(),
            duration_ms: 12_000,
            size_bytes: metadata.len(),
            audio_streams: vec![AudioStreamInfo {
                stream_index: 0,
                codec_name: "aac".to_owned(),
                sample_rate_hz: 44_100,
                channels: 2,
                channel_layout: Some("stereo".to_owned()),
                sample_format: Some("fltp".to_owned()),
                bit_rate_bps: Some(128_000),
            }],
        })
    }

    fn normalize(
        &self,
        _input: &Path,
        output: &Path,
        options: AudioNormalizationOptions,
    ) -> CoreResult<AudioNormalizationResult> {
        std::fs::write(output, b"RIFF0000WAVE normalized fixture").map_err(|error| {
            CoreError::External {
                component: "fake-audio",
                operation: "normalize",
                message: error.to_string(),
            }
        })?;
        let output_metadata = std::fs::metadata(output).map_err(|error| CoreError::External {
            component: "fake-audio",
            operation: "inspect_output",
            message: error.to_string(),
        })?;
        Ok(AudioNormalizationResult {
            format_name: "wav".to_owned(),
            duration_ms: 12_000,
            size_bytes: output_metadata.len(),
            codec_name: "pcm_s16le".to_owned(),
            sample_rate_hz: options.sample_rate_hz,
            channels: options.channels,
            voice_enhancement_tool: options.voice_enhancement.map(|enhancement| {
                nemo_core::VoiceEnhancementTool {
                    name: format!("{} de test", enhancement.method()),
                    version: "modèle de test".to_owned(),
                }
            }),
        })
    }

    fn check_voice_enhancement(
        &self,
        enhancement: nemo_core::VoiceEnhancement,
        _progress: &mut ProgressCallback<'_>,
    ) -> CoreResult<nemo_core::VoiceEnhancementTool> {
        Ok(nemo_core::VoiceEnhancementTool {
            name: format!("{} de test", enhancement.method()),
            version: "modèle de test".to_owned(),
        })
    }
}

/// Adaptateur audio sans débruitage vocal : le contrôle par défaut le refuse.
#[derive(Debug)]
struct AudioEngineWithoutVoiceEnhancement;

impl AudioEngine for AudioEngineWithoutVoiceEnhancement {
    fn versions(&self) -> CoreResult<AudioToolchainVersion> {
        FakeAudioEngine.versions()
    }

    fn inspect(&self, input: &Path) -> CoreResult<AudioInspection> {
        FakeAudioEngine.inspect(input)
    }

    fn normalize(
        &self,
        input: &Path,
        output: &Path,
        options: AudioNormalizationOptions,
    ) -> CoreResult<AudioNormalizationResult> {
        FakeAudioEngine.normalize(input, output, options)
    }
}

#[derive(Debug)]
struct FailingTranscriptionEngine {
    invocation_count: Arc<AtomicUsize>,
}

impl TranscriptionEngine for FailingTranscriptionEngine {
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
        self.invocation_count.fetch_add(1, Ordering::SeqCst);
        std::fs::write(
            output_json,
            concat!(
                r#"{"result":{"language":"fr"},"transcription":["#,
                r#"{"offsets":{"from":0,"to":1000},"text":"Début récupérable."},"#,
                r#"{"offsets":{"from":1000,"to":1000},"text":"Passage à replacer."}]}"#,
            )
            .as_bytes(),
        )
        .map_err(|error| CoreError::External {
            component: "fake-whisper",
            operation: "write_output",
            message: error.to_string(),
        })?;
        Err(CoreError::External {
            component: "fake-whisper",
            operation: "validate_output",
            message: "échec simulé après conservation du JSON brut".to_owned(),
        })
    }
}

/// Moteur qui travaille « longtemps » : il ne rend la main que lorsque
/// `nemo jobs cancel` a été constaté (ou après un délai de garde).
#[derive(Debug)]
struct EndlessTranscriptionEngine {
    stopped_by_cancel: Arc<AtomicBool>,
}

impl TranscriptionEngine for EndlessTranscriptionEngine {
    fn version(&self) -> CoreResult<String> {
        Ok("whisper-cli test 1.0".to_owned())
    }

    fn transcribe(
        &self,
        _input_audio: &Path,
        _model_path: &Path,
        _output_json: &Path,
        _options: TranscriptionOptions,
    ) -> CoreResult<TranscriptionOutput> {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while std::time::Instant::now() < deadline {
            if nemo_shutdown::task::is_cancelled() {
                self.stopped_by_cancel.store(true, Ordering::SeqCst);
                return Err(CoreError::External {
                    component: "fake-whisper",
                    operation: "transcribe",
                    message: "traitement annulé".to_owned(),
                });
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        Err(CoreError::External {
            component: "fake-whisper",
            operation: "transcribe",
            message: "l'annulation n'a jamais été constatée".to_owned(),
        })
    }
}

#[derive(Debug)]
struct FakeAudioCaptureEngine;

struct FakeAudioCaptureSession {
    partial_path: std::path::PathBuf,
    ready_path: std::path::PathBuf,
}

impl AudioCaptureSession for FakeAudioCaptureSession {
    fn check_status(&self) -> CoreResult<()> {
        Ok(())
    }

    fn pause(&mut self) -> CoreResult<()> {
        Ok(())
    }

    fn resume(&mut self) -> CoreResult<()> {
        Ok(())
    }

    fn frames_written(&self) -> u64 {
        16
    }

    fn stop(self: Box<Self>) -> CoreResult<AudioCaptureResult> {
        let wav = tiny_test_wav();
        std::fs::write(&self.ready_path, &wav).map_err(|error| CoreError::External {
            component: "fake-audio-capture",
            operation: "write_ready",
            message: error.to_string(),
        })?;
        let _remove_partial_result = std::fs::remove_file(&self.partial_path);
        Ok(AudioCaptureResult {
            output_path: self.ready_path.clone(),
            device_id: Some("fake:microphone-1".to_owned()),
            device_name: "Microphone de test".to_owned(),
            input_sample_format: "F32".to_owned(),
            sample_rate_hz: 16_000,
            channels: 1,
            frames_written: 16,
            duration_ms: 1,
            size_bytes: wav.len() as u64,
            peak_amplitude: Some(1_000),
        })
    }
}

impl AudioCaptureEngine for FakeAudioCaptureEngine {
    fn list_input_devices(&self) -> CoreResult<Vec<AudioInputDevice>> {
        Ok(vec![AudioInputDevice {
            id: Some("fake:microphone-1".to_owned()),
            name: "Microphone de test".to_owned(),
            is_default: true,
            default_config: Some(AudioInputConfiguration {
                sample_rate_hz: 16_000,
                channels: 1,
                sample_format: "F32".to_owned(),
            }),
            configuration_error: None,
        }])
    }

    fn start_capture(
        &self,
        options: AudioCaptureOptions,
    ) -> CoreResult<Box<dyn AudioCaptureSession>> {
        std::fs::write(&options.partial_path, tiny_test_wav()).map_err(|error| {
            CoreError::External {
                component: "fake-audio-capture",
                operation: "create_partial",
                message: error.to_string(),
            }
        })?;
        Ok(Box::new(FakeAudioCaptureSession {
            partial_path: options.partial_path,
            ready_path: options.ready_path,
        }))
    }
}

#[test]
fn the_asr_runtime_is_resolved_on_first_use_not_when_the_vault_opens()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    drop(NemoApp::initialize(dir.path().join("vault"), None)?);
    let app = NemoApp::open(dir.path().join("vault"))?;
    assert!(app.asr_runtime.get().is_none(), "ouvrir un vault ne doit pas résoudre l'ASR");

    // Une commande sans transcription n'y touche pas.
    app.today()?;
    assert!(app.asr_runtime.get().is_none());

    let preferences = app.asr_preferences()?.clone();
    assert!(app.asr_runtime.get().is_some());
    assert_eq!(app.asr_preferences()?, &preferences);
    Ok(())
}

#[test]
fn academic_lifecycle_use_cases_share_the_same_service_state()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let app = NemoApp::initialize(dir.path().join("vault"), None)?;

    let year = app
        .create_year_use_case(&crate::CreateYearInput {
            label: "2026-2027".to_owned(),
            start_date: None,
            end_date: None,
            timezone: None,
        })?
        .data;
    let active_year =
        app.use_year_use_case(&crate::UseYearInput { year_reference: year.id.to_string() })?.data;
    assert_eq!(active_year.id, year.id);

    let renamed_year = app
        .rename_year_use_case(&crate::RenameYearInput {
            year_reference: year.id.to_string(),
            label: "2026–2027".to_owned(),
        })?
        .data;
    assert_eq!(renamed_year.label, "2026–2027");
    assert_eq!(
        app.show_year_use_case(&crate::ShowYearInput { year_reference: year.id.to_string() })?
            .data
            .id,
        year.id
    );

    let course = app
        .create_course_use_case(&crate::CreateCourseInput {
            name: "Apprentissage automatique".to_owned(),
            year_reference: None,
        })?
        .data;
    let course_details = app
        .show_course_details_use_case(&crate::ShowCourseDetailsInput {
            course_reference: course.id.to_string(),
        })?
        .data;
    assert_eq!(course_details.course.id, course.id);
    assert_eq!(
        app.show_course_use_case(&crate::ShowCourseInput {
            course_reference: course.id.to_string(),
        })?
        .data
        .id,
        course.id
    );
    let renamed_course = app
        .rename_course_use_case(&crate::RenameCourseInput {
            course_reference: course.id.to_string(),
            name: "IA appliquée".to_owned(),
        })?
        .data;
    assert_eq!(renamed_course.name, "IA appliquée");
    app.use_reference_use_case(&crate::UseReferenceInput { reference: course.id.to_string() })?;

    let session = app
        .create_session_use_case(&crate::CreateSessionInput {
            course_reference: Some(course.id.to_string()),
            date: None,
            title: Some("Cours introductif".to_owned()),
        })?
        .data;
    let renamed_session = app
        .rename_session_use_case(&crate::RenameSessionInput {
            session_reference: session.id.to_string(),
            title: "Introduction à l'IA".to_owned(),
        })?
        .data;
    assert_eq!(renamed_session.title, "Introduction à l'IA");
    app.use_reference_use_case(&crate::UseReferenceInput { reference: session.id.to_string() })?;

    let today = app.today_use_case(&crate::TodayInput {})?;
    assert_eq!(today.data.current_context.session_id, Some(session.id));
    assert_eq!(
        app.current_context_use_case(&crate::CurrentContextInput {})?.data.session_id,
        Some(session.id)
    );

    app.archive_session_use_case(&crate::ArchiveSessionInput {
        session_reference: session.id.to_string(),
    })?;
    app.archive_course_use_case(&crate::ArchiveCourseInput {
        course_reference: course.id.to_string(),
        active_jobs: crate::ActiveJobsOnArchive::Refuse,
    })?;
    app.archive_year_use_case(&crate::ArchiveYearInput { year_reference: year.id.to_string() })?;
    app.clear_current_context_use_case(&crate::ClearCurrentContextInput {})?;
    assert_eq!(
        app.current_context_use_case(&crate::CurrentContextInput {})?.data,
        CurrentContext::default()
    );
    Ok(())
}

fn tiny_test_wav() -> Vec<u8> {
    let channels = 1_u16;
    let sample_rate = 16_000_u32;
    let samples = [0_i16; 16];
    let data_size = (samples.len() * 2) as u32;
    let mut wav = Vec::with_capacity(44 + data_size as usize);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data_size).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16_u32.to_le_bytes());
    wav.extend_from_slice(&1_u16.to_le_bytes());
    wav.extend_from_slice(&channels.to_le_bytes());
    wav.extend_from_slice(&sample_rate.to_le_bytes());
    wav.extend_from_slice(&(sample_rate * u32::from(channels) * 2).to_le_bytes());
    wav.extend_from_slice(&(channels * 2).to_le_bytes());
    wav.extend_from_slice(&16_u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_size.to_le_bytes());
    for sample in samples {
        wav.extend_from_slice(&sample.to_le_bytes());
    }
    wav
}

#[derive(Debug)]
struct FakeTranscriptionEngine;

impl TranscriptionEngine for FakeTranscriptionEngine {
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
        std::fs::write(
            output_json,
            concat!(
                r#"{"result":{"language":"fr"},"transcription":["#,
                r#"{"timestamps":{"from":"00:00:00.250","to":"00:00:01.750"},"#,
                r#""offsets":{"from":250,"to":1750},"text":" La transcription "#,
                r#"locale fonctionne."},"#,
                r#"{"timestamps":{"from":"00:00:01.750","to":"00:00:01.750"},"#,
                r#""offsets":{"from":1750,"to":1750},"text":" passage à vérifier"}]}"#,
            )
            .as_bytes(),
        )
        .map_err(|error| CoreError::External {
            component: "fake-whisper",
            operation: "write_output",
            message: error.to_string(),
        })?;
        Ok(TranscriptionOutput {
            detected_language: Some("fr".to_owned()),
            diagnostics: vec![TranscriptionDiagnostic {
                code: "invalid_segment_duration".to_owned(),
                source_segment_index: 2,
                source_segment_end_index: None,
                start_ms: Some(1_750),
                end_ms: Some(1_750),
                text: Some("passage à vérifier".to_owned()),
                message: concat!(
                    "la durée du segment est nulle ; ",
                    "texte conservé pour révision"
                )
                .to_owned(),
                disposition: Some(nemo_core::SegmentDisposition::Isolated),
            }],
            segments: vec![TranscriptionSegment {
                start_ms: 250,
                end_ms: 1_750,
                text: "La transcription locale fonctionne.".to_owned(),
                speaker_label: None,
                confidence: None,
            }],
        })
    }
}

#[test]
fn year_rename_and_archive_preserve_courses_sessions_and_context_rules()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let app = NemoApp::initialize(dir.path().join("vault"), None)?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.id.short_ref())?;
    let course = app.create_course("Analyse", None)?;
    let session = app.create_session(&course.id.short_ref(), None, Some("Cours 1".to_owned()))?;

    let renamed = app.rename_year(&year.id.short_ref(), "2026/2027")?;
    assert_eq!(renamed.label, "2026/2027");
    assert_eq!(app.list_courses(None)?.len(), 1);
    assert_eq!(app.list_sessions(Some(&course.id.to_string()))?.len(), 1);

    let archived = app.archive_year(&renamed.id.short_ref())?;
    assert!(!archived.is_active);
    assert_eq!(app.show_course_details(&course.id.short_ref())?.active_session_count, 1);
    assert_eq!(app.show_session(&session.id.short_ref())?.title, "Cours 1");
    Ok(())
}

#[test]
fn audio_filters_combine_and_reject_inconsistent_scopes() -> Result<(), Box<dyn std::error::Error>>
{
    let dir = tempfile::tempdir()?;
    let app = NemoApp::initialize(dir.path().join("vault"), None)?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.id.short_ref())?;
    let audit = app.create_course("Audit", None)?;
    let finance = app.create_course("Finance", None)?;
    let session = app.create_session(&audit.id.short_ref(), None, Some("Cours 1".to_owned()))?;
    let other_year = app.create_year("2027-2028", None, None, None)?;

    let session_ref = session.id.short_ref();
    let audit_ref = audit.id.short_ref();
    // Filtres cohérents : tous appliqués, la séance délimite la liste.
    assert!(
        app.list_audio_resources(Some(&session_ref), Some(&audit_ref), Some(&year.id.short_ref()))
            .is_ok()
    );
    // Séance hors du cours demandé, cours hors de l'année demandée : refus explicite.
    assert!(
        app.list_audio_resources(Some(&session_ref), Some(&finance.id.short_ref()), None).is_err()
    );
    assert!(
        app.list_audio_resources(None, Some(&audit_ref), Some(&other_year.id.short_ref())).is_err()
    );
    assert!(
        app.list_audio_resources(Some(&session_ref), None, Some(&other_year.id.short_ref()))
            .is_err()
    );
    Ok(())
}

#[test]
fn phase_zero_flow_works_without_ai() -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let app = NemoApp::initialize(dir.path().join("vault"), None)?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year("2026-2027")?;
    let course = app.create_course("Apprentissage automatique", None)?;
    let date = NaiveDate::from_ymd_opt(2026, 11, 6)
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "date invalide"))?;
    let session = app.create_session(&course.id.short_ref(), Some(date), None)?;
    assert_eq!(app.use_reference(&session.id.short_ref())?, SelectedReference::Session(session.id));
    assert_eq!(app.current_context()?.academic_year_id, Some(year.id));
    assert_eq!(app.current_context()?.session_id, Some(session.id));
    assert_eq!(app.list_courses(None)?.len(), 1);
    assert_eq!(app.list_sessions(None)?.len(), 1);
    Ok(())
}

#[test]
fn question_cli_use_cases_preserve_versions_and_archive_atomically()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let app = NemoApp::initialize(directory.path().join("vault"), None)?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Apprentissage automatique", None)?;
    app.use_reference(&course.id.short_ref())?;
    let topic =
        app.create_topic("Régularisation", Some(&course.id.short_ref()), None, Vec::new(), None)?;
    let source_path = directory.path().join("support.txt");
    std::fs::write(&source_path, "La régularisation L2 pénalise les grands coefficients.")?;
    let material =
        app.ingest_add(&source_path, "professor_material", Some(&course.id.short_ref()), None)?;
    let payload = QuestionPayload::new(
        QuestionType::SingleChoice,
        "Quel est l'effet de la régularisation L2 ?",
        vec![
            QuestionOption::new("a", "Pénaliser les grands coefficients", true)?,
            QuestionOption::new("b", "Supprimer les observations", false)?,
        ],
        "La pénalité L2 réduit les amplitudes des coefficients.",
        vec![topic.id],
        vec![QuestionEvidence::new(
            material.material.id,
            None,
            Some(0),
            Some(1_000),
            Some("pénalise les grands coefficients".to_owned()),
        )?],
    )?;

    let (question, first_version) = app
        .create_question_draft_use_case(&crate::CreateQuestionDraftInput {
            payload: payload.clone(),
            course_reference: Some(course.id.short_ref()),
        })?
        .data;
    assert_eq!(question.state, QuestionState::Draft);
    assert_eq!(first_version.version_no, 1);
    assert_eq!(first_version.state, QuestionVersionState::Draft);
    let details = app.show_question(&question.id.short_ref(), Some(&course.id.short_ref()))?;
    assert_eq!(details.versions.len(), 1);
    assert_eq!(details.versions[0].id, first_version.id);

    let second_version = app
        .revise_question_use_case(&crate::ReviseQuestionInput {
            question_reference: question.id.short_ref(),
            payload,
            course_reference: Some(course.id.short_ref()),
        })?
        .data;
    assert_eq!(second_version.version_no, 2);
    assert_eq!(second_version.state, QuestionVersionState::Draft);
    assert_eq!(
        app.list_question_versions(&question.id.short_ref(), Some(&course.id.short_ref()),)?.len(),
        2
    );
    let listed =
        app.list_questions(Some(&course.id.short_ref()), Some(QuestionState::Draft), 10)?;
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].latest_version_no, Some(2));
    assert_eq!(listed[0].latest_version_state, Some(QuestionVersionState::Draft));

    let topic_input = crate::ListTopicsInput { course_reference: Some(course.id.short_ref()) };
    let typed_topics = app.list_topics_use_case(&topic_input)?;
    assert_eq!(typed_topics.data, app.list_topics(topic_input.course_reference.as_deref())?);

    let suggestion_input = crate::ListTopicSuggestionsInput {
        course_reference: Some(course.id.short_ref()),
        state: None,
    };
    let typed_suggestions = app.list_topic_suggestions_use_case(&suggestion_input)?;
    assert_eq!(
        typed_suggestions.data,
        app.list_topic_suggestions(suggestion_input.course_reference.as_deref(), None)?
    );

    let question_input = crate::ListQuestionsInput {
        course_reference: Some(course.id.short_ref()),
        state: Some(QuestionState::Draft),
        limit: 10,
    };
    let typed_questions = app.list_questions_use_case(&question_input)?;
    assert_eq!(typed_questions.data.len(), listed.len());
    assert_eq!(typed_questions.data[0].question.id, listed[0].question.id);
    assert_eq!(typed_questions.data[0].latest_version_no, listed[0].latest_version_no);

    let archived = app
        .archive_question_use_case(&crate::ArchiveQuestionInput {
            question_reference: question.id.short_ref(),
            course_reference: Some(course.id.short_ref()),
        })?
        .data;
    assert_eq!(archived.state, QuestionState::Archived);
    assert_eq!(archived.active_version_id, None);
    let archived_versions =
        app.list_question_versions(&question.id.short_ref(), Some(&course.id.short_ref()))?;
    assert!(
        archived_versions.iter().all(|version| version.state == QuestionVersionState::Archived)
    );
    assert!(
        app.revise_question(
            &question.id.short_ref(),
            QuestionPayload::new(
                QuestionType::SingleChoice,
                "Une nouvelle question ?",
                vec![
                    QuestionOption::new("a", "Oui", true)?,
                    QuestionOption::new("b", "Non", false)?
                ],
                "Une explication.",
                vec![topic.id],
                vec![QuestionEvidence::new(
                    material.material.id,
                    None,
                    Some(0),
                    Some(1_000),
                    None
                )?],
            )?,
            Some(&course.id.short_ref()),
        )
        .is_err()
    );
    assert_eq!(app.current_context()?.course_id, Some(course.id));
    Ok(())
}

#[test]
fn quiz_application_flow_persists_answers_stats_and_anki_cards()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let app = NemoApp::initialize(directory.path().join("vault"), None)?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Apprentissage automatique", None)?;
    app.use_reference(&course.id.short_ref())?;
    let topic =
        app.create_topic("Régularisation", Some(&course.id.short_ref()), None, Vec::new(), None)?;
    let source_path = directory.path().join("support.txt");
    std::fs::write(&source_path, "La régularisation L2 pénalise les coefficients élevés.")?;
    let material =
        app.ingest_add(&source_path, "professor_material", Some(&course.id.short_ref()), None)?;
    let unrelated_source_path = directory.path().join("unrelated.txt");
    std::fs::write(&unrelated_source_path, "Un contenu sans question approuvée associée.")?;
    let unrelated_material = app.ingest_add(
        &unrelated_source_path,
        "professor_material",
        Some(&course.id.short_ref()),
        None,
    )?;
    let payload = QuestionPayload::new(
        QuestionType::SingleChoice,
        "Quel est l'effet de la régularisation L2 ?",
        vec![
            QuestionOption::new("a", "Pénaliser les coefficients élevés", true)?,
            QuestionOption::new("b", "Supprimer les variables", false)?,
        ],
        "La pénalité L2 limite l'amplitude des coefficients.",
        vec![topic.id],
        vec![QuestionEvidence::new(
            material.material.id,
            None,
            Some(0),
            Some(1_000),
            Some("pénalise les coefficients élevés".to_owned()),
        )?],
    )?;
    let (question, version) = app.create_question_draft(payload, Some(&course.id.short_ref()))?;
    let review = app.start_question_review_iteration(Some(&course.id.short_ref()))?;
    assert_eq!(review.items.len(), 1);
    app.choose_review_iteration_item(&version.id.to_string(), "approve", None)?;
    app.confirm_review_iteration()?;

    let details =
        app.start_quiz(Some(&course.id.short_ref()), &["regularisation".to_owned()], 1, 0)?;
    assert_eq!(details.plan.question_count(), 1);
    assert_eq!(details.plan.ordered_questions[0].question_id, question.id);

    let show_input =
        crate::ShowQuizSessionInput { session_reference: details.session.id.to_string() };
    let typed_show = app.show_quiz_session_use_case(&show_input)?;
    assert_eq!(typed_show.data.session.id, details.session.id);

    let answer = QuizAnswer {
        question_id: question.id,
        version_id: version.id,
        selected_option_ids: vec!["a".to_owned()],
        elapsed_ms: Some(750),
        answered_at: Utc::now(),
    };
    let off_plan = QuizAnswer { question_id: nemo_domain::QuestionId::new(), ..answer.clone() };
    let refused = app
        .answer_quiz(details.session.id, &off_plan)
        .err()
        .ok_or("une réponse hors plan doit être refusée")?;
    assert!(
        refused.is_rejected_request(),
        "une réponse hors plan est une demande refusée, pas une panne"
    );
    assert!(app.answer_quiz(details.session.id, &answer)?.is_correct);
    let completed = app.finish_quiz(details.session.id)?;
    assert_eq!(completed.session.state.as_str(), "completed");
    assert_eq!(completed.session.grade.as_ref().map(|grade| grade.correct_count), Some(1));

    let typed_start = app.start_quiz_use_case(&crate::StartQuizInput {
        course_reference: Some(course.id.short_ref()),
        topic_references: vec!["regularisation".to_owned()],
        resource_references: vec![material.material.id.short_ref()],
        count: 1,
        minimum_repeat_interval_days: 0,
    })?;
    assert_eq!(typed_start.data.plan.question_count(), 1);
    assert_eq!(typed_start.data.plan.requested_material_ids, vec![material.material.id]);
    assert!(
        app.start_quiz_with_resources(
            Some(&course.id.short_ref()),
            &["regularisation".to_owned()],
            &[unrelated_material.material.id.short_ref()],
            1,
            0,
        )
        .is_err()
    );
    let typed_abandon = app.abandon_quiz_use_case(&crate::AbandonQuizInput {
        session_reference: typed_start.data.session.id.to_string(),
    })?;
    assert_eq!(typed_abandon.data.state.as_str(), "abandoned");

    let statistics = app.quiz_statistics(Some(&course.id.short_ref()), &[])?;
    assert_eq!(statistics.history.questions.len(), 1);
    assert_eq!(statistics.history.questions[0].attempts, 1);
    assert_eq!(statistics.history.topics[0].attempts, 1);
    assert_eq!(statistics.sessions.len(), 2);
    let quiz_sessions_input =
        crate::ListQuizSessionsInput { course_reference: Some(course.id.short_ref()), limit: 100 };
    let typed_quiz_sessions = app.list_quiz_sessions_use_case(&quiz_sessions_input)?;
    assert_eq!(typed_quiz_sessions.data, statistics.sessions);
    assert_eq!(
        typed_quiz_sessions.data,
        app.list_quiz_sessions(
            quiz_sessions_input.course_reference.as_deref(),
            quiz_sessions_input.limit,
        )?
    );
    let filtered_statistics =
        app.quiz_statistics(Some(&course.id.short_ref()), &["regularisation".to_owned()])?;
    assert_eq!(filtered_statistics.topics.len(), 1);
    assert_eq!(filtered_statistics.history.topics.len(), 1);
    assert_eq!(filtered_statistics.history.questions.len(), 1);

    let cards = app.anki_export_cards(Some(&course.id.short_ref()), &[])?;
    assert_eq!(cards.len(), 1);
    assert_eq!(cards[0].front, "Quel est l'effet de la régularisation L2 ?");
    assert!(cards[0].back.contains("Pénaliser les coefficients élevés"));
    assert!(cards[0].back.contains("limite l'amplitude"));
    assert_eq!(cards[0].tags, vec!["regularisation"]);
    Ok(())
}

#[test]
fn question_list_and_compare_warn_when_truncated_and_stale_review_names_the_way_out()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let app = NemoApp::initialize(directory.path().join("vault"), None)?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Apprentissage automatique", None)?;
    app.use_reference(&course.id.short_ref())?;
    let topic =
        app.create_topic("Régularisation", Some(&course.id.short_ref()), None, Vec::new(), None)?;
    let source_path = directory.path().join("support.txt");
    std::fs::write(&source_path, "La régularisation L2 pénalise les grands coefficients.")?;
    let material =
        app.ingest_add(&source_path, "professor_material", Some(&course.id.short_ref()), None)?;
    let payload_for = |prompt: &str| -> Result<QuestionPayload, Box<dyn std::error::Error>> {
        Ok(QuestionPayload::new(
            QuestionType::SingleChoice,
            prompt,
            vec![
                QuestionOption::new("a", "Pénaliser les grands coefficients", true)?,
                QuestionOption::new("b", "Supprimer les observations", false)?,
            ],
            "La pénalité L2 réduit les amplitudes des coefficients.",
            vec![topic.id],
            vec![QuestionEvidence::new(
                material.material.id,
                None,
                Some(0),
                Some(1_000),
                Some("pénalise les grands coefficients".to_owned()),
            )?],
        )?)
    };
    let (first, _) = app.create_question_draft(
        payload_for("Quel est l'effet de la régularisation L2 ?")?,
        Some(&course.id.short_ref()),
    )?;
    let (_, second_version) = app.create_question_draft(
        payload_for("Que fait la régularisation L2 sur les coefficients ?")?,
        Some(&course.id.short_ref()),
    )?;

    // Troncature signalée par `list` et `compare`, jamais silencieuse.
    let course_ref = Some(course.id.short_ref());
    let listed = app.list_questions_use_case(&crate::ListQuestionsInput {
        course_reference: course_ref.clone(),
        state: None,
        limit: 1,
    })?;
    assert_eq!(listed.data.len(), 1);
    assert!(listed.warnings[0].contains("1 question affichée sur 2"), "{:?}", listed.warnings);
    let full = app.list_questions_use_case(&crate::ListQuestionsInput {
        course_reference: course_ref.clone(),
        state: None,
        limit: 2,
    })?;
    assert!(full.warnings.is_empty(), "{:?}", full.warnings);
    let compared =
        app.compare_question_formulations_use_case(&crate::CompareQuestionFormulationsInput {
            course_reference: course_ref.clone(),
            limit: 1,
        })?;
    assert!(
        compared.warnings[0].contains("seule 1 question sur 2 a été comparée"),
        "{:?}",
        compared.warnings
    );

    // Une question révisée après le début de la revue : message actionnable, rien d'appliqué.
    let iteration = app.start_question_review_iteration(Some(&course.id.short_ref()))?;
    assert_eq!(iteration.items.len(), 2);
    app.revise_question(
        &first.id.short_ref(),
        payload_for("Quel est l'effet de la régularisation L2 sur un modèle ?")?,
        Some(&course.id.short_ref()),
    )?;
    app.choose_all_review_iteration_items("approve")?;
    let error = app.confirm_review_iteration().err().ok_or("revue périmée acceptée")?.to_string();
    assert!(
        error.contains(&first.id.short_ref())
            && error.contains("nemo iter choose")
            && error.contains("nemo iter cancel"),
        "{error}"
    );
    let still_draft = app.show_question(&second_version.question_id.to_string(), None)?;
    assert_eq!(still_draft.versions[0].state, QuestionVersionState::Draft);
    Ok(())
}

#[test]
fn question_review_iteration_approves_latest_version_and_rejects_atomically()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let app = NemoApp::initialize(directory.path().join("vault"), None)?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Apprentissage automatique", None)?;
    app.use_reference(&course.id.short_ref())?;
    let topic =
        app.create_topic("Régularisation", Some(&course.id.short_ref()), None, Vec::new(), None)?;
    let source_path = directory.path().join("support.txt");
    std::fs::write(&source_path, "La régularisation L2 pénalise les grands coefficients.")?;
    let material =
        app.ingest_add(&source_path, "professor_material", Some(&course.id.short_ref()), None)?;
    let payload = QuestionPayload::new(
        QuestionType::SingleChoice,
        "Quel est l'effet de la régularisation L2 ?",
        vec![
            QuestionOption::new("a", "Pénaliser les grands coefficients", true)?,
            QuestionOption::new("b", "Supprimer les observations", false)?,
        ],
        "La pénalité L2 réduit les amplitudes des coefficients.",
        vec![topic.id],
        vec![QuestionEvidence::new(
            material.material.id,
            None,
            Some(0),
            Some(1_000),
            Some("pénalise les grands coefficients".to_owned()),
        )?],
    )?;

    let (approved_question, first_version) =
        app.create_question_draft(payload.clone(), Some(&course.id.short_ref()))?;
    let latest_version = app.revise_question(
        &approved_question.id.short_ref(),
        payload.clone(),
        Some(&course.id.short_ref()),
    )?;
    let (rejected_question, rejected_version) =
        app.create_question_draft(payload, Some(&course.id.short_ref()))?;

    let iteration = app.start_question_review_iteration(Some(&course.id.short_ref()))?;
    assert_eq!(iteration.kind, "question_versions");
    assert_eq!(iteration.items.len(), 2);
    assert!(iteration.items.iter().any(|item| item.item_ref == latest_version.id.to_string()));
    assert!(
        !iteration.items.iter().any(|item| item.item_ref == first_version.id.to_string()),
        "seule la dernière version d'une question doit rejoindre la revue"
    );
    assert!(
        app.start_question_review_iteration(Some(&course.id.short_ref())).is_err(),
        "une seule itération ouverte est autorisée dans le vault"
    );
    // La référence affichée dans le titre est celle que `nemo iter choose` accepte.
    let shown = iteration
        .items
        .iter()
        .find(|item| item.item_ref == latest_version.id.to_string())
        .ok_or("élément de la dernière version")?;
    assert!(shown.title.contains(&latest_version.id.short_ref()), "{}", shown.title);
    assert!(!shown.title.contains(&approved_question.id.short_ref()), "{}", shown.title);
    let unknown = app
        .choose_review_iteration_item("0000000000000000", "approve", None)
        .err()
        .ok_or("référence inconnue acceptée")?
        .to_string();
    assert!(
        unknown.contains("références valides") && unknown.contains(&latest_version.id.short_ref()),
        "{unknown}"
    );

    let _staged_approval =
        app.choose_review_iteration_item(&latest_version.id.to_string(), "approve", None)?;
    let staged_rejection = app.choose_review_iteration_item(
        &rejected_version.id.to_string(),
        "reject",
        Some(serde_json::json!({"reason": "La formulation est ambiguë."})),
    )?;
    assert_eq!(staged_rejection.state, nemo_domain::ReviewIterationState::AwaitingConfirmation);

    let suspended = app.suspend_review_iteration()?;
    assert_eq!(suspended.state, nemo_domain::ReviewIterationState::Suspended);
    let resumed = app.resume_review_iteration()?;
    assert_eq!(resumed.state, nemo_domain::ReviewIterationState::AwaitingConfirmation);
    let cancelled = {
        let mut events = Vec::new();
        let mut action_callback = |request: &nemo_core::InteractionRequest| {
            Some(nemo_core::OperationAction::Confirm {
                request_id: request.id.clone(),
                accepted: false,
            })
        };
        let result = crate::run_with_interaction_events(
            "review.confirm",
            None,
            &mut |event| events.push(event),
            &mut action_callback,
            |context| {
                app.confirm_review_iteration_with_interaction_use_case(context)
                    .map(|result| result.data)
            },
        )?;
        assert!(events.iter().any(|event| matches!(
            &event.kind,
            nemo_core::OperationEventKind::InteractionRequested(request)
                if request.kind == nemo_core::InteractionKind::Confirmation
        )));
        result
    };
    assert!(cancelled.is_none(), "une annulation ne doit pas confirmer l'itération");
    let pending = app.current_review_iteration()?.ok_or(nemo_core::CoreError::NotFound {
        entity: "itération de revue courante",
        reference: "aucune après annulation".to_owned(),
    })?;
    assert_eq!(pending.state, nemo_domain::ReviewIterationState::AwaitingConfirmation);

    let completed = {
        let mut action_callback = |request: &nemo_core::InteractionRequest| {
            Some(nemo_core::OperationAction::Confirm {
                request_id: request.id.clone(),
                accepted: true,
            })
        };
        crate::run_with_interaction_events(
            "review.confirm",
            None,
            &mut |_| {},
            &mut action_callback,
            |context| {
                app.confirm_review_iteration_with_interaction_use_case(context)
                    .map(|result| result.data)
            },
        )?
        .ok_or(nemo_core::CoreError::NotFound {
            entity: "itération de revue confirmée",
            reference: "aucune après accord".to_owned(),
        })?
    };
    assert_eq!(completed.state, nemo_domain::ReviewIterationState::Completed);
    assert_eq!(app.current_review_iteration()?, None);

    let approved_details =
        app.show_question(&approved_question.id.short_ref(), Some(&course.id.short_ref()))?;
    assert_eq!(approved_details.question.state, QuestionState::Active);
    assert_eq!(approved_details.question.active_version_id, Some(latest_version.id));
    assert_eq!(approved_details.versions[0].state, QuestionVersionState::Approved);
    assert_eq!(
        approved_details.versions[1].state,
        QuestionVersionState::Draft,
        "la version antérieure doit rester immuable et conserver son état"
    );

    let rejected_details =
        app.show_question(&rejected_question.id.short_ref(), Some(&course.id.short_ref()))?;
    assert_eq!(rejected_details.question.state, QuestionState::Draft);
    assert_eq!(rejected_details.question.active_version_id, None);
    assert_eq!(rejected_details.versions[0].state, QuestionVersionState::Rejected);
    Ok(())
}

#[test]
fn topic_taxonomy_uses_course_context_and_preserves_aliases_relations_and_targets()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let app = NemoApp::initialize(dir.path().join("vault"), None)?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Apprentissage automatique", None)?;
    app.use_reference(&course.id.to_string())?;
    let date = NaiveDate::from_ymd_opt(2026, 11, 13)
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "date invalide"))?;
    let session = app.create_session(&course.id.short_ref(), Some(date), None)?;

    let root = app.create_topic(
        "Régularisation",
        None,
        None,
        vec!["penalty".to_owned()],
        Some("Contrôle de complexité"),
    )?;
    let child =
        app.create_topic("Régularisation L2", None, Some(&root.id.short_ref()), Vec::new(), None)?;
    assert!(app.create_topic("Penalty", None, None, Vec::new(), None).is_err());
    assert_eq!(app.list_topics(None)?.len(), 2);
    let context_before = app.current_context()?;

    let renamed = app.rename_topic(&child.id.short_ref(), "Pénalité L2", None)?;
    assert!(renamed.aliases.iter().any(|alias| alias == "Régularisation L2"));
    assert!(renamed.aliases.iter().any(|alias| alias == "regularisation-l2"));
    let relation = app.relate_topics(&root.slug, "Pénalité L2", "prerequisite_of", None)?;
    assert_eq!(relation.relation_kind, TopicRelationKind::PrerequisiteOf);
    assert_eq!(app.list_topic_relations(&root.name, None)?.len(), 1);

    let source_path = dir.path().join("notes.txt");
    std::fs::write(&source_path, "Notes sur la régularisation L2.")?;
    let ingest =
        app.ingest_add(&source_path, "personal_note", Some(&course.id.short_ref()), None)?;
    app.attach_topic_to_session("Régularisation L2", &session.id.short_ref())?;
    app.attach_topic_to_material(&renamed.slug, &ingest.material.id.short_ref())?;
    app.detach_topic_from_session(&renamed.slug, &session.id.short_ref())?;
    app.attach_topic_to_session(&renamed.slug, &session.id.short_ref())?;

    let merged = app.merge_topics(&renamed.slug, &root.slug, None)?;
    assert_eq!(merged.id, root.id);
    assert!(merged.aliases.iter().any(|alias| alias == "Pénalité L2"));
    assert!(merged.aliases.iter().any(|alias| alias == "Régularisation L2"));
    assert!(merged.aliases.iter().any(|alias| alias == "regularisation-l2"));
    assert_eq!(app.current_context()?, context_before);
    assert_eq!(app.list_topics(None)?.len(), 1);
    assert_eq!(app.list_topic_relations(&root.slug, None)?.len(), 0);
    Ok(())
}

#[test]
fn resolve_course_for_context_prefers_explicit_then_current_then_unique_active_year()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let app = NemoApp::initialize(dir.path().join("vault"), None)?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.id.to_string())?;

    let first = app.create_course("Bases de données distribuées", None)?;
    let inferred = app
        .resolve_course_for_context_use_case(&crate::ResolveCourseForContextInput {
            course_reference: None,
        })?
        .data;
    assert_eq!(inferred.id, first.id, "un cours unique de l'année active doit être inféré");

    let second = app.create_course("Réseaux", None)?;
    assert!(
        app.resolve_course_for_context_use_case(&crate::ResolveCourseForContextInput {
            course_reference: None
        },)
            .is_err(),
        "plusieurs cours actifs sans cours courant doivent rester ambigus"
    );

    app.use_reference(&second.id.to_string())?;
    let current = app
        .resolve_course_for_context_use_case(&crate::ResolveCourseForContextInput {
            course_reference: None,
        })?
        .data;
    assert_eq!(current.id, second.id, "le cours du contexte courant est prioritaire");

    let explicit = app
        .resolve_course_for_context_use_case(&crate::ResolveCourseForContextInput {
            course_reference: Some(first.id.short_ref()),
        })?
        .data;
    assert_eq!(explicit.id, first.id, "une référence explicite prévaut sur le contexte courant");
    Ok(())
}

#[test]
fn current_context_resolves_unique_session_and_clear_preserves_navigation_history()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let app = NemoApp::initialize(dir.path().join("vault"), None)?;
    app.create_year("2026-2027", None, None, None)?;
    app.use_year("2026-2027")?;
    let course = app.create_course("Réseaux", None)?;
    app.use_reference(&course.id.to_string())?;
    let date = NaiveDate::from_ymd_opt(2026, 11, 11)
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "date invalide"))?;
    let first = app.create_session_in_context(None, Some(date), Some("TCP/IP".to_owned()))?;
    assert_eq!(app.resolve_session_for_context(None)?.id, first.id);

    let second = app.create_session_in_context(
        Some(&course.id.to_string()),
        Some(date),
        Some("Routage".to_owned()),
    )?;
    assert!(app.resolve_session_for_context(None).is_err());
    assert_eq!(app.resolve_session_for_context(Some(&first.id.short_ref()))?.id, first.id);

    app.use_reference(&second.id.to_string())?;
    app.clear_current_context()?;
    assert_eq!(app.current_context()?, CurrentContext::default());
    assert!(app.resolve_session_for_context(None).is_err());
    assert_eq!(app.repository.recent_selections(1)?, vec![SelectedReference::Session(second.id)]);
    Ok(())
}

#[test]
fn current_year_infers_a_unique_course_when_creating_a_session()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let app = NemoApp::initialize(dir.path().join("vault"), None)?;
    app.create_year("2026-2027", None, None, None)?;
    app.use_year("2026-2027")?;
    app.create_course("Statistiques", None)?;
    let session = app.create_session_in_context(None, None, None)?;
    assert_eq!(app.list_sessions(None)?.len(), 1);
    assert!(!session.title.trim().is_empty());
    Ok(())
}

#[test]
fn audio_capture_creates_job_manifest_and_imports_into_explicit_session()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let vault = Vault::initialize(dir.path().join("vault"), super::default_timezone())?;
    let app = NemoApp::from_vault_with_capture_engine(vault, Arc::new(FakeAudioCaptureEngine))?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Capture", None)?;
    let date = NaiveDate::from_ymd_opt(2026, 11, 9)
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "date invalide"))?;
    let session = app.create_session(&course.id.short_ref(), Some(date), None)?;

    let (started, mut capture) =
        app.begin_audio_capture(&session.id.short_ref(), "professor_lecture", None)?;
    assert_eq!(started.session_reference, session.id.short_ref());
    assert_eq!(started.device.name, "Microphone de test");
    let active_job = app.show_processing_job(&started.job_reference)?;
    assert_eq!(active_job.job.job_type, nemo_domain::ProcessingJobType::AudioCapture);
    assert_eq!(active_job.job.state, nemo_domain::JobState::Running);
    assert_eq!(active_job.job.stage, Some(nemo_domain::ProcessingStage::Capture));

    assert_eq!(app.pause_audio_capture(&mut capture)?, 16);
    assert_eq!(app.resume_audio_capture(&mut capture)?, 16);
    let outcome = app.stop_audio_capture(capture)?;
    assert_eq!(outcome.job.state, nemo_domain::JobState::Succeeded);
    assert_eq!(outcome.run.state, nemo_domain::ProcessingRunState::Succeeded);
    assert_eq!(outcome.run.validation_state, nemo_domain::RunValidationState::Valid);
    assert_eq!(outcome.ingest.material.media_kind, nemo_domain::MediaKind::Audio);
    assert_eq!(outcome.run.output_sha256.as_deref(), Some(outcome.ingest.material.sha256.as_str()));
    assert_eq!(outcome.run.output_size_bytes, Some(outcome.ingest.material.size_bytes));
    assert!(outcome.ingest.created);
    assert!(outcome.ingest.session_linked);

    let stored = app.vault().resolve_relative(&outcome.ingest.material.stored_path)?;
    assert!(stored.is_file());
    let manifest_path = app.vault().resolve_relative(&outcome.manifest_path)?;
    let manifest: serde_json::Value = serde_json::from_slice(&std::fs::read(&manifest_path)?)?;
    assert_eq!(manifest["state"].as_str(), Some("imported"));
    let expected_material_id = outcome.ingest.material.id.to_string();
    assert_eq!(manifest["material_id"].as_str(), Some(expected_material_id.as_str()));
    let ready_path = app
        .vault()
        .resolve_relative(format!(".nemo/captures/{}/capture.ready.wav", started.capture_id))?;
    assert!(!ready_path.exists(), "le ready de staging est retiré après import vérifié");
    Ok(())
}

#[test]
fn failed_capture_import_keeps_ready_file_for_explicit_recovery()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let vault = Vault::initialize(dir.path().join("vault"), super::default_timezone())?;
    let app = NemoApp::from_vault_with_capture_engine(vault, Arc::new(FakeAudioCaptureEngine))?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Capture", None)?;
    let session = app.create_session(&course.id.short_ref(), None, None)?;
    let (started, capture) =
        app.begin_audio_capture(&session.id.short_ref(), "professor_lecture", None)?;
    app.end_course(&course.id.short_ref())?;

    assert!(app.stop_audio_capture(capture).is_err());
    let ready_path = app
        .vault()
        .resolve_relative(format!(".nemo/captures/{}/capture.ready.wav", started.capture_id))?;
    assert!(ready_path.is_file(), "le ready reste disponible si l'import échoue");
    let manifest_path = app.vault().resolve_relative(&started.manifest_path)?;
    let manifest: serde_json::Value = serde_json::from_slice(&std::fs::read(manifest_path)?)?;
    assert_eq!(manifest["state"].as_str(), Some("ready"));
    assert_eq!(
        app.show_processing_job(&started.job_reference)?.job.state,
        nemo_domain::JobState::Succeeded,
    );
    Ok(())
}

#[test]
fn orphaned_partial_capture_is_listed_imported_and_keeps_original_run_interrupted()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let vault = Vault::initialize(dir.path().join("vault"), super::default_timezone())?;
    let app = NemoApp::from_vault_with_capture_engine(vault, Arc::new(FakeAudioCaptureEngine))?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Récupération audio", None)?;
    let session = app.create_session(&course.id.short_ref(), None, None)?;
    let (started, capture) =
        app.begin_audio_capture(&session.id.short_ref(), "professor_lecture", None)?;
    drop(capture);

    let manifest_path = app.vault().resolve_relative(&started.manifest_path)?;
    let mut manifest: serde_json::Value = serde_json::from_slice(&std::fs::read(&manifest_path)?)?;
    manifest["process_id"] = serde_json::Value::from(0_u32);
    std::fs::write(&manifest_path, serde_json::to_vec_pretty(&manifest)?)?;

    let report = app.list_audio_capture_recoveries(Some(&session.id.short_ref()))?;
    assert!(report.issues.is_empty());
    assert_eq!(report.candidates.len(), 1);
    let candidate = &report.candidates[0];
    assert_eq!(candidate.capture_id, started.capture_id);
    assert_eq!(candidate.artifact_kind, "partial");
    assert_eq!(candidate.frames_recoverable, 16);
    assert_eq!(candidate.manifest_state, "interrupted");
    assert!(candidate.recoverable);

    let before_import = app.show_processing_job(&started.job_reference)?;
    assert_eq!(before_import.job.state, nemo_domain::JobState::Interrupted);
    assert_eq!(before_import.runs[0].state, nemo_domain::ProcessingRunState::Interrupted);

    let recovered = app.recover_audio_capture(&started.capture_id)?;
    assert!(recovered.recovered_from_partial);
    assert_eq!(recovered.frames_recovered, 16);
    assert!(recovered.ingest.created);
    assert!(recovered.ingest.session_linked);
    assert!(app.vault().resolve_relative(&recovered.ingest.material.stored_path)?.is_file());

    let after_import = app.show_processing_job(&started.job_reference)?;
    assert_eq!(after_import.job.state, nemo_domain::JobState::Interrupted);
    assert_eq!(after_import.runs[0].state, nemo_domain::ProcessingRunState::Interrupted);
    let ready = app
        .vault()
        .resolve_relative(format!(".nemo/captures/{}/capture.ready.wav", started.capture_id))?;
    let partial = app
        .vault()
        .resolve_relative(format!(".nemo/captures/{}/capture.partial.wav", started.capture_id))?;
    assert!(!ready.exists());
    assert!(!partial.exists());
    let manifest_path = app.vault().resolve_relative(&recovered.manifest_path)?;
    let manifest: serde_json::Value = serde_json::from_slice(&std::fs::read(manifest_path)?)?;
    assert_eq!(manifest["state"].as_str(), Some("imported"));
    let expected_material_id = recovered.ingest.material.id.to_string();
    assert_eq!(manifest["material_id"].as_str(), Some(expected_material_id.as_str()));
    Ok(())
}

#[test]
fn discard_removes_a_capture_whose_manifest_is_corrupt() -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let vault = Vault::initialize(dir.path().join("vault"), super::default_timezone())?;
    let app = NemoApp::from_vault_with_capture_engine(vault, Arc::new(FakeAudioCaptureEngine))?;
    let capture_id = "11111111-2222-4333-8444-555555555555";
    let directory = app.vault().resolve_relative(format!(".nemo/captures/{capture_id}"))?;
    std::fs::create_dir_all(&directory)?;
    std::fs::write(directory.join("capture.json"), b"{broken")?;
    std::fs::write(directory.join("capture.partial.wav"), b"RIFF")?;

    assert!(app.discard_audio_capture(capture_id)?);
    assert!(!directory.exists());
    Ok(())
}

#[test]
fn orphaned_paused_capture_is_recoverable_without_reopening_its_run()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let vault = Vault::initialize(dir.path().join("vault"), super::default_timezone())?;
    let app = NemoApp::from_vault_with_capture_engine(vault, Arc::new(FakeAudioCaptureEngine))?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Capture en pause", None)?;
    let session = app.create_session(&course.id.short_ref(), None, None)?;
    let (started, mut capture) =
        app.begin_audio_capture(&session.id.short_ref(), "professor_lecture", None)?;
    app.pause_audio_capture(&mut capture)?;
    drop(capture);

    let manifest_path = app.vault().resolve_relative(&started.manifest_path)?;
    let mut manifest: serde_json::Value = serde_json::from_slice(&std::fs::read(&manifest_path)?)?;
    manifest["process_id"] = serde_json::Value::from(0_u32);
    std::fs::write(&manifest_path, serde_json::to_vec_pretty(&manifest)?)?;

    let report = app.list_audio_capture_recoveries(Some(&session.id.short_ref()))?;
    assert_eq!(report.candidates.len(), 1);
    assert_eq!(report.candidates[0].manifest_state, "interrupted");
    assert!(report.candidates[0].recoverable);
    let before = app.show_processing_job(&started.job_reference)?;
    assert_eq!(before.job.state, nemo_domain::JobState::Interrupted);
    assert_eq!(before.runs[0].state, nemo_domain::ProcessingRunState::Interrupted);

    let recovered = app.recover_audio_capture(&started.capture_id)?;
    assert!(recovered.ingest.session_linked);
    let after = app.show_processing_job(&started.job_reference)?;
    assert_eq!(after.job.state, nemo_domain::JobState::Interrupted);
    assert_eq!(after.runs[0].state, nemo_domain::ProcessingRunState::Interrupted);
    Ok(())
}

#[test]
fn abandoned_importing_capture_returns_to_ready_and_remains_idempotently_recoverable()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let vault = Vault::initialize(dir.path().join("vault"), super::default_timezone())?;
    let app = NemoApp::from_vault_with_capture_engine(vault, Arc::new(FakeAudioCaptureEngine))?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Import interrompu", None)?;
    let session = app.create_session(&course.id.short_ref(), None, None)?;
    let (started, capture) =
        app.begin_audio_capture(&session.id.short_ref(), "professor_lecture", None)?;
    drop(capture);

    let manifest_path = app.vault().resolve_relative(&started.manifest_path)?;
    let mut manifest: serde_json::Value = serde_json::from_slice(&std::fs::read(&manifest_path)?)?;
    manifest["state"] = serde_json::Value::String("importing".to_owned());
    manifest["process_id"] = serde_json::Value::from(0_u32);
    std::fs::write(&manifest_path, serde_json::to_vec_pretty(&manifest)?)?;

    let report = app.list_audio_capture_recoveries(Some(&session.id.short_ref()))?;
    assert_eq!(report.candidates.len(), 1);
    assert_eq!(report.candidates[0].manifest_state, "ready");
    assert!(report.candidates[0].recoverable);
    assert_eq!(
        app.show_processing_job(&started.job_reference)?.job.state,
        nemo_domain::JobState::Interrupted,
    );

    let recovered = app.recover_audio_capture(&started.capture_id)?;
    assert!(recovered.ingest.session_linked);
    assert!(recovered.recovered_from_partial);
    let second_report = app.list_audio_capture_recoveries(Some(&session.id.short_ref()))?;
    assert!(second_report.candidates.is_empty());
    let material = app.show_material(&recovered.ingest.material.id.short_ref())?;
    assert_eq!(material.sha256, recovered.ingest.material.sha256);
    Ok(())
}

#[test]
fn processing_job_commands_share_the_persisted_lifecycle() -> Result<(), Box<dyn std::error::Error>>
{
    use nemo_domain::{ProcessingJobType, ProcessingStage, ProcessingTarget, RunMetadata};

    let dir = tempfile::tempdir()?;
    let app = NemoApp::initialize(dir.path().join("vault"), None)?;
    app.create_year("2026-2027", None, None, None)?;
    app.use_year("2026-2027")?;
    let course = app.create_course("Traitements", None)?;
    let date = NaiveDate::from_ymd_opt(2026, 11, 7)
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "date invalide"))?;
    let session = app.create_session(&course.id.short_ref(), Some(date), None)?;
    let job = app
        .create_processing_job(ProcessingTarget::Session(session.id), ProcessingJobType::Digest)?;
    assert_eq!(app.list_processing_jobs(None, 10)?.len(), 1);
    let manifest_path = app.vault().root().join("manifests/material.json");
    std::fs::create_dir_all(manifest_path.parent().ok_or("parent absent")?)?;
    std::fs::write(&manifest_path, br#"{"source":"before-run"}"#)?;
    let input_fingerprint = Vault::fingerprint_file(&manifest_path)?;

    app.start_processing_attempt(
        &job.id.short_ref(),
        RunMetadata::new(
            "pdftotext",
            Some("24.02".to_owned()),
            None,
            serde_json::json!({"layout": true}),
            None,
            "manifests/material.json",
            None,
        )?,
    )?;
    app.update_processing_progress(&job.id.short_ref(), ProcessingStage::Extract, 0.6)?;
    app.fail_processing_job(&job.id.short_ref(), "extract_failed", "erreur de test")?;

    let details = app.show_processing_job(&job.id.short_ref())?;
    assert_eq!(details.job.state, nemo_domain::JobState::Failed);
    assert_eq!(details.runs.len(), 1);
    assert_eq!(details.runs[0].state, nemo_domain::ProcessingRunState::Failed);
    assert_eq!(
        details.runs[0].input_manifest_sha256.as_deref(),
        Some(input_fingerprint.sha256.as_str())
    );
    assert_eq!(details.runs[0].input_manifest_size_bytes, Some(input_fingerprint.size_bytes));

    let refused = app
        .retry_processing_job(&job.id.short_ref())
        .err()
        .ok_or_else(|| std::io::Error::other("jobs retry doit refuser un digest"))?
        .to_string();
    assert!(refused.contains("nemo digest resume"), "{refused}");
    assert_eq!(
        app.show_processing_job(&job.id.short_ref())?.job.state,
        nemo_domain::JobState::Failed,
        "le refus ne change pas l'état du job",
    );
    let retried = app.requeue_processing_job(&job.id.short_ref())?;
    assert_eq!(retried.state, nemo_domain::JobState::Queued);
    assert_eq!(retried.attempt_count, 1);
    let cancelled = app.cancel_processing_job(&job.id.short_ref())?;
    assert_eq!(cancelled.state, nemo_domain::JobState::Cancelled);
    assert_eq!(app.show_processing_job(&job.id.short_ref())?.runs.len(), 1);
    Ok(())
}

#[test]
fn processing_success_refuses_an_input_manifest_changed_during_the_run()
-> Result<(), Box<dyn std::error::Error>> {
    use nemo_domain::{ProcessingJobType, ProcessingTarget, RunMetadata, RunValidationState};

    let directory = tempfile::tempdir()?;
    let app = NemoApp::initialize(directory.path().join("vault"), None)?;
    app.create_year("2026-2027", None, None, None)?;
    app.use_year("2026-2027")?;
    let course = app.create_course("Traçabilité", None)?;
    let date = NaiveDate::from_ymd_opt(2026, 12, 25).ok_or("date invalide")?;
    let session = app.create_session(&course.id.short_ref(), Some(date), None)?;
    let manifest = app.vault().root().join("manifests/input.json");
    std::fs::create_dir_all(manifest.parent().ok_or("parent absent")?)?;
    std::fs::write(&manifest, br#"{"input":"original"}"#)?;
    let job = app
        .create_processing_job(ProcessingTarget::Session(session.id), ProcessingJobType::Digest)?;
    let reference = job.id.short_ref();
    app.start_processing_attempt(
        &reference,
        RunMetadata::new(
            "fake-engine",
            Some("1.0".to_owned()),
            None,
            serde_json::json!({}),
            None,
            "manifests/input.json",
            None,
        )?,
    )?;
    std::fs::write(&manifest, br#"{"input":"changed"}"#)?;

    let error = app
        .succeed_processing_job(&reference, None, RunValidationState::Valid)
        .err()
        .ok_or("le manifeste modifié doit empêcher la réussite")?
        .to_string();
    assert!(error.contains("a changé pendant son exécution"), "{error}");
    assert_eq!(app.show_processing_job(&reference)?.job.state, nemo_domain::JobState::Running);
    Ok(())
}

#[test]
fn a_cancelled_digest_job_ends_with_the_cancellation_error_not_a_state_error()
-> Result<(), Box<dyn std::error::Error>> {
    use nemo_domain::{
        ProcessingJobType, ProcessingStage, ProcessingTarget, RunMetadata, RunValidationState,
    };

    let dir = tempfile::tempdir()?;
    let app = NemoApp::initialize(dir.path().join("vault"), None)?;
    app.create_year("2026-2027", None, None, None)?;
    app.use_year("2026-2027")?;
    let course = app.create_course("Traitements", None)?;
    let date = NaiveDate::from_ymd_opt(2026, 11, 7)
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "date invalide"))?;
    let session = app.create_session(&course.id.short_ref(), Some(date), None)?;
    let job = app
        .create_processing_job(ProcessingTarget::Session(session.id), ProcessingJobType::Digest)?;
    let reference = job.id.short_ref();
    app.start_processing_attempt(
        &reference,
        RunMetadata::new(
            "llm:fake",
            None,
            Some("m".to_owned()),
            serde_json::json!({}),
            None,
            "manifests/packet.json",
            None,
        )?,
    )?;
    app.cancel_processing_job(&reference)?;
    let progress = app
        .update_processing_progress(&reference, ProcessingStage::Validate, 0.75)
        .err()
        .ok_or("la progression d'un job annulé doit être refusée")?
        .to_string();
    let success = app
        .succeed_processing_job(&reference, None, RunValidationState::Valid)
        .err()
        .ok_or("le résultat d'un job annulé doit être refusé")?
        .to_string();
    for message in [progress, success] {
        assert!(message.contains("annulé par `nemo jobs cancel`"), "{message}");
        assert!(!message.contains("ne peut pas passer"), "{message}");
    }
    Ok(())
}

#[test]
fn cancelling_a_running_extraction_stops_it_at_the_next_page()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let app = NemoApp::initialize(dir.path().join("vault"), None)?;
    app.create_year("2026-2027", None, None, None)?;
    app.use_year("2026-2027")?;
    let course = app.create_course("Documents", None)?;
    let source = dir.path().join("support.pdf");
    std::fs::write(&source, b"%PDF-1.7\nfixture PDF bytes\n")?;
    let imported =
        app.ingest_add(&source, "professor_material", Some(&course.id.short_ref()), None)?;
    let mut no_progress = |_event: nemo_core::ExecutionProgress| {};
    let mut pages_reported = 0_usize;
    let result = app.extract_pdf_with_page_progress(
        &imported.material.id.short_ref(),
        true,
        "fra",
        &mut no_progress,
        |_input, _options, on_page_progress| {
            // La première page se termine, puis `nemo jobs cancel` arrive.
            let jobs = app.list_processing_jobs(None, 10)?;
            let job = jobs.first().ok_or_else(|| CoreError::Conflict("aucun job".to_owned()))?;
            app.cancel_processing_job(&job.id.short_ref())?;
            for page in 1..=40 {
                pages_reported = page;
                if on_page_progress(page, 40).is_break() {
                    return Err(nemo_docs::DocumentError::Cancelled.into());
                }
            }
            Err(CoreError::Conflict("l'extraction aurait dû s'arrêter".to_owned()).into())
        },
    );
    let message = result.err().ok_or("l'extraction annulée doit échouer")?.to_string();
    assert_eq!(pages_reported, 1, "l'arrêt est pris en compte à la page suivante");
    assert!(message.contains("annulé par `nemo jobs cancel`"), "{message}");
    assert!(!message.contains("dernière tentative"), "{message}");
    let jobs = app.list_processing_jobs(None, 10)?;
    assert_eq!(jobs.first().ok_or("aucun job")?.state, nemo_domain::JobState::Cancelled);
    Ok(())
}

#[test]
fn pdf_extraction_is_traced_persisted_and_indexed_without_mutating_source()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let app = NemoApp::initialize(dir.path().join("vault"), None)?;
    app.create_year("2026-2027", None, None, None)?;
    app.use_year("2026-2027")?;
    let course = app.create_course("Documents", None)?;
    let session_date = NaiveDate::from_ymd_opt(2026, 11, 26)
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "date invalide"))?;
    let session = app.create_session(&course.id.short_ref(), Some(session_date), None)?;
    let source = dir.path().join("support.pdf");
    let original = b"%PDF-1.7\nfixture PDF bytes, kept immutable\n";
    std::fs::write(&source, original)?;
    let imported = app.ingest_add(
        &source,
        "professor_material",
        Some(&course.id.short_ref()),
        Some(&session.id.short_ref()),
    )?;
    assert_eq!(imported.material.media_kind, nemo_domain::MediaKind::Pdf);
    let source_path = app.vault().resolve_relative(&imported.material.stored_path)?;
    let before = Vault::fingerprint_file(&source_path)?;

    let outcome = app.extract_pdf_with(
        &imported.material.id.short_ref(),
        true,
        "fra+eng",
        |input, options| {
            assert!(input.is_file());
            assert!(options.ocr);
            assert_eq!(options.ocr_languages, "fra+eng");
            Ok(nemo_docs::ExtractionOutput {
                source_path: input.display().to_string(),
                pages: vec![nemo_docs::ExtractedPage {
                    page_number: 1,
                    text: "La régression logistique est un modèle de classification.".to_owned(),
                    extraction_method: nemo_docs::ExtractionMethod::Native,
                    blocks: vec![nemo_docs::ExtractedBlock {
                        block_index: 1,
                        origin: nemo_docs::ExtractionOrigin::Native,
                        image_index: None,
                        text: "La régression logistique est un modèle de classification."
                            .to_owned(),
                        possible_overlap_with_native: false,
                    }],
                    ocr_attempted: false,
                    duplicate_blocks_suppressed: 0,
                }],
                native_pages: 1,
                ocr_pages: 0,
                mixed_pages: 0,
                ocr_attempted_pages: 0,
                embedded_images_detected: 0,
                empty_pages: 0,
                total_pages: 0,
                selected_pages: None,
            })
        },
    )?;

    assert_eq!(outcome.job.job_type, nemo_domain::ProcessingJobType::Extraction);
    assert_eq!(outcome.job.state, nemo_domain::JobState::Succeeded);
    assert_eq!(outcome.run.state, nemo_domain::ProcessingRunState::Succeeded);
    assert_eq!(outcome.run.engine, nemo_docs::EXTRACTION_ENGINE_ID);
    assert_eq!(outcome.run.validation_state, nemo_domain::RunValidationState::Valid);
    let stored_output =
        Vault::fingerprint_file(&app.vault().resolve_relative(&outcome.output_path)?)?;
    assert_eq!(outcome.run.output_sha256.as_deref(), Some(stored_output.sha256.as_str()));
    assert_eq!(outcome.run.output_size_bytes, Some(stored_output.size_bytes));
    assert_eq!(outcome.run.options["ocr"].as_bool(), Some(true));
    assert_eq!(outcome.extraction.source_path, imported.material.stored_path);

    let after = Vault::fingerprint_file(&source_path)?;
    assert_eq!(before, after);
    assert_eq!(std::fs::read(&source_path)?.as_slice(), original);

    let artifact_path = app.vault().resolve_relative(&outcome.output_path)?;
    let artifact: serde_json::Value = serde_json::from_slice(&std::fs::read(artifact_path)?)?;
    assert_eq!(artifact["schema_version"].as_u64(), Some(2));
    assert_eq!(artifact["artifact_kind"].as_str(), Some("pdf_extraction"));
    assert_follows_schema(
        include_str!("../../../../schemas/pdf-extraction.schema.json"),
        &artifact,
    )?;
    assert_eq!(artifact["engine"]["id"].as_str(), Some(nemo_docs::EXTRACTION_ENGINE_ID));
    assert_eq!(artifact["extraction"]["pages"][0]["blocks"][0]["origin"].as_str(), Some("native"));
    assert_eq!(artifact["source"]["sha256"].as_str(), Some(imported.material.sha256.as_str()));
    assert_eq!(artifact["extraction"]["pages"][0]["page_number"].as_u64(), Some(1));
    assert_eq!(
        artifact["extraction"]["source_path"].as_str(),
        Some(imported.material.stored_path.as_str())
    );

    let hits = app.find("régression logistique", 10)?;
    assert!(
        hits.iter()
            .any(|hit| { hit.target_type == "extraction" && hit.id == outcome.run.id.to_string() })
    );
    let details = app.show_processing_job(&outcome.job.id.short_ref())?;
    assert_eq!(details.runs.len(), 1);
    assert_eq!(details.runs[0].output_path.as_deref(), Some(outcome.output_path.as_str()));
    let removed = app.remove_material(&imported.material.id.short_ref())?;
    assert_eq!(removed.id, imported.material.id);
    assert!(removed.archived_at.is_some());
    assert!(!source_path.exists());
    assert!(app.show_material(&imported.material.id.short_ref()).is_err());
    assert!(app.list_materials(Some(&course.id.short_ref()), None)?.is_empty());
    assert!(app.list_materials(None, Some(&session.id.short_ref()))?.is_empty());
    let historical_hits = app.find("régression logistique", 10)?;
    assert!(
        historical_hits.iter().all(|hit| hit.target_type != "extraction"),
        "le texte d'une ressource retirée ne doit plus être trouvé",
    );

    let archived_job = app.show_processing_job(&outcome.job.id.short_ref())?;
    assert_eq!(archived_job.runs.len(), 1, "le retrait ne doit pas supprimer les runs");
    assert_eq!(archived_job.runs[0].id, outcome.run.id);
    assert_eq!(archived_job.runs[0].output_path.as_deref(), Some(outcome.output_path.as_str()));
    let preserved_artifact = app.vault().resolve_relative(&outcome.output_path)?;
    assert!(preserved_artifact.is_file(), "les artefacts dérivés doivent être conservés");
    assert_eq!(app.list_processing_jobs(None, 10)?.len(), 1);
    assert!(
        app.retry_processing_job(&outcome.job.id.short_ref()).is_err(),
        "un job attaché à une ressource archivée ne doit pas être relancé",
    );

    // Réimporter le même contenu réactive l'identité archivée sans perdre les runs.
    let reimport_source = dir.path().join("support-reimported.pdf");
    std::fs::write(&reimport_source, original)?;
    let restored =
        app.ingest_add(&reimport_source, "professor_material", Some(&course.id.short_ref()), None)?;
    assert!(restored.created);
    assert_eq!(restored.material.id, imported.material.id);
    assert!(restored.material.archived_at.is_none());
    assert_eq!(restored.material.created_at, imported.material.created_at);
    assert!(app.vault().resolve_relative(&restored.material.stored_path)?.is_file());
    assert_eq!(
        app.list_materials(None, Some(&session.id.short_ref()))?.len(),
        1,
        "le lien historique de séance doit redevenir actif après réimport",
    );
    assert_eq!(app.show_processing_job(&outcome.job.id.short_ref())?.runs.len(), 1);
    assert!(
        app.find("régression logistique", 10)?.iter().any(|hit| hit.target_type == "extraction"),
        "la ressource réactivée retrouve son extraction dans l'index",
    );
    Ok(())
}

/// Une extraction partielle d'un polycopié scanné (plus de 512 images) garde ses
/// plages et le total de pages, et reste conforme au schéma publié.
#[test]
fn a_partial_scanned_extraction_follows_the_published_schema()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let app = NemoApp::initialize(dir.path().join("vault"), None)?;
    app.create_year("2026-2027", None, None, None)?;
    app.use_year("2026-2027")?;
    let course = app.create_course("Documents", None)?;
    let source = dir.path().join("support.pdf");
    std::fs::write(&source, b"%PDF-1.7\nfixture PDF bytes\n")?;
    let imported =
        app.ingest_add(&source, "professor_material", Some(&course.id.short_ref()), None)?;
    let outcome =
        app.extract_pdf_with(&imported.material.id.short_ref(), false, "fra", |_, _| {
            Ok(nemo_docs::ExtractionOutput {
                source_path: String::new(),
                pages: vec![nemo_docs::ExtractedPage {
                    page_number: 2,
                    text: String::new(),
                    extraction_method: nemo_docs::ExtractionMethod::Empty,
                    blocks: Vec::new(),
                    ocr_attempted: false,
                    duplicate_blocks_suppressed: 0,
                }],
                native_pages: 0,
                ocr_pages: 0,
                mixed_pages: 0,
                ocr_attempted_pages: 0,
                embedded_images_detected: 900,
                empty_pages: 1,
                total_pages: 12,
                selected_pages: Some(vec![[2, 4]]),
            })
        })?;
    let path = app.vault().resolve_relative(&outcome.output_path)?;
    let artifact: serde_json::Value = serde_json::from_slice(&std::fs::read(path)?)?;
    assert_eq!(artifact["extraction"]["selected_pages"], serde_json::json!([[2, 4]]));
    assert_eq!(artifact["extraction"]["total_pages"], 12);
    assert_follows_schema(include_str!("../../../../schemas/pdf-extraction.schema.json"), &artifact)
}

/// Les rendus de pages de l'OCR vont dans la zone de travail du vault (`.nemo/work/ocr`),
/// que le balayage retire après un arrêt brutal, jamais dans le dossier temporaire du système.
#[test]
fn the_ocr_renders_get_the_vault_scratch_root() -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let app = NemoApp::initialize(dir.path().join("vault"), None)?;
    app.create_year("2026-2027", None, None, None)?;
    app.use_year("2026-2027")?;
    let course = app.create_course("Documents", None)?;
    let source = dir.path().join("prive.pdf");
    std::fs::write(&source, b"%PDF-1.7\nfixture PDF bytes\n")?;
    let imported =
        app.ingest_add(&source, "professor_material", Some(&course.id.short_ref()), None)?;

    let seen = std::cell::RefCell::new(None);
    let result =
        app.extract_pdf_with(&imported.material.id.short_ref(), true, "fra", |_input, options| {
            *seen.borrow_mut() = Some(options.scratch_root.map(Path::to_path_buf));
            Err(AppError::Refused("arrêt du test après lecture des options".to_owned()))
        });

    assert!(result.is_err());
    let expected = app.vault().root().join(".nemo/work/ocr");
    assert_eq!(seen.into_inner(), Some(Some(expected)));
    Ok(())
}

#[test]
fn pdf_extraction_failure_is_kept_in_job_and_run_history() -> Result<(), Box<dyn std::error::Error>>
{
    let dir = tempfile::tempdir()?;
    let app = NemoApp::initialize(dir.path().join("vault"), None)?;
    app.create_year("2026-2027", None, None, None)?;
    app.use_year("2026-2027")?;
    let course = app.create_course("Documents", None)?;
    let source = dir.path().join("empty.pdf");
    std::fs::write(&source, b"%PDF-1.7\nfixture PDF bytes\n")?;
    let imported =
        app.ingest_add(&source, "professor_material", Some(&course.id.short_ref()), None)?;

    let result = app.extract_pdf_with(
        &imported.material.id.short_ref(),
        false,
        "fra+eng",
        |_input, _options| {
            Ok(nemo_docs::ExtractionOutput {
                source_path: "unused".to_owned(),
                pages: Vec::new(),
                native_pages: 0,
                ocr_pages: 0,
                mixed_pages: 0,
                ocr_attempted_pages: 0,
                embedded_images_detected: 0,
                empty_pages: 0,
                total_pages: 0,
                selected_pages: None,
            })
        },
    );
    assert!(result.is_err());

    let jobs = app.list_processing_jobs(None, 10)?;
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0].job_type, nemo_domain::ProcessingJobType::Extraction);
    assert_eq!(jobs[0].state, nemo_domain::JobState::Failed);
    let details = app.show_processing_job(&jobs[0].id.short_ref())?;
    assert_eq!(details.runs.len(), 1);
    assert_eq!(details.runs[0].state, nemo_domain::ProcessingRunState::Failed);
    assert_eq!(
        details.runs[0].failure.as_ref().map(|failure| failure.code.as_str()),
        Some("pdf_extraction_failed")
    );
    assert!(details.runs[0].output_path.is_none());
    let extractions = app
        .vault()
        .root()
        .join(Path::new(&imported.material.stored_path).parent().ok_or("dossier de la ressource")?)
        .join("derived/extractions");
    let empty_run_directories =
        std::fs::read_dir(&extractions).map(|entries| entries.flatten().count()).unwrap_or(0);
    assert_eq!(empty_run_directories, 0, "un échec ne laisse aucun dossier de run vide");
    Ok(())
}

#[test]
fn audio_normalization_is_traced_and_keeps_the_original_immutable()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let vault = Vault::initialize(dir.path().join("vault"), super::default_timezone())?;
    let app = NemoApp::from_vault_with_audio_engine(vault, Arc::new(FakeAudioEngine))?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Audio", None)?;
    let source = dir.path().join("cours.m4a");
    let original = b"\0\0\0\x18ftypM4A \0\0\0\0 original audio bytes";
    std::fs::write(&source, original)?;
    let imported =
        app.ingest_add(&source, "professor_lecture", Some(&course.id.short_ref()), None)?;
    assert_eq!(imported.material.media_kind, nemo_domain::MediaKind::Audio);

    let inspected = app.inspect_audio(&imported.material.id.short_ref())?;
    assert_eq!(inspected.inspection.audio_streams[0].codec_name, "aac");

    let normalized = app.normalize_audio(&imported.material.id.short_ref())?;
    assert_eq!(normalized.job.state, nemo_domain::JobState::Succeeded);
    assert_eq!(normalized.run.state, nemo_domain::ProcessingRunState::Succeeded);
    assert_eq!(normalized.run.output_sha256.as_deref(), Some(normalized.output_sha256.as_str()));
    assert_eq!(normalized.run.output_size_bytes, Some(normalized.output_size_bytes));
    assert!(normalized.run.input_manifest_sha256.as_deref().is_some_and(|sha| sha.len() == 64));
    assert!(normalized.run.input_manifest_size_bytes.is_some());
    assert_eq!(normalized.audio.codec_name, "pcm_s16le");
    assert_eq!(normalized.audio.sample_rate_hz, 16_000);
    assert_eq!(normalized.audio.channels, 1);
    let original_path =
        app.resolve_audio_playback_path(&imported.material.id.short_ref(), false)?;
    assert_eq!(original_path, app.vault().resolve_relative(&imported.material.stored_path)?);
    let normalized_path =
        app.resolve_audio_playback_path(&imported.material.id.short_ref(), true)?;
    assert_eq!(normalized_path, app.vault().resolve_relative(&normalized.output_path)?);
    assert_eq!(std::fs::read(&source)?, original);
    let stored_original = app.vault().resolve_relative(&imported.material.stored_path)?;
    assert_eq!(std::fs::read(stored_original)?, original);
    let output = app.vault().resolve_relative(&normalized.output_path)?;
    assert!(output.is_file());
    // `resolve_relative` renvoie un chemin absolu. Pour résoudre un second
    // artefact du vault, conserver le chemin relatif de l'API et dériver
    // le manifeste depuis celui-ci plutôt que depuis `output`.
    let output_parent = Path::new(&normalized.output_path).parent().ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::InvalidInput, "output sans parent")
    })?;
    let manifest = output_parent.join("normalization.json");
    let manifest_path = app.vault().resolve_relative(manifest)?;
    assert!(manifest_path.is_file());
    let manifest: serde_json::Value = serde_json::from_slice(&std::fs::read(manifest_path)?)?;
    assert_eq!(
        manifest["source_inspection"]["audio_streams"][0]["codec_name"].as_str(),
        Some("aac"),
    );
    assert_eq!(manifest["output"]["sha256"].as_str(), Some(normalized.output_sha256.as_str()),);
    assert_eq!(manifest["output"]["sample_rate_hz"].as_u64(), Some(16_000));
    assert_eq!(app.list_processing_jobs(None, 10)?.len(), 1);
    Ok(())
}

#[test]
fn cancelling_a_running_transcription_stops_the_engine_without_a_result()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let vault = Vault::initialize(dir.path().join("vault"), super::default_timezone())?;
    let stopped_by_cancel = Arc::new(AtomicBool::new(false));
    let engine = EndlessTranscriptionEngine { stopped_by_cancel: Arc::clone(&stopped_by_cancel) };
    let app = NemoApp::from_vault_with_engines(vault, Arc::new(FakeAudioEngine), Arc::new(engine))?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Annulation ASR", None)?;
    let source = dir.path().join("cours.m4a");
    std::fs::write(&source, b"\0\0\0\x18ftypM4A immutable source")?;
    let imported =
        app.ingest_add(&source, "professor_lecture", Some(&course.id.short_ref()), None)?;
    let model = dir.path().join("ggml-test.bin");
    std::fs::write(&model, b"test model bytes")?;

    let result = std::thread::scope(|scope| {
        // `nemo jobs cancel`, depuis un autre fil : le job de transcription tourne.
        let canceller = scope.spawn(|| -> Result<(), String> {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
            while std::time::Instant::now() < deadline {
                let running = app
                    .list_processing_jobs(Some(nemo_domain::JobState::Running), 10)
                    .map_err(|error| error.to_string())?;
                // La normalisation porte le même type de job : seul le run ASR compte.
                let mut job = None;
                for candidate in &running {
                    let details = app
                        .show_processing_job(&candidate.id.short_ref())
                        .map_err(|error| error.to_string())?;
                    if details.runs.iter().any(|run| run.engine != "ffmpeg") {
                        job = Some(candidate);
                    }
                }
                if let Some(job) = job {
                    std::thread::sleep(std::time::Duration::from_millis(100));
                    app.cancel_processing_job(&job.id.short_ref())
                        .map_err(|error| error.to_string())?;
                    return Ok(());
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            Err("aucun job de transcription en cours".to_owned())
        });
        let result = app.transcribe_audio(
            &imported.material.id.short_ref(),
            &model,
            TranscriptionOptions::default(),
        );
        (result, canceller.join())
    });
    let (result, cancelled) = result;
    cancelled.map_err(|_| "fil d'annulation en panne")??;
    let message = result.err().ok_or("la transcription annulée doit échouer")?.to_string();
    assert!(message.contains("annulé par `nemo jobs cancel`"), "{message}");
    assert!(
        stopped_by_cancel.load(Ordering::SeqCst),
        "le moteur doit être arrêté en cours de route"
    );
    let job = app
        .list_processing_jobs(Some(nemo_domain::JobState::Cancelled), 10)?
        .into_iter()
        .find(|job| job.job_type == nemo_domain::ProcessingJobType::Transcription)
        .ok_or("le job doit être annulé")?;
    assert_eq!(
        app.show_processing_job(&job.id.short_ref())?.job.state,
        nemo_domain::JobState::Cancelled
    );
    // Seule la normalisation (même type de job) a abouti : aucun transcript n'est enregistré.
    let succeeded = app.list_processing_jobs(Some(nemo_domain::JobState::Succeeded), 10)?;
    assert_eq!(succeeded.len(), 1);
    for job in succeeded {
        let engines = app
            .show_processing_job(&job.id.short_ref())?
            .runs
            .into_iter()
            .map(|run| run.engine)
            .collect::<Vec<_>>();
        assert_eq!(engines, ["ffmpeg"]);
    }
    Ok(())
}

#[test]
fn failed_whisper_json_is_automatically_recovered_without_running_the_engine_again()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let vault = Vault::initialize(dir.path().join("vault"), super::default_timezone())?;
    let invocation_count = Arc::new(AtomicUsize::new(0));
    let engine = FailingTranscriptionEngine { invocation_count: Arc::clone(&invocation_count) };
    let app = NemoApp::from_vault_with_engines(vault, Arc::new(FakeAudioEngine), Arc::new(engine))?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Récupération ASR", None)?;
    let source = dir.path().join("cours.m4a");
    std::fs::write(&source, b"\0\0\0\x18ftypM4A immutable source")?;
    let imported =
        app.ingest_add(&source, "professor_lecture", Some(&course.id.short_ref()), None)?;
    let model = dir.path().join("ggml-test.bin");
    std::fs::write(&model, b"test model bytes")?;

    let recovered = app.transcribe_audio(
        &imported.material.id.short_ref(),
        &model,
        TranscriptionOptions::default(),
    )?;
    assert_eq!(invocation_count.load(Ordering::SeqCst), 1);
    assert_eq!(recovered.run.engine, "nemo-asr-recovery");

    let failed_job = app
        .list_processing_jobs(Some(nemo_domain::JobState::Failed), 20)?
        .into_iter()
        .find(|job| job.job_type == nemo_domain::ProcessingJobType::Transcription)
        .ok_or_else(|| std::io::Error::other("job Whisper échoué introuvable"))?;
    let failed_details = app.show_processing_job(&failed_job.id.short_ref())?;
    assert_eq!(failed_details.job.state, nemo_domain::JobState::Failed);
    let failed_run = failed_details
        .runs
        .iter()
        .find(|run| run.engine == "whisper.cpp")
        .ok_or_else(|| std::io::Error::other("run Whisper échoué introuvable"))?;
    assert_eq!(failed_run.state, nemo_domain::ProcessingRunState::Failed);

    let material_directory = Path::new(&imported.material.stored_path)
        .parent()
        .ok_or_else(|| std::io::Error::other("dossier du matériel introuvable"))?;
    let raw_relative = material_directory
        .join("derived/transcripts")
        .join(format!("run-{}", failed_run.id.short_ref()))
        .join("whisper-output.json");
    let raw_absolute = app.vault().resolve_relative(&raw_relative)?;
    let raw_before = std::fs::read(&raw_absolute)?;

    assert_eq!(
        invocation_count.load(Ordering::SeqCst),
        1,
        "la récupération automatique ne doit pas rappeler Whisper"
    );
    assert_eq!(recovered.job.state, nemo_domain::JobState::Succeeded);
    assert_eq!(recovered.run.state, nemo_domain::ProcessingRunState::Succeeded);
    assert_eq!(recovered.run.engine, "nemo-asr-recovery");
    assert_eq!(recovered.transcription.segments.len(), 1);
    assert_eq!(recovered.transcription.segments[0].text, "Début récupérable.");
    assert!(recovered.transcription.diagnostics.iter().any(|diagnostic| {
        diagnostic.code == "invalid_segment_duration"
            && diagnostic.source_segment_index == 2
            && diagnostic.text.as_deref() == Some("Passage à replacer.")
    }));
    assert_eq!(
        std::fs::read(&raw_absolute)?,
        raw_before,
        "le JSON brut initial doit rester immuable"
    );

    let draft = app.load_transcription_edit_draft(
        &recovered.job.id.short_ref(),
        &recovered.run.id.short_ref(),
    )?;
    assert_eq!(draft.audio_duration_ms, Some(12_000));
    assert_eq!(draft.segments.len(), 1);
    assert_eq!(draft.diagnostics.len(), 1);
    assert_eq!(draft.diagnostics[0].text.as_deref(), Some("Passage à replacer."));

    let original_job_after = app.show_processing_job(&failed_job.id.short_ref())?;
    assert_eq!(original_job_after.job.state, nemo_domain::JobState::Failed);
    assert_eq!(original_job_after.runs[0].state, nemo_domain::ProcessingRunState::Failed);

    // `jobs retry` ne remet pas une transcription en file sans rien relancer : il nomme la
    // commande qui fait le travail, et le job reste récupérable.
    let retry_error = app
        .retry_processing_job(&failed_job.id.short_ref())
        .err()
        .ok_or_else(|| std::io::Error::other("jobs retry doit refuser une transcription"))?
        .to_string();
    assert!(retry_error.contains("nemo transcribe"), "{retry_error}");
    assert_eq!(
        app.show_processing_job(&failed_job.id.short_ref())?.job.state,
        nemo_domain::JobState::Failed
    );

    // Un job « en cours » (processus tué) : retry et recover nomment `nemo jobs cancel` ; une fois
    // annulé, le job est récupérable depuis son JSON brut.
    let stuck = app.create_processing_job(
        failed_details.job.target,
        nemo_domain::ProcessingJobType::Transcription,
    )?;
    let stuck_run = app.start_processing_attempt(
        &stuck.id.short_ref(),
        nemo_domain::RunMetadata::new(
            failed_run.engine.clone(),
            failed_run.engine_version.clone(),
            failed_run.model_id.clone(),
            failed_run.options.clone(),
            failed_run.prompt_version.clone(),
            failed_run.input_manifest_path.clone(),
            failed_run.schema_version.clone(),
        )?,
    )?;
    let retry_running = app
        .retry_processing_job(&stuck.id.short_ref())
        .err()
        .ok_or_else(|| std::io::Error::other("retry doit refuser un job en cours"))?
        .to_string();
    assert!(retry_running.contains("nemo jobs cancel"), "{retry_running}");
    let recover_running = app
        .recover_transcription_from_failed_job(&stuck.id.short_ref(), &mut |_| {})
        .err()
        .ok_or_else(|| std::io::Error::other("recover doit refuser un job en cours"))?
        .to_string();
    assert!(recover_running.contains("nemo jobs cancel"), "{recover_running}");
    let cancelled = app.cancel_processing_job(&stuck.id.short_ref())?;
    assert_eq!(cancelled.state, nemo_domain::JobState::Cancelled);
    let stuck_raw = app.vault().resolve_relative(
        material_directory
            .join("derived/transcripts")
            .join(format!("run-{}", stuck_run.id.short_ref()))
            .join("whisper-output.json"),
    )?;
    if let Some(parent) = stuck_raw.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(&stuck_raw, &raw_before)?;
    let from_cancelled =
        app.recover_transcription_from_failed_job(&stuck.id.short_ref(), &mut |_| {})?;
    assert_eq!(from_cancelled.transcription.segments.len(), 1);

    // Sans JSON brut, la récupération dit qu'il n'y a rien à récupérer et nomme la commande.
    std::fs::remove_file(&raw_absolute)?;
    let recover_error = app
        .recover_transcription_from_failed_job(&failed_job.id.short_ref(), &mut |_| {})
        .err()
        .ok_or_else(|| std::io::Error::other("la récupération sans JSON brut doit échouer"))?
        .to_string();
    assert!(recover_error.contains("aucun JSON ASR brut"), "{recover_error}");
    assert!(recover_error.contains("nemo transcribe"), "{recover_error}");
    assert!(!recover_error.contains("os error"), "{recover_error}");

    // Un job de type transcription sans run ASR (normalisation tuée) : message explicite.
    let normalization = app.create_processing_job(
        failed_details.job.target,
        nemo_domain::ProcessingJobType::Transcription,
    )?;
    app.start_processing_attempt(
        &normalization.id.short_ref(),
        nemo_domain::RunMetadata::new(
            "ffmpeg".to_owned(),
            failed_run.engine_version.clone(),
            None,
            serde_json::json!({}),
            failed_run.prompt_version.clone(),
            failed_run.input_manifest_path.clone(),
            failed_run.schema_version.clone(),
        )?,
    )?;
    app.cancel_processing_job(&normalization.id.short_ref())?;
    let normalization_error = app
        .recover_transcription_from_failed_job(&normalization.id.short_ref(), &mut |_| {})
        .err()
        .ok_or_else(|| std::io::Error::other("une normalisation n'est pas récupérable"))?
        .to_string();
    assert!(normalization_error.contains("normalisation audio"), "{normalization_error}");
    assert!(normalization_error.contains("nemo transcribe"), "{normalization_error}");
    Ok(())
}

#[test]
fn jobs_retry_only_requeues_digests_and_names_the_command_for_other_types()
-> Result<(), Box<dyn std::error::Error>> {
    use nemo_domain::{ProcessingJobType, ProcessingTarget};
    let dir = tempfile::tempdir()?;
    let app = NemoApp::initialize(dir.path().join("vault"), None)?;
    app.create_year("2026-2027", None, None, None)?;
    app.use_year("2026-2027")?;
    let course = app.create_course("Relance", None)?;
    let session = app.create_session(&course.id.short_ref(), None, None)?;
    for (job_type, expected) in [
        (ProcessingJobType::AudioCapture, "nemo ingest recover"),
        (ProcessingJobType::Extraction, "nemo extract"),
        (ProcessingJobType::Export, "nemo jobs cancel"),
    ] {
        let job = app.create_processing_job(ProcessingTarget::Session(session.id), job_type)?;
        let error = app
            .retry_processing_job(&job.id.short_ref())
            .err()
            .ok_or_else(|| std::io::Error::other("jobs retry doit refuser ce type"))?
            .to_string();
        assert!(error.contains(expected), "{job_type} : {error}");
    }
    Ok(())
}

#[test]
fn context_selection_of_a_resource_never_picks_a_session_arbitrarily()
-> Result<(), Box<dyn std::error::Error>> {
    use crate::ContextTarget;
    use nemo_core::SelectedReference;
    let dir = tempfile::tempdir()?;
    let app = NemoApp::initialize(dir.path().join("vault"), None)?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Audit", None)?;
    let first = app.create_session(&course.id.short_ref(), None, Some("Séance 1".to_owned()))?;
    let second = app.create_session(&course.id.short_ref(), None, Some("Séance 2".to_owned()))?;
    let other = app.create_session(&course.id.short_ref(), None, Some("Séance 3".to_owned()))?;
    let source = dir.path().join("support.txt");
    std::fs::write(&source, "Gouvernance et management opérationnel.")?;
    let imported = app.ingest_add(
        &source,
        "professor_material",
        Some(&course.id.short_ref()),
        Some(&first.id.short_ref()),
    )?;
    let material = ContextTarget::Material(imported.material.id.short_ref());

    // Une seule séance liée : c'est elle.
    assert_eq!(app.context_selection_for(&material)?, SelectedReference::Session(first.id));

    // Deux séances liées et un contexte ailleurs : le cours, sans choix arbitraire.
    app.link_material(&imported.material.id.short_ref(), &[second.id.short_ref()], None)?;
    app.use_reference(&other.id.short_ref())?;
    assert_eq!(app.context_selection_for(&material)?, SelectedReference::Course(course.id));

    // Le contexte est déjà sur l'une des séances liées : il y reste.
    app.use_reference(&second.id.short_ref())?;
    assert_eq!(app.select_context_target(&material)?, SelectedReference::Session(second.id));
    assert_eq!(app.current_context()?.session_id, Some(second.id));

    // Un job de transcription désigne sa ressource, donc la même règle.
    let normalized = {
        let app = NemoApp::from_vault_with_audio_engine(
            Vault::open(dir.path().join("vault"))?,
            Arc::new(FakeAudioEngine),
        )?;
        let audio = dir.path().join("cours.m4a");
        std::fs::write(&audio, b"\0\0\0\x18ftypM4A context source")?;
        let imported_audio = app.ingest_add(
            &audio,
            "professor_lecture",
            Some(&course.id.short_ref()),
            Some(&other.id.short_ref()),
        )?;
        app.normalize_audio(&imported_audio.material.id.short_ref())?
    };
    assert_eq!(
        app.context_selection_for(&ContextTarget::ProcessingJob(normalized.job.id.short_ref()))?,
        SelectedReference::Session(other.id)
    );
    Ok(())
}

#[test]
fn identical_normalization_is_reused_and_existing_transcription_is_reported()
-> Result<(), Box<dyn std::error::Error>> {
    use nemo_core::{AudioEnhancementPreset, AudioNormalizationOptions};
    let dir = tempfile::tempdir()?;
    let vault = Vault::initialize(dir.path().join("vault"), super::default_timezone())?;
    let app = NemoApp::from_vault_with_engines(
        vault,
        Arc::new(FakeAudioEngine),
        Arc::new(FakeTranscriptionEngine),
    )?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Réutilisation", None)?;
    let source = dir.path().join("cours.m4a");
    std::fs::write(&source, b"\0\0\0\x18ftypM4A reusable source")?;
    let imported =
        app.ingest_add(&source, "professor_lecture", Some(&course.id.short_ref()), None)?;
    let reference = imported.material.id.short_ref();
    let mut no_progress = |_event| {};
    let defaults = AudioNormalizationOptions::default();

    assert!(
        app.find_reusable_audio_normalization(&reference, defaults, &mut no_progress)?.is_none()
    );
    assert!(app.existing_transcription_for_material(&reference)?.is_none());

    let first = app.normalize_audio(&reference)?;
    let reused = app
        .find_reusable_audio_normalization(&reference, defaults, &mut no_progress)?
        .ok_or("la normalisation identique doit être réutilisée")?;
    assert_eq!(reused.run.id, first.run.id);
    assert_eq!(reused.output_sha256, first.output_sha256);

    // Un autre profil audio exige une nouvelle passe.
    let other_preset = if defaults.enhancement == AudioEnhancementPreset::Minimal {
        AudioEnhancementPreset::Speech
    } else {
        AudioEnhancementPreset::Minimal
    };
    let other = AudioNormalizationOptions { enhancement: other_preset, ..defaults };
    assert!(app.find_reusable_audio_normalization(&reference, other, &mut no_progress)?.is_none());

    // Le run de transcription d'une normalisation réutilisée est bien rattaché.
    let model = dir.path().join("ggml-test.bin");
    std::fs::write(&model, b"test model bytes")?;
    let outcome = app.transcribe_audio_with_prepared_normalization(
        &reference,
        &model,
        TranscriptionOptions::default(),
        &reused.run.id.short_ref(),
        &mut no_progress,
    )?;
    let existing = app
        .existing_transcription_for_material(&reference)?
        .ok_or("la transcription réussie doit être signalée")?;
    assert_eq!(existing.run_reference, outcome.run.id.short_ref());
    assert_eq!(existing.engine, "whisper.cpp");
    assert!(!existing.approved, "aucune révision n'a encore été approuvée");
    assert!(!existing.approved_in_any_run);

    // Une révision approuvée sur ce run reste signalée après un recalcul non
    // validé : les digests lisent encore l'approbation de l'ancien run.
    let draft =
        app.load_transcription_edit_draft(&existing.job_reference, &existing.run_reference)?;
    app.save_transcription_revision(&draft, draft.segments.clone(), false)?;
    let approved = app
        .existing_transcription_for_material(&reference)?
        .ok_or("la transcription approuvée doit être signalée")?;
    assert!(approved.approved && approved.approved_in_any_run);
    std::thread::sleep(std::time::Duration::from_millis(5));
    let recomputed = app.transcribe_audio_with_prepared_normalization(
        &reference,
        &model,
        TranscriptionOptions::default(),
        &reused.run.id.short_ref(),
        &mut no_progress,
    )?;
    let latest = app
        .existing_transcription_for_material(&reference)?
        .ok_or("le recalcul doit être signalé")?;
    assert_eq!(latest.run_reference, recomputed.run.id.short_ref());
    assert!(!latest.approved, "le nouveau run n'est pas validé");
    assert!(latest.approved_in_any_run, "l'ancien run reste approuvé");

    // Un WAV altéré n'est jamais réutilisé.
    std::fs::write(app.vault().resolve_relative(&first.output_path)?, b"altered")?;
    assert!(
        app.find_reusable_audio_normalization(&reference, defaults, &mut no_progress)?.is_none()
    );
    Ok(())
}

#[test]
fn a_voice_enhanced_normalization_is_traced_and_reused_only_with_the_same_settings()
-> Result<(), Box<dyn std::error::Error>> {
    use nemo_core::{DeepFilterSettings, RnnoiseModel, RnnoiseSettings, VoiceEnhancement};
    let dir = tempfile::tempdir()?;
    let vault = Vault::initialize(dir.path().join("vault"), super::default_timezone())?;
    let app = NemoApp::from_vault_with_engines(
        vault,
        Arc::new(FakeAudioEngine),
        Arc::new(FakeTranscriptionEngine),
    )?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Débruitage", None)?;
    let source = dir.path().join("cours.m4a");
    std::fs::write(&source, b"\0\0\0\x18ftypM4A voice source")?;
    let imported =
        app.ingest_add(&source, "professor_lecture", Some(&course.id.short_ref()), None)?;
    let reference = imported.material.id.short_ref();
    let mut no_progress = |_event| {};
    let defaults = AudioNormalizationOptions::default();
    let rnnoise = AudioNormalizationOptions {
        voice_enhancement: Some(VoiceEnhancement::Rnnoise(RnnoiseSettings::default())),
        ..defaults
    };

    let enhanced = app.normalize_audio_with_options(&reference, rnnoise)?;
    assert_eq!(
        enhanced.run.options["voice_enhancement"],
        serde_json::json!({"method": "rnnoise", "model": "sh", "mix_percent": 50})
    );
    assert_eq!(enhanced.run.options["voice_enhancement_tool"]["name"], "rnnoise de test");
    let manifest_path = Path::new(&enhanced.output_path)
        .parent()
        .ok_or("dossier du run")?
        .join("normalization.json");
    let manifest: serde_json::Value =
        serde_json::from_slice(&std::fs::read(app.vault().resolve_relative(&manifest_path)?)?)?;
    assert_eq!(manifest["voice_enhancement_tool"]["version"], "modèle de test");

    // Mêmes réglages : réutilisée. Sans débruitage ou avec d'autres réglages : non.
    let reused = app
        .find_reusable_audio_normalization(&reference, rnnoise, &mut no_progress)?
        .ok_or("la normalisation débruitée doit être réutilisée")?;
    assert_eq!(reused.run.id, enhanced.run.id);
    assert!(
        app.find_reusable_audio_normalization(&reference, defaults, &mut no_progress)?.is_none()
    );
    let other = AudioNormalizationOptions {
        voice_enhancement: Some(VoiceEnhancement::Rnnoise(RnnoiseSettings {
            model: RnnoiseModel::Std,
            mix_percent: 50,
        })),
        ..defaults
    };
    assert!(app.find_reusable_audio_normalization(&reference, other, &mut no_progress)?.is_none());
    let deep_filter = AudioNormalizationOptions {
        voice_enhancement: Some(VoiceEnhancement::DeepFilter(DeepFilterSettings::default())),
        ..defaults
    };
    assert!(
        app.find_reusable_audio_normalization(&reference, deep_filter, &mut no_progress)?.is_none()
    );
    let filtered = app.normalize_audio_with_options(&reference, deep_filter)?;
    assert_eq!(
        filtered.run.options["voice_enhancement"],
        serde_json::json!({"method": "deep_filter", "attenuation_limit_db": 6, "post_filter": false})
    );
    let reused = app
        .find_reusable_audio_normalization(&reference, deep_filter, &mut no_progress)?
        .ok_or("la normalisation DeepFilterNet doit être réutilisée")?;
    assert_eq!(reused.run.id, filtered.run.id);

    // La normalisation habituelle garde exactement ses options : aucune clé ajoutée.
    let plain = app.normalize_audio(&reference)?;
    assert!(plain.run.options.get("voice_enhancement").is_none());
    let reused_plain = app
        .find_reusable_audio_normalization(&reference, defaults, &mut no_progress)?
        .ok_or("la normalisation habituelle doit être réutilisée")?;
    assert_eq!(reused_plain.run.id, plain.run.id);
    Ok(())
}

#[test]
fn an_unavailable_voice_enhancement_stops_before_any_job() -> Result<(), Box<dyn std::error::Error>>
{
    use nemo_core::{RnnoiseSettings, VoiceEnhancement};
    let dir = tempfile::tempdir()?;
    let vault = Vault::initialize(dir.path().join("vault"), super::default_timezone())?;
    let app = NemoApp::from_vault_with_engines(
        vault,
        Arc::new(AudioEngineWithoutVoiceEnhancement),
        Arc::new(FakeTranscriptionEngine),
    )?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Sans débruitage", None)?;
    let source = dir.path().join("cours.m4a");
    std::fs::write(&source, b"\0\0\0\x18ftypM4A plain source")?;
    let imported =
        app.ingest_add(&source, "professor_lecture", Some(&course.id.short_ref()), None)?;
    let options = AudioNormalizationOptions {
        voice_enhancement: Some(VoiceEnhancement::Rnnoise(RnnoiseSettings::default())),
        ..AudioNormalizationOptions::default()
    };
    let error = app
        .normalize_audio_with_options(&imported.material.id.short_ref(), options)
        .err()
        .ok_or("un débruitage indisponible doit être refusé")?;
    assert!(error.to_string().contains("rnnoise"), "{error}");
    let jobs = app.repository.list_processing_jobs_for_target(
        nemo_domain::ProcessingTarget::Material(imported.material.id),
        nemo_domain::ProcessingJobType::Transcription,
        10,
    )?;
    assert!(jobs.is_empty(), "aucun job ne doit être créé");
    Ok(())
}

/// Moteur audio dont l'exécution déclare un autre outil de débruitage que
/// celui de la vérification, comme si le binaire avait été remplacé entre-temps.
#[derive(Debug)]
struct SwappedToolAudioEngine {
    executed: Option<nemo_core::VoiceEnhancementTool>,
}

impl AudioEngine for SwappedToolAudioEngine {
    fn versions(&self) -> CoreResult<AudioToolchainVersion> {
        FakeAudioEngine.versions()
    }

    fn inspect(&self, input: &Path) -> CoreResult<AudioInspection> {
        FakeAudioEngine.inspect(input)
    }

    fn normalize(
        &self,
        input: &Path,
        output: &Path,
        options: AudioNormalizationOptions,
    ) -> CoreResult<AudioNormalizationResult> {
        let mut result = FakeAudioEngine.normalize(input, output, options)?;
        result.voice_enhancement_tool.clone_from(&self.executed);
        Ok(result)
    }

    fn check_voice_enhancement(
        &self,
        enhancement: nemo_core::VoiceEnhancement,
        progress: &mut ProgressCallback<'_>,
    ) -> CoreResult<nemo_core::VoiceEnhancementTool> {
        FakeAudioEngine.check_voice_enhancement(enhancement, progress)
    }
}

#[test]
fn a_voice_tool_that_changed_after_the_preflight_fails_the_job_and_removes_the_derivative()
-> Result<(), Box<dyn std::error::Error>> {
    use nemo_core::{RnnoiseSettings, VoiceEnhancement, VoiceEnhancementTool};
    let swapped = Some(VoiceEnhancementTool {
        name: "rnnoise de test".to_owned(),
        version: "autre modèle".to_owned(),
    });
    for executed in [swapped, None] {
        let dir = tempfile::tempdir()?;
        let vault = Vault::initialize(dir.path().join("vault"), super::default_timezone())?;
        let app = NemoApp::from_vault_with_engines(
            vault,
            Arc::new(SwappedToolAudioEngine { executed }),
            Arc::new(FakeTranscriptionEngine),
        )?;
        let year = app.create_year("2026-2027", None, None, None)?;
        app.use_year(&year.label)?;
        let course = app.create_course("Outil changé", None)?;
        let source = dir.path().join("cours.m4a");
        std::fs::write(&source, b"\0\0\0\x18ftypM4A swapped source")?;
        let imported =
            app.ingest_add(&source, "professor_lecture", Some(&course.id.short_ref()), None)?;
        let options = AudioNormalizationOptions {
            voice_enhancement: Some(VoiceEnhancement::Rnnoise(RnnoiseSettings::default())),
            ..AudioNormalizationOptions::default()
        };
        let error = app
            .normalize_audio_with_options(&imported.material.id.short_ref(), options)
            .err()
            .ok_or("un outil différent de celui vérifié doit être refusé")?;
        assert!(
            error
                .to_string()
                .contains("rnnoise de test a changé entre la vérification et l'exécution"),
            "{error}"
        );
        let failed = app.list_processing_jobs(Some(nemo_domain::JobState::Failed), 20)?;
        assert_eq!(failed.len(), 1, "le job doit échouer");
        let material_directory = Path::new(&imported.material.stored_path)
            .parent()
            .ok_or("dossier de la ressource")?
            .join("derived")
            .join("audio");
        let derived = app.vault().resolve_relative(&material_directory)?;
        let published = walk_files(&derived);
        assert!(published.is_empty(), "dérivés restants : {published:?}");
    }
    Ok(())
}

fn walk_files(directory: &Path) -> Vec<std::path::PathBuf> {
    let mut files = Vec::new();
    let mut pending = vec![directory.to_path_buf()];
    while let Some(current) = pending.pop() {
        for entry in std::fs::read_dir(&current).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                pending.push(path);
            } else {
                files.push(path);
            }
        }
    }
    files
}

/// Moteur qui déclare un fichier VAD lu à côté du modèle, comme whisper.cpp ;
/// `tamper` le modifie pendant la transcription.
#[derive(Debug)]
struct VadReadingEngine {
    vad: nemo_core::AuxiliaryFile,
    tamper: bool,
}

impl TranscriptionEngine for VadReadingEngine {
    fn version(&self) -> CoreResult<String> {
        FakeTranscriptionEngine.version()
    }

    fn preflight_engine_options(
        &self,
        _engine_options: &serde_json::Value,
        _progress: &mut nemo_core::ProgressCallback<'_>,
    ) -> CoreResult<Vec<nemo_core::AuxiliaryFile>> {
        Ok(vec![self.vad.clone()])
    }

    fn transcribe(
        &self,
        input_audio: &Path,
        model_path: &Path,
        output_json: &Path,
        options: TranscriptionOptions,
    ) -> CoreResult<TranscriptionOutput> {
        if self.tamper {
            std::fs::write(&self.vad.path, b"vad remplace").map_err(|error| {
                CoreError::Persistence(format!("modification du VAD de test : {error}"))
            })?;
        }
        FakeTranscriptionEngine.transcribe(input_audio, model_path, output_json, options)
    }
}

/// Résultat d'une transcription de test : dossier temporaire, application et
/// issue du run.
type VadRun = (tempfile::TempDir, NemoApp, Result<TranscriptionOutcome, AppError>);

/// Transcrit un enregistrement de test avec un moteur qui lit un VAD.
fn transcribe_with_vad(tamper: bool) -> Result<VadRun, Box<dyn std::error::Error>> {
    use sha2::{Digest, Sha256};
    let dir = tempfile::tempdir()?;
    let vad_bytes = b"poids du vad".to_vec();
    let vad_path = dir.path().join("ggml-silero-test.bin");
    std::fs::write(&vad_path, &vad_bytes)?;
    let vad = nemo_core::AuxiliaryFile {
        id: "silero-vad".to_owned(),
        revision: "0123456789abcdef0123456789abcdef01234567".to_owned(),
        sha256: hex::encode(Sha256::digest(&vad_bytes)),
        size_bytes: vad_bytes.len() as u64,
        path: vad_path,
    };
    let vault = Vault::initialize(dir.path().join("vault"), super::default_timezone())?;
    let app = NemoApp::from_vault_with_engines(
        vault,
        Arc::new(FakeAudioEngine),
        Arc::new(VadReadingEngine { vad, tamper }),
    )?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Transcription", None)?;
    let source = dir.path().join("cours.m4a");
    std::fs::write(&source, b"\0\0\0\x18ftypM4A \0\0\0\0 immutable source")?;
    let imported =
        app.ingest_add(&source, "professor_lecture", Some(&course.id.short_ref()), None)?;
    let model = dir.path().join("ggml-test.bin");
    std::fs::write(&model, b"test model bytes")?;
    let outcome = app.transcribe_audio_with_progress(
        &imported.material.id.short_ref(),
        &model,
        TranscriptionOptions::default(),
        &mut |_| {},
    );
    Ok((dir, app, outcome))
}

/// Moteur qui annonce un sort du prompt, écrit un écho du prompt puis échoue :
/// la récupération lit ce que le run a consigné.
struct PromptEchoEngine {
    delivery: nemo_core::PromptDelivery,
}

impl TranscriptionEngine for PromptEchoEngine {
    fn version(&self) -> CoreResult<String> {
        Ok("whisper-cli test 1.0".to_owned())
    }

    fn invocation(
        &self,
        _options: &TranscriptionOptions,
        _engine_options: &serde_json::Value,
    ) -> CoreResult<nemo_core::EngineInvocation> {
        Ok(nemo_core::EngineInvocation {
            prompt_delivery: self.delivery,
            arguments: Some(vec!["--fake".to_owned()]),
        })
    }

    fn transcribe(
        &self,
        _input_audio: &Path,
        _model_path: &Path,
        output_json: &Path,
        _options: TranscriptionOptions,
    ) -> CoreResult<TranscriptionOutput> {
        std::fs::write(
            output_json,
            concat!(
                r#"{"result":{"language":"fr"},"transcription":["#,
                r#"{"offsets":{"from":0,"to":3000},"text":" Cours de bases de données "#,
                r#"distribuées en français. Conserver les termes anglais, sigles et noms propres."},"#,
                r#"{"offsets":{"from":3000,"to":6000},"text":" La fragmentation, c'est "#,
                r#"découper une table."}]}"#,
            )
            .as_bytes(),
        )
        .map_err(|error| CoreError::External {
            component: "fake-whisper",
            operation: "write_output",
            message: error.to_string(),
        })?;
        Err(CoreError::External {
            component: "fake-whisper",
            operation: "validate_output",
            message: "échec simulé après conservation du JSON brut".to_owned(),
        })
    }
}

/// Transcrit avec un prompt de cours et un moteur qui annonce `delivery` ;
/// rend le résultat récupéré, le run d'origine et la progression.
fn transcribe_with_prompt_delivery(
    delivery: nemo_core::PromptDelivery,
) -> Result<
    (TranscriptionOutcome, nemo_domain::ProcessingRun, Vec<ExecutionProgress>),
    Box<dyn std::error::Error>,
> {
    let dir = tempfile::tempdir()?;
    let vault = Vault::initialize(dir.path().join("vault"), super::default_timezone())?;
    let app = NemoApp::from_vault_with_engines(
        vault,
        Arc::new(FakeAudioEngine),
        Arc::new(PromptEchoEngine { delivery }),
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
    let options = TranscriptionOptions {
        initial_prompt: Some(
            "Cours de bases de données distribuées en français. Conserver les termes anglais, \
             sigles et noms propres tels que prononcés ; ne pas inventer ni reformuler."
                .to_owned(),
        ),
        lexicon_terms: vec!["fragmentation".to_owned(), "NoSQL".to_owned()],
        ..TranscriptionOptions::default()
    };
    let mut events = Vec::new();
    let recovered = app.transcribe_audio_with_progress(
        &imported.material.id.short_ref(),
        &model,
        options,
        &mut |event| events.push(event),
    )?;
    let failed = app
        .list_processing_jobs(Some(nemo_domain::JobState::Failed), 20)?
        .into_iter()
        .find(|job| job.job_type == nemo_domain::ProcessingJobType::Transcription)
        .ok_or("job ASR d'origine introuvable")?;
    let run = app
        .show_processing_job(&failed.id.short_ref())?
        .runs
        .into_iter()
        .find(|run| run.engine == "whisper.cpp")
        .ok_or("run ASR d'origine introuvable")?;
    Ok((recovered, run, events))
}

/// Le run consigne ce que le modèle reçoit ; la récupération retire les échos
/// du prompt seulement s'il a été transmis.
#[test]
fn a_run_records_how_the_prompt_reaches_the_model() -> Result<(), Box<dyn std::error::Error>> {
    use nemo_core::PromptDelivery;
    let (recovered, run, events) =
        transcribe_with_prompt_delivery(PromptDelivery::FirstWindowOnly)?;
    assert_eq!(run.options["prompt_delivery"], "first_window_only");
    assert_eq!(run.options["submitted_prompt"], run.options["effective_prompt"]);
    assert_eq!(run.options["engine_arguments"], serde_json::json!(["--fake"]));
    // La politique de nettoyage et ses constantes sont consignées par le run
    // et par la récupération, qui applique la passe courante.
    let policy = nemo_asr::transcript_cleanup::TRANSCRIPT_CLEANUP_POLICY;
    assert_eq!(run.options["transcript_cleanup"]["policy"], policy);
    assert_eq!(recovered.run.options["transcript_cleanup"]["policy"], policy);
    assert_eq!(recovered.cleanup.as_ref().map(|report| report.policy.as_str()), Some(policy));
    // La récupération reprend le sort du prompt du run source.
    assert_eq!(recovered.run.options["prompt_delivery"], "first_window_only");
    assert_eq!(recovered.run.options["effective_prompt"], run.options["effective_prompt"]);
    let texts: Vec<_> =
        recovered.transcription.segments.iter().map(|segment| segment.text.as_str()).collect();
    assert_eq!(texts, ["La fragmentation, c'est découper une table."]);
    assert!(
        events.iter().any(|event| event.kind == nemo_core::ExecutionProgressKind::Informational
            && event.message.contains("30 premières secondes")),
        "{events:?}"
    );

    // Non transmis : le passage ressemblant au prompt est de la parole réelle.
    let (recovered, run, events) = transcribe_with_prompt_delivery(PromptDelivery::NotSent)?;
    assert_eq!(run.options["prompt_delivery"], "not_sent");
    assert!(run.options["submitted_prompt"].is_null());
    assert_eq!(recovered.transcription.segments.len(), 2);
    assert!(
        events.iter().any(|event| event.kind == nemo_core::ExecutionProgressKind::Warning
            && event.message.contains("ne sont pas transmis à whisper.cpp")
            && event.message.contains("`standard`")),
        "{events:?}"
    );
    Ok(())
}

/// Le premier préflight annonce la mise à niveau d'un ancien set, une seule
/// fois par instance.
#[test]
fn the_first_preflight_announces_a_set_upgrade_once() -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let sets = dir.path().join("vault.test-user").join("config").join("transcribe-sets");
    std::fs::create_dir_all(&sets)?;
    // Copie `legacy-threads-8` telle que la migration de Nemo 0.5 l'écrivait.
    let mut copy = nemo_asr::TranscribeSet::parse(include_str!(
        "../../../nemo-asr/profiles/history/standard-0.5.toml"
    ))?;
    copy.id = "legacy-threads-8".to_owned();
    copy.name = "Standard (migré)".to_owned();
    copy.description = "Copie de `standard` créée lors de la migration de l'ancienne préférence transcription.threads=8.".to_owned();
    copy.common.execution.threads = 8;
    std::fs::write(sets.join("legacy-threads-8.toml"), copy.to_toml()?)?;
    let vault = Vault::initialize(dir.path().join("vault"), super::default_timezone())?;
    let app = NemoApp::from_vault_with_engines(
        vault,
        Arc::new(FakeAudioEngine),
        Arc::new(FakeTranscriptionEngine),
    )?;
    let model = dir.path().join("ggml-test.bin");
    std::fs::write(&model, b"test model bytes")?;
    let mut warnings = Vec::new();
    let mut collect = |event: ExecutionProgress| {
        if event.kind == nemo_core::ExecutionProgressKind::Warning {
            warnings.push(event.message);
        }
    };
    app.preflight_transcription_with_explicit_path(&model, &mut collect)?;
    app.preflight_transcription_with_explicit_path(&model, &mut collect)?;
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("`legacy-threads-8` aligné sur le `standard` actuel"));
    assert!(warnings[0].contains("8 threads conservés"));
    assert!(sets.join("legacy-threads-8.toml.pre-standard-update.bak").is_file());
    Ok(())
}

/// Le VAD vérifié au préflight est consigné dans le run, comme le modèle.
#[test]
fn a_run_records_the_vad_it_used() -> Result<(), Box<dyn std::error::Error>> {
    let (_dir, _app, outcome) = transcribe_with_vad(false)?;
    let outcome = outcome?;
    let recorded = &outcome.run.options["auxiliary_artifacts"];
    assert_eq!(recorded[0]["id"], "silero-vad", "{recorded}");
    assert_eq!(recorded[0]["size_bytes"], 12);
    assert_eq!(recorded[0]["sha256"].as_str().map(str::len), Some(64));
    Ok(())
}

/// Un VAD modifié pendant la transcription fait échouer le run, comme un
/// modèle modifié : le job garde la raison, et seule la récupération du JSON
/// brut produit un résultat, marqué comme tel.
#[test]
fn a_vad_changed_during_the_run_fails_it() -> Result<(), Box<dyn std::error::Error>> {
    let (_dir, app, outcome) = transcribe_with_vad(true)?;
    let recovered = outcome?;
    assert_eq!(recovered.run.engine, "nemo-asr-recovery");
    let failed = app
        .list_processing_jobs(Some(nemo_domain::JobState::Failed), 20)?
        .into_iter()
        .find(|job| job.job_type == nemo_domain::ProcessingJobType::Transcription)
        .ok_or("le job ASR d'origine doit être en échec")?;
    let failure = failed.failure.map(|failure| failure.message).unwrap_or_default();
    assert!(failure.contains("silero-vad a été modifié pendant la transcription"), "{failure}");
    assert!(failure.contains("nemo deps asr-models download silero-vad"), "{failure}");
    Ok(())
}

/// L'artefact écrit par Nemo respecte le schéma publié dans `schemas/`.
fn assert_follows_schema(
    schema: &str,
    artifact: &serde_json::Value,
) -> Result<(), Box<dyn std::error::Error>> {
    let schema: serde_json::Value = serde_json::from_str(schema)?;
    let violations = super::schema_check::violations(&schema, artifact);
    assert!(violations.is_empty(), "artefact non conforme au schéma : {violations:#?}");
    Ok(())
}

/// Une transcription récupérée (options du run source, rapport de récupération)
/// respecte aussi le schéma publié.
#[test]
fn a_recovered_transcript_follows_the_published_schema() -> Result<(), Box<dyn std::error::Error>> {
    let (_dir, app, outcome) = transcribe_with_vad(true)?;
    let recovered = outcome?;
    assert_eq!(recovered.run.engine, "nemo-asr-recovery");
    let path = app.vault().resolve_relative(&recovered.transcript_path)?;
    let transcript: serde_json::Value = serde_json::from_slice(&std::fs::read(path)?)?;
    assert!(transcript.get("transcript_cleanup").is_some());
    assert_follows_schema(
        include_str!("../../../../schemas/transcription.schema.json"),
        &transcript,
    )
}

#[test]
fn transcription_is_traced_and_keeps_original_and_normalized_sources()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let vault = Vault::initialize(dir.path().join("vault"), super::default_timezone())?;
    let app = NemoApp::from_vault_with_engines(
        vault,
        Arc::new(FakeAudioEngine),
        Arc::new(FakeTranscriptionEngine),
    )?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Transcription", None)?;
    let source = dir.path().join("cours.m4a");
    let original = b"\0\0\0\x18ftypM4A \0\0\0\0 immutable source";
    std::fs::write(&source, original)?;
    let imported =
        app.ingest_add(&source, "professor_lecture", Some(&course.id.short_ref()), None)?;
    let model = dir.path().join("ggml-test.bin");
    std::fs::write(&model, b"test model bytes")?;

    let mut progress_events = Vec::new();
    let outcome = {
        let mut progress = |event| progress_events.push(event);
        app.transcribe_audio_with_progress(
            &imported.material.id.short_ref(),
            &model,
            TranscriptionOptions::default(),
            &mut progress,
        )?
    };
    assert!(progress_events.iter().any(|event| event.message.contains("Inspection audio")));
    assert!(progress_events.iter().any(|event| event.message.contains("normalisation audio")
        || event.message.contains("Normalisation audio")));
    assert!(progress_events.iter().any(|event| event.message.contains("moteur de transcription")));
    assert_eq!(outcome.job.state, nemo_domain::JobState::Succeeded);
    assert_eq!(outcome.run.state, nemo_domain::ProcessingRunState::Succeeded);
    assert_eq!(outcome.run.engine, "whisper.cpp");
    assert_eq!(outcome.run.model_id.as_deref(), Some("ggml-test.bin"));
    let (resolved_job, resolved_run) =
        app.resolve_transcription_for_material(&imported.material.id.short_ref())?;
    assert_eq!(resolved_job, outcome.job.id.short_ref());
    assert_eq!(resolved_run, outcome.run.id.short_ref());
    assert_eq!(outcome.model_size_bytes, Some(b"test model bytes".len() as u64));
    assert_eq!(outcome.transcription.detected_language.as_deref(), Some("fr"));
    assert_eq!(outcome.transcription.segments.len(), 1);
    let raw_output_path = app.vault().resolve_relative(&outcome.raw_output_path)?;
    let raw_output: serde_json::Value = serde_json::from_slice(&std::fs::read(&raw_output_path)?)?;
    assert_eq!(raw_output["transcription"][0]["offsets"]["from"].as_u64(), Some(250));
    assert_eq!(raw_output["transcription"][0]["offsets"]["to"].as_u64(), Some(1_750));
    assert_eq!(std::fs::metadata(raw_output_path)?.len(), outcome.raw_output_size_bytes);

    let transcript_absolute = app.vault().resolve_relative(&outcome.transcript_path)?;
    let raw_transcript_before = std::fs::read(&transcript_absolute)?;
    let transcript: serde_json::Value = serde_json::from_slice(&raw_transcript_before)?;
    assert_eq!(transcript["artifact_kind"].as_str(), Some("transcription"));
    assert_follows_schema(
        include_str!("../../../../schemas/transcription.schema.json"),
        &transcript,
    )?;
    assert_eq!(
        transcript["source"]["original_sha256"].as_str(),
        Some(imported.material.sha256.as_str())
    );
    assert_eq!(transcript["engine"]["version"].as_str(), Some("whisper-cli test 1.0"));
    assert_eq!(transcript["model_sha256"].as_str(), outcome.model_sha256.as_deref());
    assert_eq!(transcript["raw_output_sha256"].as_str(), Some(outcome.raw_output_sha256.as_str()));
    assert_eq!(transcript["segments"][0]["start_ms"].as_u64(), Some(250));
    let search_hits = app.find("transcription locale", 10)?;
    assert!(
        search_hits
            .iter()
            .any(|hit| { hit.target_type == "transcript" && hit.id == outcome.run.id.to_string() })
    );

    // Vérifier le cycle complet des corrections : persistance, rechargement,
    // chaînage, immutabilité du brut et rejet d'un brouillon devenu obsolète.
    let first_draft = app
        .load_transcription_edit_draft(&outcome.job.id.short_ref(), &outcome.run.id.short_ref())?;
    assert_eq!(first_draft.segments.len(), 1);
    assert_eq!(first_draft.audio_duration_ms, Some(12_000));
    assert_eq!(first_draft.diagnostics.len(), 1);
    assert_eq!(first_draft.diagnostics[0].source_segment_index, 2);
    assert_eq!(first_draft.diagnostics[0].text.as_deref(), Some("passage à vérifier"));
    let stale_draft = first_draft.clone();
    let mut first_edits = first_draft.segments.clone();
    first_edits[0].start_ms = 300;
    first_edits[0].end_ms = 1_200;
    first_edits[0].text = "La transcription corrigée".to_owned();
    first_edits.push(TranscriptionSegmentEdit {
        start_ms: 1_200,
        end_ms: 2_000,
        text: first_draft.diagnostics[0]
            .text
            .clone()
            .ok_or("texte du segment mis en quarantaine absent")?,
        speaker_label: Some("Professeur".to_owned()),
        confidence: None,
    });
    let first_revision = app.save_transcription_revision(&first_draft, first_edits, false)?;
    assert_eq!(first_revision.review_state, "approved");
    assert_eq!(first_revision.parent_revision_id, None);
    assert_eq!(
        first_revision.segment_count, 2,
        "le segment mis en quarantaine doit pouvoir être récupéré manuellement"
    );
    let first_revision_path = app.vault().resolve_relative(&first_revision.revision_path)?;
    let first_revision_bytes = std::fs::read(&first_revision_path)?;
    let first_revision_json: serde_json::Value = serde_json::from_slice(&first_revision_bytes)?;
    assert_eq!(first_revision_json["artifact_kind"].as_str(), Some("transcription_revision"));
    assert_eq!(first_revision_json["review_state"].as_str(), Some("approved"));
    assert_eq!(
        first_revision_json["segments"][0]["text"].as_str(),
        Some("La transcription corrigée")
    );
    assert_eq!(first_revision_json["segments"][0]["start_ms"].as_u64(), Some(300));
    assert_eq!(first_revision_json["segments"][0]["end_ms"].as_u64(), Some(1_200));
    assert_eq!(first_revision_json["segments"][1]["text"].as_str(), Some("passage à vérifier"));
    assert_eq!(first_revision_json["segments"][1]["start_ms"].as_u64(), Some(1_200));
    assert_eq!(first_revision_json["segments"][1]["end_ms"].as_u64(), Some(2_000));

    let reloaded_draft = app
        .load_transcription_edit_draft(&outcome.job.id.short_ref(), &outcome.run.id.short_ref())?;
    assert_eq!(
        reloaded_draft.parent_revision_id.as_deref(),
        Some(first_revision.revision_id.as_str())
    );
    assert_eq!(reloaded_draft.segments.len(), 2);
    assert_eq!(reloaded_draft.segments[0].text, "La transcription corrigée");
    assert_eq!(reloaded_draft.segments[1].text, "passage à vérifier");
    assert_eq!(
        reloaded_draft.diagnostics.len(),
        1,
        "le diagnostic source doit rester consultable après récupération"
    );

    // Une correction temporelle incohérente est rejetée sans créer de révision.
    let mut invalid_edits = reloaded_draft.segments.clone();
    invalid_edits[1].start_ms = 200;
    invalid_edits[1].end_ms = 400;
    assert!(app.save_transcription_revision(&reloaded_draft, invalid_edits, false).is_err());
    assert_eq!(std::fs::read(&first_revision_path)?, first_revision_bytes);

    // La seconde révision corrige le texte et supprime le bloc récupéré par omission.
    let second_edits = vec![TranscriptionSegmentEdit {
        start_ms: 320,
        end_ms: 1_200,
        text: "Deuxième version corrigée.".to_owned(),
        speaker_label: None,
        confidence: None,
    }];
    let second_revision = app.save_transcription_revision(&reloaded_draft, second_edits, false)?;
    assert_eq!(
        second_revision.parent_revision_id.as_deref(),
        Some(first_revision.revision_id.as_str())
    );
    assert_eq!(second_revision.review_state, "approved");
    assert_eq!(second_revision.segment_count, 1);
    assert_eq!(std::fs::read(&first_revision_path)?, first_revision_bytes);
    let indexed_second_revision = app.find("deuxième version corrigée", 10)?;
    assert!(
        indexed_second_revision
            .iter()
            .any(|hit| { hit.target_type == "transcript" && hit.id == outcome.run.id.to_string() })
    );

    let stale_result =
        app.save_transcription_revision(&stale_draft, stale_draft.segments.clone(), false);
    assert!(stale_result.is_err(), "un brouillon basé sur une ancienne révision doit être refusé");
    let latest_draft = app
        .load_transcription_edit_draft(&outcome.job.id.short_ref(), &outcome.run.id.short_ref())?;
    assert_eq!(
        latest_draft.parent_revision_id.as_deref(),
        Some(second_revision.revision_id.as_str())
    );
    assert_eq!(latest_draft.segments.len(), 1);
    assert_eq!(latest_draft.segments[0].text, "Deuxième version corrigée.");
    assert_eq!(latest_draft.segments[0].start_ms, 320);
    assert_eq!(latest_draft.diagnostics.len(), 1);

    // Une liste vide est une décision utilisateur valide : tous les blocs sont retirés.
    let empty_revision = app.save_transcription_revision(&latest_draft, Vec::new(), false)?;
    assert_eq!(empty_revision.segment_count, 0);
    let empty_draft = app
        .load_transcription_edit_draft(&outcome.job.id.short_ref(), &outcome.run.id.short_ref())?;
    assert!(empty_draft.segments.is_empty());
    assert_eq!(empty_draft.diagnostics.len(), 1);
    let removed_search_hits = app.find("deuxième version corrigée", 10)?;
    assert!(
        !removed_search_hits
            .iter()
            .any(|hit| { hit.target_type == "transcript" && hit.id == outcome.run.id.to_string() })
    );

    let raw_transcript_after = std::fs::read(&transcript_absolute)?;
    assert_eq!(
        raw_transcript_after, raw_transcript_before,
        "le transcript brut doit rester immuable"
    );
    assert_eq!(std::fs::read(&source)?, original);
    assert_eq!(app.list_processing_jobs(None, 10)?.len(), 2);
    Ok(())
}

#[test]
fn faster_whisper_uses_the_same_transcription_and_revision_workflow()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let vault = Vault::initialize(dir.path().join("vault"), super::default_timezone())?;
    let app = NemoApp::from_vault_with_test_asr_engine(
        vault,
        Arc::new(FakeAudioEngine),
        Arc::new(FakeAudioCaptureEngine),
        AsrEngineId::FasterWhisper,
        Arc::new(FakeTranscriptionEngine),
    )?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Transcription faster-whisper", None)?;
    let source = dir.path().join("cours.m4a");
    std::fs::write(&source, b"\0\0\0\x18ftypM4A faster whisper source")?;
    let imported =
        app.ingest_add(&source, "professor_lecture", Some(&course.id.short_ref()), None)?;

    let model = dir.path().join("ct2-small");
    std::fs::create_dir(&model)?;
    let config: &[u8] = br#"{"model_type":"whisper"}"#;
    let weights: &[u8] = b"fake ctranslate2 weights";
    let tokenizer: &[u8] = b"{}";
    let vocabulary: &[u8] = b"fake vocabulary";
    std::fs::write(model.join("config.json"), config)?;
    std::fs::write(model.join("model.bin"), weights)?;
    std::fs::write(model.join("tokenizer.json"), tokenizer)?;
    std::fs::write(model.join("vocabulary.txt"), vocabulary)?;

    let outcome = {
        let mut progress = |_event| {};
        app.transcribe_audio_with_progress(
            &imported.material.id.short_ref(),
            &model,
            TranscriptionOptions::default(),
            &mut progress,
        )?
    };
    assert_eq!(outcome.job.state, nemo_domain::JobState::Succeeded);
    assert_eq!(outcome.run.state, nemo_domain::ProcessingRunState::Succeeded);
    assert_eq!(outcome.run.engine, "faster-whisper");
    assert_eq!(outcome.run.model_id.as_deref(), Some("ct2-small"));
    let expected_model_size_bytes = [config, weights, tokenizer, vocabulary]
        .iter()
        .map(|contents| contents.len() as u64)
        .sum::<u64>();
    assert_eq!(outcome.model_size_bytes, Some(expected_model_size_bytes));
    assert_eq!(outcome.transcription.detected_language.as_deref(), Some("fr"));

    let run_options = &outcome.run.options;
    assert_eq!(run_options["engine_id"].as_str(), Some("faster-whisper"));
    assert_eq!(run_options["model_id"].as_str(), Some("small"));
    assert_eq!(run_options["model_format"].as_str(), Some("ctranslate2_directory"));
    assert_eq!(run_options["transcribe_set"]["id"].as_str(), Some("standard"));
    assert_eq!(run_options["engine_options"]["compute_type"].as_str(), Some("int8"));

    let (resolved_job, resolved_run) =
        app.resolve_transcription_for_material(&imported.material.id.short_ref())?;
    assert_eq!(resolved_job, outcome.job.id.short_ref());
    assert_eq!(resolved_run, outcome.run.id.short_ref());
    let draft = app
        .load_transcription_edit_draft(&outcome.job.id.short_ref(), &outcome.run.id.short_ref())?;
    assert_eq!(draft.segments.len(), 1);
    assert_eq!(draft.segments[0].text, "La transcription locale fonctionne.");
    let revision = app.save_transcription_revision(
        &draft,
        vec![TranscriptionSegmentEdit {
            start_ms: 300,
            end_ms: 1_500,
            text: "Transcription faster-whisper corrigée.".to_owned(),
            speaker_label: Some("Professeur".to_owned()),
            confidence: None,
        }],
        false,
    )?;
    assert_eq!(revision.review_state, "approved");
    let reloaded = app
        .load_transcription_edit_draft(&outcome.job.id.short_ref(), &outcome.run.id.short_ref())?;
    assert_eq!(reloaded.segments[0].text, "Transcription faster-whisper corrigée.");
    Ok(())
}

#[test]
fn asr_preflight_rejects_a_non_catalogue_model_override_before_creating_audio_jobs()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let vault = Vault::initialize(dir.path().join("vault"), super::default_timezone())?;
    let app = NemoApp::from_vault_with_engines(
        vault,
        Arc::new(FakeAudioEngine),
        Arc::new(FakeTranscriptionEngine),
    )?;
    let result = {
        let mut progress = |_event| {};
        app.preflight_transcription(Some("unknown-model-id"), &mut progress)
    };
    assert!(result.is_err());
    assert!(app.list_processing_jobs(None, 10)?.is_empty());
    Ok(())
}

#[test]
fn a_missing_asr_model_says_it_is_not_installed_without_a_doubled_prefix()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let vault = Vault::initialize(dir.path().join("vault"), super::default_timezone())?;
    let app = NemoApp::from_vault_with_engines(
        vault,
        Arc::new(FakeAudioEngine),
        Arc::new(FakeTranscriptionEngine),
    )?;
    let message = match app.resolve_asr_model_path(nemo_core::AsrModelId::Small) {
        Err(error) => error.to_string(),
        Ok(path) => return Err(format!("modèle inattendu : {}", path.display()).into()),
    };
    assert!(message.contains("le modèle `small` n'est pas installé"), "{message}");
    assert!(message.contains("`nemo deps asr-models download small`"), "{message}");
    assert!(!message.contains("conflit : conflit"), "{message}");
    assert!(!message.contains("os error"), "{message}");
    Ok(())
}

#[test]
fn an_incomplete_asr_model_folder_is_removed_before_it_is_downloaded()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let vault = Vault::initialize(dir.path().join("vault"), super::default_timezone())?;
    let app = NemoApp::from_vault_with_engines(
        vault,
        Arc::new(FakeAudioEngine),
        Arc::new(FakeTranscriptionEngine),
    )?;
    let runtime = app.asr()?;
    let descriptor =
        nemo_asr::artifact_for(runtime.preferences.default_engine, nemo_core::AsrModelId::Small)
            .ok_or("artefact absent du catalogue")?;
    let path = match descriptor.resolve_path(&runtime.model_cache_root) {
        nemo_core::ResolvedModelArtifact::File { path, .. }
        | nemo_core::ResolvedModelArtifact::Directory { path, .. } => path,
    };
    std::fs::create_dir_all(&path)?;
    let message = match app.resolve_asr_model_path(nemo_core::AsrModelId::Small) {
        Err(error) => error.to_string(),
        Ok(path) => return Err(format!("modèle inattendu : {}", path.display()).into()),
    };
    let remove = message.find("`nemo deps asr-models remove small`").ok_or(message.clone())?;
    let download = message.find("`nemo deps asr-models download small`").ok_or(message.clone())?;
    assert!(remove < download, "{message}");
    Ok(())
}

/// Moteur distant factice : aucun modèle local, une identité de profil.
struct FakeRemoteTranscriptionEngine;

impl TranscriptionEngine for FakeRemoteTranscriptionEngine {
    fn version(&self) -> CoreResult<String> {
        Ok("nemo-ai gemini / test-transcribe".to_owned())
    }

    fn remote_model(&self) -> CoreResult<Option<nemo_core::RemoteModelIdentity>> {
        Ok(Some(nemo_core::RemoteModelIdentity {
            profile_id: "gemini-audio".to_owned(),
            provider_kind: "gemini".to_owned(),
            model: "test-transcribe".to_owned(),
        }))
    }

    fn transcribe(
        &self,
        input_audio: &Path,
        model_path: &Path,
        output_json: &Path,
        options: TranscriptionOptions,
    ) -> CoreResult<TranscriptionOutput> {
        if !model_path.as_os_str().is_empty() {
            return Err(CoreError::Conflict(
                "le moteur distant ne reçoit aucun chemin de modèle".to_owned(),
            ));
        }
        FakeTranscriptionEngine.transcribe(input_audio, model_path, output_json, options)
    }
}

#[test]
fn remote_transcription_records_the_provider_profile_without_a_local_model()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let vault = Vault::initialize(dir.path().join("vault"), super::default_timezone())?;
    let app = NemoApp::from_vault_with_test_asr_engine(
        vault,
        Arc::new(FakeAudioEngine),
        Arc::new(CpalAudioCaptureEngine::new()),
        AsrEngineId::Remote,
        Arc::new(FakeRemoteTranscriptionEngine),
    )?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Transcription distante", None)?;
    let source = dir.path().join("cours.m4a");
    std::fs::write(&source, b"\0\0\0\x18ftypM4A \0\0\0\0 remote source")?;
    let imported =
        app.ingest_add(&source, "professor_lecture", Some(&course.id.short_ref()), None)?;

    let mut progress = |_event| {};
    // Un modèle local n'a pas de sens pour le moteur distant.
    assert!(app.preflight_transcription(Some("small"), &mut progress).is_err());
    let preflight = app.preflight_transcription(None, &mut progress)?;
    let crate::AsrModelRequirement::Remote { identity } = preflight.model() else {
        return Err("le préflight distant doit porter l'identité du profil".into());
    };
    assert_eq!(identity.profile_id, "gemini-audio");
    app.set_material_sensitive(&imported.material.id.short_ref(), true)?;
    let refused = app.transcribe_audio_use_case(
        &crate::TranscribeAudioInput {
            material_reference: imported.material.id.short_ref(),
            preflight: preflight.clone(),
            options: TranscriptionOptions::default(),
            normalization_run_reference: None,
            allow_sensitive_remote: false,
        },
        &mut progress,
    );
    let Err(refused) = refused else {
        return Err("la transcription distante sensible aurait dû être refusée".into());
    };
    assert!(refused.to_string().contains("--allow-sensitive-remote"));

    let outcome = app
        .transcribe_audio_use_case(
            &crate::TranscribeAudioInput {
                material_reference: imported.material.id.short_ref(),
                preflight: preflight.clone(),
                options: TranscriptionOptions::default(),
                normalization_run_reference: None,
                allow_sensitive_remote: true,
            },
            &mut progress,
        )?
        .data;
    assert_eq!(outcome.run.engine, "remote");
    assert_eq!(outcome.run.schema_version.as_deref(), Some("nemo-remote-asr-whisper-json-v1"));
    assert_eq!(outcome.model_sha256, None);
    assert_eq!(outcome.model_size_bytes, None);
    assert_eq!(
        outcome.remote_model.as_ref().map(|model| model.model.as_str()),
        Some("test-transcribe")
    );
    assert_eq!(outcome.run.options["model_format"].as_str(), Some("remote"));
    assert_eq!(outcome.run.options["remote_model"]["profile_id"].as_str(), Some("gemini-audio"));
    assert_eq!(outcome.transcription.segments.len(), 1);

    let transcript: serde_json::Value = serde_json::from_slice(&std::fs::read(
        app.vault().resolve_relative(&outcome.transcript_path)?,
    )?)?;
    assert!(transcript["model_sha256"].is_null());
    assert_eq!(transcript["model"]["remote"]["provider_kind"].as_str(), Some("gemini"));
    app.withhold_material_original(&imported.material.id.short_ref())?;
    let refused_after_withhold = app.transcribe_audio_use_case(
        &crate::TranscribeAudioInput {
            material_reference: imported.material.id.short_ref(),
            preflight,
            options: TranscriptionOptions::default(),
            normalization_run_reference: None,
            allow_sensitive_remote: true,
        },
        &mut progress,
    );
    assert!(refused_after_withhold.is_err(), "un original retiré ne doit jamais partir à l'ASR");
    Ok(())
}

/// Moteur distant qui reçoit `received` morceaux puis échoue.
struct RemoteEngineFailingAfter {
    received: u8,
    /// Simule Ctrl+C juste avant l'échec ; la demande est retirée par le test.
    interrupted: bool,
}

impl TranscriptionEngine for RemoteEngineFailingAfter {
    fn version(&self) -> CoreResult<String> {
        Ok("nemo-ai gemini / test-transcribe".to_owned())
    }

    fn remote_model(&self) -> CoreResult<Option<nemo_core::RemoteModelIdentity>> {
        FakeRemoteTranscriptionEngine.remote_model()
    }

    fn transcribe(
        &self,
        input_audio: &Path,
        model_path: &Path,
        output_json: &Path,
        options: TranscriptionOptions,
    ) -> CoreResult<TranscriptionOutput> {
        self.transcribe_with_progress(input_audio, model_path, output_json, options, &mut |_| {})
    }

    fn transcribe_with_progress(
        &self,
        _input_audio: &Path,
        _model_path: &Path,
        _output_json: &Path,
        _options: TranscriptionOptions,
        progress: &mut nemo_core::ProgressCallback<'_>,
    ) -> CoreResult<TranscriptionOutput> {
        for piece in 1..=self.received {
            progress(nemo_core::ExecutionProgress::percentage(
                piece * 20,
                format!("Morceau {piece}/5 transcrit"),
            ));
        }
        if self.interrupted {
            nemo_shutdown::simulated::set_on_this_thread(true);
        }
        Err(CoreError::External {
            component: "remote",
            operation: "transcribe",
            message: "le fournisseur répond 500".to_owned(),
        })
    }
}

#[test]
fn a_failed_remote_transcription_announces_the_pieces_really_received()
-> Result<(), Box<dyn std::error::Error>> {
    for (received, interrupted, expected, unexpected) in [
        (0_u8, false, "avant le premier morceau", "conservé"),
        (2, false, "2 morceaux déjà reçus sont conservés", "avant le premier"),
        (2, true, "La transcription distante a été interrompue. 2 morceaux", "s'est interrompue"),
    ] {
        let dir = tempfile::tempdir()?;
        let vault = Vault::initialize(dir.path().join("vault"), super::default_timezone())?;
        let app = NemoApp::from_vault_with_test_asr_engine(
            vault,
            Arc::new(FakeAudioEngine),
            Arc::new(CpalAudioCaptureEngine::new()),
            AsrEngineId::Remote,
            Arc::new(RemoteEngineFailingAfter { received, interrupted }),
        )?;
        let year = app.create_year("2026-2027", None, None, None)?;
        app.use_year(&year.label)?;
        let course = app.create_course("Reprise distante", None)?;
        let source = dir.path().join("cours.m4a");
        std::fs::write(&source, b"\0\0\0\x18ftypM4A \0\0\0\0 remote source")?;
        let imported =
            app.ingest_add(&source, "professor_lecture", Some(&course.id.short_ref()), None)?;
        let mut ignore = |_event| {};
        let preflight = app.preflight_transcription(None, &mut ignore)?;
        let mut warnings = Vec::new();
        let mut collect = |event: nemo_core::ExecutionProgress| {
            if event.kind == nemo_core::ExecutionProgressKind::Warning {
                warnings.push(event.message);
            }
        };
        let result = app.transcribe_audio_use_case(
            &crate::TranscribeAudioInput {
                material_reference: imported.material.id.short_ref(),
                preflight,
                options: TranscriptionOptions::default(),
                normalization_run_reference: None,
                allow_sensitive_remote: false,
            },
            &mut collect,
        );
        nemo_shutdown::simulated::set_on_this_thread(false);
        assert!(result.is_err());
        let notice = warnings.join("\n");
        if interrupted {
            assert!(notice.contains("relance la même commande"), "{notice}");
        }
        assert!(notice.contains(expected), "{received} morceau(x) : {notice}");
        assert!(!notice.contains(unexpected), "{received} morceau(x) : {notice}");
    }
    Ok(())
}

#[test]
fn audio_commands_reject_non_audio_materials() -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let app = NemoApp::initialize(dir.path().join("vault"), None)?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Documents", None)?;
    let source = dir.path().join("notes.txt");
    std::fs::write(&source, "texte de cours")?;
    let imported = app.ingest_add(&source, "personal_note", Some(&course.id.short_ref()), None)?;
    assert!(app.inspect_audio(&imported.material.id.short_ref()).is_err());
    assert!(app.normalize_audio(&imported.material.id.short_ref()).is_err());
    assert!(app.list_processing_jobs(None, 10)?.is_empty());
    Ok(())
}

#[test]
fn french_course_names_produce_readable_ascii_slugs() {
    assert_eq!(super::slugify("Réseaux & systèmes distribués"), "reseaux-systemes-distribues");
    assert_eq!(super::slugify("Économie, droit & management"), "economie-droit-management");
    assert_eq!(super::slugify("Déjà vu 2026"), "deja-vu-2026");
    assert_eq!(super::slugify("RÉSEAUX"), "reseaux");
}

#[test]
fn slugs_fold_every_latin_letter_from_the_shared_rule() {
    for (name, slug) in [
        ("Tiếng Việt", "tieng-viet"),
        ("Ṣanskrit", "sanskrit"),
        ("Ǎnalyse", "analyse"),
        ("Ĳsland", "ijsland"),
        ("Ɓantu", "bantu"),
        ("ﬂux", "flux"),
        ("Deﬁnition", "definition"),
        ("Ｄéfinition", "definition"),
        ("Ｆlux", "flux"),
        ("Ångström", "angstrom"),
        ("Źdźbło", "zdzblo"),
        ("Straße", "strasse"),
        ("Cours\u{ad}X", "coursx"),
        ("İstanbul", "istanbul"),
    ] {
        assert_eq!(super::slugify(name), slug, "{name}");
    }
    assert!(super::resource_helpers::slug_base("日本語").is_none());
}

#[test]
fn folder_names_never_collide_with_windows_reserved_names() {
    assert_eq!(super::resource_helpers::year_directory_name("Aux", "01a2", |_| false), "aux-01a2");
    assert_eq!(
        super::resource_helpers::year_directory_name("COM1", "01a2", |_| false),
        "com1-01a2"
    );
    assert_eq!(super::resource_helpers::year_directory_name("Aux", "01a2", |_| true), "aux");
    // « Aux » et « Aux dossier » ne partagent jamais leur dossier.
    assert_ne!(
        super::resource_helpers::year_directory_name("Aux", "01a2", |_| false),
        super::resource_helpers::year_directory_name("Aux dossier", "01b3", |_| false)
    );
    // Un libellé sans lettre latine garde le dossier `item` déjà créé par une année héritée.
    assert_eq!(
        super::resource_helpers::year_directory_name("日本", "01a2", |_| false),
        "item-01a2"
    );
    assert_eq!(super::resource_helpers::year_directory_name("日本", "01a2", |_| true), "item");
    assert_eq!(super::safe_path_segment("2026-2027"), "2026-2027");
    assert_eq!(super::safe_path_segment("Café"), "cafe");
    let path = super::material_storage_path("lpt1-01a2", "aux", "01a2", "m1", "txt");
    assert!(path.starts_with("academic-years/lpt1-01a2"), "{path:?}");
}

#[test]
fn short_reference_resolver_accepts_canonical_and_legacy_refs() {
    let id = "01a1b4db-686b-7070-bbb2-b163fd385b85";
    assert!(super::id_matches(id, "01a1b163fd385b85"));
    assert!(super::id_matches(id, "01a1b163"));
    assert!(super::id_matches(id, "01a1b4db"));
    assert!(super::id_matches(id, "01a1b4db686b7070bbb2b163fd385b85"));
    // Les préfixes de 9 à 16 caractères valent pour l'UUID comme pour la référence courte.
    assert!(super::id_matches(id, "01a1b4db6"));
    assert!(super::id_matches(id, "01a1b4db-686b"));
    assert!(super::id_matches(id, "01a1b4db686b7070"));
    assert!(super::id_matches(id, "01a1b163fd385b"));
    assert!(!super::id_matches(id, "01a1b4db6870"));
    assert!(!super::id_matches(id, "session:01a1b163fd385b85"));
    assert!(!super::id_matches(id, "réseau"));
}

#[test]
fn last_and_indexed_recent_reference_work() -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let app = NemoApp::initialize(dir.path().join("vault"), None)?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    let first = app.create_course("Analyse", None)?;
    let second = app.create_course("Statistiques", None)?;
    assert_ne!(first.id.short_ref(), second.id.short_ref());
    app.use_reference(&first.id.short_ref())?;
    app.use_reference(&second.id.short_ref())?;
    assert_eq!(app.use_reference("last")?, SelectedReference::Course(second.id));
    assert_eq!(app.use_reference("@2")?, SelectedReference::Course(first.id));
    Ok(())
}

#[test]
fn ingest_accepts_file_names_with_invisible_marks_and_cleans_the_display_name()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let app = NemoApp::initialize(dir.path().join("vault"), None)?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Réseaux", None)?;
    let source = dir.path().join("\u{200f}Notes\u{202e} WhatsApp.pdf");
    std::fs::write(&source, b"%PDF-1.7\nfixture")?;
    let result =
        app.ingest_add(&source, "professor_material", Some(&course.id.short_ref()), None)?;
    assert_eq!(result.material.original_name, "_Notes_ WhatsApp.pdf");
    Ok(())
}

/// Le manifeste de chaque provenance acceptée par `--source` respecte le schéma publié,
/// et l'énumération du schéma est exactement celle de `SourceKind`.
#[test]
fn material_manifest_schema_covers_every_source_kind() -> Result<(), Box<dyn std::error::Error>> {
    let schema_text = include_str!("../../../../schemas/material-manifest.schema.json");
    let schema: serde_json::Value = serde_json::from_str(schema_text)?;
    let published: std::collections::BTreeSet<String> = schema["properties"]["source_kind"]["enum"]
        .as_array()
        .ok_or("énumération absente")?
        .iter()
        .filter_map(|value| value.as_str().map(str::to_owned))
        .collect();
    let known: std::collections::BTreeSet<String> =
        nemo_domain::SourceKind::ALL.iter().map(|kind| kind.as_str().to_owned()).collect();
    assert_eq!(published, known);

    let dir = tempfile::tempdir()?;
    let app = NemoApp::initialize(dir.path().join("vault"), None)?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Réseaux", None)?;
    for (index, kind) in nemo_domain::SourceKind::ALL.iter().enumerate() {
        let source = dir.path().join(format!("note-{index}.txt"));
        std::fs::write(&source, format!("contenu {index}"))?;
        let imported =
            app.ingest_add(&source, kind.as_str(), Some(&course.id.short_ref()), None)?;
        let manifest_path = std::path::Path::new(&imported.material.stored_path)
            .parent()
            .ok_or("chemin sans parent")?
            .join("metadata.json");
        let manifest: serde_json::Value =
            serde_json::from_slice(&std::fs::read(app.vault().resolve_relative(manifest_path)?)?)?;
        assert_eq!(manifest["source_kind"].as_str(), Some(kind.as_str()));
        assert_follows_schema(schema_text, &manifest)?;
    }
    Ok(())
}

#[test]
fn ingest_is_signature_based_deduplicated_and_keeps_original_unchanged()
-> Result<(), Box<dyn std::error::Error>> {
    use std::fs;
    let dir = tempfile::tempdir()?;
    let vault_path = dir.path().join("vault");
    let app = NemoApp::initialize(&vault_path, None)?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Réseaux & systèmes", None)?;
    let session_a = app.create_session(&course.id.short_ref(), None, None)?;
    let session_b = app.create_session(&course.id.short_ref(), None, None)?;
    let source = dir.path().join("support.dat");
    let original = b"%PDF-1.7\nNemo phase 1 fixture";
    fs::write(&source, original)?;

    let first = app.ingest_add(
        &source,
        "professor_material",
        Some(&course.id.short_ref()),
        Some(&session_a.id.short_ref()),
    )?;
    assert!(first.created);
    assert!(first.session_linked);
    assert_eq!(first.material.media_kind, nemo_domain::MediaKind::Pdf);
    assert_eq!(fs::read(&source)?, original);
    let stored = app.vault().resolve_relative(&first.material.stored_path)?;
    assert_eq!(fs::read(stored)?, original);
    let manifest_path = std::path::Path::new(&first.material.stored_path)
        .parent()
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "chemin sans parent"))?
        .join("metadata.json");
    let manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(app.vault().resolve_relative(&manifest_path)?)?)?;
    assert_eq!(manifest["schema_version"].as_i64(), Some(1));
    assert_eq!(manifest["sha256"].as_str(), Some(first.material.sha256.as_str()));
    let extracted_path = manifest_path
        .parent()
        .ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "manifest sans parent")
        })?
        .join("extracted");
    assert!(app.vault().resolve_relative(extracted_path)?.is_dir());

    let second = app.ingest_add(
        &source,
        "professor_material",
        Some(&course.id.short_ref()),
        Some(&session_b.id.short_ref()),
    )?;
    assert!(!second.created);
    assert!(second.session_linked);
    assert_eq!(first.material.id, second.material.id);
    assert_eq!(app.list_materials(None, Some(&session_a.id.short_ref()))?.len(), 1);
    assert_eq!(app.list_materials(None, Some(&session_b.id.short_ref()))?.len(), 1);
    assert_eq!(app.list_materials(Some(&course.id.short_ref()), None)?.len(), 1);
    Ok(())
}

#[test]
fn lab_report_is_stored_as_a_distinct_digest_source_kind() -> Result<(), Box<dyn std::error::Error>>
{
    let directory = tempfile::tempdir()?;
    let app = NemoApp::initialize(directory.path().join("vault"), None)?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Travaux pratiques", None)?;
    let session = app.create_session(&course.id.short_ref(), None, None)?;
    let report_path = directory.path().join("rapport-tp.txt");
    std::fs::write(&report_path, "Résultats et observations du TP.")?;

    let report = app.ingest_add(
        &report_path,
        "lab_report",
        Some(&course.id.short_ref()),
        Some(&session.id.short_ref()),
    )?;

    assert_eq!(report.material.source_kind, nemo_domain::SourceKind::LabReport);
    assert_eq!(report.material.original_name, "rapport-tp.txt");
    let packet = app.prepare_digest_context(&session.id.short_ref(), false, "fra+eng", &[])?;
    assert_eq!(packet.chunks.len(), 1);
    assert_eq!(packet.chunks[0].source_kind, "lab_report");
    Ok(())
}

#[test]
fn imported_text_is_findable_without_network_or_ai() -> Result<(), Box<dyn std::error::Error>> {
    use std::fs;
    let dir = tempfile::tempdir()?;
    let app = NemoApp::initialize(dir.path().join("vault"), None)?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Apprentissage automatique", None)?;
    let source = dir.path().join("notes.txt");
    fs::write(&source, "La régularisation L2 réduit le surapprentissage.")?;
    app.ingest_add(&source, "personal_note", Some(&course.id.short_ref()), None)?;

    let hits = app.find("regularisation surapprentissage", 10)?;
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].target_type, "material");
    assert_eq!(hits[0].title, "notes.txt");
    assert!(
        hits[0].snippet.contains("[régularisation]") || hits[0].snippet.contains("[régularisation")
    );
    Ok(())
}

#[test]
fn ingest_rejects_cross_course_session_links() -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let app = NemoApp::initialize(dir.path().join("vault"), None)?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    let course_a = app.create_course("Analyse", None)?;
    let course_b = app.create_course("Statistiques", None)?;
    let session_b = app.create_session(&course_b.id.short_ref(), None, None)?;
    let source = dir.path().join("notes.txt");
    std::fs::write(&source, "Quelques notes de cours\n")?;
    assert!(
        app.ingest_add(
            &source,
            "personal_note",
            Some(&course_a.id.short_ref()),
            Some(&session_b.id.short_ref())
        )
        .is_err()
    );
    Ok(())
}

#[test]
fn typed_course_use_case_matches_the_legacy_application_method()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let app = NemoApp::initialize(directory.path().join("vault"), None)?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    app.create_course("Anatomie", None)?;
    app.create_course("Physiologie", None)?;

    let legacy = app.list_courses(None)?;
    let contract = app.list_courses_use_case(&crate::ListCoursesInput::default())?;

    assert_eq!(contract.data, legacy);
    assert!(contract.warnings.is_empty());
    assert!(contract.suggestions.is_empty());
    assert!(contract.partial_errors.is_empty());
    Ok(())
}

#[test]
fn typed_year_and_session_use_cases_match_legacy_methods() -> Result<(), Box<dyn std::error::Error>>
{
    let directory = tempfile::tempdir()?;
    let app = NemoApp::initialize(directory.path().join("vault"), None)?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Anatomie", None)?;
    app.use_reference(&course.id.short_ref())?;
    app.create_session(&course.id.short_ref(), None, Some("Introduction".to_owned()))?;

    let years = app.list_years()?;
    let years_result = app.list_years_use_case(&crate::ListYearsInput {})?;
    assert_eq!(years_result.data, years);

    let explicit_sessions = app.list_sessions(Some(&course.id.short_ref()))?;
    let explicit_result = app.list_sessions_use_case(&crate::ListSessionsInput {
        course_reference: Some(course.id.short_ref()),
    })?;
    assert_eq!(explicit_result.data, explicit_sessions);

    let contextual_sessions = app.list_sessions(None)?;
    let contextual_result = app.list_sessions_use_case(&crate::ListSessionsInput::default())?;
    assert_eq!(contextual_result.data, contextual_sessions);
    assert!(years_result.warnings.is_empty());
    assert!(explicit_result.partial_errors.is_empty());
    assert!(contextual_result.suggestions.is_empty());
    Ok(())
}

#[test]
fn operation_runner_emits_started_progress_and_completed_events()
-> Result<(), Box<dyn std::error::Error>> {
    use nemo_core::{ExecutionProgress, OperationEventKind, ProgressCallback};

    let mut events = Vec::new();
    let mut callback = |event| events.push(event);
    let result = crate::run_with_events(
        "operation-test",
        Some("run-test".to_owned()),
        &mut callback,
        |progress: &mut ProgressCallback<'_>| {
            progress(ExecutionProgress::percentage(42, "étape 1"));
            Ok::<_, AppError>("résultat")
        },
    )?;

    assert_eq!(result.data, "résultat");
    assert_eq!(events.len(), 3);
    assert!(matches!(&events[0].kind, OperationEventKind::Started));
    assert!(matches!(&events[1].kind, OperationEventKind::Progress { percent: Some(42), .. }));
    assert!(matches!(&events[2].kind, OperationEventKind::Completed));
    assert!(events.iter().all(|event| event.operation_id == "operation-test"));
    assert!(events.iter().all(|event| event.run_id.as_deref() == Some("run-test")));
    Ok(())
}

#[test]
fn operation_runner_normalizes_errors_without_exposing_internal_details()
-> Result<(), Box<dyn std::error::Error>> {
    use nemo_core::OperationEventKind;

    let mut events = Vec::new();
    let mut callback = |event| events.push(event);
    let result = crate::run_with_events("operation-failure", None, &mut callback, |_progress| {
        Err::<(), AppError>(AppError::Core(CoreError::Conflict(
            "secret-path-or-provider-token".to_owned(),
        )))
    });

    let failure = result.err().ok_or_else(|| std::io::Error::other("un échec était attendu"))?;
    assert_eq!(failure.code, "core_error");
    assert!(!failure.message.contains("secret-path-or-provider-token"));
    assert_eq!(events.len(), 2);
    assert!(matches!(
        &events[1].kind,
        OperationEventKind::Failed { failure }
            if failure.code == "core_error"
                && !failure.message.contains("secret-path-or-provider-token")
    ));
    assert!(events[1].kind.is_terminal());
    Ok(())
}

#[test]
fn correlation_and_secret_redaction_prevent_token_leakage_in_logs()
-> Result<(), Box<dyn std::error::Error>> {
    use nemo_core::{CorrelationContext, Redacted, mask_credential, redact_secrets};

    let ctx = CorrelationContext::new("ai_digest").with_target("session-42");
    assert_eq!(ctx.operation, "ai_digest");
    assert_eq!(ctx.target.as_deref(), Some("session-42"));
    assert!(!ctx.correlation_id.is_empty());

    let raw_api_key = "sk-live-abcdef1234567890secret";
    let masked = mask_credential(raw_api_key);
    assert_eq!(masked, "sk-***ret");

    let log_sample = format!(
        "Appel LLM avec Bearer {raw_api_key} et header x-api-key: {raw_api_key} vers le endpoint"
    );
    let cleaned = redact_secrets(&log_sample);
    assert!(!cleaned.contains(raw_api_key));
    assert!(cleaned.contains("Bearer sk-***ret"));
    assert!(cleaned.contains("x-api-key: sk-***ret"));

    let protected = Redacted(raw_api_key);
    assert_eq!(format!("{protected}"), "sk-***ret");
    assert_eq!(format!("{protected:?}"), "sk-***ret");
    Ok(())
}

#[test]
fn accumulate_topics_from_multiple_runs_deduplicates_and_keeps_provenance()
-> Result<(), Box<dyn std::error::Error>> {
    use nemo_core::TopicRepository;
    let dir = tempfile::tempdir()?;
    let app = NemoApp::initialize(dir.path(), Some("Europe/Paris"))?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.id.to_string())?;
    let course = app.create_course("Algorithmique", None)?;
    let session = app.create_session(
        &course.id.to_string(),
        NaiveDate::from_ymd_opt(2026, 11, 26),
        Some("Tri rapide".to_owned()),
    )?;
    let mat_path = dir.path().join("notes.txt");
    fs::write(&mat_path, "Pivot et partitionnement.")?;
    let ingested = app.ingest_add(
        &mat_path,
        "personal_note",
        Some(&course.id.to_string()),
        Some(&session.id.to_string()),
    )?;

    let evidence = vec![TopicSuggestionEvidence {
        resource_id: ingested.material.id.to_string(),
        session_id: Some(session.id.to_string()),
        page_number: Some(1),
        start_ms: None,
        end_ms: None,
        quote_or_excerpt: Some("Pivot et partitionnement.".to_owned()),
    }];

    let topic_tri =
        app.create_topic("Tri rapide", Some(&course.id.to_string()), None, Vec::new(), None)?;
    let topic_complexity = app.create_topic(
        "Complexité amortie",
        Some(&course.id.to_string()),
        None,
        Vec::new(),
        None,
    )?;
    let s1 = TopicSuggestion::new(
        session.id,
        Some(topic_tri.id),
        None,
        0.9,
        evidence.clone(),
        "Sujet central",
        "run-alpha",
    )?;
    let s2 = TopicSuggestion::new(
        session.id,
        Some(topic_tri.id),
        None,
        0.85,
        evidence.clone(),
        "Doublon entre runs",
        "run-beta",
    )?;
    let s3 = TopicSuggestion::new(
        session.id,
        Some(topic_complexity.id),
        None,
        0.8,
        evidence.clone(),
        "Même topic canonique dans un second run",
        "run-beta",
    )?;
    let s4 = TopicSuggestion::new(
        session.id,
        Some(topic_complexity.id),
        None,
        0.78,
        evidence,
        "Même topic canonique dans un troisième run",
        "run-gamma",
    )?;

    let now = Utc::now().to_rfc3339();
    app.store.create_topic_suggestion_run(
        "run-alpha",
        "mock",
        "model-a",
        "in.json",
        None,
        "valid",
        &now,
        std::slice::from_ref(&s1),
    )?;
    // Une suggestion décidée n'est jamais remplacée : chaque run garde sa
    // provenance une fois accepté. Une suggestion encore en attente serait
    // remplacée sur place par une proposition de même cible.
    app.accept_topic_suggestion(&s1.id.to_string())?;
    app.store.create_topic_suggestion_run(
        "run-beta",
        "mock",
        "model-b",
        "in2.json",
        None,
        "valid",
        &now,
        &[s2.clone(), s3.clone()],
    )?;
    app.accept_topic_suggestion(&s2.id.to_string())?;
    app.accept_topic_suggestion(&s3.id.to_string())?;
    app.store.create_topic_suggestion_run(
        "run-gamma",
        "mock",
        "model-c",
        "in3.json",
        None,
        "valid",
        &now,
        std::slice::from_ref(&s4),
    )?;
    app.accept_topic_suggestion(&s4.id.to_string())?;

    let outcome = app
        .accumulate_topics_from_runs_use_case(&crate::AccumulateTopicsInput {
            session_reference: session.id.to_string(),
            run_references: Vec::new(),
        })?
        .data;
    assert_eq!(outcome.total_accumulated, 4);
    assert_eq!(outcome.deduplicated_count, 2);
    assert_eq!(outcome.runs_used.len(), 3);
    assert_eq!(outcome.topics.iter().filter(|t| t.is_duplicate).count(), 2);
    assert_eq!(outcome.topics.iter().filter(|t| !t.is_duplicate).count(), 2);
    Ok(())
}

#[test]
fn accumulate_questions_from_multiple_runs_tracks_provenance()
-> Result<(), Box<dyn std::error::Error>> {
    use nemo_core::QuestionRepository;
    let dir = tempfile::tempdir()?;
    let app = NemoApp::initialize(dir.path(), Some("Europe/Paris"))?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.id.to_string())?;
    let course = app.create_course("Systèmes", None)?;
    let session = app.create_session(
        &course.id.to_string(),
        NaiveDate::from_ymd_opt(2026, 11, 26),
        Some("Mémoire virtuelle".to_owned()),
    )?;
    let topic =
        app.create_topic("Pagination", Some(&course.id.to_string()), None, Vec::new(), None)?;
    let mat_path = dir.path().join("cours.txt");
    fs::write(&mat_path, "La table des pages traduit les adresses virtuelles.")?;
    let ingested = app.ingest_add(
        &mat_path,
        "personal_note",
        Some(&course.id.to_string()),
        Some(&session.id.to_string()),
    )?;

    let make_payload = |prompt: &str| QuestionPayload {
        question_type: QuestionType::SingleChoice,
        prompt: prompt.to_owned(),
        options: vec![
            QuestionOption { key: "a".to_owned(), text: "Oui".to_owned(), is_correct: Some(true) },
            QuestionOption { key: "b".to_owned(), text: "Non".to_owned(), is_correct: Some(false) },
        ],
        correct_option_ids: vec!["a".to_owned()],
        explanation: Some("Expliqué dans le cours.".to_owned()),
        topic_ids: vec![topic.id],
        evidence: vec![QuestionEvidence {
            material_id: ingested.material.id,
            page_number: Some(1),
            start_ms: None,
            end_ms: None,
            quote_or_excerpt: Some(
                "La table des pages traduit les adresses virtuelles.".to_owned(),
            ),
            source_revision_id: None,
        }],
        origin: nemo_domain::QuestionOrigin::UserAuthored,
        answer_status: nemo_domain::QuestionAnswerStatus::Available,
        expected_answer: None,
        source_run_ids: Vec::new(),
        source_fingerprint: None,
    };

    let (q1, v1) = app.create_question_draft(
        make_payload("À quoi sert la table des pages ?"),
        Some(&course.id.to_string()),
    )?;
    let (q2, v2) = app.create_question_draft(
        make_payload("  À quoi sert la table des pages ! "),
        Some(&course.id.to_string()),
    )?;
    let (q3, v3) = app.create_question_draft(
        make_payload("Quel est le rôle du TLB ?"),
        Some(&course.id.to_string()),
    )?;

    for version_id in [v1.id, v2.id, v3.id] {
        app.store.transition_question_version(version_id, QuestionVersionState::PendingReview)?;
        app.store.transition_question_version(version_id, QuestionVersionState::Approved)?;
    }

    // Une nouvelle version devient active après le run. L'accumulation doit
    // néanmoins conserver la version exacte référencée par le manifeste.
    let newer_q1_payload = make_payload("Formulation plus récente de la question ?");
    let newer_q1_version = app.store.create_question_revision(q1.id, &newer_q1_payload)?;
    app.store
        .transition_question_version(newer_q1_version.id, QuestionVersionState::PendingReview)?;
    app.store.transition_question_version(newer_q1_version.id, QuestionVersionState::Approved)?;

    let gen1_dir = PathBuf::from(".nemo/assistance/question-drafts/gen-1");
    let gen2_dir = PathBuf::from(".nemo/assistance/question-drafts/gen-2");
    app.vault().ensure_directory(&gen1_dir)?;
    app.vault().ensure_directory(&gen2_dir)?;
    fs::write(
        app.vault().resolve_relative(gen1_dir.join("manifest.json"))?,
        serde_json::to_vec(&serde_json::json!({
            "generation_id": "gen-1",
            "digest_run_reference": "digest-run-1",
            "session_id": session.id.to_string(),
            "questions": [{
                "question_reference": q1.id.short_ref(),
                "version_reference": v1.id.short_ref(),
                "question_type": q1.question_type.to_string(),
                "prompt": v1.payload.prompt,
            }]
        }))?,
    )?;
    fs::write(
        app.vault().resolve_relative(gen2_dir.join("manifest.json"))?,
        serde_json::to_vec(&serde_json::json!({
            "generation_id": "gen-2",
            "digest_run_reference": "digest-run-2",
            "session_id": session.id.to_string(),
            "questions": [
                {
                    "question_reference": q2.id.short_ref(),
                    "version_reference": v2.id.short_ref(),
                    "question_type": q2.question_type.to_string(),
                    "prompt": v2.payload.prompt,
                },
                {
                    "question_reference": q3.id.short_ref(),
                    "version_reference": v3.id.short_ref(),
                    "question_type": q3.question_type.to_string(),
                    "prompt": v3.payload.prompt,
                }
            ]
        }))?,
    )?;

    let outcome = app
        .accumulate_questions_from_runs_use_case(&crate::AccumulateQuestionsInput {
            session_reference: session.id.to_string(),
            run_references: Vec::new(),
        })?
        .data;
    assert_eq!(outcome.total_accumulated, 3);
    assert_eq!(outcome.deduplicated_count, 1);
    assert_eq!(outcome.runs_used, vec!["digest-run-1", "digest-run-2"]);
    assert_eq!(outcome.questions.iter().filter(|q| q.is_duplicate).count(), 1);
    assert_eq!(outcome.questions.iter().filter(|q| !q.is_duplicate).count(), 2);
    let accumulated_q1 = outcome
        .questions
        .iter()
        .find(|entry| entry.question_id == q1.id.to_string())
        .ok_or("question q1 absent de l'accumulation")?;
    assert_eq!(accumulated_q1.version_id, v1.id.to_string());
    assert_eq!(accumulated_q1.version_reference, v1.id.short_ref());
    assert_eq!(
        accumulated_q1.prompt_preview,
        v1.payload.prompt.chars().take(80).collect::<String>()
    );
    assert_ne!(accumulated_q1.version_id, newer_q1_version.id.to_string());

    // Archiver la question ne doit pas effacer la preuve historique de la
    // version approuvée et explicitement référencée par le run.
    let archived_q1 = app.archive_question(&q1.id.to_string(), Some(&course.id.to_string()))?;
    assert_eq!(archived_q1.state, QuestionState::Archived);
    let archived_versions = app.store.list_question_versions(q1.id)?;
    assert!(archived_versions.iter().all(|version| {
        version.state == QuestionVersionState::Archived && version.approved_at.is_some()
    }));

    let filtered = app
        .accumulate_questions_from_runs_use_case(&crate::AccumulateQuestionsInput {
            session_reference: session.id.to_string(),
            run_references: vec!["digest-run-1".to_owned()],
        })?
        .data;
    assert_eq!(filtered.total_accumulated, 1);
    assert_eq!(filtered.runs_used, vec!["digest-run-1"]);
    assert_eq!(filtered.questions[0].question_id, q1.id.to_string());
    assert_eq!(filtered.questions[0].version_id, v1.id.to_string());
    Ok(())
}

#[test]
fn accumulate_questions_scans_active_questions_beyond_first_page()
-> Result<(), Box<dyn std::error::Error>> {
    use nemo_core::QuestionRepository;
    use nemo_domain::{QuestionVersionReviewAction, QuestionVersionReviewActionKind};
    use std::time::Duration;

    let dir = tempfile::tempdir()?;
    let app = NemoApp::initialize(dir.path(), Some("Europe/Paris"))?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.id.to_string())?;
    let course = app.create_course("Systèmes distribués", None)?;
    let session = app.create_session(
        &course.id.to_string(),
        NaiveDate::from_ymd_opt(2026, 11, 26),
        Some("Cohérence et réplication".to_owned()),
    )?;
    let topic =
        app.create_topic("Réplication", Some(&course.id.to_string()), None, Vec::new(), None)?;
    let source = dir.path().join("replication.txt");
    fs::write(&source, "La réplication maintient des copies cohérentes des données.")?;
    let material = app.ingest_add(
        &source,
        "personal_note",
        Some(&course.id.to_string()),
        Some(&session.id.to_string()),
    )?;

    let make_payload = |prompt: String| QuestionPayload {
        question_type: QuestionType::SingleChoice,
        prompt,
        options: vec![
            QuestionOption { key: "a".to_owned(), text: "Oui".to_owned(), is_correct: Some(true) },
            QuestionOption { key: "b".to_owned(), text: "Non".to_owned(), is_correct: Some(false) },
        ],
        correct_option_ids: vec!["a".to_owned()],
        explanation: Some("La source décrit la réplication.".to_owned()),
        topic_ids: vec![topic.id],
        evidence: vec![QuestionEvidence {
            material_id: material.material.id,
            page_number: Some(1),
            start_ms: None,
            end_ms: None,
            quote_or_excerpt: Some(
                "La réplication maintient des copies cohérentes des données.".to_owned(),
            ),
            source_revision_id: None,
        }],
        origin: nemo_domain::QuestionOrigin::UserAuthored,
        answer_status: nemo_domain::QuestionAnswerStatus::Available,
        expected_answer: None,
        source_run_ids: Vec::new(),
        source_fingerprint: None,
    };

    // Cette question est volontairement la plus ancienne : elle se trouve après la première page.
    let (tracked_question, tracked_version) = app.create_question_draft(
        make_payload("Pourquoi répliquer les données ?".to_owned()),
        Some(&course.id.to_string()),
    )?;
    std::thread::sleep(Duration::from_millis(5));

    let mut review_actions = vec![QuestionVersionReviewAction {
        version_id: tracked_version.id,
        action: QuestionVersionReviewActionKind::Approve,
    }];
    for index in 0..500 {
        let (_, version) = app.create_question_draft(
            make_payload(format!("Question de réplication numéro {index} ?")),
            Some(&course.id.to_string()),
        )?;
        review_actions.push(QuestionVersionReviewAction {
            version_id: version.id,
            action: QuestionVersionReviewActionKind::Approve,
        });
    }
    for batch in review_actions.chunks(500) {
        app.store.apply_question_version_review_actions(batch)?;
    }

    let run_directory = PathBuf::from(".nemo/assistance/question-drafts/page-two-run");
    app.vault().ensure_directory(&run_directory)?;
    app.vault().write_atomic(
        run_directory.join("manifest.json"),
        &serde_json::to_vec(&serde_json::json!({
            "generation_id": "page-two-run",
            "digest_run_id": "digest-run-page-two",
            "session_id": session.id.to_string(),
            "questions": [{"question_id": tracked_question.id.to_string()}]
        }))?,
    )?;

    let outcome = app
        .accumulate_questions_from_runs_use_case(&crate::AccumulateQuestionsInput {
            session_reference: session.id.to_string(),
            run_references: Vec::new(),
        })?
        .data;
    assert_eq!(outcome.total_accumulated, 1);
    assert_eq!(outcome.questions.len(), 1);
    assert_eq!(outcome.questions[0].question_id, tracked_question.id.to_string());
    assert_eq!(outcome.questions[0].source_run_id, "digest-run-page-two");
    Ok(())
}

#[test]
fn search_finds_entities_by_metadata_and_documents_by_content()
-> Result<(), Box<dyn std::error::Error>> {
    use crate::{SearchInput, SearchKind, SearchProximity, SearchSelection};
    let dir = tempfile::tempdir()?;
    let app = NemoApp::initialize(dir.path().join("vault"), None)?;
    let previous_year = app.create_year("2025-2026", None, None, None)?;
    app.create_course("Audit", Some(&previous_year.id.short_ref()))?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.id.short_ref())?;
    let audit = app.create_course("Audit financier", None)?;
    let finance = app.create_course("Finance", None)?;
    let session =
        app.create_session(&audit.id.short_ref(), None, Some("Introduction".to_owned()))?;
    let source = dir.path().join("plan-de-cours.txt");
    std::fs::write(&source, "Le risque d'audit dépend du contrôle interne.")?;
    app.ingest_add(
        &source,
        "personal_note",
        Some(&audit.id.short_ref()),
        Some(&session.id.short_ref()),
    )?;
    app.use_reference(&finance.id.short_ref())?;
    // Le slug affiché par la recherche est réutilisable comme référence de cours.
    assert_eq!(app.use_reference(&audit.slug)?, SelectedReference::Course(audit.id));
    app.use_reference(&finance.id.short_ref())?;

    let search = |query: &str, kinds: Vec<SearchKind>, page: usize, limit: usize| {
        app.search(&SearchInput { query: query.to_owned(), kinds, page, limit })
    };

    // « audit 2026 » : les deux cours d'audit (2025-2026 contient aussi 2026), la séance et
    // le document rattachés au cours d'audit de 2026-2027 ; les types sont mélangés.
    let results = search("audit 2026", Vec::new(), 1, 20)?;
    let found: Vec<(SearchKind, &str)> =
        results.items.iter().map(|item| (item.kind, item.name.as_str())).collect();
    assert!(found.contains(&(SearchKind::Course, "Audit financier")));
    assert!(found.contains(&(SearchKind::Course, "Audit")));
    assert!(found.contains(&(SearchKind::Session, "Introduction")));
    assert!(found.contains(&(SearchKind::Document, "plan-de-cours.txt")));
    assert!(!found.iter().any(|(_, name)| *name == "Finance"));
    assert_eq!(results.counts.get(&SearchKind::Course), Some(&2));
    let document = results
        .items
        .iter()
        .find(|item| item.kind == SearchKind::Document)
        .ok_or("document attendu")?;
    assert_eq!(document.detail.as_deref(), Some("txt"));
    assert_eq!(document.context.path(), "2026-2027 › Audit financier › Introduction");
    assert_eq!(document.selection(), Some(SearchSelection::Reference(session.id.to_string())));

    // Contexte actif : le cours Finance, donc l'année 2026-2027 est « contexte ».
    let years = search("2026", vec![SearchKind::Year], 1, 20)?;
    assert_eq!(years.items.first().map(|item| item.proximity), Some(SearchProximity::Context));
    assert_eq!(years.items.first().map(|item| item.name.as_str()), Some("2026-2027"));
    // La sélection récente du cours d'audit le rend « récent ».
    app.use_reference(&audit.id.short_ref())?;
    app.use_reference(&finance.id.short_ref())?;
    let courses = search("audit", vec![SearchKind::Course], 1, 20)?;
    assert_eq!(courses.items.first().map(|item| item.proximity), Some(SearchProximity::Recent));
    assert_eq!(
        courses.items.first().and_then(|item| item.slug.as_deref()),
        Some(audit.slug.as_str())
    );

    // Faute de frappe et texte des documents.
    assert_eq!(search("audti", vec![SearchKind::Course], 1, 20)?.total, 2);
    let content = search("controle interne", vec![SearchKind::Content], 1, 20)?;
    assert_eq!(content.total, 1);
    let excerpt = content.items.first().ok_or("extrait attendu")?;
    assert_eq!(excerpt.context.course.as_deref(), Some("Audit financier"));
    assert!(excerpt.detail.as_deref().is_some_and(|snippet| snippet.contains('[')));

    // Pagination : rangs globaux stables, page hors limites refusée.
    let first = search("audit", Vec::new(), 1, 2)?;
    let second = search("audit", Vec::new(), 2, 2)?;
    assert_eq!(first.total, second.total);
    assert_eq!(first.total_pages, first.total.div_ceil(2));
    assert_eq!(second.items.first().map(|item| item.rank), Some(3));
    assert!(search("audit", Vec::new(), first.total_pages + 1, 2).is_err());
    assert!(search("audit", Vec::new(), 1, 0).is_err());
    assert!(search(" -- ", Vec::new(), 1, 10).is_err());
    Ok(())
}

#[test]
fn implicit_context_is_announced_deduced_targets_are_retained_and_archiving_moves_up()
-> Result<(), Box<dyn std::error::Error>> {
    use crate::ContextNotice;
    use nemo_core::SelectedReference;
    use std::sync::{Arc, Mutex};
    let dir = tempfile::tempdir()?;
    let app = NemoApp::initialize(dir.path().join("vault"), None)?;
    let notices: Arc<Mutex<Vec<ContextNotice>>> = Arc::default();
    let sink = Arc::clone(&notices);
    app.set_context_observer(move |notice| {
        if let Ok(mut notices) = sink.lock() {
            notices.push(notice.clone());
        }
    });
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Anglais", None)?;
    let session = app.create_session(&course.id.short_ref(), None, Some("Séance 1".to_owned()))?;
    app.clear_current_context()?;
    app.use_year(&year.label)?;
    let _ = app.take_implicit_context_selection();
    notices.lock().map_err(|_| "verrou")?.clear();

    // Une résolution explicite n'annonce rien et ne retient rien.
    app.resolve_session_for_context(Some(&session.id.short_ref()))?;
    assert!(notices.lock().map_err(|_| "verrou")?.is_empty());
    assert_eq!(app.take_implicit_context_selection(), None);

    // Année seule, une séance : elle est déduite, annoncée et retenue.
    assert_eq!(app.resolve_session_for_context(None)?.id, session.id);
    let announced = notices.lock().map_err(|_| "verrou")?.clone();
    assert_eq!(announced.len(), 1);
    assert_eq!(announced[0].path, "2026-2027 › Anglais › Séance 1");
    assert_eq!(announced[0].deduced, Some("seule séance de l'année courante"));
    assert_eq!(app.take_implicit_context_selection(), Some(SelectedReference::Session(session.id)));

    // Une même annonce n'est faite qu'une fois par commande.
    app.resolve_session_for_context(None)?;
    assert_eq!(notices.lock().map_err(|_| "verrou")?.len(), 1);
    let _ = app.take_implicit_context_selection();

    // Contexte employé tel quel : annoncé sans déduction.
    app.apply_context_selection(SelectedReference::Session(session.id))?;
    app.resolve_session_for_context(None)?;
    let last = notices.lock().map_err(|_| "verrou")?.last().cloned();
    assert_eq!(last.map(|notice| notice.deduced), Some(None));
    assert_eq!(app.take_implicit_context_selection(), None);

    // Archiver la séance courante remonte au cours, puis le cours à l'année.
    app.archive_session(&session.id.short_ref())?;
    let context = app.current_context()?;
    assert_eq!(context.course_id, Some(course.id));
    assert_eq!(context.session_id, None);
    app.archive_course(&course.id.short_ref())?;
    let context = app.current_context()?;
    assert_eq!(context.academic_year_id, Some(year.id));
    assert_eq!(context.course_id, None);
    Ok(())
}

#[test]
fn a_transcription_engine_can_be_chosen_for_one_run_only() -> Result<(), Box<dyn std::error::Error>>
{
    use nemo_core::{AsrEngineId, AsrEngineRequest};
    let dir = tempfile::tempdir()?;

    // Configuration intégrée : faster-whisper. `remote` est retenu pour cette
    // instance seulement, et toutes ses vérifications portent sur lui.
    let app = NemoApp::initialize(dir.path().join("vault"), None)?;
    assert_eq!(app.use_asr_engine_for_this_run(AsrEngineRequest::Remote)?, AsrEngineId::Remote);
    assert_eq!(app.asr_preferences()?.default_engine, AsrEngineId::Remote);
    // Le moteur local préféré reste celui de la configuration.
    assert_eq!(app.asr_preferences()?.local_engine, AsrEngineId::FasterWhisper);
    // Une fois le runtime construit, un autre moteur est refusé ; le même passe.
    assert!(app.use_asr_engine_for_this_run(AsrEngineRequest::Local).is_err());
    assert_eq!(app.use_asr_engine_for_this_run(AsrEngineRequest::Remote)?, AsrEngineId::Remote);

    // Une nouvelle instance repart de la configuration.
    let next = NemoApp::open(dir.path().join("vault"))?;
    assert_eq!(next.asr_preferences()?.default_engine, AsrEngineId::FasterWhisper);
    assert!(next.use_asr_engine_for_this_run(AsrEngineRequest::Remote).is_err());

    let local = NemoApp::open(dir.path().join("vault"))?;
    assert_eq!(
        local.use_asr_engine_for_this_run(AsrEngineRequest::Engine(AsrEngineId::WhisperCpp))?,
        AsrEngineId::WhisperCpp
    );
    assert_eq!(local.asr_preferences()?.default_engine, AsrEngineId::WhisperCpp);
    Ok(())
}

#[test]
fn refreshing_a_hand_edited_original_unblocks_it_and_refuses_twins()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let app = NemoApp::initialize(dir.path().join("vault"), None)?;
    app.create_year("2026-2027", None, None, None)?;
    app.use_year("2026-2027")?;
    let course = app.create_course("Optique", None)?;
    let course_ref = course.id.short_ref();
    let session = app.create_session(&course_ref, None, None)?;
    let session_ref = session.id.short_ref();
    let first = dir.path().join("support.txt");
    std::fs::write(&first, "Définition de la latence.")?;
    let imported = app.ingest_add(&first, "professor_material", None, Some(&session_ref))?;
    let material_ref = imported.material.id.short_ref();
    let second = dir.path().join("autre.txt");
    std::fs::write(&second, "Un autre contenu.")?;
    let other = app.ingest_add(&second, "professor_material", None, Some(&session_ref))?;

    // Rien n'a changé : l'actualisation le dit et ne touche à rien.
    let same = app.refresh_material(&material_ref)?;
    assert!(!same.changed);

    let stored = app.vault().resolve_relative(&imported.material.stored_path)?;
    std::fs::write(&stored, "Définition de la latence, corrigée.")?;
    // Chaque garde-fou nomme son opération et la même issue.
    let removal = app.remove_material(&material_ref).err().map(|error| error.to_string());
    let removal = removal.unwrap_or_default();
    assert!(removal.contains("le retrait est refusé"), "{removal}");
    assert!(removal.contains(&format!("`nemo doc refresh {material_ref}`")), "{removal}");
    assert!(removal.contains("`nemo backup list`"), "{removal}");
    let digest = app
        .prepare_digest_context(&session_ref, false, "fra+eng", &[])
        .err()
        .map(|error| error.to_string())
        .unwrap_or_default();
    assert!(digest.contains("la préparation du digest est interrompue"), "{digest}");
    assert!(digest.contains("nemo doc refresh"), "{digest}");

    let refreshed = app.refresh_material(&material_ref)?;
    assert!(refreshed.changed);
    assert_ne!(refreshed.material.sha256, imported.material.sha256);
    assert_eq!(app.show_material(&material_ref)?.sha256, refreshed.material.sha256);
    let manifest = std::fs::read_to_string(
        stored.parent().ok_or("dossier du document")?.join("metadata.json"),
    )?;
    assert!(manifest.contains(&refreshed.material.sha256), "{manifest}");
    assert_eq!(app.prepare_digest_context(&session_ref, false, "fra+eng", &[])?.chunks.len(), 2);

    // Deux documents d'un même cours ne peuvent pas avoir le même contenu.
    let other_stored = app.vault().resolve_relative(&other.material.stored_path)?;
    std::fs::write(&other_stored, "Définition de la latence, corrigée.")?;
    let twin = app
        .refresh_material(&other.material.id.short_ref())
        .err()
        .map(|error| error.to_string())
        .unwrap_or_default();
    assert!(twin.contains("déjà celui de « support.txt »"), "{twin}");
    Ok(())
}

#[test]
fn a_vanished_original_is_named_with_its_way_out_by_the_guards()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let app = NemoApp::initialize(dir.path().join("vault"), None)?;
    app.create_year("2026-2027", None, None, None)?;
    app.use_year("2026-2027")?;
    let course = app.create_course("Optique", None)?;
    let session = app.create_session(&course.id.short_ref(), None, None)?;
    let session_ref = session.id.short_ref();
    let source = dir.path().join("support.txt");
    std::fs::write(&source, "Définition de la latence.")?;
    let imported = app.ingest_add(&source, "professor_material", None, Some(&session_ref))?;
    let material_ref = imported.material.id.short_ref();
    std::fs::remove_file(app.vault().resolve_relative(&imported.material.stored_path)?)?;

    let message = app
        .prepare_digest_context(&session_ref, false, "fra+eng", &[])
        .err()
        .map(|error| error.to_string())
        .unwrap_or_default();
    assert!(message.contains("est absent du vault"), "{message}");
    assert!(message.contains("la préparation du digest est interrompue"), "{message}");
    assert!(message.contains("`nemo backup list`"), "{message}");
    assert!(message.contains(&format!("`nemo doc remove {material_ref} --yes`")), "{message}");
    assert!(!message.contains("os error"), "{message}");
    Ok(())
}

#[test]
fn a_vanished_audio_original_is_named_with_its_way_out_on_normalize_and_inspect()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let vault = Vault::initialize(dir.path().join("vault"), super::default_timezone())?;
    let app = NemoApp::from_vault_with_audio_engine(vault, Arc::new(FakeAudioEngine))?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Audio", None)?;
    let source = dir.path().join("cours.m4a");
    std::fs::write(&source, b"\0\0\0\x18ftypM4A \0\0\0\0 original audio bytes")?;
    let imported =
        app.ingest_add(&source, "professor_lecture", Some(&course.id.short_ref()), None)?;
    let material_ref = imported.material.id.short_ref();
    let stored = app.vault().resolve_relative(&imported.material.stored_path)?;
    std::fs::remove_file(&stored)?;

    let normalize = app.normalize_audio(&material_ref).err().map(|e| e.to_string());
    let inspect = app.inspect_audio(&material_ref).err().map(|e| e.to_string());
    for message in [normalize.unwrap_or_default(), inspect.unwrap_or_default()] {
        assert!(message.contains("est absent du vault"), "{message}");
        assert!(message.contains("`nemo backup list`"), "{message}");
        assert!(message.contains(&format!("`nemo doc remove {material_ref} --yes`")), "{message}");
        assert!(!message.contains("os error"), "{message}");
    }

    // Modifié à la main : `nemo doc refresh` est nommé.
    std::fs::write(&stored, b"autre contenu")?;
    let changed = app.inspect_audio(&material_ref).err().map(|e| e.to_string()).unwrap_or_default();
    assert!(changed.contains(&format!("`nemo doc refresh {material_ref}`")), "{changed}");
    Ok(())
}

#[test]
fn doctor_full_checks_original_fingerprints_and_unknown_resource_folders()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let app = NemoApp::initialize(dir.path().join("vault"), None)?;
    app.create_year("2026-2027", None, None, None)?;
    app.use_year("2026-2027")?;
    let course = app.create_course("Optique", None)?;
    let source = dir.path().join("support.txt");
    std::fs::write(&source, "Définition de la latence.")?;
    let imported =
        app.ingest_add(&source, "professor_material", Some(&course.id.short_ref()), None)?;
    let material_ref = imported.material.id.short_ref();
    let find = |report: &DoctorReport, name: &str| {
        report.checks.iter().find(|check| check.name == name).cloned()
    };

    // Sans l'option, ces contrôles ne tournent pas ; avec elle, un vault sain est vert.
    assert!(find(&app.doctor(false), "vault_originals").is_none());
    let healthy = app.doctor(true);
    for name in ["vault_originals", "vault_orphan_folders"] {
        let check = find(&healthy, name).ok_or(name)?;
        assert!(matches!(check.status, CheckStatus::Ok), "{check:?}");
    }

    // Original modifié à la main : la référence et `nemo doc refresh` sont nommés.
    let stored = app.vault().resolve_relative(&imported.material.stored_path)?;
    std::fs::write(&stored, "Définition modifiée.")?;
    let changed = find(&app.doctor(true), "vault_originals").ok_or("contrôle des originaux")?;
    assert!(matches!(changed.status, CheckStatus::Warning), "{changed:?}");
    assert!(changed.detail.contains(&material_ref), "{}", changed.detail);
    assert!(changed.detail.contains("nemo doc refresh"), "{}", changed.detail);
    assert!(changed.detail.contains("nemo backup list"), "{}", changed.detail);

    // Dossier de ressource que la base ne connaît pas.
    let materials = stored.parent().and_then(Path::parent).ok_or("dossier materials")?;
    let stray = "01900000-0000-7000-8000-000000000001";
    std::fs::create_dir(materials.join(stray))?;
    let orphan = find(&app.doctor(true), "vault_orphan_folders").ok_or("contrôle des dossiers")?;
    assert!(matches!(orphan.status, CheckStatus::Warning), "{orphan:?}");
    assert!(orphan.detail.contains(stray), "{}", orphan.detail);
    assert!(orphan.detail.contains("nemo backup list"), "{}", orphan.detail);

    // Un original absent est signalé avec la restauration.
    std::fs::remove_file(&stored)?;
    let missing = find(&app.doctor(false), "material_originals").ok_or("originaux")?;
    assert!(missing.detail.contains("nemo restore"), "{}", missing.detail);
    Ok(())
}

#[test]
fn ended_course_freezes_its_sources_but_keeps_operations_until_reopened()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let app = NemoApp::initialize(dir.path().join("vault"), None)?;
    app.create_year("2026-2027", None, None, None)?;
    app.use_year("2026-2027")?;
    let course = app.create_course("Cours terminé", None)?;
    let course_ref = course.id.short_ref();
    let session = app.create_session(&course_ref, None, None)?;
    let other_session = app.create_session(&course_ref, None, Some("Autre".to_owned()))?;
    let session_ref = session.id.short_ref();
    let first = dir.path().join("support.txt");
    std::fs::write(&first, "Définition de la latence.")?;
    let imported = app.ingest_add(&first, "professor_material", None, Some(&session_ref))?;
    let material_ref = imported.material.id.short_ref();

    let ended = app.end_course(&course_ref)?;
    assert_eq!(ended.status, CourseStatus::Ended);
    assert_eq!(app.end_course(&course_ref)?.status, CourseStatus::Ended, "idempotent");

    // Liste des sources figée : import, lien, retrait d'association et retrait refusés.
    let second = dir.path().join("nouveau.txt");
    std::fs::write(&second, "Nouvelle source.")?;
    let refused = app.ingest_add(&second, "professor_material", None, Some(&session_ref));
    assert!(refused.as_ref().is_err_and(|error| error.to_string().contains("course reopen")));
    assert!(app.link_material(&material_ref, &[other_session.id.short_ref()], None).is_err());
    assert!(app.unlink_material(&material_ref, &session_ref).is_err());
    assert!(app.remove_material(&material_ref).is_err());
    // La vérification qui précède la confirmation d'un retrait refuse sans rien modifier.
    assert!(app.check_material_accepts_changes(&material_ref).is_err());
    assert!(app.check_material_accepts_changes("inexistante").is_err());
    // Séances figées aussi : ni création ni archivage.
    assert!(app.create_session(&course_ref, None, None).is_err());
    assert!(app.archive_session(&other_session.id.short_ref()).is_err());

    // Les traitements restent possibles.
    let packet = app.prepare_digest_context(&session_ref, false, "fra+eng", &[])?;
    assert_eq!(packet.chunks.len(), 1);

    let reopened = app.reopen_course(&course_ref)?;
    assert_eq!(reopened.status, CourseStatus::Active);
    app.check_material_accepts_changes(&material_ref)?;
    app.ingest_add(&second, "professor_material", None, Some(&session_ref))?;
    app.link_material(&material_ref, &[other_session.id.short_ref()], None)?;

    // Un traitement actif bloque l'archivage, sauf à l'annuler ou l'interrompre.
    app.end_course(&course_ref)?;
    let pending = app.create_processing_job(
        nemo_domain::ProcessingTarget::Session(session.id),
        nemo_domain::ProcessingJobType::Extraction,
    )?;
    let blocked = app.archive_course(&course_ref);
    assert!(blocked.is_err_and(|error| error.to_string().contains("--jobs cancel")));
    let outcome = app.archive_course_with(&course_ref, crate::ActiveJobsOnArchive::Interrupt)?;
    assert_eq!(outcome.cancelled_jobs, vec![pending.id.short_ref()]);
    let archived = outcome.course;
    assert_eq!(archived.status, CourseStatus::Archived);
    assert_eq!(app.archive_course(&course_ref)?.status, CourseStatus::Archived);

    // Archivé : lecture seule pour les traitements.
    assert!(app.prepare_digest_context(&session_ref, false, "fra+eng", &[]).is_err());
    assert!(app.create_session(&course_ref, None, None).is_err());
    assert!(app.rename_session(&session_ref, "Nouveau titre").is_err());
    assert!(app.rename_course(&course_ref, "Nouveau nom").is_err());
    let job = app.create_processing_job(
        nemo_domain::ProcessingTarget::Session(session.id),
        nemo_domain::ProcessingJobType::Extraction,
    );
    assert!(job.is_err(), "aucun nouveau job dans un cours archivé");

    // L'archivage est réversible : vers « terminé » puis « en cours ».
    assert_eq!(app.end_course(&course_ref)?.status, CourseStatus::Ended);
    assert!(app.prepare_digest_context(&session_ref, false, "fra+eng", &[]).is_ok());
    app.archive_course(&course_ref)?;
    assert_eq!(app.reopen_course(&course_ref)?.status, CourseStatus::Active);
    app.create_session(&course_ref, None, Some("Après réouverture".to_owned()))?;
    Ok(())
}

#[test]
fn archived_session_is_unarchived_with_its_state_recomputed_from_its_sources()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let app = NemoApp::initialize(dir.path().join("vault"), None)?;
    app.create_year("2026-2027", None, None, None)?;
    app.use_year("2026-2027")?;
    let course = app.create_course("Séances réversibles", None)?;
    let course_ref = course.id.short_ref();
    let with_sources = app.create_session(&course_ref, None, Some("Avec sources".to_owned()))?;
    let empty = app.create_session(&course_ref, None, Some("Vide".to_owned()))?;
    let source = dir.path().join("support.txt");
    std::fs::write(&source, "Définition du débit.")?;
    app.ingest_add(&source, "professor_material", None, Some(&with_sources.id.short_ref()))?;

    for session in [&with_sources, &empty] {
        let archived = app.archive_session(&session.id.short_ref())?;
        assert_eq!(archived.status, SessionStatus::Archived);
    }
    // Comme une création de séance, le désarchivage exige un cours en cours.
    app.end_course(&course_ref)?;
    assert!(app.unarchive_session(&with_sources.id.short_ref()).is_err());
    app.reopen_course(&course_ref)?;

    let restored = app.unarchive_session(&with_sources.id.short_ref())?;
    assert_eq!(restored.status, SessionStatus::SourcesAdded);
    assert_eq!(app.unarchive_session(&empty.id.short_ref())?.status, SessionStatus::New);
    // Idempotent : une séance active reste inchangée.
    assert_eq!(app.unarchive_session(&empty.id.short_ref())?.status, SessionStatus::New);
    // La séance désarchivée accepte de nouveau des sources.
    let other = dir.path().join("autre.txt");
    std::fs::write(&other, "Définition de la gigue.")?;
    app.ingest_add(&other, "professor_material", None, Some(&empty.id.short_ref()))?;
    Ok(())
}

#[test]
fn every_archived_session_refusal_names_the_unarchive_command()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let app = NemoApp::initialize(dir.path().join("vault"), None)?;
    app.create_year("2026-2027", None, None, None)?;
    app.use_year("2026-2027")?;
    let course = app.create_course("Réseaux", None)?;
    let course_ref = course.id.short_ref();
    let session = app.create_session(&course_ref, None, Some("Séance 1".to_owned()))?;
    let session_ref = session.id.short_ref();
    let source = dir.path().join("support.txt");
    std::fs::write(&source, "Définition du débit.")?;
    app.ingest_add(&source, "professor_material", None, Some(&session_ref))?;
    // Un paquet préparé avant l'archivage ne rend pas `digest prepare` permis ensuite.
    app.prepare_digest_context(&session_ref, false, "fra", &[])?;
    app.archive_session(&session_ref)?;

    let expected = format!("nemo session unarchive {session_ref}");
    let other = dir.path().join("autre.txt");
    std::fs::write(&other, "Autre contenu.")?;
    let refusals = [
        app.prepare_digest_context(&session_ref, false, "fra", &[]).err(),
        app.ingest_add(&other, "professor_material", None, Some(&session_ref)).err(),
    ];
    for refusal in refusals {
        let message = refusal.ok_or("refus attendu")?.to_string();
        assert!(message.contains(&expected) && message.contains("archivée"), "{message}");
        assert!(!message.contains("topics"), "{message}");
    }
    Ok(())
}

#[test]
fn archived_course_stays_quizzable_but_refuses_every_write()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let app = NemoApp::initialize(directory.path().join("vault"), None)?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Optique", None)?;
    let course_ref = course.id.short_ref();
    let session = app.create_session(&course_ref, None, None)?;
    let topic = app.create_topic("Réfraction", Some(&course_ref), None, Vec::new(), None)?;
    let other = app.create_topic("Diffraction", Some(&course_ref), None, Vec::new(), None)?;
    let source_path = directory.path().join("support.txt");
    std::fs::write(&source_path, "La réfraction dévie la lumière à l'interface.")?;
    let material = app.ingest_add(&source_path, "professor_material", Some(&course_ref), None)?;
    let payload = QuestionPayload::new(
        QuestionType::SingleChoice,
        "Que fait la réfraction ?",
        vec![
            QuestionOption::new("a", "Dévier la lumière", true)?,
            QuestionOption::new("b", "Arrêter la lumière", false)?,
        ],
        "La lumière change de direction à l'interface.",
        vec![topic.id],
        vec![QuestionEvidence::new(material.material.id, None, Some(0), Some(1_000), None)?],
    )?;
    let (question, version) = app.create_question_draft(payload.clone(), Some(&course_ref))?;
    app.start_question_review_iteration(Some(&course_ref))?;
    app.choose_review_iteration_item(&version.id.to_string(), "approve", None)?;
    app.confirm_review_iteration()?;
    // Une revue ouverte avant l'archivage ne s'applique plus après.
    let (_, pending_version) = app.create_question_draft(
        QuestionPayload::new(
            QuestionType::SingleChoice,
            "La réfraction change-t-elle la direction ?",
            vec![QuestionOption::new("a", "Oui", true)?, QuestionOption::new("b", "Non", false)?],
            "Oui, à l'interface.",
            vec![topic.id],
            vec![QuestionEvidence::new(material.material.id, None, Some(0), Some(1_000), None)?],
        )?,
        Some(&course_ref),
    )?;
    app.start_question_review_iteration(Some(&course_ref))?;
    app.choose_review_iteration_item(&pending_version.id.to_string(), "approve", None)?;

    // `--jobs cancel` annule les traitements actifs avant d'archiver.
    let pending = app.create_processing_job(
        nemo_domain::ProcessingTarget::Session(session.id),
        nemo_domain::ProcessingJobType::Extraction,
    )?;
    let outcome = app.archive_course_with(&course_ref, crate::ActiveJobsOnArchive::Cancel)?;
    assert_eq!(outcome.cancelled_jobs, vec![pending.id.short_ref()]);
    assert_eq!(
        app.show_processing_job(&pending.id.short_ref())?.job.state,
        nemo_domain::JobState::Cancelled
    );

    assert!(app.confirm_review_iteration().is_err(), "revue confirmée après l'archivage");
    for refused in [
        app.rename_topic(&topic.id.short_ref(), "Réfraction optique", Some(&course_ref)).map(drop),
        app.merge_topics(&other.id.short_ref(), &topic.id.short_ref(), Some(&course_ref)).map(drop),
        app.relate_topics(
            &topic.id.short_ref(),
            &other.id.short_ref(),
            "related",
            Some(&course_ref),
        )
        .map(drop),
        app.attach_topic_to_session(&topic.id.short_ref(), &session.id.short_ref()).map(drop),
        app.attach_topic_to_material(&topic.id.short_ref(), &material.material.id.short_ref())
            .map(drop),
        app.create_question_draft(payload, Some(&course_ref)).map(drop),
    ] {
        assert!(
            refused.is_err_and(|error| {
                let text = error.to_string();
                text.contains("archivé") && text.contains("nemo course reopen")
            }),
            "écriture acceptée dans un cours archivé, ou refus sans la commande qui le rouvre"
        );
    }

    // Les quiz restent possibles, y compris quand le cours est déduit : c'est le
    // seul cours de l'année, même archivé.
    app.clear_current_context()?;
    app.use_year(&year.label)?;
    let details = app.start_quiz(None, &[], 1, 0)?;
    assert_eq!(details.plan.ordered_questions[0].question_id, question.id);
    let answer = QuizAnswer {
        question_id: question.id,
        version_id: version.id,
        selected_option_ids: vec!["a".to_owned()],
        elapsed_ms: Some(500),
        answered_at: Utc::now(),
    };
    assert!(app.answer_quiz(details.session.id, &answer)?.is_correct);
    assert_eq!(app.finish_quiz(details.session.id)?.session.state.as_str(), "completed");

    // Désarchivé, le cours accepte de nouveau les écritures.
    app.reopen_course(&course_ref)?;
    app.rename_topic(&topic.id.short_ref(), "Réfraction optique", Some(&course_ref))?;
    Ok(())
}

#[test]
fn archived_year_is_reactivated_by_year_use() -> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let app = NemoApp::initialize(directory.path().join("vault"), None)?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    assert!(!app.archive_year(&year.label)?.is_active);
    assert!(app.use_year(&year.label)?.is_active);
    Ok(())
}

mod cleanup;
mod context_topics;

/// Vieillit un fichier ou un dossier de `by` secondes.
fn age_path(path: &Path, by: u64) -> std::io::Result<()> {
    let modified = std::time::SystemTime::now() - std::time::Duration::from_secs(by);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        let mut options = std::fs::File::options();
        // Windows demande ces droits pour vieillir aussi les dossiers de fixture.
        options.access_mode(0x0100).custom_flags(0x0200_0000);
        options.open(path)?.set_modified(modified)
    }
    #[cfg(not(windows))]
    {
        std::fs::File::open(path)?.set_modified(modified)
    }
}

#[test]
fn normalization_sweeps_old_legacy_scratch_and_keeps_fresh_leftovers()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let vault = Vault::initialize(dir.path().join("vault"), super::default_timezone())?;
    let app = NemoApp::from_vault_with_engines(
        vault,
        Arc::new(FakeAudioEngine),
        Arc::new(FakeTranscriptionEngine),
    )?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Restes", None)?;
    let source = dir.path().join("cours.m4a");
    std::fs::write(&source, b"\0\0\0\x18ftypM4A legacy scratch source")?;
    let imported =
        app.ingest_add(&source, "professor_lecture", Some(&course.id.short_ref()), None)?;
    let material_directory = app.vault().resolve_relative(
        Path::new(&imported.material.stored_path).parent().ok_or("dossier de ressource")?,
    )?;
    let earlier_run = material_directory.join("derived/audio/run-0001");
    std::fs::create_dir_all(earlier_run.join(".nemo-audio-2.partial.deepfilter"))?;
    let old_wav = earlier_run.join(".nemo-audio-1.partial.wav");
    let old_directory = earlier_run.join(".nemo-audio-2.partial.deepfilter");
    let fresh_wav = earlier_run.join(".nemo-audio-3.partial.wav");
    let published = earlier_run.join("normalized.wav");
    std::fs::write(&old_wav, b"vieux")?;
    std::fs::write(old_directory.join("source.wav"), b"vieux")?;
    std::fs::write(&fresh_wav, b"frais")?;
    std::fs::write(&published, b"publie")?;
    std::fs::write(earlier_run.join("normalization.json"), b"{}")?;
    let undeclared_run = material_directory.join("derived/audio/run-0002");
    std::fs::create_dir_all(&undeclared_run)?;
    let undeclared = undeclared_run.join("normalized.wav");
    std::fs::write(&undeclared, b"publie sans manifeste")?;
    let week = 7 * 24 * 3600;
    for path in
        [&old_wav, &old_directory.join("source.wav"), &old_directory, &published, &undeclared]
    {
        age_path(path, week)?;
    }

    app.normalize_audio(&imported.material.id.short_ref())?;

    assert!(!old_wav.exists() && !old_directory.exists(), "les restes anciens sont retirés");
    assert!(fresh_wav.exists(), "un reste récent peut appartenir à une exécution en cours");
    assert!(published.exists(), "un fichier publié et déclaré n'est jamais touché");
    assert!(!undeclared.exists(), "un WAV publié sans manifeste, abandonné, est retiré");
    Ok(())
}

#[test]
fn doctor_reports_orphan_audio_scratch_without_removing_it()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let app = NemoApp::initialize(dir.path().join("vault"), None)?;
    let check = |app: &NemoApp| -> Result<crate::DoctorCheck, Box<dyn std::error::Error>> {
        app.doctor(false)
            .checks
            .into_iter()
            .find(|check| check.name == "audio_scratch")
            .ok_or_else(|| "contrôle audio_scratch absent".into())
    };
    assert_eq!(check(&app)?.status, crate::CheckStatus::Ok);

    let orphan = app.vault().scratch_root("audio").join("0198-orphelin");
    std::fs::create_dir_all(&orphan)?;
    std::fs::write(orphan.join("lock"), b"")?;
    std::fs::write(orphan.join("output.partial.wav"), b"123456")?;

    let warning = check(&app)?;
    assert_eq!(warning.status, crate::CheckStatus::Warning);
    assert!(warning.detail.contains("1 dossier(s)") && warning.detail.contains("6 o"));
    assert!(warning.detail.contains("prochaine commande"), "{}", warning.detail);
    assert!(!warning.detail.contains("nemo audio normalize"), "{}", warning.detail);
    assert!(orphan.join("output.partial.wav").exists(), "le diagnostic ne retire rien");
    Ok(())
}

#[cfg(unix)]
#[test]
fn doctor_reports_an_unusable_work_directory_and_names_the_fix()
-> Result<(), Box<dyn std::error::Error>> {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir()?;
    let app = NemoApp::initialize(dir.path().join("vault"), None)?;
    let audio = app.vault().scratch_root("audio");
    std::fs::create_dir_all(&audio)?;
    let check = |app: &NemoApp| -> Result<crate::DoctorCheck, Box<dyn std::error::Error>> {
        app.doctor(false)
            .checks
            .into_iter()
            .find(|check| check.name == "audio_scratch")
            .ok_or_else(|| "contrôle audio_scratch absent".into())
    };
    assert_eq!(check(&app)?.status, crate::CheckStatus::Ok);

    std::fs::set_permissions(&audio, std::fs::Permissions::from_mode(0o500))?;
    let blocked = check(&app);
    // Un compte root ignore les droits : le diagnostic ne peut alors rien détecter.
    let ignores_rights = std::fs::File::create(audio.join(".root-probe")).is_ok();
    std::fs::set_permissions(&audio, std::fs::Permissions::from_mode(0o700))?;
    let blocked = blocked?;
    if ignores_rights {
        return Ok(());
    }
    assert_eq!(blocked.status, crate::CheckStatus::Error);
    assert!(blocked.detail.contains("droits insuffisants"), "{}", blocked.detail);
    assert!(blocked.detail.contains("chmod"), "{}", blocked.detail);
    Ok(())
}

#[test]
fn opening_a_vault_sweeps_the_leftovers_of_a_killed_process_and_doctor_reports_them()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let vault_path = dir.path().join("vault");
    let app = NemoApp::initialize(&vault_path, None)?;
    let material = vault_path.join("academic-years/2026/courses/c1_algo/materials/m1");
    std::fs::create_dir_all(&material)?;
    let stale = material.join(".nemo-copy-0198aabbccddeeff0011223344556610.partial");
    std::fs::write(&stale, b"12345678")?;
    age_path(&stale, 3600)?;
    let live = material.join(".nemo-copy-0198aabbccddeeff0011223344556611.partial");
    std::fs::write(&live, b"x")?;
    let check = |app: &NemoApp| -> Result<crate::DoctorCheck, Box<dyn std::error::Error>> {
        app.doctor(false)
            .checks
            .into_iter()
            .find(|check| check.name == "crash_leftovers")
            .ok_or_else(|| "contrôle crash_leftovers absent".into())
    };
    // `initialize` ne balaie pas : seule la commande suivante le fait.
    let warning = check(&app)?;
    assert_eq!(warning.status, crate::CheckStatus::Warning);
    assert!(warning.detail.contains("1 reste(s)") && warning.detail.contains("8 o"));
    assert!(warning.detail.contains("`nemo doctor`"), "{}", warning.detail);
    assert!(stale.exists(), "le diagnostic ne retire rien");
    drop(app);

    let reopened = NemoApp::open(&vault_path)?;

    assert!(!stale.exists(), "le reste d'un processus mort est retiré à l'ouverture");
    assert!(live.exists(), "un fichier récent n'est jamais retiré");
    let report = check(&reopened)?;
    assert_eq!(report.status, crate::CheckStatus::Ok);
    assert!(report.detail.contains("1 reste(s)") && report.detail.contains("8 o"));
    Ok(())
}

#[cfg(unix)]
#[test]
fn doctor_flags_a_vault_readable_by_other_accounts_and_names_the_fix()
-> Result<(), Box<dyn std::error::Error>> {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir()?;
    let app = NemoApp::initialize(dir.path().join("vault"), None)?;
    let check = |app: &NemoApp| -> Result<crate::DoctorCheck, Box<dyn std::error::Error>> {
        app.doctor(false)
            .checks
            .into_iter()
            .find(|check| check.name == "vault_privacy")
            .ok_or_else(|| "contrôle vault_privacy absent".into())
    };
    assert_eq!(check(&app)?.status, crate::CheckStatus::Ok);

    let config = app.vault().root().join("nemo-vault.toml");
    std::fs::set_permissions(&config, std::fs::Permissions::from_mode(0o644))?;
    let warning = check(&app)?;
    assert_eq!(warning.status, crate::CheckStatus::Warning);
    assert!(warning.detail.contains("1 élément(s)"), "{}", warning.detail);
    assert!(warning.detail.contains("nemo-vault.toml (644)"), "{}", warning.detail);
    assert!(warning.detail.contains("`chmod -R go-rwx '"), "{}", warning.detail);
    assert_eq!(
        std::fs::metadata(&config)?.permissions().mode() & 0o777,
        0o644,
        "le diagnostic ne modifie rien"
    );
    Ok(())
}

#[test]
fn open_refuses_a_vault_whose_database_vanished_but_recreates_an_empty_vault()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let vault_path = dir.path().join("vault");
    drop(NemoApp::initialize(&vault_path, None)?);
    let database = vault_path.join(".nemo/state.sqlite3");

    // Initialisation interrompue avant la création de la base (aucun témoin) :
    // la base peut renaître.
    std::fs::remove_file(&database)?;
    std::fs::remove_file(vault_path.join(".nemo/database-created"))?;
    drop(NemoApp::open(&vault_path)?);
    assert!(database.is_file());

    // Une base créée puis perdue est un accident, même si le vault n'a ni fichier
    // ni dossier : les années et les cours n'existent que dans la base.
    {
        let app = NemoApp::open(&vault_path)?;
        let year = app.create_year("2026-2027", None, None, None)?;
        app.create_course("Analyse", Some(&year.label))?;
    }
    for empty in [false, true] {
        let _ = std::fs::remove_file(&database);
        if empty {
            std::fs::write(&database, b"")?;
        }
        assert!(NemoApp::open(&vault_path).is_err(), "vault avec année et cours accepté sans base");
        assert!(!database.exists() || std::fs::metadata(&database)?.len() == 0);
    }

    // Dès qu'un fichier existe, une base absente ou vide est un accident.
    std::fs::write(vault_path.join("academic-years/note.txt"), "contenu")?;
    for empty in [false, true] {
        let _ = std::fs::remove_file(&database);
        if empty {
            std::fs::write(&database, b"")?;
        }
        let error = NemoApp::open(&vault_path).err().ok_or("vault sans base accepté")?;
        let message = error.to_string();
        assert!(message.contains("nemo restore"), "{message}");
        assert_eq!(message.contains("` est vide alors"), empty, "{message}");
        assert_eq!(std::fs::metadata(&database).map(|metadata| metadata.len()).unwrap_or(0), 0);
    }
    Ok(())
}

#[test]
fn package_names_cannot_forge_report_lines() {
    assert_eq!(
        super::exchange::display_line("COURSE\u{1b}[41mBG\ninjected line"),
        "COURSE [41mBG injected line"
    );
    assert_eq!(super::exchange::display_line("Maths\t\r\n"), "Maths");
}

#[test]
fn non_latin_course_names_get_distinct_slugs() -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let app = NemoApp::initialize(dir.path().join("vault"), None)?;
    app.create_year("2030", None, None, None)?;
    let names = ["日本語", "中文", "Αλγεβρα", "C++", "C#", "///", "Aux"];
    let mut slugs = std::collections::BTreeSet::new();
    for name in names {
        let course = app.create_course(name, Some("2030"))?;
        assert!(course.slug.is_ascii(), "{}", course.slug);
        assert!(slugs.insert(course.slug.clone()), "slug en double : {}", course.slug);
        if name == "日本語" {
            assert_eq!(course.slug, format!("cours-{}", course.id.short_ref()));
        }
        if name == "Aux" {
            assert_eq!(course.slug, format!("aux-{}", course.id.short_ref()));
        }
    }
    // Le premier « C » garde son nom simplifié, le second reçoit la référence courte.
    let courses = app.list_courses(Some("2030"))?;
    assert!(courses.iter().any(|course| course.slug == "c"));
    // Renommer vers un nom déjà pris donne aussi un slug distinct, sans erreur SQLite.
    let other = app.create_course("Autre", Some("2030"))?;
    let renamed = app.rename_course(&other.id.short_ref(), "C")?;
    assert_eq!(renamed.slug, format!("c-{}", other.id.short_ref()));
    // Renommer sans changer le nom simplifié garde le slug.
    let kept = app.rename_course(&other.id.short_ref(), "C!")?;
    assert_eq!(kept.slug, renamed.slug);
    Ok(())
}

#[test]
fn course_slugs_are_bounded_for_the_folder_name() -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let app = NemoApp::initialize(dir.path().join("vault"), None)?;
    app.create_year("2030", None, None, None)?;
    let long = format!("{} fin", "mot ".repeat(40));
    let course = app.create_course(&long, Some("2030"))?;
    assert!(course.slug.len() <= 40, "{}", course.slug);
    assert!(!course.slug.ends_with('-'), "{}", course.slug);
    // Deux noms longs qui ne diffèrent qu'après la coupure restent distincts.
    let twin = app.create_course(&format!("{} autre fin", "mot ".repeat(40)), Some("2030"))?;
    assert_ne!(course.slug, twin.slug);
    Ok(())
}

#[test]
fn topics_with_the_same_simplified_slug_are_created_and_collisions_name_the_field()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let app = NemoApp::initialize(dir.path().join("vault"), None)?;
    app.create_year("2030", None, None, None)?;
    let course = app.create_course("Algèbre", Some("2030"))?;
    let reference = course.id.short_ref();
    let mut slugs = std::collections::BTreeSet::new();
    for name in ["Группа", "Кольцо", "Σ séries", "Ω séries", "Séries"] {
        let topic = app.create_topic(name, Some(&reference), None, Vec::new(), None)?;
        assert!(slugs.insert(topic.slug.clone()), "slug en double : {}", topic.slug);
        if name == "Кольцо" {
            assert_eq!(topic.slug, format!("notion-{}", topic.id.short_ref()));
        }
    }
    let error = app
        .create_topic("séries", Some(&reference), None, Vec::new(), None)
        .err()
        .map(|error| error.to_string())
        .unwrap_or_default();
    assert!(error.contains("le nom `séries`") && error.contains("de la notion `"), "{error}");
    let renamed = app.rename_topic("Кольцо", "Ψ séries", Some(&reference))?;
    assert_eq!(renamed.name, "Ψ séries");
    assert!(renamed.slug.starts_with("series-"), "{}", renamed.slug);
    Ok(())
}

#[test]
fn year_labels_differing_only_by_case_are_refused() -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let app = NemoApp::initialize(dir.path().join("vault"), None)?;
    app.create_year("Qq", None, None, None)?;
    let error = app.create_year("qq", None, None, None).err().map(|error| error.to_string());
    assert!(error.is_some_and(|error| error.contains("existe déjà")));
    assert_eq!(app.resolve_year("qq")?.label, "Qq");
    Ok(())
}

#[test]
fn a_course_name_already_taken_in_the_year_is_refused() -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let app = NemoApp::initialize(dir.path().join("vault"), None)?;
    app.create_year("2030", None, None, None)?;
    app.create_year("2031", None, None, None)?;
    app.create_course("Algèbre", Some("2030"))?;
    for name in ["Algèbre", "ALGÈBRE", " algèbre "] {
        let error = app
            .create_course(name, Some("2030"))
            .err()
            .map(|error| error.to_string())
            .unwrap_or_default();
        assert!(
            error.contains("nemo course list") && error.contains("nemo course rename"),
            "{error}"
        );
    }
    // Une autre année reste permise ; un nom qui se replie pareil (accents, ligatures,
    // formes de compatibilité, caractères invisibles) est refusé comme celui d'une notion.
    app.create_course("Algèbre", Some("2031"))?;
    for name in ["Algebre", "ALGEBRE", "Algè\u{200d}bre", "Ａlgèbre"] {
        assert!(app.create_course(name, Some("2030")).is_err(), "{name}");
    }
    app.create_course("Straße", Some("2030"))?;
    for name in ["Strasse", "STRASSE", "ſtrasse"] {
        assert!(app.create_course(name, Some("2030")).is_err(), "{name}");
    }
    app.create_course("Œuvre", Some("2030"))?;
    assert!(app.create_course("oeuvre", Some("2030")).is_err());
    app.create_course("Définition", Some("2030"))?;
    for name in ["Definition", "Deﬁnition", "Ｄéfinition"] {
        assert!(app.create_course(name, Some("2030")).is_err(), "{name}");
    }
    let other = app.create_course("Analyse", Some("2030"))?;
    assert!(app.rename_course(&other.id.short_ref(), "algèbre").is_err());
    // Renommer un cours vers son propre nom (autre casse) reste permis.
    app.rename_course(&other.id.short_ref(), "ANALYSE")?;
    Ok(())
}

#[test]
fn year_labels_giving_the_same_folder_are_refused_and_legacy_twins_get_distinct_folders()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let vault_path = dir.path().join("vault");
    let app = NemoApp::initialize(&vault_path, None)?;
    app.create_year("2025/2026", None, None, None)?;
    for label in ["2025-2026", "2025 2026", "2025/2026"] {
        let error = app.create_year(label, None, None, None).err().map(|error| error.to_string());
        assert!(error.is_some_and(|error| error.contains("même dossier")), "{label}");
    }
    // Deux libellés non latins ne donnent aucun dossier : ils restent acceptés, distincts.
    let first = app.create_year("日本語", None, None, None)?;
    let second = app.create_year("中文", None, None, None)?;
    assert_ne!(
        app.year_directory(&first.label, &first.id.short_ref()),
        app.year_directory(&second.label, &second.id.short_ref())
    );

    // Deux années héritées au même dossier : la plus ancienne le garde, l'autre reçoit sa référence.
    let older = app.create_year("2024/2025", None, None, None)?;
    let connection = rusqlite::Connection::open(vault_path.join(".nemo/state.sqlite3"))?;
    let newer_id = nemo_domain::YearId::new();
    connection.execute(
        "INSERT INTO academic_years(id,label,timezone,is_active,created_at) VALUES (?1,'2024-2025','UTC',0,?2)",
        rusqlite::params![
            newer_id.to_string(),
            (older.created_at + chrono::Duration::seconds(5)).to_rfc3339()
        ],
    )?;
    assert_eq!(app.year_directory(&older.label, &older.id.short_ref()), "2024-2025");
    assert_eq!(
        app.year_directory("2024-2025", &newer_id.short_ref()),
        format!("2024-2025-{}", newer_id.short_ref())
    );
    Ok(())
}

#[test]
fn the_exact_year_label_wins_among_legacy_labels_differing_by_case()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let vault_path = dir.path().join("vault");
    let app = NemoApp::initialize(&vault_path, None)?;
    let upper = app.create_year("Qq", None, None, None)?;
    let connection = rusqlite::Connection::open(vault_path.join(".nemo/state.sqlite3"))?;
    let lower_id = nemo_domain::YearId::new();
    connection.execute(
        "INSERT INTO academic_years(id,label,timezone,is_active,created_at) VALUES (?1,'qq','UTC',0,?2)",
        rusqlite::params![lower_id.to_string(), chrono::Utc::now().to_rfc3339()],
    )?;
    assert_eq!(app.resolve_year("Qq")?.id, upper.id);
    assert_eq!(app.resolve_year("qq")?.id, lower_id);
    let error = app.resolve_year("QQ").err().map(|error| error.to_string()).unwrap_or_default();
    assert!(
        error.contains(&upper.id.short_ref()) && error.contains(&lower_id.short_ref()),
        "{error}"
    );
    Ok(())
}

#[test]
fn topic_suggestions_with_the_same_simplified_slug_stay_distinct_topics()
-> Result<(), Box<dyn std::error::Error>> {
    use nemo_core::TopicRepository;
    let dir = tempfile::tempdir()?;
    let app = NemoApp::initialize(dir.path(), Some("Europe/Paris"))?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.id.to_string())?;
    let course = app.create_course("Langages", None)?;
    let session = app.create_session(
        &course.id.to_string(),
        NaiveDate::from_ymd_opt(2026, 11, 26),
        Some("Séance".to_owned()),
    )?;
    let reference = course.id.short_ref();
    app.create_topic("C++", Some(&reference), None, Vec::new(), None)?;
    let notes = dir.path().join("notes.txt");
    std::fs::write(&notes, "C++, C#, D++ et D#.")?;
    let ingested = app.ingest_add(
        &notes,
        "personal_note",
        Some(&course.id.to_string()),
        Some(&session.id.to_string()),
    )?;
    let evidence = vec![TopicSuggestionEvidence {
        resource_id: ingested.material.id.to_string(),
        session_id: Some(session.id.to_string()),
        page_number: Some(1),
        start_ms: None,
        end_ms: None,
        quote_or_excerpt: Some("C++, C#, D++ et D#.".to_owned()),
    }];
    let now = Utc::now().to_rfc3339();
    let labels = ["C#", "D++", "D#"];
    let suggestions = labels
        .iter()
        .map(|label| {
            TopicSuggestion::new(
                session.id,
                None,
                Some((*label).to_owned()),
                0.9,
                evidence.clone(),
                "Langage",
                "run-labels",
            )
        })
        .collect::<Result<Vec<_>, _>>()?;
    app.store.create_topic_suggestion_run(
        "run-labels",
        "mock",
        "model",
        "in.json",
        None,
        "valid",
        &now,
        &suggestions,
    )?;
    // Chemin unitaire : `C#` ne se rattache pas à `C++` (slug simplifié commun `c`).
    app.accept_topic_suggestion(&suggestions[0].id.to_string())?;
    // Chemin groupé : `D++` et `D#` partagent le slug `d`, calculé avant la création.
    app.start_topic_suggestion_review_iteration(Some(&session.id.to_string()), None)?;
    app.choose_all_review_iteration_items("accept")?;
    app.confirm_review_iteration()?;
    let topics = app.list_topics(Some(&reference))?;
    let mut names = topics.iter().map(|topic| topic.name.as_str()).collect::<Vec<_>>();
    names.sort_unstable();
    assert_eq!(names, ["C#", "C++", "D#", "D++"]);
    let slugs = topics.iter().map(|topic| topic.slug.as_str()).collect::<HashSet<_>>();
    assert_eq!(slugs.len(), 4);
    Ok(())
}

#[test]
fn name_references_ignore_case_accents_and_prefer_the_exact_name()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let app = NemoApp::initialize(dir.path().join("vault"), None)?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.id.short_ref())?;
    let economy = app.create_course("Économie", None)?;
    let algebra = app.create_course("Algèbre", None)?;
    assert_eq!(app.show_course("économie")?.id, economy.id);
    assert_eq!(app.show_course("ÉCONOMIE")?.id, economy.id);
    assert_eq!(app.show_course("ALGÈBRE")?.id, algebra.id);
    assert_eq!(app.show_course("algebre")?.id, algebra.id);

    // Un nom exact l'emporte sur le slug d'un autre cours. Un vault d'une version qui
    // laissait créer deux cours homonymes à l'accent près s'ouvre et se résout toujours :
    // le second est ici renommé directement dans la base.
    assert!(app.create_course("Algebre", None).is_err());
    let plain = app.create_course("Algebre bis", None)?;
    rusqlite::Connection::open(dir.path().join("vault/.nemo/state.sqlite3"))?
        .execute("UPDATE courses SET name='Algebre' WHERE id=?1", [plain.id.to_string()])?;
    assert_eq!(app.show_course("Algebre")?.id, plain.id);
    assert_eq!(app.show_course("algèbre")?.id, algebra.id);

    let session = app.create_session(&economy.id.short_ref(), None, Some("Éléments".to_owned()))?;
    assert_eq!(app.show_session("éléments")?.id, session.id);
    assert_eq!(app.show_session("ELEMENTS")?.id, session.id);

    let topic = app.create_topic(
        "Étude",
        Some(&economy.id.short_ref()),
        None,
        vec!["Équations".to_owned()],
        None,
    )?;
    assert_eq!(app.resolve_topic_for_course(economy.id, "étude")?.id, topic.id);
    assert_eq!(app.resolve_topic_for_course(economy.id, "equations")?.id, topic.id);
    // Un alias qui ne diffère que par les accents est refusé.
    assert!(
        app.create_topic(
            "Autre",
            Some(&economy.id.short_ref()),
            None,
            vec!["equations".to_owned()],
            None
        )
        .is_err()
    );
    Ok(())
}

#[test]
fn search_finds_decomposed_names_and_ligatures_and_rebuild_names_unreadable_originals()
-> Result<(), Box<dyn std::error::Error>> {
    use crate::{SearchInput, SearchKind};
    let dir = tempfile::tempdir()?;
    let app = NemoApp::initialize(dir.path().join("vault"), None)?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.id.short_ref())?;
    let course = app.create_course("Lettres", None)?;
    let decomposed = dir.path().join("e\u{301}le\u{301}phant.txt");
    std::fs::write(&decomposed, "Le cœur de l'œuvre. Straße. København. naïve façade")?;
    let outcome =
        app.ingest_add(&decomposed, "personal_note", Some(&course.id.short_ref()), None)?;
    let other = dir.path().join("notes.txt");
    std::fs::write(&other, "Texte ordinaire")?;
    let second = app.ingest_add(&other, "personal_note", Some(&course.id.short_ref()), None)?;

    let search = |query: &str, kind: SearchKind| {
        app.search(&SearchInput { query: query.to_owned(), kinds: vec![kind], page: 1, limit: 20 })
            .map(|results| results.total)
    };
    for query in ["éléphant", "elephant", "eleph", "e\u{301}le\u{301}phant"] {
        assert_eq!(search(query, SearchKind::Document)?, 1, "document : {query}");
    }
    for query in ["cœur", "coeur", "œuvre", "Straße", "strasse", "København", "kobenhavn", "naive"]
    {
        assert_eq!(search(query, SearchKind::Content)?, 1, "contenu : {query}");
    }

    // Un original manquant n'empêche ni l'indexation des autres ni le compte rendu.
    let path = app.vault().resolve_relative(&second.material.stored_path)?;
    std::fs::remove_file(&path)?;
    let report = app.rebuild_search_index_with_progress(&mut |_| {})?;
    assert_eq!(report.unindexed, vec!["notes.txt (original absent)".to_owned()]);
    assert_eq!(search("coeur", SearchKind::Content)?, 1);
    let _ = outcome;
    Ok(())
}

fn search_fixture_extraction(
    text: &str,
    input: &Path,
) -> Result<nemo_docs::ExtractionOutput, AppError> {
    Ok(nemo_docs::ExtractionOutput {
        source_path: input.display().to_string(),
        pages: vec![nemo_docs::ExtractedPage {
            page_number: 1,
            text: text.to_owned(),
            extraction_method: nemo_docs::ExtractionMethod::Native,
            blocks: vec![nemo_docs::ExtractedBlock {
                block_index: 1,
                origin: nemo_docs::ExtractionOrigin::Native,
                image_index: None,
                text: text.to_owned(),
                possible_overlap_with_native: false,
            }],
            ocr_attempted: false,
            duplicate_blocks_suppressed: 0,
        }],
        native_pages: 1,
        ocr_pages: 0,
        mixed_pages: 0,
        ocr_attempted_pages: 0,
        embedded_images_detected: 0,
        empty_pages: 0,
        total_pages: 0,
        selected_pages: None,
    })
}

#[test]
fn only_the_latest_extraction_of_a_resource_is_searchable_and_rebuild_keeps_it_so()
-> Result<(), Box<dyn std::error::Error>> {
    use crate::{SearchInput, SearchKind};
    let dir = tempfile::tempdir()?;
    let app = NemoApp::initialize(dir.path().join("vault"), None)?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.id.short_ref())?;
    let course = app.create_course("Documents", None)?;
    let source = dir.path().join("support.pdf");
    std::fs::write(&source, b"%PDF-1.7\nfixture PDF bytes\n")?;
    let imported =
        app.ingest_add(&source, "professor_material", Some(&course.id.short_ref()), None)?;
    let reference = imported.material.id.short_ref();
    let mut runs = Vec::new();
    for text in ["premiere version partielle", "deuxieme version complete"] {
        let outcome = app.extract_pdf_with(&reference, false, "fra", |input, _| {
            search_fixture_extraction(text, input)
        })?;
        runs.push(outcome.run.id.to_string());
    }
    let extraction_hits = |query: &str| -> Result<Vec<String>, Box<dyn std::error::Error>> {
        Ok(app
            .find(query, 20)?
            .into_iter()
            .filter(|hit| hit.target_type == "extraction")
            .map(|hit| hit.id)
            .collect())
    };
    assert!(extraction_hits("partielle")?.is_empty(), "le texte périmé ne doit plus être trouvé");
    assert_eq!(extraction_hits("complete")?, vec![runs[1].clone()]);

    // Un document orphelin (run disparu) ou périmé laissé par une version antérieure est purgé.
    app.search_repository.index_document("extraction", &runs[0], "Ancien", "texte perime")?;
    app.search_repository.index_document(
        "extraction",
        "run-inconnu",
        "Orphelin",
        "texte orphelin",
    )?;
    app.rebuild_search_index()?;
    assert!(extraction_hits("perime")?.is_empty());
    assert!(extraction_hits("orphelin")?.is_empty());
    assert_eq!(extraction_hits("complete")?, vec![runs[1].clone()]);
    let results = app.search(&SearchInput {
        query: "complete".to_owned(),
        kinds: vec![SearchKind::Content],
        page: 1,
        limit: 20,
    })?;
    assert_eq!(results.total, 1);

    // Retirée du catalogue, la ressource n'est plus trouvée par son texte.
    app.remove_material(&reference)?;
    assert!(extraction_hits("complete")?.is_empty());
    app.rebuild_search_index()?;
    assert!(extraction_hits("complete")?.is_empty());
    Ok(())
}

#[test]
fn text_import_warns_when_content_cannot_be_indexed_and_labels_are_not_searchable()
-> Result<(), Box<dyn std::error::Error>> {
    use crate::{SearchInput, SearchKind};
    let dir = tempfile::tempdir()?;
    let app = NemoApp::initialize(dir.path().join("vault"), None)?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.id.short_ref())?;
    let course = app.create_course("Lettres", None)?;
    let latin1 = dir.path().join("theoreme.txt");
    std::fs::write(&latin1, b"Le th\xe9or\xe8me de Pythagore")?;
    let imported = app.ingest_add(&latin1, "exercise", Some(&course.id.short_ref()), None)?;
    let warning = imported.text_index_warning.as_deref().ok_or("avertissement attendu")?;
    assert!(warning.contains("theoreme.txt") && warning.contains("UTF-8"), "{warning}");

    let utf8 = dir.path().join("notes.txt");
    std::fs::write(&utf8, "Le théorème de Thalès")?;
    let fine = app.ingest_add(&utf8, "exercise", Some(&course.id.short_ref()), None)?;
    assert!(fine.text_index_warning.is_none());

    let content = |query: &str| {
        app.search(&SearchInput {
            query: query.to_owned(),
            kinds: vec![SearchKind::Content],
            page: 1,
            limit: 20,
        })
        .map(|results| results.total)
    };
    assert_eq!(content("thales")?, 1);
    assert_eq!(content("pythagore")?, 0);
    // Les étiquettes internes (`exercise`, `text`) ne sont pas du contenu.
    assert_eq!(content("exercise")?, 0);
    assert_eq!(content("text")?, 0);

    let report = app.rebuild_search_index_with_progress(&mut |_| {})?;
    assert_eq!(report.text_not_indexed.len(), 1);
    assert!(report.text_not_indexed[0].contains("theoreme.txt"));
    Ok(())
}

#[test]
fn withholding_sensitive_original_can_be_restored_by_same_sha_reimport()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let app = NemoApp::initialize(dir.path().join("vault"), None)?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.id.short_ref())?;
    let course = app.create_course("Notes", None)?;
    let source = dir.path().join("confidentiel.txt");
    std::fs::write(&source, "Une information personnelle conservée dans les extraits.")?;
    let imported = app.ingest_add(&source, "personal_note", Some(&course.id.short_ref()), None)?;
    let other_course = app.create_course("Notes partagées", None)?;
    let duplicate =
        app.ingest_add(&source, "personal_note", Some(&other_course.id.short_ref()), None)?;
    let reference = imported.material.id.short_ref();
    app.set_material_sensitive(&reference, true)?;
    assert!(app.show_material(&duplicate.material.id.short_ref())?.sensitive);
    let later_course = app.create_course("Notes réimportées", None)?;
    let later_copy =
        app.ingest_add(&source, "personal_note", Some(&later_course.id.short_ref()), None)?;
    assert!(later_copy.material.sensitive);
    assert!(app.show_material(&later_copy.material.id.short_ref())?.sensitive);
    app.remove_material(&duplicate.material.id.short_ref())?;
    let withheld = app.withhold_material_original(&reference)?;
    assert!(withheld.sensitive && withheld.original_removed);
    let stored = app.vault().resolve_relative(&withheld.stored_path)?;
    assert!(!stored.exists());
    let duplicate_after = app
        .list_archived_materials(None, None)?
        .into_iter()
        .find(|material| material.id == duplicate.material.id)
        .ok_or("copie archivée absente")?;
    assert!(duplicate_after.original_removed && duplicate_after.sensitive);
    assert!(!app.vault().resolve_relative(&duplicate_after.stored_path)?.exists());
    let later_after = app.show_material(&later_copy.material.id.short_ref())?;
    assert!(later_after.original_removed && later_after.sensitive);
    let doctor = app.doctor(true);
    let originals_check = doctor
        .checks
        .iter()
        .find(|check| check.name == "material_originals")
        .ok_or("contrôle des originaux absent")?;
    assert!(matches!(originals_check.status, CheckStatus::Ok), "{originals_check:?}");
    assert!(originals_check.detail.contains("retiré"), "{}", originals_check.detail);
    let manifest_path = std::path::Path::new(&withheld.stored_path)
        .parent()
        .ok_or("dossier du document")?
        .join("metadata.json");
    let manifest: serde_json::Value =
        serde_json::from_slice(&std::fs::read(app.vault().resolve_relative(&manifest_path)?)?)?;
    assert_eq!(manifest["sensitive"].as_bool(), Some(true));
    assert_eq!(manifest["original_removed"].as_bool(), Some(true));
    let restored = app.ingest_add(&source, "personal_note", Some(&course.id.short_ref()), None)?;
    assert_eq!(restored.material.id, imported.material.id);
    assert!(restored.material.sensitive);
    assert!(!restored.material.original_removed);
    assert!(stored.is_file());
    let manifest: serde_json::Value =
        serde_json::from_slice(&std::fs::read(app.vault().resolve_relative(&manifest_path)?)?)?;
    assert_eq!(manifest["original_removed"].as_bool(), Some(false));
    Ok(())
}

#[test]
fn privacy_changes_cannot_race_with_readers_or_audio_writers()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let app = NemoApp::initialize(directory.path().join("vault"), None)?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Audio", None)?;
    let source = directory.path().join("lecture.m4a");
    std::fs::write(&source, b"\0\0\0\x18ftypM4A \\x00 original")?;
    let material =
        app.ingest_add(&source, "professor_lecture", Some(&course.id.short_ref()), None)?;
    let reference = material.material.id.short_ref();

    let reader = crate::privacy_lock::shared(app.vault())?.ok_or("verrou partagé absent")?;
    let refused_mark = app.set_material_sensitive(&reference, true);
    assert!(
        refused_mark.is_err_and(|error| error.to_string().contains("opération sur le contenu"))
    );
    drop(reader);

    app.set_material_sensitive(&reference, true)?;
    let writer = crate::privacy_lock::shared(app.vault())?.ok_or("verrou writer absent")?;
    let refused_withhold = app.withhold_material_original(&reference);
    assert!(
        refused_withhold.is_err_and(|error| error.to_string().contains("opération sur le contenu"))
    );
    assert!(app.vault().resolve_relative(&material.material.stored_path)?.is_file());
    drop(writer);
    Ok(())
}

#[test]
fn search_rejects_long_terms_for_every_type_and_counts_distinct_terms_only()
-> Result<(), Box<dyn std::error::Error>> {
    use crate::{SearchInput, SearchKind};
    let dir = tempfile::tempdir()?;
    let app = NemoApp::initialize(dir.path().join("vault"), None)?;
    let search = |query: &str, kinds: Vec<SearchKind>| {
        app.search(&SearchInput { query: query.to_owned(), kinds, page: 1, limit: 20 })
    };
    let long = "a".repeat(100);
    assert!(search(&long, vec![SearchKind::Course]).is_err());
    assert!(search(&long, Vec::new()).is_err());
    assert!(search(&"ab cd ".repeat(18), vec![SearchKind::Course]).is_ok());
    Ok(())
}

#[test]
fn search_marks_archived_sessions() -> Result<(), Box<dyn std::error::Error>> {
    use crate::{SearchInput, SearchKind};
    let dir = tempfile::tempdir()?;
    let app = NemoApp::initialize(dir.path().join("vault"), None)?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.id.short_ref())?;
    let course = app.create_course("Chimie", None)?;
    let session = app.create_session(&course.id.short_ref(), None, Some("Acides".to_owned()))?;
    app.archive_session(&session.id.short_ref())?;
    let results = app.search(&SearchInput {
        query: "acides".to_owned(),
        kinds: vec![SearchKind::Session],
        page: 1,
        limit: 20,
    })?;
    assert_eq!(results.items.first().and_then(|item| item.status.as_deref()), Some("archived"));
    Ok(())
}

#[test]
fn year_folders_fold_accents_and_reuse_a_folder_made_before_the_fold()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let app = NemoApp::initialize(dir.path().join("vault"), None)?;
    let year = app.create_year("Année", None, None, None)?;
    assert_eq!(app.year_directory(&year.label, &year.id.short_ref()), "annee");
    // Deux libellés sans rapport ne se confondent plus faute de lettre ASCII.
    app.create_year("Étudiant 1", None, None, None)?;
    app.create_year("Tudiant 1", None, None, None)?;
    app.create_year("Été", None, None, None)?;
    app.create_year("Ôté", None, None, None)?;
    // Le même nom pour la résolution est refusé comme doublon.
    for label in ["Annee", "ANNÉE", "Ａnnée"] {
        assert!(app.create_year(label, None, None, None).is_err(), "{label}");
    }
    // Un vault d'une version sans repli des accents : le dossier `ann-e` existe déjà.
    let root = app.vault().root().to_path_buf();
    std::fs::create_dir_all(root.join("academic-years/ann-e"))?;
    assert_eq!(app.year_directory(&year.label, &year.id.short_ref()), "ann-e");
    Ok(())
}

#[test]
fn a_newer_year_never_takes_the_legacy_folder_of_an_older_year()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let app = NemoApp::initialize(dir.path().join("vault"), None)?;
    let old = app.create_year("Année", None, None, None)?;
    let root = app.vault().root().to_path_buf();
    std::fs::create_dir_all(root.join("academic-years/ann-e"))?;
    let newer = app.create_year("Ann-e", None, None, None)?;
    assert_eq!(app.year_directory(&old.label, &old.id.short_ref()), "ann-e");
    let other = app.year_directory(&newer.label, &newer.id.short_ref());
    assert_ne!(other, "ann-e");
    assert_ne!(other, "annee");
    Ok(())
}

/// Le `nemo-vault.toml` écrit à l'initialisation respecte le schéma publié `vault.schema.json`.
#[test]
fn the_vault_configuration_follows_the_published_schema() -> Result<(), Box<dyn std::error::Error>>
{
    let dir = tempfile::tempdir()?;
    let root = dir.path().join("vault");
    NemoApp::initialize(root.clone(), None)?;
    let text = std::fs::read_to_string(root.join("nemo-vault.toml"))?;
    // Fichier plat `clé = valeur` : chaînes entre guillemets ou entiers.
    let mut config = serde_json::Map::new();
    for line in
        text.lines().map(str::trim).filter(|line| !line.is_empty() && !line.starts_with('#'))
    {
        let (key, value) = line.split_once('=').ok_or("ligne sans `=`")?;
        let value = value.trim();
        let parsed = match value.strip_prefix('"').and_then(|rest| rest.strip_suffix('"')) {
            Some(text) => serde_json::Value::String(text.to_owned()),
            None => serde_json::Value::from(value.parse::<u64>()?),
        };
        config.insert(key.trim().to_owned(), parsed);
    }
    assert!(config.len() >= 4, "{text}");
    assert_follows_schema(
        include_str!("../../../../schemas/vault.schema.json"),
        &serde_json::Value::Object(config),
    )
}
