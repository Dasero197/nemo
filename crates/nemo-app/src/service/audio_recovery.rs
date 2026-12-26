// Internal helpers for the service layer.
use super::*;
use nemo_core::SegmentDisposition;

#[cfg(any(all(unix, not(target_os = "linux")), windows))]
use std::process::Command;

pub(super) fn find_matching_audio_capture_run<'a>(
    manifest: &AudioCaptureManifest,
    details: &'a ProcessingJobDetails,
) -> Option<&'a ProcessingRun> {
    if details.job.id.to_string() != manifest.job_id
        || details.job.job_type != ProcessingJobType::AudioCapture
        || details.job.target.target_type() != "session"
        || details.job.target.target_id() != manifest.session_id
    {
        return None;
    }
    details.runs.iter().find(|run| {
        run.id.to_string() == manifest.run_id
            && run.job_id == details.job.id
            && run.engine == "cpal"
            && run.input_manifest_path == manifest.manifest_path
    })
}

pub(super) fn safe_regular_file_exists(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .is_ok_and(|metadata| metadata.is_file() && !metadata.file_type().is_symlink())
}

pub(super) fn capture_process_is_running_nemo(process_id: u32) -> bool {
    if process_id == 0 {
        return false;
    }
    #[cfg(target_os = "linux")]
    {
        let command_path = format!("/proc/{process_id}/cmdline");
        let Ok(command_line) = fs::read(command_path) else {
            return false;
        };
        let executable = command_line.split(|byte| *byte == 0).next().unwrap_or_default();
        let executable = String::from_utf8_lossy(executable);
        Path::new(executable.as_ref())
            .file_name()
            .is_some_and(|name| name.to_string_lossy() == "nemo")
    }
    #[cfg(all(unix, not(target_os = "linux")))]
    {
        // `kill -0` vérifie l'existence du PID sans envoyer de signal.
        Command::new("/bin/kill")
            .arg("-0")
            .arg(process_id.to_string())
            .status()
            .is_ok_and(|status| status.success())
    }
    #[cfg(windows)]
    {
        let filter = format!("PID eq {process_id}");
        let Ok(output) =
            Command::new("tasklist").args(["/FI", filter.as_str(), "/FO", "CSV", "/NH"]).output()
        else {
            // En cas d'impossibilité de vérifier, bloquer par prudence la récupération.
            return true;
        };
        let expected_pid = process_id.to_string();
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .any(|line| line.split(',').any(|field| field.trim().trim_matches('"') == expected_pid))
    }
    #[cfg(not(any(unix, windows)))]
    {
        // Ne jamais récupérer un fichier tant que la vivacité du créateur est inconnue.
        true
    }
}

/// Lit le dernier checkpoint durable d'un WAV PCM16. Un partiel peut contenir
/// une queue non checkpointée après la longueur annoncée dans son en-tête.
pub(super) fn inspect_recovery_pcm16_wav(
    path: &Path,
    allow_uncheckpointed_tail: bool,
) -> Result<RecoveryWavInfo, AppError> {
    let metadata = fs::symlink_metadata(path).map_err(|error| CoreError::External {
        component: "audio-capture-recovery",
        operation: "inspect_wav_metadata",
        message: error.to_string(),
    })?;
    if !metadata.is_file() || metadata.file_type().is_symlink() {
        return Err(CoreError::Conflict(
            "l'artefact de capture n'est pas un fichier régulier".to_owned(),
        )
        .into());
    }
    let mut file = fs::File::open(path).map_err(|error| CoreError::External {
        component: "audio-capture-recovery",
        operation: "open_wav",
        message: error.to_string(),
    })?;
    let mut header = [0_u8; 44];
    file.read_exact(&mut header)
        .map_err(|error| CoreError::Conflict(format!("en-tête WAV incomplet : {error}")))?;
    let file_size = metadata.len();
    let channels = u16::from_le_bytes([header[22], header[23]]);
    let sample_rate_hz = u32::from_le_bytes([header[24], header[25], header[26], header[27]]);
    let block_align = u16::from_le_bytes([header[32], header[33]]);
    let data_size = u32::from_le_bytes([header[40], header[41], header[42], header[43]]);
    let checkpoint_size = 44_u64.saturating_add(u64::from(data_size));
    let expected_block_align = channels.saturating_mul(2);
    let header_valid = &header[0..4] == b"RIFF"
        && &header[8..12] == b"WAVE"
        && &header[12..16] == b"fmt "
        && u32::from_le_bytes([header[16], header[17], header[18], header[19]]) == 16
        && u16::from_le_bytes([header[20], header[21]]) == 1
        && channels > 0
        && channels <= 64
        && sample_rate_hz > 0
        && u32::from_le_bytes([header[28], header[29], header[30], header[31]])
            == sample_rate_hz.saturating_mul(u32::from(channels)).saturating_mul(2)
        && block_align == expected_block_align
        && u16::from_le_bytes([header[34], header[35]]) == 16
        && &header[36..40] == b"data"
        && u64::from(u32::from_le_bytes([header[4], header[5], header[6], header[7]])) + 8
            == checkpoint_size
        && data_size > 0
        && data_size % u32::from(expected_block_align) == 0
        && file_size >= checkpoint_size
        && (allow_uncheckpointed_tail || file_size == checkpoint_size);
    if !header_valid {
        return Err(CoreError::Conflict(
            "le WAV n'est pas un PCM16 cohérent au dernier checkpoint".to_owned(),
        )
        .into());
    }
    let frames = u64::from(data_size) / u64::from(expected_block_align);
    Ok(RecoveryWavInfo { sample_rate_hz, channels, frames, checkpoint_size })
}

