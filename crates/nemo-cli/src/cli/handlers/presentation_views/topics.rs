//! Vues des notions : suggestions et accumulation.

use super::*;

pub(crate) fn emit_topic_suggestions_outcome(
    json: bool,
    outcome: &nemo_app::TopicSuggestionRunOutcome,
) -> Result<()> {
    let title = if outcome.reused_existing {
        "Suggestions de notions existantes — entrées identiques, aucun appel IA"
    } else {
        "Suggestions de notions générées — revue humaine requise"
    };
    let mut model =
        presentation_from_data(title, outcome)?.with_badge(PresentationBadge::info("REVUE"));
    let mut kv = KeyValueGroup::new();
    kv.add("Séance", format!("{} · {}", outcome.session_title, outcome.session_id))
        .add(
            "Fournisseur",
            format!(
                "{} / {} / {}",
                outcome.provider_profile_id, outcome.provider_kind, outcome.model
            ),
        )
        .add("Suggestions / run", format!("{} · {}", outcome.suggestion_count, outcome.run_id))
        .add("Artefact", outcome.output_path.clone());
    model.add_key_values(kv);

    if !outcome.suggestions.is_empty() {
        let mut table = PresentationTable::new(["Réf.", "Notion proposée", "Confiance", "État"])
            .with_status_columns([3]);
        for suggestion in &outcome.suggestions {
            table.add_row([
                suggestion.id.short_ref(),
                suggestion.suggested_label.clone().unwrap_or_else(|| "notion existante".to_owned()),
                format!("{:.0} %", suggestion.confidence * 100.0),
                topic_suggestion_state_label(suggestion.state).to_owned(),
            ]);
        }
        model.add_table(table);
    }
    add_topic_suggestion_details(&mut model, &outcome.suggestions);
    emit_presentation(json, &model)
}

fn add_topic_suggestion_details(
    model: &mut PresentationModel,
    suggestions: &[nemo_domain::TopicSuggestion],
) {
    for (index, suggestion) in suggestions.iter().enumerate() {
        let target = suggestion.suggested_topic_id.map_or_else(
            || suggestion.suggested_label.clone().unwrap_or_else(|| "nouvelle notion".to_owned()),
            |topic_id| format!("notion existante · {}", topic_id.short_ref()),
        );
        model.add_heading(format!("Suggestion {} · {}", index + 1, target));
        let mut details = KeyValueGroup::new();
        details
            .add("État", topic_suggestion_state_label(suggestion.state))
            .add("Confiance", format!("{:.0} %", suggestion.confidence * 100.0));
        model.add_key_values(details);
        model.add_heading("Justification");
        model.add_paragraph(suggestion.reason.clone());

        if suggestion.evidence.is_empty() {
            model.add_paragraph("Aucune preuve détaillée enregistrée pour cette suggestion.");
            continue;
        }
        model.add_heading("Preuves et provenance");
        for proof in &suggestion.evidence {
            let resource =
                short_ref_from_str(&proof.resource_id).unwrap_or_else(|| proof.resource_id.clone());
            let position = if let Some(page) = proof.page_number {
                format!("page {page}")
            } else if let (Some(start), Some(end)) = (proof.start_ms, proof.end_ms) {
                format!(
                    "{}–{}",
                    format_transcript_timestamp(start, '.'),
                    format_transcript_timestamp(end, '.')
                )
            } else {
                "extrait texte".to_owned()
            };
            model.add_paragraph(format!("Ressource {resource} · {position}"));
            if let Some(quote) = proof.quote_or_excerpt.as_deref() {
                model.add_paragraph(format!("Citation : {}", quote.replace('\n', " ")));
            }
        }
    }
}

fn topic_suggestion_state_label(state: nemo_domain::TopicSuggestionState) -> &'static str {
    match state {
        nemo_domain::TopicSuggestionState::Pending => "En attente de revue",
        nemo_domain::TopicSuggestionState::Accepted => "Acceptée",
        nemo_domain::TopicSuggestionState::Rejected => "Rejetée",
    }
}

/// Libellé français d'un type de relation, lu « origine · type · destination ».
pub(crate) const fn topic_relation_kind_label(
    kind: nemo_domain::TopicRelationKind,
) -> &'static str {
    match kind {
        nemo_domain::TopicRelationKind::RelatedTo => "est lié à",
        nemo_domain::TopicRelationKind::PrerequisiteOf => "est un prérequis de",
        nemo_domain::TopicRelationKind::PartOf => "fait partie de",
        nemo_domain::TopicRelationKind::ContrastsWith => "s'oppose à",
    }
}

