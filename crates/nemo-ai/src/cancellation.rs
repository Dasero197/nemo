//! Annulation coopérative des opérations IA.
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

/// Jeton d'annulation partagé entre l'appelant (CLI, interface) et le moteur.
///
/// L'annulation est coopérative : le moteur la vérifie avant chaque appel
/// fournisseur et pendant les attentes de quota. Un appel HTTP déjà parti n'est
/// pas interrompu ; sa réponse est persistée puis l'opération s'arrête en état
/// reprenable.
#[derive(Debug, Clone, Default)]
pub struct AiCancellation(Arc<AtomicBool>);

impl AiCancellation {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.0.store(true, Ordering::SeqCst);
    }

    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}