pub(super) fn validate_pcm_capture_wav(
    path: &Path,
    result: &AudioCaptureResult,
) -> Result<(), AppError> {
    let mut file = fs::File::open(path).map_err(|error| CoreError::External {
        component: "audio-capture",
        operation: "open_finalized_wav",
        message: error.to_string(),
    })?;
    let mut header = [0_u8; 44];
    file.read_exact(&mut header).map_err(|error| {
        CoreError::Conflict(format!("en-tête WAV de capture incomplet : {error}"))
    })?;
    let file_size = file
        .metadata()
        .map_err(|error| CoreError::External {
            component: "audio-capture",
            operation: "inspect_finalized_wav",
            message: error.to_string(),
        })?
        .len();
    let data_size = u32::from_le_bytes([header[40], header[41], header[42], header[43]]);
    let expected_data_size = result
        .frames_written
        .checked_mul(u64::from(result.channels))
        .and_then(|samples| samples.checked_mul(2))
        .ok_or_else(|| CoreError::Conflict("taille WAV de capture hors limites".to_owned()))?;
    let is_pcm16_wav = &header[0..4] == b"RIFF"
        && &header[8..12] == b"WAVE"
        && &header[12..16] == b"fmt "
        && u32::from_le_bytes([header[16], header[17], header[18], header[19]]) == 16
        && u16::from_le_bytes([header[20], header[21]]) == 1
        && u16::from_le_bytes([header[22], header[23]]) == result.channels
        && u32::from_le_bytes([header[24], header[25], header[26], header[27]])
            == result.sample_rate_hz
        && u16::from_le_bytes([header[34], header[35]]) == 16
        && &header[36..40] == b"data";
    let sizes_match = u64::from(data_size) == expected_data_size
        && file_size == 44_u64.saturating_add(u64::from(data_size))
        && u64::from(u32::from_le_bytes([header[4], header[5], header[6], header[7]]))
            == file_size.saturating_sub(8);
    if !is_pcm16_wav || !sizes_match || result.channels == 0 || result.sample_rate_hz == 0 {
        return Err(CoreError::Conflict(
            "le WAV finalisé ne correspond pas au contrat PCM16 ou au nombre de frames déclaré"
                .to_owned(),
        )
        .into());
    }
    Ok(())
}

/// Mesure la couverture temporelle cumulée des segments retenus.
/// Les intervalles qui se chevauchent sont fusionnés pour ne pas compter deux
/// fois une même portion audio. Cette mesure ne prétend pas évaluer la parole
/// réellement présente dans les zones sans segment.
pub(super) fn build_transcription_recovery_report(
    transcription: &TranscriptionOutput,
    source_json_truncated: bool,
    discarded_terminal_segment_index: Option<usize>,
    audio_duration_ms: u64,
) -> TranscriptionRecoveryReport {
    let mut intervals = transcription
        .segments
        .iter()
        .filter_map(|segment| {
            let start_ms = segment.start_ms;
            let end_ms = segment.end_ms.min(audio_duration_ms);
            (start_ms < end_ms && start_ms < audio_duration_ms).then_some((start_ms, end_ms))
        })
        .collect::<Vec<_>>();
    intervals.sort_unstable_by_key(|(start_ms, end_ms)| (*start_ms, *end_ms));

    let mut covered_timeline_ms = 0_u64;
    let mut current_interval: Option<(u64, u64)> = None;
    for (start_ms, end_ms) in intervals {
        match current_interval {
            Some((current_start, current_end)) if start_ms <= current_end => {
                current_interval = Some((current_start, current_end.max(end_ms)));
            }
            Some((current_start, current_end)) => {
                covered_timeline_ms =
                    covered_timeline_ms.saturating_add(current_end.saturating_sub(current_start));
                current_interval = Some((start_ms, end_ms));
            }
            None => current_interval = Some((start_ms, end_ms)),
        }
    }
    if let Some((start_ms, end_ms)) = current_interval {
        covered_timeline_ms = covered_timeline_ms.saturating_add(end_ms.saturating_sub(start_ms));
    }

    let latest_segment_end_ms = transcription
        .segments
        .iter()
        .filter(|segment| segment.start_ms < audio_duration_ms)
        .map(|segment| segment.end_ms.min(audio_duration_ms))
        .max();
    let covered_timeline_percent = if audio_duration_ms == 0 {
        0.0
    } else {
        (covered_timeline_ms as f64 / audio_duration_ms as f64 * 100.0).clamp(0.0, 100.0)
    };

    TranscriptionRecoveryReport {
        source_json_truncated,
        discarded_terminal_segment_index,
        retained_segment_count: transcription.segments.len(),
        audio_duration_ms,
        latest_segment_end_ms,
        covered_timeline_ms,
        covered_timeline_percent,
    }
}

/// Applique les seules corrections temporelles déterministes que Nemo peut garantir.
/// Un dépassement d'une milliseconde au plus est traité comme un arrondi de borne ;
/// tout dépassement plus important est isolé en quarantaine au lieu d'être tronqué.
/// Chaque segment garde l'index source que l'analyse du JSON brut lui a donné.
pub(super) fn apply_transcription_audio_bounds(
    parsed: &mut nemo_asr::ParsedTranscription,
    audio_duration_ms: u64,
) -> Vec<TranscriptionAutomaticRepair> {
    const MAX_ROUNDING_OVERSHOOT_MS: u64 = 1;

    let isolated = |code: &str,
                    source_index: usize,
                    segment: &TranscriptionSegment,
                    message: String| TranscriptionDiagnostic {
        code: code.to_owned(),
        source_segment_index: source_index,
        source_segment_end_index: None,
        start_ms: Some(segment.start_ms),
        end_ms: Some(segment.end_ms),
        text: Some(segment.text.clone()),
        message,
        disposition: Some(nemo_core::SegmentDisposition::Isolated),
    };
    let mut keep = vec![true; parsed.output.segments.len()];
    let mut diagnostics = Vec::new();
    let mut repairs = Vec::new();
    for index in 0..parsed.output.segments.len() {
        let source_index = parsed.source_index(index);
        let segment = &mut parsed.output.segments[index];
        if segment.start_ms >= audio_duration_ms {
            diagnostics.push(isolated(
                "segment_starts_after_audio_end",
                source_index,
                segment,
                format!(
                    "le segment commence à {} ms, après la fin de l'audio à {} ms ; segment isolé en quarantaine",
                    segment.start_ms, audio_duration_ms
                ),
            ));
            keep[index] = false;
            continue;
        }

        if segment.end_ms > audio_duration_ms {
            let overshoot_ms = segment.end_ms.saturating_sub(audio_duration_ms);
            if overshoot_ms <= MAX_ROUNDING_OVERSHOOT_MS {
                let original_end_ms = segment.end_ms;
                segment.end_ms = audio_duration_ms;
                repairs.push(TranscriptionAutomaticRepair {
                    source_segment_index: source_index,
                    field: "end_ms".to_owned(),
                    original_value_ms: original_end_ms,
                    repaired_value_ms: audio_duration_ms,
                    reason: "dépassement d'une milliseconde au plus, compatible avec un arrondi de borne audio".to_owned(),
                });
            } else {
                diagnostics.push(isolated(
                    "timestamp_out_of_audio_range",
                    source_index,
                    segment,
                    format!(
                        "la fin du segment dépasse la durée audio de {overshoot_ms} ms ; dépassement trop important pour une correction automatique"
                    ),
                ));
                keep[index] = false;
                continue;
            }
        }
        if segment.start_ms >= segment.end_ms {
            diagnostics.push(isolated(
                "empty_after_audio_bound_repair",
                source_index,
                segment,
                "le segment ne conserve plus de durée positive après bornage ; segment isolé en quarantaine".to_owned(),
            ));
            keep[index] = false;
        }
    }
    parsed.retain_segments(&keep);
    parsed.output.diagnostics.extend(diagnostics);
    repairs
}

