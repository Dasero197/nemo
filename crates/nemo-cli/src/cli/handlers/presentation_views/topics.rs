//! Vues des notions : suggestions et accumulation.

use super::*;

/// Noms des notions d'un cours, par identifiant complet : sert à nommer la notion
/// existante qu'une suggestion vise.
pub(crate) type TopicNames = std::collections::HashMap<String, String>;

/// Ce que propose une suggestion : le nom proposé, ou le nom de la notion existante visée.
fn suggestion_target_name(
    suggestion: &nemo_domain::TopicSuggestion,
    names: &TopicNames,
) -> Option<String> {
    suggestion.suggested_label.clone().or_else(|| {
        suggestion.suggested_topic_id.map(|id| {
            names
                .get(&id.to_string())
                .cloned()
                .unwrap_or_else(|| format!("notion {}", id.short_ref()))
        })
    })
}

/// Ajoute `suggested_topic_name` (nom de la notion existante visée) aux suggestions du
/// document `--json`, pour qu'un script n'ait pas à relire les notions.
fn add_suggested_topic_names(suggestions: &mut serde_json::Value, names: &TopicNames) {
    let Some(items) = suggestions.as_array_mut() else { return };
    for item in items {
        let name = item
            .get("suggested_topic_id")
            .and_then(serde_json::Value::as_str)
            .and_then(|id| names.get(id))
            .cloned();
        if let (Some(name), Some(fields)) = (name, item.as_object_mut()) {
            fields.insert("suggested_topic_name".to_owned(), serde_json::Value::String(name));
        }
    }
}

/// Libellé français de l'état de revue d'une notion.
pub(crate) const fn topic_review_state_label(state: nemo_domain::TopicReviewState) -> &'static str {
    match state {
        nemo_domain::TopicReviewState::Pending => "en attente de revue",
        nemo_domain::TopicReviewState::Approved => "approuvée",
        nemo_domain::TopicReviewState::NeedsReview => "à relire",
    }
}

/// Nom d'une notion, avec sa référence courte quand elle est connue des `names`.
fn topic_display(id: nemo_domain::TopicId, names: &TopicNames) -> String {
    names.get(&id.to_string()).map_or_else(
        || format!("notion {}", id.short_ref()),
        |name| format!("{name} ({})", id.short_ref()),
    )
}

/// `nemo topics list` : une ligne par notion, la notion parente nommée.
pub(crate) fn emit_topics_list(json: bool, topics: &[nemo_domain::Topic]) -> Result<()> {
    let mut model = presentation_from_data("Notions du cours", topics)?;
    if topics.is_empty() {
        model.add_paragraph("Aucune notion dans ce cours ; crée-en une avec `nemo topics new`.");
        return emit_presentation(json, &model);
    }
    let names: TopicNames =
        topics.iter().map(|topic| (topic.id.to_string(), topic.name.clone())).collect();
    let mut table = PresentationTable::new(["Réf.", "Nom", "Alias", "Notion parente", "État"])
        .with_status_columns([4]);
    for topic in topics {
        table.add_row([
            topic.id.short_ref(),
            topic.name.clone(),
            if topic.aliases.is_empty() { "—".to_owned() } else { topic.aliases.join(", ") },
            topic.parent_id.map_or_else(|| "—".to_owned(), |id| topic_display(id, &names)),
            topic_review_state_label(topic.review_state).to_owned(),
        ]);
    }
    model.add_table(table);
    emit_presentation(json, &model)
}

/// Fiche d'une notion après une commande qui la crée ou la modifie : `title` dit ce qui
/// vient de se passer, `sentences` précisent la cible (séance, ressource...).
pub(crate) fn emit_topic_card(
    json: bool,
    title: &str,
    topic: &nemo_domain::Topic,
    names: &TopicNames,
    sentences: Vec<String>,
) -> Result<()> {
    let mut model = presentation_from_data(title, topic)?;
    let mut kv = KeyValueGroup::new();
    kv.add("Nom", topic.name.clone())
        .add("Référence", topic.id.short_ref())
        .add("Dossier", topic.slug.clone())
        .add(
            "Alias",
            if topic.aliases.is_empty() { "—".to_owned() } else { topic.aliases.join(", ") },
        )
        .add(
            "Notion parente",
            topic.parent_id.map_or_else(|| "—".to_owned(), |id| topic_display(id, names)),
        )
        .add("Description", topic.description.clone().unwrap_or_else(|| "—".to_owned()))
        .add("État", topic_review_state_label(topic.review_state));
    model.add_key_values(kv);
    for sentence in sentences {
        model.add_paragraph(sentence);
    }
    emit_presentation(json, &model)
}

