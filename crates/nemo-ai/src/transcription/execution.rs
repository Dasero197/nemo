//! Exécution gérée d'une transcription : quotas, retries, annulation et usage par tentative.
use super::*;

/// Observateur limité à l'annulation, pour les attentes de quota.
pub(super) struct CancellationObserver<'a>(Option<&'a AiCancellation>);

impl AiCallObserver for CancellationObserver<'_> {
    fn is_cancelled(&self) -> bool {
        self.0.is_some_and(AiCancellation::is_cancelled)
    }
}

/// Attend `delay` par tranches courtes ; renvoie `false` si l'annulation est
/// demandée pendant l'attente.
pub(super) fn sleep_unless_cancelled(delay: Duration, observer: &CancellationObserver<'_>) -> bool {
    const SLICE: Duration = Duration::from_millis(250);
    let deadline = Instant::now().checked_add(delay);
    loop {
        if observer.is_cancelled() {
            return false;
        }
        let remaining = match deadline {
            Some(deadline) => deadline.saturating_duration_since(Instant::now()),
            None => Duration::ZERO,
        };
        if remaining.is_zero() {
            return true;
        }
        std::thread::sleep(remaining.min(SLICE));
    }
}

impl AiExecutionEngine {
    /// Exécute une transcription avec le runtime partagé du moteur.
    ///
    /// L'annulation est vérifiée avant chaque tentative et pendant les attentes
    /// de quota ; un appel HTTP déjà parti n'est pas interrompu. Sans route de
    /// repli, un cooldown actif est attendu. Le coût en tokens de l'audio n'est
    /// pas connu avant l'appel : seules les limites de requêtes, de concurrence
    /// et les cooldowns sont appliqués a priori ; les tokens déclarés par le
    /// fournisseur sont ensuite comptés dans les fenêtres TPM/TPD.
    pub fn transcribe(
        &self,
        profile: &ProviderProfile,
        transcriber: &dyn AudioTranscriber,
        request: &AudioTranscriptionRequest,
        cancellation: Option<&AiCancellation>,
    ) -> Result<AiTranscriptionOutcome, AiError> {
        profile.validate().map_err(|error| AiError::Configuration(error.to_string()))?;
        if !profile.supports(AiCapability::Transcription) {
            return Err(AiError::Configuration(format!(
                "le profil `{}` ne déclare pas la capacité `{}`",
                profile.id,
                AiCapability::Transcription
            )));
        }
        if request.model != profile.model {
            return Err(AiError::Configuration(
                "le modèle de la requête ne correspond pas au profil sélectionné".to_owned(),
            ));
        }
        request.validate()?;
        let policy = profile.retry_policy;
        policy.validate().map_err(AiError::Configuration)?;
        let operation_id = uuid::Uuid::now_v7().to_string();
        let observer = CancellationObserver(cancellation);
        let mut total_quota_wait = Duration::ZERO;

        for attempt in 1..=policy.max_attempts {
            if observer.is_cancelled() {
                return Err(AiError::Cancelled);
            }
            let permit = self
                .runtime_manager()
                .acquire(&profile.id, &profile.runtime, 0, CooldownMode::Wait, &observer)
                .map_err(cancelled_or_provider)?;
            total_quota_wait = total_quota_wait.saturating_add(permit.quota_wait());
            let started = Instant::now();
            let result = transcriber.transcribe(request).and_then(|response| {
                if response.model != request.model || response.provider_profile_id != profile.id {
                    return Err(LlmError::InvalidResponse(
                        "l'identité du profil ou du modèle ne correspond pas à la requête"
                            .to_owned(),
                    ));
                }
                Ok(response)
            });
            let attempt_record = AttemptRecord {
                operation_id: &operation_id,
                profile,
                provider_kind: transcriber.id(),
                request,
                attempt,
                duration: started.elapsed(),
                permit: &permit,
            };
            if let Ok(response) = &result {
                permit.finish(response.usage);
            }
            let recorded = self.record_transcription_attempt(&attempt_record, &result);
            drop(permit);
            match result {
                Ok(response) => {
                    self.runtime_manager().record_success(&profile.id, &profile.runtime);
                    // Une transcription reçue et facturée n'est jamais jetée parce
                    // que sa ligne d'usage n'a pas pu être écrite.
                    if let Err(error) = recorded {
                        tracing::warn!(%error, "usage de transcription non enregistré");
                    }
                    return Ok(AiTranscriptionOutcome {
                        operation_id,
                        response,
                        attempts: u32::from(attempt),
                        quota_wait_ms: duration_ms(total_quota_wait),
                    });
                }
                Err(error) => {
                    // L'erreur du fournisseur prime sur un échec d'écriture de l'usage.
                    if let Err(storage) = recorded {
                        tracing::warn!(error = %storage, "usage de transcription non enregistré");
                    }
                    let delay = (error.is_retryable() && attempt < policy.max_attempts)
                        .then(|| crate::retry::retry_delay(&policy, attempt, error.retry_after()))
                        .flatten();
                    let Some(delay) = delay else {
                        self.runtime_manager().record_failure(
                            &profile.id,
                            &profile.runtime,
                            &error,
                        );
                        return Err(AiError::Provider(error));
                    };
                    tracing::warn!(
                        profile_id = %profile.id,
                        attempt = u64::from(attempt),
                        retry_delay_ms = duration_ms(delay),
                        failure_code = error.safe_failure_code(),
                        "nouvelle tentative de transcription planifiée"
                    );
                    if !sleep_unless_cancelled(delay, &observer) {
                        return Err(AiError::Cancelled);
                    }
                }
            }
        }
        Err(AiError::Configuration("la politique de retry n'a permis aucune tentative".to_owned()))
    }

