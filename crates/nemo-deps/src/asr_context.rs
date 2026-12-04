//! Importance des dépendances ASR résolue selon le moteur par défaut.

use nemo_core::AsrEngineId;

use crate::{DependencyId, Importance, find_dependency};

/// Contexte explicitement fourni par la couche de configuration.
///
/// `nemo-deps` ne lit aucun fichier de configuration utilisateur : le CLI lui
/// transmet cette valeur résolue afin que les dépendances restent testables.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DependencyContext {
    pub default_asr_engine: AsrEngineId,
}

/// Renvoie l'importance effective d'une dépendance dans le contexte demandé.
///
/// Les modèles sont exclusivement gérés par le catalogue et le cache `nemo-asr`.
#[must_use]
pub fn effective_importance(
    id: DependencyId,
    context: DependencyContext,
) -> Option<Importance> {
    let spec = find_dependency(id)?;
    Some(match id {
        DependencyId::NemoFasterWhisperWorker => match context.default_asr_engine {
            AsrEngineId::FasterWhisper => Importance::Required,
            AsrEngineId::WhisperCpp => Importance::Optional,
        },
        DependencyId::WhisperCli => match context.default_asr_engine {
            AsrEngineId::FasterWhisper => Importance::Optional,
            AsrEngineId::WhisperCpp => Importance::Required,
        },
        _ => spec.importance,
    })
}

#[cfg(test)]
mod tests {
    use nemo_core::AsrEngineId;

    use crate::{DependencyId, DependencyContext, Importance, effective_importance};

    #[test]
    fn faster_whisper_is_required_and_whisper_cpp_is_optional_by_default() {
        let context = DependencyContext { default_asr_engine: AsrEngineId::FasterWhisper };
        assert_eq!(
            effective_importance(DependencyId::NemoFasterWhisperWorker, context),
            Some(Importance::Required)
        );
        assert_eq!(
            effective_importance(DependencyId::WhisperCli, context),
            Some(Importance::Optional)
        );
    }

    #[test]
    fn whisper_cpp_selection_reverses_engine_requirements_without_requiring_a_model_package() {
        let context = DependencyContext { default_asr_engine: AsrEngineId::WhisperCpp };
        assert_eq!(
            effective_importance(DependencyId::NemoFasterWhisperWorker, context),
            Some(Importance::Optional)
        );
        assert_eq!(
            effective_importance(DependencyId::WhisperCli, context),
            Some(Importance::Required)
        );
    }
}