/// Relation créée entre deux notions, lue « origine · type · destination ».
pub(crate) fn emit_topic_relation(
    json: bool,
    relation: &nemo_domain::TopicRelation,
    names: &TopicNames,
) -> Result<()> {
    let mut model = presentation_from_data("Relation créée", relation)?;
    let mut kv = KeyValueGroup::new();
    kv.add("Référence", relation.id.short_ref())
        .add("Notion d'origine", topic_display(relation.source_topic_id, names))
        .add("Type", topic_relation_kind_label(relation.relation_kind))
        .add("Notion cible", topic_display(relation.target_topic_id, names))
        .add(
            "Origine",
            match relation.origin {
                nemo_domain::TopicRelationOrigin::Manual => "manuelle",
                nemo_domain::TopicRelationOrigin::Assistant => "assistant",
            },
        );
    model.add_key_values(kv);
    emit_presentation(json, &model)
}

/// Décision prise sur une suggestion de notion.
pub(crate) fn emit_topic_suggestion_decision(
    json: bool,
    suggestion: &nemo_domain::TopicSuggestion,
    names: &TopicNames,
) -> Result<()> {
    let mut data = presentation_data_value(suggestion)?;
    add_suggested_topic_names(&mut data, names);
    let title = match suggestion.state {
        nemo_domain::TopicSuggestionState::Accepted => "Suggestion acceptée",
        nemo_domain::TopicSuggestionState::Rejected => "Suggestion rejetée",
        nemo_domain::TopicSuggestionState::Pending => "Suggestion en attente",
    };
    let mut model = PresentationModel::with_title(title).with_data(data);
    let mut kv = KeyValueGroup::new();
    kv.add("Référence", suggestion.id.short_ref())
        .add("Notion", suggestion_target_name(suggestion, names).unwrap_or_else(|| "—".to_owned()))
        .add(
            "Cible",
            if suggestion.suggested_topic_id.is_some() {
                "notion existante"
            } else {
                "nouvelle notion"
            },
        )
        .add("Confiance", format!("{:.0} %", suggestion.confidence * 100.0))
        .add("État", topic_suggestion_state_label(suggestion.state));
    model.add_key_values(kv);
    model.add_paragraph(suggestion.reason.clone());
    emit_presentation(json, &model)
}

/// `nemo topics suggestions` : une ligne par suggestion, avec la notion proposée ou visée.
pub(crate) fn emit_topic_suggestions_list(
    json: bool,
    suggestions: &[nemo_domain::TopicSuggestion],
    names: &TopicNames,
) -> Result<()> {
    emit_presentation(json, &topic_suggestions_list_model(suggestions, names)?)
}

fn topic_suggestions_list_model(
    suggestions: &[nemo_domain::TopicSuggestion],
    names: &TopicNames,
) -> Result<PresentationModel> {
    let mut data = presentation_data_value(suggestions)?;
    add_suggested_topic_names(&mut data, names);
    let mut model = PresentationModel::with_title("Suggestions de notions").with_data(data);
    if suggestions.is_empty() {
        model.add_paragraph("Aucun élément.");
        return Ok(model);
    }
    let mut table = PresentationTable::new(["Réf.", "Notion", "Cible", "Confiance", "État"])
        .with_status_columns([4]);
    for suggestion in suggestions {
        table.add_row([
            suggestion.id.short_ref(),
            suggestion_target_name(suggestion, names).unwrap_or_else(|| "—".to_owned()),
            if suggestion.suggested_topic_id.is_some() { "existante" } else { "nouvelle" }
                .to_owned(),
            format!("{:.0} %", suggestion.confidence * 100.0),
            topic_suggestion_state_label(suggestion.state).to_owned(),
        ]);
    }
    model.add_table(table);
    Ok(model)
}

