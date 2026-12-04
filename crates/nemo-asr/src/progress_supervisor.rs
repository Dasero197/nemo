//! Heartbeat commun des moteurs ASR externes.
//!
//! Un heartbeat décrit uniquement l'absence récente d'événement moteur. Il ne
//! constitue jamais une mesure de progression et ne réinitialise pas l'horloge
//! d'inactivité qu'il observe.

use std::time::{Duration, Instant};

pub(super) const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, Copy)]
pub(super) struct ProgressHeartbeat {
    started_at: Instant,
    last_engine_event_at: Instant,
    last_heartbeat_at: Instant,
}

impl ProgressHeartbeat {
    pub(super) fn new(started_at: Instant) -> Self {
        Self {
            started_at,
            last_engine_event_at: started_at,
            last_heartbeat_at: started_at,
        }
    }

    /// Recale l'inactivité uniquement après un événement moteur reconnu.
    pub(super) fn record_engine_event(&mut self, at: Instant) {
        self.last_engine_event_at = at;
    }

    /// Le heartbeat n'est dû que si le moteur est silencieux et que l'intervalle
    /// minimal depuis le heartbeat précédent est également écoulé.
    pub(super) fn should_emit(&self, now: Instant, interval: Duration) -> bool {
        !interval.is_zero()
            && now.saturating_duration_since(self.last_engine_event_at) >= interval
            && now.saturating_duration_since(self.last_heartbeat_at) >= interval
    }

    pub(super) fn record_heartbeat(&mut self, at: Instant) {
        self.last_heartbeat_at = at;
    }

    pub(super) fn elapsed(&self, now: Instant) -> Duration {
        now.saturating_duration_since(self.started_at)
    }
}

#[cfg(test)]
mod tests {
    use super::{HEARTBEAT_INTERVAL, ProgressHeartbeat};
    use std::time::{Duration, Instant};

    #[test]
    fn heartbeat_waits_for_engine_silence() {
        let started = Instant::now();
        let heartbeat = ProgressHeartbeat::new(started);

        assert!(!heartbeat.should_emit(started + Duration::from_millis(999), HEARTBEAT_INTERVAL));
        assert!(heartbeat.should_emit(started + HEARTBEAT_INTERVAL, HEARTBEAT_INTERVAL));
    }

    #[test]
    fn recognized_engine_event_resets_idle_window() {
        let started = Instant::now();
        let mut heartbeat = ProgressHeartbeat::new(started);
        heartbeat.record_heartbeat(started + HEARTBEAT_INTERVAL);
        heartbeat.record_engine_event(started + Duration::from_millis(1_500));

        assert!(!heartbeat.should_emit(started + Duration::from_millis(2_499), HEARTBEAT_INTERVAL));
        assert!(heartbeat.should_emit(started + Duration::from_millis(2_500), HEARTBEAT_INTERVAL));
    }

    #[test]
    fn heartbeat_does_not_reset_engine_idle_clock() {
        let started = Instant::now();
        let mut heartbeat = ProgressHeartbeat::new(started);
        let first_heartbeat = started + HEARTBEAT_INTERVAL;
        assert!(heartbeat.should_emit(first_heartbeat, HEARTBEAT_INTERVAL));
        heartbeat.record_heartbeat(first_heartbeat);

        let second_heartbeat = first_heartbeat + HEARTBEAT_INTERVAL;
        assert!(heartbeat.should_emit(second_heartbeat, HEARTBEAT_INTERVAL));
        heartbeat.record_heartbeat(second_heartbeat);
        assert!(heartbeat.elapsed(second_heartbeat) >= Duration::from_secs(2));
    }
}