/// Version du document de quarantaine écrit par Nemo.
///
/// - v1 : `decision` vaut `discard` ou `null`, et `null` réintègre la correction.
/// - v2 : `decision` vaut `reintegrate`, `discard` ou `null` ; `null` signifie
///   « en attente de décision » et l'entrée reste en quarantaine. Une entrée
///   en attente porte la proposition du détecteur (`proposal`), en lecture
///   seule.
pub(crate) const TRANSCRIPTION_QUARANTINE_SCHEMA_VERSION: u64 = 2;

/// Construit l'artefact de quarantaine à partir des diagnostics et des objets ASR
/// d'origine lorsqu'ils sont encore disponibles dans le JSON source.
pub(super) fn build_transcription_quarantine_artifact(
    raw_bytes: &[u8],
    transcription: &TranscriptionOutput,
    source_raw_output_path: &str,
    source_raw_output_sha256: &str,
    audio_duration_ms: u64,
) -> Option<serde_json::Value> {
    if transcription.diagnostics.is_empty() {
        return None;
    }

    // Le texte d'origine est relu après la même réparation Unicode que
    // l'analyse : sans elle, un JSON à octet UTF-8 coupé ou à substitut isolé
    // ne donnerait aucun texte source aux entrées de quarantaine.
    let repaired_bytes = nemo_asr::sanitize_whisper_json_bytes(raw_bytes);
    let parsed_source =
        serde_json::from_slice::<serde_json::Value>(&repaired_bytes).ok().or_else(|| {
            let (recovered, _) = recover_truncated_whisper_json_prefix(&repaired_bytes)?;
            serde_json::from_slice::<serde_json::Value>(&recovered).ok()
        });
    let source_segments = parsed_source
        .as_ref()
        .and_then(|document| document.get("transcription"))
        .and_then(serde_json::Value::as_array);

    let mut entries: Vec<serde_json::Value> = Vec::new();
    let mut global_issues = Vec::new();
    for diagnostic in &transcription.diagnostics {
        if diagnostic.source_segment_index == 0 {
            global_issues.push(serde_json::to_value(diagnostic).ok()?);
            continue;
        }
        let disposition = diagnostic.disposition;
        // Un défaut probable laissé dans le transcript n'a pas d'entrée : le
        // réintégrer dupliquerait un segment conservé.
        if disposition == Some(SegmentDisposition::Flagged) {
            continue;
        }
        let source_index = diagnostic.source_segment_index;
        let original = source_segments
            .and_then(|segments| segments.get(source_index.saturating_sub(1)))
            .cloned();
        let offset = |key: &str| {
            original
                .as_ref()
                .and_then(|original| original.get("offsets"))
                .and_then(|offsets| offsets.get(key))
                .and_then(serde_json::Value::as_u64)
        };
        let raw_text = original
            .as_ref()
            .and_then(|original| original.get("text"))
            .and_then(|text| text.as_str());
        let issue = serde_json::to_value(diagnostic).ok()?;

        if let Some(SegmentDisposition::TrimmedRepetition { start_char, end_char }) = disposition {
            // Les répétitions retirées d'un segment conservé : leur texte est
            // relu dans le JSON brut à leurs positions, jamais dans le
            // diagnostic. Réintégrées, elles suivent le texte gardé, au même
            // horodatage.
            let repetition = 1 + entries
                .iter()
                .filter(|entry| {
                    entry.get("source_segment_index").and_then(serde_json::Value::as_u64)
                        == u64::try_from(source_index).ok()
                        && entry.get("repetition").is_some()
                })
                .count();
            let removed_text = raw_text.and_then(|text| {
                let characters = text.trim().chars().collect::<Vec<_>>();
                let removed = characters.get(start_char..end_char)?.iter().collect::<String>();
                Some(removed.trim().to_owned()).filter(|removed| !removed.is_empty())
            });
            let correction = removed_text.map(|text| {
                serde_json::json!({
                    "start_ms": offset("from"),
                    "end_ms": offset("to"),
                    "text": text,
                    "speaker_label": null,
                    "confidence": null,
                })
            });
            entries.push(serde_json::json!({
                "quarantine_id": format!("source-segment-{source_index}-repetition-{repetition}"),
                "source_segment_index": source_index,
                "repetition": repetition,
                "original": original,
                "issues": [issue],
                "status": "pending",
                "correction": correction,
                "decision": "discard",
            }));
            continue;
        }

        // Ne jamais reconstruire un segment source à partir des champs du diagnostic :
        // lorsque l'objet brut manque, la quarantaine indique explicitement cette absence.
        // Le texte proposé est celui de l'objet brut, sans ses espaces de bord,
        // comme le texte de chaque segment analysé.
        let correction = original.as_ref().map(|_| {
            serde_json::json!({
                "start_ms": offset("from"),
                "end_ms": offset("to"),
                "text": raw_text.map(str::trim),
                "speaker_label": null,
                "confidence": null,
            })
        });
        let existing_index = entries.iter().position(|entry| {
            entry.get("source_segment_index").and_then(serde_json::Value::as_u64)
                == u64::try_from(source_index).ok()
                && entry.get("repetition").is_none()
        });
        // Décision proposée selon le sort du segment :
        // - incohérent en lui-même : `reintegrate`, la correction le fera revenir ;
        // - défaut avéré, déjà retiré : `discard` ;
        // - défaut probable, déjà retiré : aucune (`null`), il attend la
        //   décision de l'utilisateur, avec la proposition du détecteur.
        let (decision, proposal) = match disposition {
            Some(SegmentDisposition::RemovedArtifact) => (serde_json::json!("discard"), None),
            Some(SegmentDisposition::RemovedPendingReview) => (
                serde_json::Value::Null,
                Some(serde_json::json!({"action": "discard", "detector": diagnostic.code})),
            ),
            _ => (serde_json::json!("reintegrate"), None),
        };
        if let Some(existing_index) = existing_index {
            // Un même segment signalé deux fois : le retrait l'emporte sur
            // l'isolement, et un défaut avéré sur un défaut probable.
            let entry = entries.get_mut(existing_index)?.as_object_mut()?;
            entry.get_mut("issues")?.as_array_mut()?.push(issue);
            let current = entry.get("decision").cloned().unwrap_or(serde_json::Value::Null);
            let stronger = match (current.as_str(), decision.as_str()) {
                (_, Some("discard")) => current.as_str() != Some("discard"),
                (Some("reintegrate"), None) => true,
                _ => false,
            };
            if stronger {
                entry.insert("decision".to_owned(), decision);
                match proposal {
                    Some(proposal) => entry.insert("proposal".to_owned(), proposal),
                    None => entry.remove("proposal"),
                };
            }
        } else {
            let mut entry = serde_json::json!({
                "quarantine_id": format!("source-segment-{source_index}"),
                "source_segment_index": source_index,
                "original": original,
                "issues": [issue],
                "status": "pending",
                "correction": correction,
                "decision": decision,
            });
            if let Some(proposal) = proposal {
                entry.as_object_mut()?.insert("proposal".to_owned(), proposal);
            }
            entries.push(entry);
        }
    }
    // Dans l'ordre du JSON brut ; les répétitions suivent leur segment.
    entries.sort_by_key(|entry| {
        (
            entry.get("source_segment_index").and_then(serde_json::Value::as_u64),
            entry.get("repetition").and_then(serde_json::Value::as_u64),
        )
    });

    Some(serde_json::json!({
        "schema_version": TRANSCRIPTION_QUARANTINE_SCHEMA_VERSION,
        "artifact_kind": "transcription_quarantine",
        "source_raw_output_path": source_raw_output_path,
        "source_raw_output_sha256": source_raw_output_sha256,
        "audio_duration_ms": audio_duration_ms,
        "status": "pending_review",
        "entries": entries,
        "global_issues": global_issues,
    }))
}