pub(crate) fn emit_topic_suggestions_outcome(
    json: bool,
    outcome: &nemo_app::TopicSuggestionRunOutcome,
    names: &TopicNames,
) -> Result<()> {
    let title = if outcome.suggestions.is_empty() {
        "Aucune notion proposée pour cette séance"
    } else if outcome.reused_existing {
        "Suggestions de notions existantes — entrées identiques, aucun appel IA"
    } else {
        "Suggestions de notions générées — revue humaine requise"
    };
    let mut data = presentation_data_value(outcome)?;
    if let Some(suggestions) = data.get_mut("suggestions") {
        add_suggested_topic_names(suggestions, names);
    }
    let mut model = PresentationModel::with_title(title)
        .with_data(data)
        .with_badge(PresentationBadge::info("REVUE"));
    let mut kv = KeyValueGroup::new();
    kv.add("Séance", format!("{} · {}", outcome.session_title, short_or_full(&outcome.session_id)))
        .add(
            "Fournisseur",
            format!(
                "{} / {} / {}",
                outcome.provider_profile_id, outcome.provider_kind, outcome.model
            ),
        )
        .add(
            "Suggestions / run",
            format!("{} · {}", outcome.suggestion_count, short_or_full(&outcome.run_id)),
        )
        .add("Artefact", outcome.output_path.clone());
    model.add_key_values(kv);

    if !outcome.suggestions.is_empty() {
        let mut table =
            PresentationTable::new(["Réf.", "Notion proposée", "Cible", "Confiance", "État"])
                .with_status_columns([4]);
        for suggestion in &outcome.suggestions {
            table.add_row([
                suggestion.id.short_ref(),
                suggestion_target_name(suggestion, names).unwrap_or_else(|| "—".to_owned()),
                if suggestion.suggested_topic_id.is_some() { "existante" } else { "nouvelle" }
                    .to_owned(),
                format!("{:.0} %", suggestion.confidence * 100.0),
                topic_suggestion_state_label(suggestion.state).to_owned(),
            ]);
        }
        model.add_table(table);
    }
    add_topic_suggestion_details(&mut model, &outcome.suggestions, names);
    if let Some(paragraph) = dropped_suggestions_paragraph(&outcome.dropped_reasons) {
        model.add_paragraph(paragraph);
    }
    if outcome.suggestions.is_empty() && outcome.dropped_reasons.is_empty() {
        model.add_paragraph(
            "Le modèle n'a trouvé aucun rattachement assez fiable dans les sources de cette \
             séance (ou les preuves qu'il citait ne figurent pas dans les sources). Ajoute des \
             sources, ou crée une notion toi-même avec `nemo topics new`.",
        );
    }
    emit_presentation(json, &model)
}

fn add_topic_suggestion_details(
    model: &mut PresentationModel,
    suggestions: &[nemo_domain::TopicSuggestion],
    names: &TopicNames,
) {
    for (index, suggestion) in suggestions.iter().enumerate() {
        let target = match suggestion.suggested_topic_id {
            Some(topic_id) => format!(
                "notion existante · {} · {}",
                suggestion_target_name(suggestion, names).unwrap_or_default(),
                topic_id.short_ref()
            ),
            None => suggestion_target_name(suggestion, names)
                .unwrap_or_else(|| "nouvelle notion".to_owned()),
        };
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
    kv.add("Séance", short_or_full(&outcome.session_id))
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

    use super::{TopicNames, add_topic_suggestion_details, topic_suggestions_list_model};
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
        add_topic_suggestion_details(
            &mut model,
            std::slice::from_ref(&suggestion),
            &TopicNames::new(),
        );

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

    #[test]
    fn a_suggestion_aimed_at_an_existing_topic_shows_its_name_in_the_table_and_the_json()
    -> Result<(), Box<dyn std::error::Error>> {
        let session_id = SessionId::new();
        let topic_id = nemo_domain::TopicId::new();
        let suggestion = TopicSuggestion::new(
            session_id,
            Some(topic_id),
            None,
            0.8,
            vec![TopicSuggestionEvidence {
                resource_id: MaterialId::new().to_string(),
                session_id: Some(session_id.to_string()),
                page_number: Some(2),
                start_ms: None,
                end_ms: None,
                quote_or_excerpt: None,
            }],
            "Déjà vue en cours.",
            "run-existing",
        )?;
        let names = TopicNames::from([(topic_id.to_string(), "Groupes abéliens".to_owned())]);
        let model = topic_suggestions_list_model(std::slice::from_ref(&suggestion), &names)?;

        let mut output = Cursor::new(Vec::new());
        crate::cli::output::render_model_to(&mut output, false, &model, false)?;
        let rendered = String::from_utf8(output.into_inner())?;
        assert!(rendered.contains("Groupes abéliens"), "{rendered}");
        assert!(rendered.contains("existante"), "{rendered}");
        assert!(!rendered.contains('—'), "{rendered}");

        let mut json = Cursor::new(Vec::new());
        crate::cli::output::render_model_to(&mut json, true, &model, false)?;
        let json = String::from_utf8(json.into_inner())?;
        assert!(json.contains("\"suggested_topic_name\""), "{json}");
        assert!(json.contains("Groupes abéliens"), "{json}");
        Ok(())
    }
}
