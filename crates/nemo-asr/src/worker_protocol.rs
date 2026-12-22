//! Contrat canonique JSONL entre Nemo et `nemo-faster-whisper-worker`.
//!
//! Ce module est la source de vérité Rust. Les schémas et fixtures Python sont
//! des miroirs contrôlés par tests de contrat.

use serde::Serialize;
use serde_json::Value;

use nemo_core::{CoreError, CoreResult};

pub const WORKER_PROTOCOL_VERSION: u64 = 1;
pub const MAX_WORKER_EVENT_LINE_BYTES: usize = 64 * 1024;

/// Valeurs de démarrage sérialisées selon le protocole v1.
///
/// Ce type est volontairement versionné et ne doit pas être réutilisé pour
/// modifier le schéma d'une future version : ajouter `WorkerRequestV2`.
#[derive(Debug, Clone, Serialize)]
pub struct WorkerRequestV1 {
    pub protocol_version: u64,
    pub request_id: String,
    pub audio_path: String,
    pub model_path: String,
    pub output_prefix: String,
    pub threads: usize,
    pub language: String,
    pub initial_prompt: Option<String>,
    pub options: Value,
    pub emit_progress: bool,
}

/// Vérifie le marqueur du JSON métier avant d'appeler le parseur Whisper commun.
pub fn validate_result_protocol(bytes: &[u8]) -> CoreResult<()> {
    let document: Value = serde_json::from_slice(bytes)
        .map_err(|error| protocol_error(format!("JSON de transcription invalide : {error}")))?;
    let actual = document
        .get("protocol_version")
        .and_then(Value::as_u64)
        .ok_or_else(|| protocol_error("protocol_version absent du JSON de transcription"))?;
    if actual != WORKER_PROTOCOL_VERSION {
        return Err(protocol_error(format!(
            "version de protocole du JSON incompatible : {actual} (attendu {WORKER_PROTOCOL_VERSION})"
        )));
    }
    if !document.get("result").is_some_and(Value::is_object)
        || !document.get("transcription").is_some_and(Value::is_array)
    {
        return Err(protocol_error("JSON de transcription v1 incomplet"));
    }
    Ok(())
}

const KNOWN_EVENTS: &[&str] = &[
    "started",
    "model_loading",
    "model_loaded",
    "transcription_started",
    "segment_processed",
    "warning",
    "diagnostic",
    "result_writing",
    "completed",
    "failed",
];

#[derive(Debug, Clone, PartialEq)]
pub struct WorkerProtocolEvent {
    pub name: String,
    pub payload: Value,
    pub percent: Option<u8>,
    /// Avertissement non bloquant lié à une métadonnée de progression incohérente.
    pub warning: Option<String>,
}

#[derive(Debug, Clone)]
pub struct WorkerEventValidator {
    request_id: String,
    last_sequence: u64,
    last_timestamp_ms: u64,
    last_segment_count: u64,
    last_audio_position: f64,
    last_percent: u8,
    audio_position_warning_emitted: bool,
    terminal: bool,
    successful: bool,
}

impl WorkerEventValidator {
    #[must_use]
    pub fn new(request_id: impl Into<String>) -> Self {
        Self {
            request_id: request_id.into(),
            last_sequence: 0,
            last_timestamp_ms: 0,
            last_segment_count: 0,
            last_audio_position: 0.0,
            last_percent: 0,
            audio_position_warning_emitted: false,
            terminal: false,
            successful: false,
        }
    }

