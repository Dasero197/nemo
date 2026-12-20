//! `nemo audio voice-enhancement` : état et installation des modèles des
//! débruiteurs vocaux. Aucun vault n'est ouvert : les modèles vivent dans le
//! magasin de ressources de l'utilisateur.

use super::commands::VoiceEnhancementCommand;
use super::*;

pub(super) fn run(command: VoiceEnhancementCommand, json: bool) -> Result<()> {
    match command {
        VoiceEnhancementCommand::Status => {
            let statuses = nemo_app::voice_enhancement::voice_enhancement_status()
                .context("état des débruiteurs vocaux")?;
            emit(json, &serde_json::json!({ "voice_enhancement": statuses }))
        }
        VoiceEnhancementCommand::Install { method } => {
            let method: nemo_core::VoiceEnhancementMethod = method.into();
            let mut progress_tick = 0_usize;
            let stderr_is_terminal = super::support::stderr_is_tty();
            let result =
                nemo_app::voice_enhancement::install_voice_enhancement(method, &mut |event| {
                    super::support::render_progress_event(
                        event,
                        &mut progress_tick,
                        json,
                        stderr_is_terminal,
                    );
                });
            if result.is_err() {
                super::support::finish_progress_line(stderr_is_terminal, json);
            }
            let report = result.with_context(|| format!("installation du débruiteur {method}"))?;
            emit(json, &report)
        }
    }
}
