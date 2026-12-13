//! Télémétrie d'un appel : événements, observation des tentatives et catalogue d'usage.
use super::*;

/// Mesure d'une tentative destinée au catalogue d'usage.
pub(super) struct UsageSample<'a> {
    pub(super) request: &'a StructuredRequest,
    pub(super) response: Option<&'a StructuredResponse>,
    pub(super) status: &'a str,
    pub(super) estimated_input_tokens: u64,
    pub(super) elapsed: std::time::Duration,
    pub(super) retry_count: u64,
}

/// Observateur d'un appel logique : convertit la télémétrie de la pile fournisseur
/// en événements de progression et en lignes d'usage par tentative HTTP.
pub(super) struct CallTelemetry<'a> {
    pub(super) engine: &'a AiExecutionEngine,
    pub(super) run: Run<'a>,
    pub(super) stage: &'a str,
    pub(super) unit_id: &'a str,
    pub(super) attempts: std::sync::atomic::AtomicU32,
    pub(super) storage_error: std::sync::Mutex<Option<AiStorageError>>,
}

impl<'a> CallTelemetry<'a> {
    pub(super) fn new(
        engine: &'a AiExecutionEngine,
        run: Run<'a>,
        stage: &'a str,
        unit_id: &'a str,
    ) -> Self {
        Self {
            engine,
            run,
            stage,
            unit_id,
            attempts: std::sync::atomic::AtomicU32::new(0),
            storage_error: std::sync::Mutex::new(None),
        }
    }

    pub(super) fn observed_attempts(&self) -> u32 {
        self.attempts.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Une ligne d'usage non persistée doit faire échouer l'appel, comme avant :
    /// l'observateur ne pouvant pas renvoyer d'erreur, elle est restituée ici.
    pub(super) fn take_storage_error(&self) -> Result<(), AiError> {
        match self.storage_error.lock().map(|mut slot| slot.take()) {
            Ok(Some(error)) => Err(AiError::Storage(error)),
            Ok(None) => Ok(()),
            Err(_) => Err(AiError::Storage(AiStorageError::Persistence(
                "verrou de télémétrie IA indisponible".to_owned(),
            ))),
        }
    }

    pub(super) fn base_event(&self, kind: AiEventKind) -> AiEvent {
        event(
            self.run.operation_id,
            kind,
            Some(self.stage),
            Some(self.unit_id),
            self.run.profile,
            None,
        )
    }
}

impl crate::AiCallObserver for CallTelemetry<'_> {
    fn is_cancelled(&self) -> bool {
        self.run.cancellation.is_some_and(AiCancellation::is_cancelled)
    }

    fn quota_wait(&self, notice: &crate::QuotaWaitNotice) {
        let mut event = self.base_event(AiEventKind::QuotaWait);
        event.provider_profile_id = Some(notice.profile_id.clone());
        event.quota = Some(notice.quota.as_str().to_owned());
        event.retry_after_ms =
            notice.wait.map(|wait| u64::try_from(wait.as_millis()).unwrap_or(u64::MAX));
        self.run.events.emit(event);
    }

    fn retry_scheduled(&self, notice: &crate::RetryNotice) {
        let mut event = self.base_event(AiEventKind::RetryScheduled);
        event.model = Some(notice.model.clone());
        event.retry_after_ms = Some(u64::try_from(notice.delay.as_millis()).unwrap_or(u64::MAX));
        event.message = Some(notice.failure_code.to_owned());
        self.run.events.emit(event);
    }

    fn fallback_switched(&self, notice: &crate::FallbackNotice) {
        let mut event = self.base_event(AiEventKind::FallbackSwitched);
        event.provider_profile_id = Some(notice.to_profile_id.clone());
        event.model = Some(notice.to_model.clone());
        event.message = Some(format!("{} ({})", notice.from_profile_id, notice.failure_code));
        event.retry_after_ms = notice.paused_for_ms;
        self.run.events.emit(event);
    }

    fn attempt_finished(&self, report: &crate::AttemptReport) {
        let attempt_number =
            self.attempts.fetch_add(1, std::sync::atomic::Ordering::SeqCst).saturating_add(1);
        let Some(store) = &self.engine.usage_store else { return };
        let pricing = self.engine.pricing_for(&report.profile_id, self.run.profile);
        let usage = report.usage;
        let event = AiUsageEvent {
            occurred_at: chrono::Utc::now(),
            operation_id: Some(self.run.operation_id.to_owned()),
            operation_type: self.run.strategy.operation_type().to_owned(),
            capability: self.run.strategy.capability().as_str().to_owned(),
            provider_profile_id: report.profile_id.clone(),
            provider_kind: report.provider_kind.to_owned(),
            model: report.model.clone(),
            status: if report.failure_code.is_none() { "succeeded" } else { "failed" }.to_owned(),
            estimated_input_tokens: report.estimated_input_tokens,
            reserved_output_tokens: Some(report.reserved_output_tokens),
            reported_input_tokens: usage.and_then(|value| value.input_tokens),
            reported_output_tokens: usage.and_then(|value| value.output_tokens),
            reported_total_tokens: usage.and_then(|value| value.total_tokens),
            duration_ms: u64::try_from(report.duration.as_millis()).unwrap_or(u64::MAX),
            retry_count: u64::from(attempt_number.saturating_sub(1)),
            record_kind: crate::AiUsageRecordKind::HttpAttempt,
            stage: Some(self.stage.to_owned()),
            unit_id: Some(self.unit_id.to_owned()),
            attempt_number: Some(attempt_number),
            failure_code: report.failure_code.map(str::to_owned),
            quota_wait_ms: u64::try_from(report.quota_wait.as_millis()).unwrap_or(u64::MAX),
            finish_reason: report.finish_reason.clone(),
            cost: pricing.and_then(|pricing| pricing.cost(usage)),
            currency: pricing.map(|pricing| pricing.currency.clone()),
            pricing_version: pricing.map(|pricing| pricing.version.clone()),
            input_audio_bytes: None,
            input_audio_ms: None,
        };
        if let Err(error) = store.record(&event)
            && let Ok(mut slot) = self.storage_error.lock()
        {
            slot.get_or_insert(error);
        }
    }
}