    /// Parse une ligne et valide son ordre, sa corrélation et ses invariants.
    /// Les noms d'événements inconnus sont ignorés pour permettre l'ajout
    /// d'événements compatibles au sein du protocole majeur.
    pub fn parse_line(&mut self, line: &[u8]) -> CoreResult<Option<WorkerProtocolEvent>> {
        if line.len() > MAX_WORKER_EVENT_LINE_BYTES {
            return Err(protocol_error("la ligne JSONL dépasse 64 Kio"));
        }
        let value: Value = serde_json::from_slice(line)
            .map_err(|error| protocol_error(format!("événement JSONL invalide : {error}")))?;
        let object = value
            .as_object()
            .ok_or_else(|| protocol_error("l'événement JSONL doit être un objet"))?;

        let protocol_version = object
            .get("protocol_version")
            .and_then(Value::as_u64)
            .ok_or_else(|| protocol_error("protocol_version absent ou invalide"))?;
        if protocol_version != WORKER_PROTOCOL_VERSION {
            return Err(protocol_error(format!(
                "version de protocole worker incompatible : {protocol_version} (attendu {WORKER_PROTOCOL_VERSION})"
            )));
        }
        let request_id = object
            .get("request_id")
            .and_then(Value::as_str)
            .ok_or_else(|| protocol_error("request_id absent ou invalide"))?;
        if request_id != self.request_id {
            return Err(protocol_error("request_id de l'événement différent de la requête active"));
        }
        let sequence = object
            .get("sequence")
            .and_then(Value::as_u64)
            .ok_or_else(|| protocol_error("sequence absente ou invalide"))?;
        if sequence != self.last_sequence.saturating_add(1) {
            return Err(protocol_error("séquence JSONL non strictement croissante"));
        }
        let timestamp_ms = object
            .get("timestamp_monotonic_ms")
            .and_then(Value::as_u64)
            .ok_or_else(|| protocol_error("timestamp_monotonic_ms absent ou invalide"))?;
        if timestamp_ms < self.last_timestamp_ms {
            return Err(protocol_error("timestamp monotone worker revenu en arrière"));
        }
        let event = object
            .get("event")
            .and_then(Value::as_str)
            .ok_or_else(|| protocol_error("nom d'événement absent ou invalide"))?;
        let payload = object
            .get("payload")
            .filter(|payload| payload.is_object())
            .cloned()
            .ok_or_else(|| protocol_error("payload absent ou non objet"))?;
        if self.terminal {
            return Err(protocol_error("événement reçu après un événement terminal"));
        }

        self.last_sequence = sequence;
        self.last_timestamp_ms = timestamp_ms;
        if !KNOWN_EVENTS.contains(&event) {
            return Ok(None);
        }

        let mut percent = None;
        let mut warning = None;
        match event {
            "started" | "model_loading" | "result_writing" => {
                if !payload.as_object().is_some_and(|object| object.is_empty()) {
                    return Err(protocol_error(format!("payload.{event} doit être un objet vide")));
                }
            }
            "segment_processed" => {
                reject_segment_content(&payload)?;
                let count = required_u64(&payload, "segments_processed")?;
                if count != self.last_segment_count.saturating_add(1) {
                    return Err(protocol_error(
                        "segments_processed doit augmenter exactement de 1",
                    ));
                }
                let position = required_f64(&payload, "audio_position_seconds")?;
                if position < self.last_audio_position {
                    return Err(protocol_error("position audio worker revenue en arrière"));
                }
                let duration = payload
                    .get("audio_duration_seconds")
                    .ok_or_else(|| protocol_error("audio_duration_seconds absent"))?;
                let position_is_usable = if duration.is_null() {
                    true
                } else {
                    let duration = duration
                        .as_f64()
                        .filter(|value| value.is_finite() && *value > 0.0)
                        .ok_or_else(|| protocol_error("audio_duration_seconds invalide"))?;
                    if position > duration + 0.001 {
                        if !self.audio_position_warning_emitted {
                            let position_text = format!("{position:.3}").replace('.', ",");
                            let duration_text = format!("{duration:.3}").replace('.', ",");
                            warning = Some(format!(
                                "La position audio de progression ({position_text} s) dépasse la durée annoncée ({duration_text} s) ; cette mesure est ignorée et la transcription continue."
                            ));
                            self.audio_position_warning_emitted = true;
                        }
                        false
                    } else {
                        true
                    }
                };
                if let Some(raw_percent) = payload.get("percent")
                    && !raw_percent.is_null()
                {
                    let value =
                        raw_percent.as_u64().filter(|value| *value <= 99).ok_or_else(|| {
                            protocol_error("percent doit être compris entre 0 et 99")
                        })? as u8;
                    if value < self.last_percent {
                        return Err(protocol_error("pourcentage worker revenu en arrière"));
                    }
                    if position_is_usable {
                        self.last_percent = value;
                        percent = Some(value);
                    }
                }
                self.last_segment_count = count;
                // Une position hors plage est une métadonnée de progression invalide,
                // pas une preuve que le résultat ASR est inutilisable. Ne pas la
                // mémoriser comme borne monotone ni l'utiliser pour afficher un %.
                if position_is_usable {
                    self.last_audio_position = position;
                }
            }
            "model_loaded" => {
                require_finite_non_negative(
                    payload.get("model_load_seconds").unwrap_or(&Value::Null),
                    "model_load_seconds",
                )?;
            }
            "transcription_started" => {
                required_non_empty_string(&payload, "language")?;
                let threads = required_u64(&payload, "threads")?;
                if !(1..=64).contains(&threads) {
                    return Err(protocol_error("payload.threads doit être compris entre 1 et 64"));
                }
                required_non_empty_string(&payload, "compute_type")?;
                if let Some(duration) = payload.get("audio_duration_seconds")
                    && !duration.is_null()
                {
                    require_finite_positive(duration, "audio_duration_seconds")?;
                }
            }
            "warning" | "diagnostic" => {
                required_non_empty_string(&payload, "message")?;
                if let Some(code) = payload.get("code")
                    && !code.is_null()
                    && code.as_str().is_none_or(str::is_empty)
                {
                    return Err(protocol_error(
                        "payload.code doit être une chaîne non vide ou null",
                    ));
                }
            }
            "completed" => {
                let count = required_u64(&payload, "segments_processed")?;
                if count != self.last_segment_count {
                    return Err(protocol_error(
                        "le nombre de segments de completed ne correspond pas aux événements reçus",
                    ));
                }
                required_non_empty_string(&payload, "output_path")?;
                require_finite_non_negative(
                    payload.get("model_load_seconds").unwrap_or(&Value::Null),
                    "model_load_seconds",
                )?;
                require_finite_non_negative(
                    payload.get("transcription_seconds").unwrap_or(&Value::Null),
                    "transcription_seconds",
                )?;
                if let Some(duration) = payload.get("audio_duration_seconds")
                    && !duration.is_null()
                {
                    require_finite_positive(duration, "audio_duration_seconds")?;
                }
                self.terminal = true;
                self.successful = true;
            }
            "failed" => {
                required_non_empty_string(&payload, "code")?;
                required_non_empty_string(&payload, "message")?;
                self.terminal = true;
            }
            _ => {}
        }

        Ok(Some(WorkerProtocolEvent { name: event.to_owned(), payload, percent, warning }))
    }