/// Parse une sortie ASR complète ou récupère uniquement son préfixe structurellement sûr.
///
/// La politique de récupération appartient à `nemo-app` : les adaptateurs ASR ne font
/// qu'écrire leur sortie. Pour un JSON tronqué, le dernier objet de segment incomplet
/// est abandonné ; seules les fermetures `]}` requises par le schéma sont ajoutées.
/// L'analyse est structurelle ; le nettoyage est une passe à part.
pub(super) fn parse_asr_output_for_recovery(
    bytes: &[u8],
) -> nemo_core::CoreResult<(nemo_asr::ParsedTranscription, bool, Option<usize>)> {
    match nemo_asr::parse_whisper_json(bytes) {
        Ok(parsed) => Ok((parsed, false, None)),
        Err(original_error) => {
            let Some((recovered_bytes, discarded_segment_index)) =
                recover_truncated_whisper_json_prefix(bytes)
            else {
                return Err(original_error);
            };
            let mut parsed = nemo_asr::parse_whisper_json(&recovered_bytes)?;
            parsed.output.diagnostics.push(TranscriptionDiagnostic {
                code: if discarded_segment_index.is_some() {
                    "truncated_final_segment_discarded".to_owned()
                } else {
                    "truncated_json_containers_closed".to_owned()
                },
                // Le dernier objet tronqué est volontairement abandonné : il ne
                // constitue pas un bloc complet à éditer en quarantaine.
                source_segment_index: discarded_segment_index.unwrap_or(0),
                source_segment_end_index: None,
                start_ms: None,
                end_ms: None,
                text: None,
                message: match discarded_segment_index {
                    Some(index) => format!(
                        "JSON ASR tronqué : le bloc terminal du segment {index} était incomplet et a été écarté. Les objets précédents étaient complets ; seules les fermetures du tableau et de l'objet racine ont été ajoutées."
                    ),
                    None => "JSON ASR tronqué après les segments complets : seules les fermetures de conteneurs manquantes ont été ajoutées.".to_owned(),
                },
                disposition: discarded_segment_index
                    .map(|_| nemo_core::SegmentDisposition::Isolated),
            });
            Ok((parsed, true, discarded_segment_index))
        }
    }
}

/// Contexte de nettoyage tel qu'un run ASR l'a consigné : la récupération
/// applique la passe avec ce que le modèle avait réellement reçu.
pub(super) struct RecordedCleanupContext {
    requested_language: Option<String>,
    prompt: Option<(String, nemo_core::PromptDelivery)>,
    lexicon_terms: Vec<String>,
    initial_prompt: Option<String>,
}