pub(super) fn event(
    operation_id: &str,
    kind: AiEventKind,
    stage: Option<&str>,
    unit_id: Option<&str>,
    profile: &ProviderProfile,
    message: Option<&str>,
) -> AiEvent {
    let mut event = AiEvent::new(operation_id, kind);
    event.stage = stage.map(str::to_owned);
    event.unit_id = unit_id.map(str::to_owned);
    event.provider_profile_id = Some(profile.id.clone());
    event.model = Some(profile.model.clone());
    event.message = message.map(str::to_owned);
    event
}

pub(super) fn progress_event(
    operation_id: &str,
    kind: AiEventKind,
    stage: &str,
    completed: &usize,
    total: &usize,
    profile: &ProviderProfile,
) -> AiEvent {
    let mut event = event(operation_id, kind, Some(stage), None, profile, None);
    event.completed_units = Some(*completed as u64);
    event.total_units = Some(*total as u64);
    event
}

impl AiExecutionEngine {
    /// Enregistre un appel logique lorsque la couche runtime n'a rapporté aucune
    /// tentative HTTP (fournisseur personnalisé gérant lui-même ses retries).
    /// Sinon, chaque tentative a déjà été enregistrée par [`CallTelemetry`].
    pub(super) fn record_usage(
        &self,
        run: Run<'_>,
        telemetry: &CallTelemetry<'_>,
        sample: UsageSample<'_>,
    ) -> Result<(), AiError> {
        if telemetry.observed_attempts() > 0 {
            return Ok(());
        }
        let Some(store) = &self.usage_store else {
            return Ok(());
        };
        let Run { operation_id, strategy, profile, provider, .. } = run;
        let UsageSample { request, response, status, estimated_input_tokens, elapsed, retry_count } =
            sample;
        let usage = response.and_then(|value| value.usage);
        let profile_id = response
            .and_then(|value| value.provider_profile_id.clone())
            .unwrap_or_else(|| profile.id.clone());
        let pricing = self.pricing_for(&profile_id, profile);
        let event = AiUsageEvent {
            occurred_at: chrono::Utc::now(),
            operation_id: Some(operation_id.to_owned()),
            operation_type: strategy.operation_type().to_owned(),
            capability: strategy.capability().as_str().to_owned(),
            provider_kind: response
                .map(|value| value.provider_id.clone())
                .unwrap_or_else(|| provider.id().to_owned()),
            model: response
                .map(|value| value.model.clone())
                .unwrap_or_else(|| request.model.clone()),
            status: status.to_owned(),
            estimated_input_tokens,
            reported_input_tokens: usage.and_then(|value| value.input_tokens),
            reported_output_tokens: usage.and_then(|value| value.output_tokens),
            reported_total_tokens: usage.and_then(|value| value.total_tokens),
            duration_ms: u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX),
            retry_count,
            record_kind: crate::AiUsageRecordKind::LogicalCall,
            stage: Some(telemetry.stage.to_owned()),
            unit_id: Some(telemetry.unit_id.to_owned()),
            attempt_number: None,
            failure_code: None,
            quota_wait_ms: 0,
            finish_reason: response.and_then(|value| value.finish_reason.clone()),
            cost: pricing.and_then(|pricing| pricing.cost(usage)),
            currency: pricing.map(|pricing| pricing.currency.clone()),
            pricing_version: pricing.map(|pricing| pricing.version.clone()),
            reserved_output_tokens: None,
            input_audio_bytes: None,
            input_audio_ms: None,
            provider_profile_id: profile_id,
        };
        store.record(&event).map_err(AiError::Storage)?;
        Ok(())
    }

    /// Tarification du profil qui a répondu : profil primaire ou route fallback
    /// déclarée dans le catalogue fourni par [`AiEngine`](crate::AiEngine).
    pub(super) fn pricing_for<'a>(
        &'a self,
        profile_id: &str,
        primary: &'a ProviderProfile,
    ) -> Option<&'a crate::ProviderPricing> {
        if profile_id == primary.id {
            return primary.pricing.as_ref();
        }
        self.pricing.get(profile_id)
    }
}
