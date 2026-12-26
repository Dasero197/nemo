//! Tests du moteur d'exécution ; ce module porte le support partagé.
use super::*;

mod engine_extension;
mod execution_planning;
mod interrupt_resume;
mod map_packing;
mod output_escalation;
mod stage_budget;

#[derive(Default)]
struct CollectingEventSink(std::sync::Mutex<Vec<AiEvent>>);

impl AiEventSink for CollectingEventSink {
    fn emit(&self, event: AiEvent) {
        if let Ok(mut events) = self.0.lock() {
            events.push(event);
        }
    }
}
