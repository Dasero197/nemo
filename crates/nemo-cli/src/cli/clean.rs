use super::{commands::CleanArgs, support::emit_outcome};
use anyhow::{Context, bail};
use nemo_fs::ReadablePath;
use nemo_fs::scratch::SweepReport;
use nemo_vault::Vault;
use std::{path::Path, time::Duration};

pub(super) fn run(
    args: &CleanArgs,
    confirmed: bool,
    json: bool,
    vault_path: Option<&Path>,
) -> anyhow::Result<()> {
    let Some(path) = vault_path else {
        bail!("aucun vault n'est configuré ; passe `--vault CHEMIN`");
    };
    // Open the vault directly: constructing NemoApp sweeps crash leftovers and
    // would make a default clean preview mutate the inspected data.
    let vault =
        Vault::open(path).with_context(|| format!("ouverture du vault {}", path.readable()))?;
    if let Some(operation_id) = args.restore_operation.as_deref() {
        if !confirmed {
            emit_outcome(
                json,
                "Restauration IA",
                nemo_core::PresentationBadge::success("APERÇU"),
                vec![
                    format!("Résultat à restaurer : {operation_id}"),
                    "Aucune modification".to_owned(),
                ],
                &serde_json::json!({"operation_id": operation_id, "restored": false}),
            )?;
            return Ok(());
        }
        let restored = nemo_app::restore_quarantined_ai_result(path, operation_id)?;
        emit_outcome(
            json,
            "Restauration IA",
            nemo_core::PresentationBadge::success("RESTAURÉ"),
            vec![format!("Résultat restauré : {}", restored.operation_id)],
            &serde_json::json!({"operation_id": restored.operation_id, "restored": true}),
        )?;
        return Ok(());
    }
    if let Some(run_id) = args.restore_run.as_deref() {
        if !confirmed {
            emit_outcome(
                json,
                "Restauration audio L2",
                nemo_core::PresentationBadge::success("APERÇU"),
                vec![format!("WAV à restaurer : {run_id}"), "Aucune modification".to_owned()],
                &serde_json::json!({"run_id": run_id, "restored": false}),
            )?;
            return Ok(());
        }
        nemo_app::restore_audio_normalization_l2(path, run_id)?;
        emit_outcome(
            json,
            "Restauration audio L2",
            nemo_core::PresentationBadge::success("RESTAURÉ"),
            vec![format!("WAV restauré pour le run {run_id}")],
            &serde_json::json!({"run_id": run_id, "restored": true}),
        )?;
        return Ok(());
    }
    if args.level == 3 && args.operation.is_none() {
        bail!("le niveau 3 exige `--operation ID` afin de confirmer chaque sortie séparément");
    }
    if args.operation.is_some() && args.level != 3 {
        bail!("`--operation` s'utilise avec `--level 3`");
    }
    if args.operation.is_some() && !args.include_paid {
        bail!("une sortie d'opération IA exige `--include-paid` et un aperçu de son coût");
    }
    if args.level == 2 && args.run.is_none() {
        bail!("le niveau 2 exige `--run ID` pour reproduire et confirmer un seul WAV");
    }
    if args.run.is_some() && args.level != 2 {
        bail!("`--run` s'utilise avec `--level 2`");
    }
    let selected_ai_run = args
        .operation
        .as_deref()
        .map(|operation_id| {
            nemo_ai::AiRunStore::open(&vault)
                .get(operation_id)?
                .ok_or_else(|| anyhow::anyhow!("opération IA `{operation_id}` introuvable"))
        })
        .transpose()?;
    if let Some(record) = selected_ai_run.as_ref() {
        nemo_ai::AiRunStore::open(&vault).validate_obsolete_paid_result(&record.operation_id)?;
    }
    let ai_cost = selected_ai_run
        .as_ref()
        .and_then(|record| record.report.as_ref())
        .and_then(|report| report.usage.as_ref())
        .map(|usage| {
            usage
                .cost_by_currency
                .iter()
                .map(|(currency, cost)| format!("{cost:.4} {currency}"))
                .collect::<Vec<_>>()
                .join(", ")
        })
        .unwrap_or_else(|| "inconnu".to_owned());
    let ai_result_bytes = selected_ai_run
        .as_ref()
        .and_then(|record| {
            nemo_ai::AiRunStore::open(&vault)
                .paid_result_artifact_size_bytes(&record.operation_id)
                .ok()
        })
        .unwrap_or(0);
    let legacy_age = Duration::from_secs(24 * 60 * 60);
    let audio_records = if args.level >= 1 {
        nemo_app::audio_normalization_cleanup_inventory(path)?
    } else {
        Vec::new()
    };
    let audio_candidates =
        audio_records.iter().filter(|record| record.removable).cloned().collect::<Vec<_>>();
    let selected_audio_run = args
        .run
        .as_deref()
        .map(|run_id| {
            audio_records
                .iter()
                .find(|record| record.run_id == run_id && record.replay_candidate)
                .cloned()
                .ok_or_else(|| anyhow::anyhow!("run audio `{run_id}` introuvable ou protégé"))
        })
        .transpose()?;
    let audio_reproduced = if let Some(record) = selected_audio_run.as_ref() {
        nemo_app::verify_audio_normalization_reproduction(path, record)?
    } else {
        false
    };
    if selected_audio_run.is_some() && !audio_reproduced {
        bail!("la normalisation ne se reproduit pas à l'identique; elle reste protégée");
    }
    let mut report = if selected_ai_run.is_some() || selected_audio_run.is_some() {
        SweepReport::default()
    } else {
        vault.crash_leftover_inventory()
    };
    if args.level >= 1 && selected_ai_run.is_none() && selected_audio_run.is_none() {
        add(&mut report, vault.legacy_audio_scratch_inventory(legacy_age));
        report.removed += audio_candidates.len();
        report.bytes = report.bytes.saturating_add(
            audio_candidates
                .iter()
                .fold(0_u64, |total, record| total.saturating_add(record.output_size_bytes)),
        );
        report.kept += audio_records.iter().filter(|record| !record.removable).count();
    }
    if selected_ai_run.is_some() {
        report.removed += 1;
    }
    if selected_audio_run.is_some() {
        report.removed += 1;
    }
    let mut quarantined_bytes = ai_result_bytes
        .saturating_add(selected_audio_run.as_ref().map_or(0, |record| record.output_size_bytes));
    let action = if confirmed {
        if let Some(record) = selected_audio_run.as_ref() {
            if args.confirm_run.as_deref() != Some(record.run_id.as_str()) {
                bail!(
                    "confirmation textuelle requise : répète l'identifiant complet avec `--confirm-run {}`",
                    record.run_id
                );
            }
            nemo_app::apply_audio_normalization_l2(path, record)?;
            SweepReport { removed: 1, ..SweepReport::default() }
        } else if let Some(record) = selected_ai_run.as_ref() {
            if args.confirm_operation.as_deref() != Some(record.operation_id.as_str()) {
                bail!(
                    "confirmation textuelle requise : répète l'identifiant complet avec `--confirm-operation {}`",
                    record.operation_id
                );
            }
            let (cleaned, bytes) = nemo_app::quarantine_paid_ai_result(path, &record.operation_id)?;
            quarantined_bytes = bytes;
            SweepReport {
                removed: 1,
                bytes: 0,
                kept: usize::from(cleaned.state != nemo_ai::AiRunState::Quarantined),
            }
        } else {
            let mut applied = if args.level >= 1 {
                nemo_app::apply_audio_normalization_cleanup(path, &audio_candidates)?
            } else {
                SweepReport::default()
            };
            add(&mut applied, vault.sweep_crash_leftovers());
            if args.level >= 1 {
                add(&mut applied, vault.sweep_legacy_audio_scratch(legacy_age));
            }
            applied
        }
    } else {
        report
    };
    let mode = if confirmed { "nettoyage appliqué" } else { "aperçu, aucune suppression" };
    emit_outcome(
        json,
        "Nettoyage Nemo",
        nemo_core::PresentationBadge::success(if confirmed { "APPLIQUÉ" } else { "APERÇU" }),
        vec![
            format!("Niveau : L{}", args.level),
            format!("Restes admissibles : {}", action.removed),
            format!("Espace récupérable : {} octets", action.bytes),
            format!("Volume en quarantaine : {quarantined_bytes} octets"),
            format!("Conservés ou protégés : {}", action.kept),
            selected_ai_run.as_ref().map_or_else(
                || "Sortie IA payée : aucune".to_owned(),
                |record| format!("Sortie IA {} : coût {ai_cost}", record.operation_id),
            ),
            mode.to_owned(),
        ],
        &serde_json::json!({
            "level": args.level,
            "applied": confirmed,
            "eligible": action.removed,
            "bytes": action.bytes,
            "kept": action.kept,
            "ai_operation_id": selected_ai_run.as_ref().map(|record| &record.operation_id),
            "ai_cost": selected_ai_run.as_ref().map(|_| ai_cost),
            "audio_run_id": selected_audio_run.as_ref().map(|record| &record.run_id),
            "audio_reproduced": selected_audio_run.as_ref().map(|_| audio_reproduced),
            "quarantined_bytes": quarantined_bytes,
        }),
    )?;
    if args.deps {
        super::dependency_commands::prune_dependencies(json, confirmed)?;
    }
    Ok(())
}

fn add(total: &mut SweepReport, next: SweepReport) {
    total.removed += next.removed;
    total.bytes = total.bytes.saturating_add(next.bytes);
    total.kept += next.kept;
}
