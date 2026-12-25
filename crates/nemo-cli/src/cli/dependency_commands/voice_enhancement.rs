//! `nemo deps voice-enhancement` : ressources des débruiteurs vocaux (modèles
//! RNNoise, exécutable DeepFilterNet). Aucun vault n'est ouvert : elles vivent
//! dans le magasin de ressources de l'utilisateur. Le choix du débruiteur
//! appliqué par défaut se fait dans `nemo config audio`.

use super::*;
use nemo_app::voice_enhancement::{
    VoiceEnhancementInstallReport, VoiceEnhancementResourceState, install_voice_enhancement,
    remove_voice_enhancement, voice_enhancement_installed_by_nemo, voice_enhancement_status,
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
        DepsVoiceEnhancementCommand::Install { method, managed } => {
            install(method.into(), managed, json)
        }
        DepsVoiceEnhancementCommand::Remove { method } => {
            remove(method.into(), json, no_interactive, yes)
        }
    }
}

/// Libellé lisible de l'état d'un débruiteur, partagé avec `nemo deps list`.
pub(super) fn state_label(state: VoiceEnhancementResourceState) -> &'static str {
    match state {
        VoiceEnhancementResourceState::Installed => "installé",
        VoiceEnhancementResourceState::Missing => "absent (facultatif)",
        VoiceEnhancementResourceState::Damaged => "altéré",
        VoiceEnhancementResourceState::Unusable => "inutilisable",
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

fn install(method: VoiceEnhancementMethod, managed: bool, json: bool) -> Result<()> {
    let mut progress_tick = 0_usize;
    let stderr_is_terminal = super::support::stderr_is_tty();
    let result = install_voice_enhancement(method, managed, &mut |event| {
        super::support::render_progress_event(event, &mut progress_tick, json, stderr_is_terminal);
    });
    if result.is_err() {
        super::support::finish_progress_line(stderr_is_terminal, json);
    }
    let report = result.with_context(|| {
        format!("installation du débruiteur {}", voice_enhancement_name(Some(method)))
    })?;
    let data = presentation_data_value(&report)?;
    let mut model = crate::presentation::presentation_model(&data);
    for note in install_notes(&report) {
        model.add_paragraph(note);
    }
    emit_presentation(json, &model)
}

/// Phrases qui expliquent un résultat d'installation que le seul JSON ne dit
/// pas : un `deep-filter` du système n'est ni installé ni vérifié par Nemo, un
/// exécutable imposé par variable passe avant la copie installée, et un test de
/// fonctionnement sauté laisse la copie seulement vérifiée par `--version`.
/// Plusieurs peuvent s'appliquer en même temps.
fn install_notes(report: &VoiceEnhancementInstallReport) -> Vec<String> {
    let VoiceEnhancementInstallReport::DeepFilter(report) = report else {
        return Vec::new();
    };
    let mut notes = Vec::new();
    match report.status {
        "system_provided" => notes.push(format!(
            "Un deep-filter du système est déjà utilisé : Nemo ne l'a pas installé et ne l'a pas \
             vérifié contre son empreinte (non épinglé). Pour installer la copie épinglée de \
             Nemo : `{}`.",
            crate::cli::hints::voice_enhancement_install_managed("deep-filter")
        )),
        "downloaded" | "repaired" if !report.pinned => notes.push(
            "La copie épinglée est installée, mais l'exécutable imposé par NEMO_DEEP_FILTER_BIN \
             garde la priorité : retire cette variable pour l'utiliser."
                .to_owned(),
        ),
        _ => {}
    }
    if report.smoke_test == "skipped" {
        notes.push(format!(
            "Le test de fonctionnement de deep-filter n'a pas pu avoir lieu ({}) : la version \
             installée a seulement répondu à `--version`. Installe FFmpeg avec `{}`, puis \
             réinstalle deep-filter pour le tester.",
            report.smoke_test_note.as_deref().unwrap_or("FFmpeg indisponible"),
            crate::cli::hints::tools_install(&["ffmpeg"], false)
        ));
    }
    notes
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
        return emit_presentation(json, &removal_cancelled("Suppression des ressources")?);
    }
    let removal = remove_voice_enhancement(method)
        .with_context(|| format!("suppression des ressources du débruiteur {name}"))?;
    let removal = removal.ok_or_else(not_installed)?;
    emit_outcome(
        json,
        "Ressources du débruiteur retirées",
        nemo_core::PresentationBadge::success("RETIRÉES"),
        vec![format!(
            "Les ressources du débruiteur {name} installées par Nemo sont supprimées : {}.",
            nemo_fs::ReadablePath::readable(removal.directory.as_path())
        )],
        &serde_json::json!({ "status": "removed", "removed": removal }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use nemo_app::voice_enhancement::{DeepFilterOrigin, DeepFilterReport};

    fn deep_filter_report(status: &'static str, pinned: bool) -> VoiceEnhancementInstallReport {
        VoiceEnhancementInstallReport::DeepFilter(DeepFilterReport {
            program: std::path::PathBuf::from("deep-filter"),
            version: "deep_filter 0.5.6".to_owned(),
            sha256: "0".repeat(64),
            origin: DeepFilterOrigin::Override,
            pinned,
            status,
            smoke_test: "not_run",
            smoke_test_note: None,
        })
    }

    fn skipped(status: &'static str, pinned: bool) -> Vec<String> {
        let VoiceEnhancementInstallReport::DeepFilter(mut report) =
            deep_filter_report(status, pinned)
        else {
            panic!("rapport deep-filter attendu");
        };
        report.smoke_test = "skipped";
        report.smoke_test_note = Some("démarrage de ffmpeg impossible".to_owned());
        install_notes(&VoiceEnhancementInstallReport::DeepFilter(report))
    }

    #[test]
    fn a_fresh_pinned_copy_shadowed_by_the_override_variable_is_explained() {
        for status in ["downloaded", "repaired"] {
            let notes = install_notes(&deep_filter_report(status, false));
            assert_eq!(notes.len(), 1, "{status} : {notes:?}");
            assert!(notes[0].contains("NEMO_DEEP_FILTER_BIN"), "{status} : {notes:?}");
        }
        assert!(install_notes(&deep_filter_report("downloaded", true)).is_empty());
    }

    #[test]
    fn a_skipped_smoke_test_is_explained_with_its_reason_and_the_fix() {
        let notes = skipped("downloaded", true);
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert!(notes[0].contains("démarrage de ffmpeg impossible"), "{notes:?}");
        assert!(notes[0].contains("`nemo deps tools install ffmpeg`"), "{notes:?}");
    }

    #[test]
    fn a_skipped_smoke_test_does_not_hide_the_override_variable_note() {
        let notes = skipped("downloaded", false);
        assert_eq!(notes.len(), 2, "{notes:?}");
        assert!(notes[0].contains("NEMO_DEEP_FILTER_BIN"), "{notes:?}");
        assert!(notes[1].contains("démarrage de ffmpeg impossible"), "{notes:?}");
    }

    #[test]
    fn every_state_has_its_own_label() {
        let labels = [
            state_label(VoiceEnhancementResourceState::Installed),
            state_label(VoiceEnhancementResourceState::Missing),
            state_label(VoiceEnhancementResourceState::Damaged),
            state_label(VoiceEnhancementResourceState::Unusable),
        ];
        assert_eq!(labels, ["installé", "absent (facultatif)", "altéré", "inutilisable"]);
    }
}