impl RecordedCleanupContext {
    /// Lit les options d'un run ASR. Un run antérieur au relevé de
    /// `prompt_delivery` suit la règle figée de son époque pour le texte
    /// soumis ; sa portée suit le moteur et ses options.
    pub(super) fn from_run_options(options: &serde_json::Value) -> Self {
        let text = |key: &str| options.get(key).and_then(serde_json::Value::as_str);
        let engine_options = options.get("engine_options").unwrap_or(&serde_json::Value::Null);
        let engine =
            text("engine_id").and_then(|value| value.parse::<nemo_core::AsrEngineId>().ok());
        let prompt = match options.get("prompt_delivery") {
            Some(recorded) => serde_json::from_value::<nemo_core::PromptDelivery>(recorded.clone())
                .ok()
                .zip(text("submitted_prompt"))
                .map(|(delivery, submitted)| (submitted.to_owned(), delivery)),
            None => engine.and_then(|engine| {
                let submitted = nemo_asr::legacy_submitted_prompt_v1(
                    engine,
                    engine_options,
                    text("effective_prompt"),
                )?;
                let delivery = nemo_asr::prompt_delivery(engine, engine_options, Some(submitted));
                Some((submitted.to_owned(), delivery))
            }),
        }
        .filter(|(_, delivery)| *delivery != nemo_core::PromptDelivery::NotSent);
        Self {
            requested_language: text("language")
                .filter(|language| *language != "auto")
                .map(str::to_owned),
            prompt,
            lexicon_terms: options
                .get("lexicon_terms")
                .and_then(serde_json::Value::as_array)
                .map(|terms| {
                    terms.iter().filter_map(serde_json::Value::as_str).map(str::to_owned).collect()
                })
                .unwrap_or_default(),
            initial_prompt: text("initial_prompt").map(str::to_owned),
        }
    }

    pub(super) fn context(&self) -> nemo_asr::transcript_cleanup::CleanupContext<'_> {
        nemo_asr::transcript_cleanup::CleanupContext {
            requested_language: self.requested_language.as_deref(),
            prompt: self.prompt.as_ref().map(|(text, delivery)| {
                nemo_asr::transcript_cleanup::CleanupPrompt { text, delivery: *delivery }
            }),
            lexicon_terms: &self.lexicon_terms,
            initial_prompt: self.initial_prompt.as_deref(),
        }
    }
}

/// Produit un préfixe JSON récupérable sans fabriquer de contenu de segment.
///
/// Le schéma Whisper place `transcription` dans l'objet racine. Les métadonnées
/// antérieures à ce tableau sont conservées à l'identique. On ne récupère que des
/// objets complets et individuellement parsables. Toute donnée suffixe ambiguë est
/// rejetée plutôt que corrigée par supposition.
fn recover_truncated_whisper_json_prefix(bytes: &[u8]) -> Option<(Vec<u8>, Option<usize>)> {
    // Le parseur complet sait déjà traiter certains octets/échappements Unicode
    // particuliers. Pour un préfixe tronqué, rester strict évite de modifier du texte.
    std::str::from_utf8(bytes).ok()?;
    let mut cursor = skip_json_whitespace(bytes, 0);
    if bytes.get(cursor) != Some(&b'{') {
        return None;
    }
    cursor += 1;

    loop {
        cursor = skip_json_whitespace(bytes, cursor);
        let key_start = cursor;
        let key_end = scan_json_string_end(bytes, key_start)?;
        let key: String = serde_json::from_slice(&bytes[key_start..key_end]).ok()?;
        cursor = skip_json_whitespace(bytes, key_end);
        if bytes.get(cursor) != Some(&b':') {
            return None;
        }
        cursor = skip_json_whitespace(bytes, cursor + 1);

        if key == "transcription" {
            if bytes.get(cursor) != Some(&b'[') {
                return None;
            }
            return recover_truncated_transcription_array(bytes, cursor);
        }

        let value_end = scan_json_value_end(bytes, cursor)?;
        if serde_json::from_slice::<serde_json::Value>(&bytes[cursor..value_end]).is_err() {
            return None;
        }
        cursor = skip_json_whitespace(bytes, value_end);
        match bytes.get(cursor) {
            Some(b',') => cursor += 1,
            // L'objet racine s'est terminé avant `transcription` : il n'existe
            // aucun préfixe de transcription à récupérer.
            Some(b'}') | None => return None,
            _ => return None,
        }
    }
}

fn recover_truncated_transcription_array(
    bytes: &[u8],
    array_start: usize,
) -> Option<(Vec<u8>, Option<usize>)> {
    let mut cursor = array_start + 1;
    let mut complete_objects = 0_usize;
    let mut last_complete_end = None;

    loop {
        cursor = skip_json_whitespace(bytes, cursor);
        match bytes.get(cursor) {
            Some(b']') => {
                // Le tableau est fermé mais l'objet racine manque uniquement sa
                // fermeture finale. On n'ajoute aucun champ ni valeur métier.
                let array_end = cursor + 1;
                if skip_json_whitespace(bytes, array_end) != bytes.len() {
                    return None;
                }
                let mut recovered = bytes[..array_end].to_vec();
                recovered.push(b'}');
                return Some((recovered, None));
            }
            Some(b'{') => {
                let object_end = match scan_json_container_status(bytes, cursor) {
                    JsonContainerScan::Complete(end) => end,
                    JsonContainerScan::Truncated => {
                        return recover_after_last_complete_object(
                            bytes,
                            last_complete_end,
                            complete_objects,
                            Some(complete_objects.saturating_add(1)),
                        );
                    }
                    JsonContainerScan::Invalid => return None,
                };
                let value: serde_json::Value =
                    serde_json::from_slice(&bytes[cursor..object_end]).ok()?;
                if !value.is_object() {
                    return None;
                }
                complete_objects = complete_objects.saturating_add(1);
                last_complete_end = Some(object_end);
                cursor = skip_json_whitespace(bytes, object_end);
                match bytes.get(cursor) {
                    Some(b',') => {
                        cursor = skip_json_whitespace(bytes, cursor + 1);
                        if cursor == bytes.len() {
                            return recover_after_last_complete_object(
                                bytes,
                                last_complete_end,
                                complete_objects,
                                None,
                            );
                        }
                        // La prochaine itération vérifiera que le prochain bloc
                        // commence bien par un objet JSON.
                    }
                    Some(b']') => {
                        let array_end = cursor + 1;
                        if skip_json_whitespace(bytes, array_end) != bytes.len() {
                            return None;
                        }
                        let mut recovered = bytes[..array_end].to_vec();
                        recovered.push(b'}');
                        return Some((recovered, None));
                    }
                    None => {
                        return recover_after_last_complete_object(
                            bytes,
                            last_complete_end,
                            complete_objects,
                            None,
                        );
                    }
                    _ => return None,
                }
            }
            None => {
                return recover_after_last_complete_object(
                    bytes,
                    last_complete_end,
                    complete_objects,
                    None,
                );
            }
            // Un segment Whisper est un objet. Ne pas deviner la signification
            // d'une valeur scalaire ou d'un suffixe inattendu.
            _ => return None,
        }
    }
}