    pub(super) fn record_transcription_attempt(
        &self,
        record: &AttemptRecord<'_>,
        result: &Result<AudioTranscriptionResponse, LlmError>,
    ) -> Result<(), AiError> {
        let Some(store) = self.usage_store() else { return Ok(()) };
        let usage = result.as_ref().ok().and_then(|response| response.usage);
        let pricing = record.profile.pricing.as_ref();
        let audio = &record.request.audio;
        let event = AiUsageEvent {
            occurred_at: chrono::Utc::now(),
            operation_id: Some(record.operation_id.to_owned()),
            operation_type: AUDIO_TRANSCRIPTION_OPERATION_TYPE.to_owned(),
            capability: AiCapability::Transcription.as_str().to_owned(),
            provider_profile_id: record.profile.id.clone(),
            provider_kind: record.provider_kind.to_owned(),
            model: record.request.model.clone(),
            status: if result.is_ok() { "succeeded" } else { "failed" }.to_owned(),
            // Aucune estimation locale en tokens n'existe pour l'audio : la taille
            // et la durée sont enregistrées dans leurs propres colonnes.
            estimated_input_tokens: 0,
            reported_input_tokens: usage.and_then(|value| value.input_tokens),
            reported_output_tokens: usage.and_then(|value| value.output_tokens),
            reported_total_tokens: usage.and_then(|value| value.total_tokens),
            duration_ms: duration_ms(record.duration),
            retry_count: u64::from(record.attempt.saturating_sub(1)),
            record_kind: AiUsageRecordKind::HttpAttempt,
            stage: Some("transcription".to_owned()),
            unit_id: None,
            attempt_number: Some(u32::from(record.attempt)),
            failure_code: result.as_ref().err().map(|error| error.safe_failure_code().to_owned()),
            quota_wait_ms: duration_ms(record.permit.quota_wait()),
            finish_reason: None,
            cost: pricing.and_then(|pricing| pricing.cost(usage)),
            currency: pricing.map(|pricing| pricing.currency.clone()),
            pricing_version: pricing.map(|pricing| pricing.version.clone()),
            reserved_output_tokens: None,
            input_audio_bytes: Some(u64::try_from(audio.bytes.len()).unwrap_or(u64::MAX)),
            input_audio_ms: audio.duration_ms,
        };
        store.record(&event).map_err(AiError::Storage)
    }
}

/// Mesures d'une tentative HTTP de transcription.
pub(super) struct AttemptRecord<'a> {
    pub(super) operation_id: &'a str,
    pub(super) profile: &'a ProviderProfile,
    pub(super) provider_kind: &'static str,
    pub(super) request: &'a AudioTranscriptionRequest,
    pub(super) attempt: u8,
    pub(super) duration: Duration,
    pub(super) permit: &'a RuntimePermit,
}

pub(super) fn cancelled_or_provider(error: LlmError) -> AiError {
    match error {
        LlmError::Cancelled => AiError::Cancelled,
        other => AiError::Provider(other),
    }
}

pub(super) fn duration_ms(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}
