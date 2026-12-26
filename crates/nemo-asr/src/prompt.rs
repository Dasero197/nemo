//! Sort du prompt du cours (contexte libre et lexique) selon le moteur et le
//! Profil technique : ce que le modèle reçoit, ce que le run consigne, et ce que
//! l'utilisateur doit en savoir.

use nemo_core::{AsrEngineId, PromptDelivery, TranscriptionOptions};
use serde_json::Value;

/// Comment le prompt atteint le modèle, d'après le moteur et ses options.
///
/// - faster-whisper ajoute le prompt au début du texte qui conditionne les
///   fenêtres : sans contexte textuel (`condition_on_previous_text = false`),
///   ce texte est vidé après la première fenêtre ; avec lui (sa valeur par
///   défaut), le texte transcrit finit par évincer le prompt.
/// - whisper-cli 1.9.6 ne place un prompt, même porté par
///   `--carry-initial-prompt`, que dans le contexte textuel du modèle
///   (`whisper_full_with_state`, condition `n_max_text_ctx > 0`) :
///   `--max-context 0` l'écarte de toutes les fenêtres. Sans options, il garde
///   son contexte par défaut.
/// - Le moteur distant ne reçoit que le lexique, comme vocabulaire.
#[must_use]
pub fn prompt_delivery(
    engine: AsrEngineId,
    engine_options: &Value,
    prompt: Option<&str>,
) -> PromptDelivery {
    if prompt.is_none_or(|prompt| prompt.trim().is_empty()) {
        return PromptDelivery::NotSent;
    }
    let context = engine_options.get("condition_on_previous_text").and_then(Value::as_bool);
    match engine {
        AsrEngineId::FasterWhisper => match context {
            Some(false) => PromptDelivery::FirstWindowOnly,
            Some(true) | None => PromptDelivery::UntilDisplaced,
        },
        AsrEngineId::WhisperCpp => match context {
            Some(false) => PromptDelivery::NotSent,
            Some(true) => PromptDelivery::UntilDisplaced,
            None if engine_options.is_null() => PromptDelivery::UntilDisplaced,
            // Options sans ce champ : refusées par l'adaptateur avant tout run.
            None => PromptDelivery::NotSent,
        },
        AsrEngineId::Remote => PromptDelivery::NotSent,
    }
}

/// Règle figée des runs consignés sans `prompt_delivery` (avant sa
/// création) : leur récupération retire les échos de ce prompt-là. Ne pas
/// modifier : elle décrit ce que ces runs ont fait.
#[must_use]
pub fn legacy_submitted_prompt_v1<'a>(
    engine: AsrEngineId,
    engine_options: &Value,
    effective_prompt: Option<&'a str>,
) -> Option<&'a str> {
    match engine {
        AsrEngineId::FasterWhisper => effective_prompt,
        AsrEngineId::WhisperCpp => effective_prompt.filter(|_| {
            engine_options
                .get("condition_on_previous_text")
                .and_then(Value::as_bool)
                .unwrap_or(false)
        }),
        AsrEngineId::Remote => None,
    }
}

/// Ce que l'utilisateur doit savoir du sort du prompt du cours.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptNote {
    /// Vrai quand le prompt, ou une partie, reste sans effet.
    pub warning: bool,
    pub message: String,
}

/// Note sur le sort du prompt du cours avec ce moteur et ce set ; `None` sans
/// prompt ni lexique, ou quand rien n'est à signaler.
#[must_use]
pub fn prompt_delivery_note(
    engine: AsrEngineId,
    set_id: &str,
    delivery: PromptDelivery,
    options: &TranscriptionOptions,
) -> Option<PromptNote> {
    let free_prompt =
        options.initial_prompt.as_deref().is_some_and(|prompt| !prompt.trim().is_empty());
    if !free_prompt && options.lexicon_terms.is_empty() {
        return None;
    }
    let (warning, message) = match (engine, delivery) {
        (AsrEngineId::Remote, _) if free_prompt => (
            true,
            "Le moteur distant ne reçoit que le lexique du cours, comme vocabulaire : le prompt du cours est consigné mais sans effet.".to_owned(),
        ),
        (AsrEngineId::Remote, _) => return None,
        (_, PromptDelivery::NotSent) => (
            true,
            format!(
                "Le prompt et le lexique du cours ne sont pas transmis à {engine} par le profil technique `{set_id}` (`condition_on_previous_text = false`) : ils sont consignés mais sans effet."
            ),
        ),
        (_, PromptDelivery::FirstWindowOnly) => (
            false,
            format!(
                "Avec {engine} et le profil technique `{set_id}`, le prompt du cours ne guide que les 30 premières secondes de parole."
            ),
        ),
        (_, PromptDelivery::UntilDisplaced) => (
            false,
            "Le prompt du cours guide le début de la transcription, puis le texte déjà transcrit prend sa place.".to_owned(),
        ),
    };
    Some(PromptNote { warning, message })
}

#[cfg(test)]
mod tests {
    use nemo_core::{AsrEngineId, PromptDelivery, TranscriptionOptions};

    use super::prompt_delivery_note;

    fn options(prompt: Option<&str>, lexicon: &[&str]) -> TranscriptionOptions {
        TranscriptionOptions {
            initial_prompt: prompt.map(str::to_owned),
            lexicon_terms: lexicon.iter().map(|term| (*term).to_owned()).collect(),
            ..TranscriptionOptions::default()
        }
    }

    #[test]
    fn the_note_says_what_reaches_the_model() {
        let with_prompt = options(Some("Cours de réseaux"), &["OSPF"]);
        let note = |engine, delivery, options: &TranscriptionOptions| {
            prompt_delivery_note(engine, "standard", delivery, options)
        };
        // Rien à dire sans prompt ni lexique.
        assert_eq!(
            note(AsrEngineId::WhisperCpp, PromptDelivery::NotSent, &options(None, &[])),
            None
        );
        let ignored = note(AsrEngineId::WhisperCpp, PromptDelivery::NotSent, &with_prompt);
        assert!(ignored.as_ref().is_some_and(|note| note.warning
            && note.message.contains("ne sont pas transmis à whisper.cpp")
            && note.message.contains("`standard`")));
        let first = note(AsrEngineId::FasterWhisper, PromptDelivery::FirstWindowOnly, &with_prompt);
        assert!(first.is_some_and(|note| !note.warning
            && note.message.contains("30 premières secondes")));
        let displaced = note(AsrEngineId::WhisperCpp, PromptDelivery::UntilDisplaced, &with_prompt);
        assert!(displaced.is_some_and(|note| !note.warning));
        // Le moteur distant reçoit le lexique : seul un prompt libre est sans effet.
        let remote = note(AsrEngineId::Remote, PromptDelivery::NotSent, &with_prompt);
        assert!(remote.is_some_and(|note| note.warning && note.message.contains("lexique")));
        assert_eq!(
            note(AsrEngineId::Remote, PromptDelivery::NotSent, &options(None, &["OSPF"])),
            None
        );
    }
}