fn recover_after_last_complete_object(
    bytes: &[u8],
    last_complete_end: Option<usize>,
    complete_objects: usize,
    discarded_segment_index: Option<usize>,
) -> Option<(Vec<u8>, Option<usize>)> {
    if complete_objects == 0 {
        return None;
    }
    let mut recovered = bytes[..last_complete_end?].to_vec();
    recovered.extend_from_slice(b"]}");
    Some((recovered, discarded_segment_index))
}

fn skip_json_whitespace(bytes: &[u8], mut cursor: usize) -> usize {
    while bytes.get(cursor).is_some_and(u8::is_ascii_whitespace) {
        cursor += 1;
    }
    cursor
}

fn scan_json_string_end(bytes: &[u8], start: usize) -> Option<usize> {
    if bytes.get(start) != Some(&b'"') {
        return None;
    }
    let mut cursor = start + 1;
    while let Some(byte) = bytes.get(cursor).copied() {
        match byte {
            b'"' => return Some(cursor + 1),
            b'\\' => {
                // Un échappement terminal est un texte tronqué, pas une chaîne close.
                cursor = cursor.checked_add(2)?;
                if cursor > bytes.len() {
                    return None;
                }
            }
            0..=0x1f => return None,
            _ => cursor += 1,
        }
    }
    None
}