/// Relations d'une notion : référence, notion d'origine, type, notion de destination et
/// provenance. Le JSON reste la liste brute des relations.
pub(crate) fn emit_topic_relations(
    json: bool,
    topics: &[nemo_domain::Topic],
    relations: &[nemo_domain::TopicRelation],
) -> Result<()> {
    let mut model = presentation_from_data("Relations entre notions", relations)?;
    if relations.is_empty() {
        model.add_paragraph("Aucune relation ; ajoute-en une avec `nemo topics relate`.");
        return emit_presentation(json, &model);
    }
    let name = |id: nemo_domain::TopicId| {
        topics
            .iter()
            .find(|topic| topic.id == id)
            .map_or_else(|| id.short_ref(), |topic| topic.name.clone())
    };
    let mut table =
        PresentationTable::new(["Réf.", "Notion d'origine", "Type", "Notion cible", "Origine"]);
    for relation in relations {
        table.add_row([
            relation.id.short_ref(),
            name(relation.source_topic_id),
            topic_relation_kind_label(relation.relation_kind).to_owned(),
            name(relation.target_topic_id),
            match relation.origin {
                nemo_domain::TopicRelationOrigin::Manual => "manuelle",
                nemo_domain::TopicRelationOrigin::Assistant => "assistant",
            }
            .to_owned(),
        ]);
    }
    model.add_table(table);
    emit_presentation(json, &model)
}

/// Confirmation du retrait d'une relation.
pub(crate) fn emit_topic_unrelated(
    json: bool,
    source: &str,
    target: &str,
    kind: nemo_domain::TopicRelationKind,
) -> Result<()> {
    let data = serde_json::json!({
        "status": "removed",
        "source": source,
        "target": target,
        "relation_kind": kind.as_str(),
    });
    emit_presentation(
        json,
        &outcome_model(
            "Relation retirée",
            PresentationBadge::success("RETIRÉE"),
            [format!(
                "`{source}` {} `{target}` : la relation n'existe plus ; les deux notions sont conservées.",
                topic_relation_kind_label(kind)
            )],
            &data,
        )?,
    )
}

pub(crate) fn emit_accumulated_topics(
    json: bool,
    outcome: &nemo_app::AccumulatedTopicsOutcome,
) -> Result<()> {
    let mut model = presentation_from_data("Notions accumulées (multi-runs)", outcome)?;
    let mut kv = KeyValueGroup::new();
    kv.add("Séance", outcome.session_id.clone())
        .add("Runs utilisés", outcome.runs_used.len().to_string())
        .add("Total accumulé", outcome.total_accumulated.to_string())
        .add("Doublons détectés", outcome.deduplicated_count.to_string());
    model.add_key_values(kv);
    if outcome.topics.is_empty() {
        model.add_paragraph("Aucune notion validée trouvée pour les runs demandés.");
    } else {
        let mut table = PresentationTable::new(["Notion", "Run source", "Doublon"]);
        for entry in &outcome.topics {
            table.add_row([
                entry.topic_name.clone(),
                entry.source_run_id.clone(),
                if entry.is_duplicate { "oui" } else { "non" }.to_owned(),
            ]);
        }
        model.add_table(table);
    }
    emit_presentation(json, &model)
}

#[cfg(test)]
mod specialized_output_tests {
    use std::io::Cursor;

    use super::add_topic_suggestion_details;
    use nemo_core::PresentationModel;
    use nemo_domain::{MaterialId, SessionId, TopicSuggestion, TopicSuggestionEvidence};

    #[test]
    fn topic_suggestion_pretty_details_include_reason_and_source_evidence()
    -> Result<(), Box<dyn std::error::Error>> {
        let session_id = SessionId::new();
        let suggestion = TopicSuggestion::new(
            session_id,
            None,
            Some("Régression régularisée".to_owned()),
            0.92,
            vec![TopicSuggestionEvidence {
                resource_id: MaterialId::new().to_string(),
                session_id: Some(session_id.to_string()),
                page_number: Some(7),
                start_ms: None,
                end_ms: None,
                quote_or_excerpt: Some(
                    "la pénalisation ridge réduit nettement la variance du modèle".to_owned(),
                ),
            }],
            "Lien entre pénalisation et variance.",
            "run-topic-preview",
        )?;
        let mut model = PresentationModel::with_title("Suggestions");
        add_topic_suggestion_details(&mut model, std::slice::from_ref(&suggestion));

        let mut output = Cursor::new(Vec::new());
        crate::cli::output::render_model_to(&mut output, false, &model, false)?;
        let rendered = String::from_utf8(output.into_inner())?;
        for expected in [
            "Régression régularisée",
            "Justification",
            "Lien entre pénalisation et variance.",
            "page 7",
            "la pénalisation ridge réduit nettement la variance du modèle",
            "En attente de revue",
            "92 %",
        ] {
            assert!(rendered.contains(expected), "détail de suggestion absent : {expected}");
        }
        Ok(())
    }
}