    #[must_use]
    pub fn completed(&self) -> bool {
        self.terminal && self.successful && self.last_sequence > 0
    }

    #[must_use]
    pub fn segment_count(&self) -> u64 {
        self.last_segment_count
    }
}

fn reject_segment_content(payload: &Value) -> CoreResult<()> {
    fn visit(value: &Value) -> bool {
        match value {
            Value::Object(object) => object.iter().any(|(key, value)| {
                matches!(
                    key.to_ascii_lowercase().as_str(),
                    "text"
                        | "tokens"
                        | "transcript"
                        | "transcription"
                        | "segment"
                        | "segment_text"
                        | "words"
                ) || visit(value)
            }),
            Value::Array(items) => items.iter().any(visit),
            _ => false,
        }
    }
    if visit(payload) {
        return Err(protocol_error(
            "un événement segment_processed ne doit transporter aucun texte/tokens",
        ));
    }
    Ok(())
}

fn required_u64(payload: &Value, key: &str) -> CoreResult<u64> {
    payload
        .get(key)
        .and_then(Value::as_u64)
        .ok_or_else(|| protocol_error(format!("payload.{key} absent ou invalide")))
}

fn required_f64(payload: &Value, key: &str) -> CoreResult<f64> {
    payload
        .get(key)
        .and_then(Value::as_f64)
        .filter(|value| value.is_finite() && *value >= 0.0)
        .ok_or_else(|| protocol_error(format!("payload.{key} absent ou invalide")))
}

