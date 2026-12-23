//! Vues de la compaction des sources.

use super::*;

fn compaction_saving(source_chars: usize, compacted_chars: usize) -> String {
    if source_chars == 0 {
        return "—".to_owned();
    }
    let kept = u64::try_from(compacted_chars).unwrap_or(u64::MAX).saturating_mul(100)
        / u64::try_from(source_chars).unwrap_or(u64::MAX).max(1);
    format!(
        "{compacted_chars} / {} ({kept} % du texte normalisé)",
        count_noun(source_chars as u64, "caractère", "caractères")
    )
}

pub(crate) fn emit_source_compaction_outcome(
    json: bool,
    outcome: &nemo_app::SourceCompactionOutcome,
) -> Result<()> {
    let title = if outcome.ai_operation_id.is_none() {
        "Compaction des sources — rien à compacter, aucun appel IA"
    } else {
        "Compaction des sources terminée"
    };
    let badge = if outcome.rejected.is_empty() {
        PresentationBadge::success("OK")
    } else {
        PresentationBadge::warning("ÉCARTS")
    };
    let mut model = presentation_from_data(title, outcome)?.with_badge(badge);
    let mut kv = KeyValueGroup::new();
    kv.add("Séance", format!("{} · {}", outcome.session_title, short_or_full(&outcome.session_id)))
        .add("Mode", outcome.mode.as_str())
        .add(
            "Extraits",
            format!(
                "{} au total · {} compacté(s) · {} déjà compacté(s) · {} écarté(s)",
                outcome.unit_count,
                outcome.compacted,
                outcome.reused,
                outcome.rejected.len()
            ),
        );
    if outcome.compacted + outcome.reused > 0 {
        kv.add("Taille", compaction_saving(outcome.source_chars, outcome.compacted_chars));
    }
    if let Some(operation_id) = &outcome.ai_operation_id {
        kv.add("Opération nemo-ai", operation_id.clone());
    }
    model.add_key_values(kv);
    if !outcome.rejected.is_empty() {
        let mut table = PresentationTable::new(["Extrait écarté", "Source", "Motif"]);
        for rejection in &outcome.rejected {
            table.add_row([
                rejection.chunk_id.clone(),
                rejection.source_title.clone(),
                rejection.reason.clone(),
            ]);
        }
        model.add_table(table);
        model.add_paragraph(
            "Les extraits écartés gardent leur normalisation déterministe dans le Digest.",
        );
    }
    if outcome.unit_count == 0 {
        model.add_paragraph(
            "Cette séance n'a aucune ressource exploitable : lie un document avec `nemo doc link` ou transcris un enregistrement avec `nemo transcribe`, puis relance la compaction.",
        );
    } else if outcome.compacted.saturating_add(outcome.reused) > 0 {
        model.add_paragraph(format!(
            "La prochaine préparation (`nemo digest prepare`, compaction `auto` ou `{}`) utilisera ces compactions.",
            outcome.mode.as_str()
        ));
    }
    emit_presentation(json, &model)
}

pub(crate) fn emit_source_compaction_status(
    json: bool,
    status: &nemo_app::SourceCompactionStatus,
) -> Result<()> {
    let mut model = presentation_from_data("Compactions des sources", status)?;
    let mut kv = KeyValueGroup::new();
    let count = |select: fn(&nemo_app::SourceCompactionEntry) -> Option<usize>| {
        status.entries.iter().filter(|entry| select(entry).is_some()).count()
    };
    kv.add("Séance", format!("{} · {}", status.session_title, short_or_full(&status.session_id)))
        .add(
            "Extraits",
            format!(
                "{} au total · {} nettoyé(s) · {} condensé(s)",
                status.entries.len(),
                count(|entry| entry.cleaned_chars),
                count(|entry| entry.condensed_chars)
            ),
        );
    model.add_key_values(kv);
    if !status.entries.is_empty() {
        let mut table =
            PresentationTable::new(["Extrait", "Source", "Normalisé", "Nettoyé", "Condensé"]);
        let chars = |value: Option<usize>, unusable: bool| {
            if unusable {
                "invalide".to_owned()
            } else {
                value.map_or_else(|| "—".to_owned(), |n| n.to_string())
            }
        };
        for entry in &status.entries {
            table.add_row([
                entry.chunk_id.clone(),
                entry.source_title.clone(),
                entry.normalized_chars.to_string(),
                chars(
                    entry.cleaned_chars,
                    entry.unusable_modes.contains(&nemo_app::CompactionMode::Nettoyage),
                ),
                chars(
                    entry.condensed_chars,
                    entry.unusable_modes.contains(&nemo_app::CompactionMode::Condensation),
                ),
            ]);
        }
        model.add_table(table);
        let mut invalid_modes = Vec::new();
        for mode in [nemo_app::CompactionMode::Nettoyage, nemo_app::CompactionMode::Condensation] {
            if status.entries.iter().any(|entry| entry.unusable_modes.contains(&mode)) {
                invalid_modes.push(mode);
            }
        }
        for mode in invalid_modes {
            model.add_paragraph(format!(
                "Des compactions `{}` enregistrées ne passent plus les contrôles de fidélité (fichier modifié ou seuils changés) : la préparation du Digest les ignore. Refais-les avec `{}`.",
                mode.as_str(),
                crate::cli::hints::compact_run(mode.as_str(), &status.session_id)
            ));
        }
    }
    emit_presentation(json, &model)
}
