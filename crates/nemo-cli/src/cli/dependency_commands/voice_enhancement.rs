//! `nemo deps voice-enhancement` : ressources des débruiteurs vocaux (modèles
//! RNNoise, exécutable DeepFilterNet). Aucun vault n'est ouvert : elles vivent
//! dans le magasin de ressources de l'utilisateur. Le choix du débruiteur
//! appliqué par défaut se fait dans `nemo config audio`.

use super::*;
use nemo_app::voice_enhancement::{
    install_voice_enhancement, remove_voice_enhancement, voice_enhancement_installed_by_nemo,
    voice_enhancement_status,
};
use nemo_core::VoiceEnhancementMethod;

pub(super) fn run(
    command: DepsVoiceEnhancementCommand,
    json: bool,
    no_interactive: bool,
    yes: bool,
) -> Result<()> {
    match command {
        DepsVoiceEnhancementCommand::List => list(json),
        DepsVoiceEnhancementCommand::Install { method } => install(method.into(), json),
        DepsVoiceEnhancementCommand::Remove { method } => {
            remove(method.into(), json, no_interactive, yes)
        }
    }
}

/// Libellé lisible de l'état d'un débruiteur, partagé avec `nemo deps list`.
pub(super) fn state_label(state: &str) -> &'static str {
    match state {
        "installed" => "installé",
        "missing" => "absent (facultatif)",
        _ => "altéré",
    }
}

fn list(json: bool) -> Result<()> {
    let statuses = voice_enhancement_status().context("état des débruiteurs vocaux")?;
    let data = serde_json::json!({ "voice_enhancement": statuses });
    let mut model = presentation_from_data("Débruiteurs vocaux", &data)?;
    let mut table = PresentationTable::new(["Débruiteur", "Statut", "Source", "Détail"]);
    for status in &statuses {
        table.add_row([
            voice_enhancement_name(Some(status.method)).to_owned(),
            state_label(status.state).to_owned(),
            status.source.clone(),
            status.detail.clone(),
        ]);
    }
    model.add_table(table);
    model.add_paragraph(
        "Le débruiteur appliqué par défaut se choisit dans `nemo config audio voice-enhancement set`.",
    );
    emit_presentation(json, &model)
}

fn install(method: VoiceEnhancementMethod, json: bool) -> Result<()> {
    let mut progress_tick = 0_usize;
    let stderr_is_terminal = super::support::stderr_is_tty();
    let result = install_voice_enhancement(method, &mut |event| {
        super::support::render_progress_event(event, &mut progress_tick, json, stderr_is_terminal);
    });
    if result.is_err() {
        super::support::finish_progress_line(stderr_is_terminal, json);
    }
    let report = result.with_context(|| {
        format!("installation du débruiteur {}", voice_enhancement_name(Some(method)))
    })?;
    emit(json, &report)
}

fn remove(
    method: VoiceEnhancementMethod,
    json: bool,
    no_interactive: bool,
    yes: bool,
) -> Result<()> {
    let name = voice_enhancement_name(Some(method));
    let not_installed = || {
        anyhow::anyhow!(
            "les ressources du débruiteur {name} ne sont pas installées par Nemo ; Nemo ne désinstalle jamais un programme du système"
        )
    };
    if !voice_enhancement_installed_by_nemo(method)? {
        return Err(not_installed());
    }
    if !yes
        && !confirm(
            &format!("Supprimer les ressources du débruiteur {name} installées par Nemo ?"),
            &format!("supprimer les ressources de {name}"),
            json,
            no_interactive,
        )?
    {
        crate::nemo_println!("Suppression annulée.");
        return Ok(());
    }
    let removal = remove_voice_enhancement(method)
        .with_context(|| format!("suppression des ressources du débruiteur {name}"))?;
    let removal = removal.ok_or_else(not_installed)?;
    emit(json, &serde_json::json!({ "status": "removed", "removed": removal }))
}