fn required_non_empty_string<'a>(payload: &'a Value, key: &str) -> CoreResult<&'a str> {
    payload
        .get(key)
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| protocol_error(format!("payload.{key} absent ou vide")))
}

fn require_finite_positive(value: &Value, key: &str) -> CoreResult<()> {
    if value.as_f64().is_some_and(|number| number.is_finite() && number > 0.0) {
        Ok(())
    } else {
        Err(protocol_error(format!("payload.{key} invalide")))
    }
}

fn require_finite_non_negative(value: &Value, key: &str) -> CoreResult<()> {
    if value.as_f64().is_some_and(|number| number.is_finite() && number >= 0.0) {
        Ok(())
    } else {
        Err(protocol_error(format!("payload.{key} invalide")))
    }
}

fn protocol_error(message: impl Into<String>) -> CoreError {
    CoreError::External {
        component: "faster-whisper worker",
        operation: "worker_protocol",
        message: message.into(),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{
        WORKER_PROTOCOL_VERSION, WorkerEventValidator, WorkerRequestV1, validate_result_protocol,
    };
    use serde_json::Value;

    fn line(sequence: u64, event: &str, payload: serde_json::Value) -> Vec<u8> {
        serde_json::to_vec(&json!({
            "protocol_version": 1,
            "request_id": "request-1",
            "sequence": sequence,
            "event": event,
            "timestamp_monotonic_ms": sequence * 100,
            "payload": payload,
        }))
        .unwrap_or_default()
    }

    #[test]
    fn accepts_a_well_formed_segment_and_completion() {
        let mut validator = WorkerEventValidator::new("request-1");
        assert!(validator.parse_line(&line(1, "started", json!({}))).is_ok());
        let event = validator
            .parse_line(&line(
                2,
                "segment_processed",
                json!({
                    "segments_processed": 1,
                    "audio_position_seconds": 1.25,
                    "audio_duration_seconds": 10.0,
                    "percent": 12
                }),
            ))
            .ok()
            .flatten();
        assert_eq!(event.and_then(|event| event.percent), Some(12));
        let complete = validator.parse_line(&line(
            3,
            "completed",
            json!({"output_path":"/tmp/result.json","segments_processed":1,"model_load_seconds":0.2,"transcription_seconds":1.5}),
        ));
        assert!(complete.is_ok());
        assert!(validator.completed());
    }

    #[test]
    fn out_of_range_audio_progress_is_non_fatal_and_does_not_poison_later_progress()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut validator = WorkerEventValidator::new("request-1");
        let first = validator
            .parse_line(&line(
                1,
                "segment_processed",
                json!({
                    "segments_processed": 1,
                    "audio_position_seconds": 1.0,
                    "audio_duration_seconds": 10.0,
                    "percent": 20
                }),
            ))
            .ok()
            .flatten();
        assert_eq!(first.as_ref().and_then(|event| event.percent), Some(20));
        assert!(first.as_ref().and_then(|event| event.warning.as_deref()).is_none());

        let out_of_range = validator
            .parse_line(&line(
                2,
                "segment_processed",
                json!({
                    "segments_processed": 2,
                    "audio_position_seconds": 10.5,
                    "audio_duration_seconds": 10.0,
                    "percent": 90
                }),
            ))
            .ok()
            .flatten();
        let out_of_range =
            out_of_range.ok_or_else(|| std::io::Error::other("known event should be returned"))?;
        assert_eq!(out_of_range.percent, None);
        assert!(
            out_of_range
                .warning
                .as_deref()
                .is_some_and(|message| message.contains("dépasse la durée"))
        );
        let warning = out_of_range.warning.as_deref().unwrap_or_default();
        assert!(warning.contains("(10,500 s)") && warning.contains("(10,000 s)"), "{warning}");

        let later = validator
            .parse_line(&line(
                3,
                "segment_processed",
                json!({
                    "segments_processed": 3,
                    "audio_position_seconds": 2.0,
                    "audio_duration_seconds": 10.0,
                    "percent": 30
                }),
            ))
            .ok()
            .flatten();
        assert_eq!(later.as_ref().and_then(|event| event.percent), Some(30));
        assert!(later.as_ref().and_then(|event| event.warning.as_deref()).is_none());
        assert_eq!(validator.segment_count(), 3);

        assert!(validator
            .parse_line(&line(
                4,
                "completed",
                json!({"output_path":"/tmp/result.json","segments_processed":3,"model_load_seconds":0.2,"transcription_seconds":1.5}),
            ))
            .is_ok());
        assert!(validator.completed());
        Ok(())
    }

    #[test]
    fn rejects_request_id_mismatch() {
        let mut validator = WorkerEventValidator::new("expected");
        assert!(validator.parse_line(&line(1, "started", json!({}))).is_err());
    }

    #[test]
    fn rejects_non_consecutive_sequence() {
        let mut validator = WorkerEventValidator::new("request-1");
        assert!(validator.parse_line(&line(1, "started", json!({}))).is_ok());
        assert!(validator.parse_line(&line(3, "model_loaded", json!({}))).is_err());
    }

    #[test]
    fn rejects_text_in_segment_progress() {
        let mut validator = WorkerEventValidator::new("request-1");
        assert!(validator
            .parse_line(&line(
                1,
                "segment_processed",
                json!({"segments_processed":1,"audio_position_seconds":1.0,"audio_duration_seconds":2.0,"text":"not allowed"}),
            ))
            .is_err());
    }

    #[test]
    fn v1_request_serializes_every_startup_instruction() {
        let request = WorkerRequestV1 {
            protocol_version: WORKER_PROTOCOL_VERSION,
            request_id: "request-1".to_owned(),
            audio_path: "/tmp/audio.wav".to_owned(),
            model_path: "/tmp/model".to_owned(),
            output_prefix: "/tmp/output".to_owned(),
            threads: 4,
            language: "auto".to_owned(),
            initial_prompt: Some("contexte".to_owned()),
            options: json!({"beam_size": 5}),
            emit_progress: true,
        };
        let serialized = serde_json::to_value(request).unwrap_or(Value::Null);
        assert_eq!(serialized["protocol_version"], 1);
        assert_eq!(serialized["audio_path"], "/tmp/audio.wav");
        assert_eq!(serialized["options"]["beam_size"], 5);
        assert_eq!(serialized["emit_progress"], true);
    }

    #[test]
    fn v1_cross_repository_fixture_is_accepted_in_sequence() {
        let mut validator = WorkerEventValidator::new("contract-fixture");
        for line in include_str!("../tests/fixtures/worker-events-v1.jsonl").lines() {
            let parsed = validator.parse_line(line.as_bytes());
            assert!(parsed.is_ok(), "fixture event should satisfy the Rust contract");
        }
        assert!(validator.completed());
        assert_eq!(validator.segment_count(), 1);
    }

    #[test]
    fn result_protocol_marker_is_required_and_exact() {
        assert!(
            validate_result_protocol(br#"{"protocol_version":1,"result":{},"transcription":[]}"#)
                .is_ok()
        );
        assert!(validate_result_protocol(br#"{"result":{},"transcription":[]}"#).is_err());
        assert!(
            validate_result_protocol(br#"{"protocol_version":2,"result":{},"transcription":[]}"#)
                .is_err()
        );
        assert!(
            validate_result_protocol(br#"{"protocol_version":1,"result":{},"segments":[]}"#)
                .is_err()
        );
    }

    #[test]
    fn rejects_percent_regression() {
        let mut validator = WorkerEventValidator::new("request-1");
        let first = json!({"segments_processed":1,"audio_position_seconds":1.0,"audio_duration_seconds":10.0,"percent":20});
        let second = json!({"segments_processed":2,"audio_position_seconds":2.0,"audio_duration_seconds":10.0,"percent":10});
        assert!(validator.parse_line(&line(1, "segment_processed", first)).is_ok());
        assert!(validator.parse_line(&line(2, "segment_processed", second)).is_err());
    }
}