fn scan_json_value_end(bytes: &[u8], start: usize) -> Option<usize> {
    match bytes.get(start).copied()? {
        b'{' | b'[' => match scan_json_container_status(bytes, start) {
            JsonContainerScan::Complete(end) => Some(end),
            JsonContainerScan::Truncated | JsonContainerScan::Invalid => None,
        },
        b'"' => scan_json_string_end(bytes, start),
        _ => {
            let mut cursor = start;
            while let Some(byte) = bytes.get(cursor) {
                if matches!(*byte, b',' | b']' | b'}') || byte.is_ascii_whitespace() {
                    break;
                }
                cursor += 1;
            }
            (cursor > start).then_some(cursor)
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum JsonContainerScan {
    Complete(usize),
    Truncated,
    Invalid,
}

fn scan_json_container_status(bytes: &[u8], start: usize) -> JsonContainerScan {
    let Some(first) = bytes.get(start).copied() else {
        return JsonContainerScan::Truncated;
    };
    let mut expected_closures = vec![match first {
        b'{' => b'}',
        b'[' => b']',
        _ => return JsonContainerScan::Invalid,
    }];
    let mut inside_string = false;
    let mut escaped = false;

    for (offset, byte) in bytes.iter().copied().enumerate().skip(start + 1) {
        if inside_string {
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == b'"' {
                inside_string = false;
            } else if byte <= 0x1f {
                return JsonContainerScan::Invalid;
            }
            continue;
        }
        match byte {
            b'"' => inside_string = true,
            b'{' => expected_closures.push(b'}'),
            b'[' => expected_closures.push(b']'),
            b'}' | b']' => {
                if expected_closures.pop() != Some(byte) {
                    return JsonContainerScan::Invalid;
                }
                if expected_closures.is_empty() {
                    return JsonContainerScan::Complete(offset + 1);
                }
            }
            _ => {}
        }
    }
    JsonContainerScan::Truncated
}

#[cfg(test)]
mod asr_output_recovery_tests {
    use super::parse_asr_output_for_recovery;

    #[test]
    fn drops_only_an_incomplete_final_segment_and_closes_schema_containers()
    -> Result<(), Box<dyn std::error::Error>> {
        let input = br#"{"result":{"language":"fr"},"transcription":[{"offsets":{"from":0,"to":1000},"text":"Bonjour"},{"offsets":{"from":1000,"to":2000},"text":"fin incom""#;
        let (parsed, was_truncated, discarded_index) = parse_asr_output_for_recovery(input)?;
        let output = parsed.output;

        assert_eq!(output.segments.len(), 1);
        assert_eq!(output.segments[0].text, "Bonjour");
        assert!(was_truncated);
        assert_eq!(discarded_index, Some(2));
        let diagnostic = output
            .diagnostics
            .last()
            .ok_or_else(|| std::io::Error::other("truncation diagnostic is missing"))?;
        assert_eq!(diagnostic.code, "truncated_final_segment_discarded");
        assert_eq!(diagnostic.source_segment_index, 2);
        Ok(())
    }

    #[test]
    fn closes_only_the_root_object_when_the_transcription_array_is_complete()
    -> Result<(), Box<dyn std::error::Error>> {
        let input = br#"{"result":{"language":"fr"},"transcription":[{"offsets":{"from":0,"to":1000},"text":"Bonjour"}]"#;
        let (parsed, was_truncated, discarded_index) = parse_asr_output_for_recovery(input)?;
        let output = parsed.output;

        assert_eq!(output.segments.len(), 1);
        assert!(was_truncated);
        assert_eq!(discarded_index, None);
        assert_eq!(
            output.diagnostics.last().map(|item| item.code.as_str()),
            Some("truncated_json_containers_closed")
        );
        Ok(())
    }

    #[test]
    fn refuses_to_recover_when_no_complete_segment_exists() {
        let input = br#"{"result":{"language":"fr"},"transcription":[{"offsets":{"from":0,"to":1000},"text":"incomplet""#;
        assert!(parse_asr_output_for_recovery(input).is_err());
    }

    #[test]
    fn coverage_merges_overlaps_and_clips_to_audio_duration() {
        use super::build_transcription_recovery_report;
        use nemo_core::{TranscriptionOutput, TranscriptionSegment};

        let transcription = TranscriptionOutput {
            detected_language: Some("fr".to_owned()),
            segments: vec![
                TranscriptionSegment {
                    start_ms: 0,
                    end_ms: 1_000,
                    text: "A".to_owned(),
                    speaker_label: None,
                    confidence: None,
                },
                TranscriptionSegment {
                    start_ms: 500,
                    end_ms: 1_500,
                    text: "B".to_owned(),
                    speaker_label: None,
                    confidence: None,
                },
                TranscriptionSegment {
                    start_ms: 2_000,
                    end_ms: 5_000,
                    text: "C".to_owned(),
                    speaker_label: None,
                    confidence: None,
                },
            ],
            diagnostics: Vec::new(),
        };
        let report = build_transcription_recovery_report(&transcription, true, None, 3_000);

        assert_eq!(report.covered_timeline_ms, 2_500);
        assert_eq!(report.latest_segment_end_ms, Some(3_000));
        assert!((report.covered_timeline_percent - 83.333333).abs() < 0.01);
    }

    #[test]
    fn refuses_to_drop_a_structurally_malformed_but_not_truncated_segment() {
        let input = br#"{"result":{"language":"fr"},"transcription":[{"offsets":{"from":0,"to":1000},"text":"Bonjour"},{"offsets":{"from":1000,"to":2000],"text":"corrompu"}]"#;
        assert!(parse_asr_output_for_recovery(input).is_err());
    }

    #[test]
    fn audio_bounds_clamp_only_one_millisecond_rounding_and_quarantine_larger_overruns()
    -> Result<(), Box<dyn std::error::Error>> {
        use super::apply_transcription_audio_bounds;

        let raw = r#"{"result":{"language":"fr"},"transcription":[{"offsets":{"from":0,"to":1001},"text":"arrondi"},{"offsets":{"from":900,"to":1050},"text":"dépassement"}]}"#.as_bytes();
        let mut parsed = nemo_asr::parse_whisper_json(raw)?;
        let repairs = apply_transcription_audio_bounds(&mut parsed, 1_000);
        let transcription = parsed.output;

        assert_eq!(repairs.len(), 1);
        assert_eq!(repairs[0].source_segment_index, 1);
        assert_eq!(repairs[0].original_value_ms, 1_001);
        assert_eq!(repairs[0].repaired_value_ms, 1_000);
        assert_eq!(transcription.segments.len(), 1);
        assert_eq!(transcription.segments[0].end_ms, 1_000);
        assert_eq!(transcription.diagnostics.len(), 1);
        assert_eq!(transcription.diagnostics[0].code, "timestamp_out_of_audio_range");
        assert_eq!(transcription.diagnostics[0].source_segment_index, 2);
        Ok(())
    }

    #[test]
    fn audio_bounds_keep_the_parser_source_index_of_identical_segments()
    -> Result<(), Box<dyn std::error::Error>> {
        use super::apply_transcription_audio_bounds;

        // Deux segments identiques séparés d'un segment isolé : l'index source
        // vient de l'analyse, pas d'une comparaison des textes.
        let raw = br#"{"result":{"language":"fr"},"transcription":[{"offsets":{"from":0,"to":500},"text":"oui"},{"offsets":{"from":600,"to":600},"text":"vide"},{"offsets":{"from":0,"to":500},"text":"oui"},{"offsets":{"from":900,"to":1500},"text":"oui"}]}"#;
        let mut parsed = nemo_asr::parse_whisper_json(raw)?;
        apply_transcription_audio_bounds(&mut parsed, 1_000);
        assert_eq!(parsed.source_segment_indices, [1, 3]);
        let overrun = parsed
            .output
            .diagnostics
            .iter()
            .find(|diagnostic| diagnostic.code == "timestamp_out_of_audio_range")
            .ok_or("dépassement non signalé")?;
        assert_eq!(overrun.source_segment_index, 4);
        assert_eq!(overrun.disposition, Some(nemo_core::SegmentDisposition::Isolated));
        Ok(())
    }

    #[test]
    fn quarantine_artifact_keeps_original_segment_and_groups_issues()
    -> Result<(), Box<dyn std::error::Error>> {
        use super::build_transcription_quarantine_artifact;
        use nemo_core::{TranscriptionDiagnostic, TranscriptionOutput};

        let raw = br#"{"result":{"language":"fr"},"transcription":[{"offsets":{"from":10,"to":0},"text":"Bonjour","speaker_id":4}]}"#;
        let transcription = TranscriptionOutput {
            detected_language: Some("fr".to_owned()),
            segments: Vec::new(),
            diagnostics: vec![
                TranscriptionDiagnostic {
                    code: "invalid_segment_duration".to_owned(),
                    source_segment_index: 1,
                    start_ms: Some(10),
                    end_ms: Some(0),
                    text: Some("Bonjour".to_owned()),
                    message: "durée invalide".to_owned(),
                    ..TranscriptionDiagnostic::default()
                },
                TranscriptionDiagnostic {
                    code: "invalid_segment_offsets".to_owned(),
                    source_segment_index: 1,
                    start_ms: Some(10),
                    end_ms: None,
                    text: Some("Bonjour".to_owned()),
                    message: "offset incomplet".to_owned(),
                    ..TranscriptionDiagnostic::default()
                },
            ],
        };

        let quarantine = build_transcription_quarantine_artifact(
            raw,
            &transcription,
            "runs/raw.json",
            "sha256",
            2_000,
        )
        .ok_or_else(|| std::io::Error::other("quarantine artifact should exist"))?;

        assert_eq!(quarantine["entries"].as_array().map(Vec::len), Some(1));
        assert_eq!(quarantine["entries"][0]["original"]["speaker_id"], 4);
        assert_eq!(quarantine["entries"][0]["issues"].as_array().map(Vec::len), Some(2));
        assert_eq!(quarantine["entries"][0]["status"], "pending");
        assert_eq!(quarantine["entries"][0]["correction"]["start_ms"], 10);
        assert_eq!(quarantine["entries"][0]["correction"]["end_ms"], 0);
        assert_eq!(quarantine["entries"][0]["correction"]["text"], "Bonjour");
        Ok(())
    }

    #[test]
    fn quarantine_reads_source_text_of_raw_json_needing_unicode_repair()
    -> Result<(), Box<dyn std::error::Error>> {
        use super::build_transcription_quarantine_artifact;
        use nemo_core::{TranscriptionDiagnostic, TranscriptionOutput};

        let mut raw = br#"{"result":{"language":"fr"},"transcription":[{"offsets":{"from":10,"to":0},"text":"a"#.to_vec();
        raw.extend_from_slice(&[0xe4, 0xb8]);
        raw.extend_from_slice(br#"b \ud800 fin"}]}"#);
        let transcription = TranscriptionOutput {
            detected_language: Some("fr".to_owned()),
            segments: Vec::new(),
            diagnostics: vec![TranscriptionDiagnostic {
                code: "invalid_segment_duration".to_owned(),
                source_segment_index: 1,
                start_ms: Some(10),
                end_ms: Some(0),
                message: "durée invalide".to_owned(),
                ..TranscriptionDiagnostic::default()
            }],
        };

        let quarantine = build_transcription_quarantine_artifact(
            &raw,
            &transcription,
            "runs/raw.json",
            "sha256",
            2_000,
        )
        .ok_or_else(|| std::io::Error::other("quarantine artifact should exist"))?;

        let text = quarantine["entries"][0]["correction"]["text"]
            .as_str()
            .ok_or_else(|| std::io::Error::other("correction text should be filled"))?;
        assert!(text.starts_with('a') && text.ends_with("fin"), "{text}");
        assert!(quarantine["entries"][0]["original"].is_object());
        Ok(())
    }

    #[test]
    fn quarantine_does_not_fabricate_missing_original_segment_data()
    -> Result<(), Box<dyn std::error::Error>> {
        use super::build_transcription_quarantine_artifact;
        use nemo_core::{TranscriptionDiagnostic, TranscriptionOutput};

        let raw = br#"{"result":{"language":"fr"},"transcription":[{"offsets":{"from":0,"to":1000},"text":"Bonjour"}]}"#;
        let transcription = TranscriptionOutput {
            detected_language: Some("fr".to_owned()),
            segments: Vec::new(),
            diagnostics: vec![TranscriptionDiagnostic {
                code: "missing_source_object".to_owned(),
                source_segment_index: 2,
                text: Some("texte diagnostique, pas un objet source".to_owned()),
                message: "l'objet brut correspondant est indisponible".to_owned(),
                ..TranscriptionDiagnostic::default()
            }],
        };

        let quarantine = build_transcription_quarantine_artifact(
            raw,
            &transcription,
            "runs/raw.json",
            "sha256",
            2_000,
        )
        .ok_or_else(|| std::io::Error::other("quarantine artifact should exist"))?;

        assert!(quarantine["entries"][0]["original"].is_null());
        assert!(quarantine["entries"][0]["correction"].is_null());
        Ok(())
    }

    #[test]
    fn a_removed_decoding_loop_arrives_in_quarantine_already_discarded()
    -> Result<(), Box<dyn std::error::Error>> {
        use super::build_transcription_quarantine_artifact;
        use nemo_core::{TranscriptionDiagnostic, TranscriptionOutput};

        let raw = br#"{"result":{"language":"fr"},"transcription":[{"offsets":{"from":0,"to":1000},"text":"Bonjour"},{"offsets":{"from":1000,"to":2000},"text":"pour nous pour nous"},{"offsets":{"from":2000,"to":3000},"text":"Merci"}]}"#;
        use nemo_core::SegmentDisposition::{Isolated, RemovedArtifact};
        let diagnostic = |code: &str, source_segment_index, disposition| TranscriptionDiagnostic {
            code: code.to_owned(),
            source_segment_index,
            message: "diagnostic".to_owned(),
            disposition: Some(disposition),
            ..TranscriptionDiagnostic::default()
        };
        let transcription = TranscriptionOutput {
            detected_language: Some("fr".to_owned()),
            segments: Vec::new(),
            diagnostics: vec![
                diagnostic("invalid_segment_duration", 2, Isolated),
                diagnostic("repeated_phrase_in_segment", 2, RemovedArtifact),
                diagnostic("repeated_segment_sequence", 3, RemovedArtifact),
                diagnostic("invalid_segment_offsets", 1, Isolated),
            ],
        };

        let quarantine = build_transcription_quarantine_artifact(
            raw,
            &transcription,
            "runs/raw.json",
            "sha256",
            3_000,
        )
        .ok_or_else(|| std::io::Error::other("quarantine artifact should exist"))?;

        let decision = |index: u64| {
            quarantine["entries"]
                .as_array()
                .and_then(|entries| {
                    entries.iter().find(|entry| entry["source_segment_index"] == index)
                })
                .map(|entry| entry["decision"].clone())
        };
        // Un segment déjà signalé reste rejeté dès qu'il est retiré comme boucle ;
        // un segment seulement isolé revient une fois corrigé.
        assert_eq!(quarantine["schema_version"], 2);
        assert_eq!(decision(2), Some(serde_json::json!("discard")));
        assert_eq!(decision(3), Some(serde_json::json!("discard")));
        assert_eq!(decision(1), Some(serde_json::json!("reintegrate")));
        Ok(())
    }

    #[test]
    fn refuses_to_repair_an_unexpected_suffix() {
        let input = br#"{"result":{"language":"fr"},"transcription":[{"offsets":{"from":0,"to":1000},"text":"Bonjour"}],"unexpected"#;
        assert!(parse_asr_output_for_recovery(input).is_err());
    }
}
