use super::*;

pub(crate) fn emit_digest_review(json: bool, review: &nemo_app::DigestReviewDraft) -> Result<()> {
    let mut model = presentation_from_data(
        format!("Digest {} — {}", review.run_reference, review.session_title),
        review,
    )?;

    let mut summary = presentation::KeyValueGroup::with_title("Revue");
    summary
        .add("Séance", short_or_full(&review.session_id))
        .add(
            "Révision",
            format!(
                "{} · {} · {} · {} en attente",
                review.review_revision,
                count_noun(review.approved_count as u64, "approuvé", "approuvés"),
                count_noun(review.rejected_count as u64, "rejeté", "rejetés"),
                review.pending_count,
            ),
        )
        .add("Artefact", review.digest_path.clone());
    model.add_key_values(summary);

    for (index, entry) in review.items.iter().enumerate() {
        let label = match entry.review_state.as_str() {
            "approved" => ("APPROUVÉ", presentation::BadgeTone::Success),
            "rejected" => ("REJETÉ", presentation::BadgeTone::Error),
            "unsupported" => ("SANS SUPPORT", presentation::BadgeTone::Warning),
            _ => ("À RELIRE", presentation::BadgeTone::Info),
        };
        model.add_heading(format!(
            "{}. {} · {}",
            index + 1,
            entry.item.kind.label(),
            entry.item.id
        ));
        let mut metadata = presentation::KeyValueGroup::new();
        metadata.add_pair(
            presentation::KeyValuePair::new("État", label.0)
                .with_badge(presentation::PresentationBadge::new(label.0, label.1)),
        );
        let origin_type = entry.item.effective_origin_type();
        metadata.add(
            "Origine",
            match origin_type {
                nemo_domain::digest::DigestOriginType::SourceExtracted => "Extrait des sources",
                nemo_domain::digest::DigestOriginType::SourceSynthesized => "Synthèse des sources",
                nemo_domain::digest::DigestOriginType::AiEnriched => {
                    "Complément généré par Nemo — non présent dans les sources"
                }
                nemo_domain::digest::DigestOriginType::LegacyUnknown => {
                    "Provenance historique inconnue"
                }
            },
        );
        if let Some(subtype) = entry.item.subtype.as_deref() {
            metadata.add("Sous-type", subtype);
        }
        if origin_type == nemo_domain::digest::DigestOriginType::AiEnriched
            && let Some(origin) = entry.item.origin.as_ref()
            && !origin.derived_from_item_ids.is_empty()
        {
            metadata.add("Éléments sources liés", origin.derived_from_item_ids.join(", "));
        }
        if let Some(importance) = entry.item.importance {
            metadata.add(
                "Importance",
                match importance {
                    nemo_domain::digest::DigestImportance::Essential => "essentielle",
                    nemo_domain::digest::DigestImportance::Important => "importante",
                    nemo_domain::digest::DigestImportance::Supplementary => "complémentaire",
                },
            );
        }
        if !entry.item.purposes.is_empty() {
            let purposes = entry
                .item
                .purposes
                .iter()
                .map(|purpose| match purpose {
                    nemo_domain::digest::DigestPurpose::Memorize => "mémoriser",
                    nemo_domain::digest::DigestPurpose::Understand => "comprendre",
                    nemo_domain::digest::DigestPurpose::Apply => "appliquer",
                    nemo_domain::digest::DigestPurpose::Revise => "réviser",
                    nemo_domain::digest::DigestPurpose::PrepareExam => "préparer une évaluation",
                })
                .collect::<Vec<_>>()
                .join(", ");
            metadata.add("Finalités", purposes);
        }
        if let Some(reason) = entry.review_reason.as_deref() {
            metadata.add("Motif", reason);
        }
        if !entry.item.topic_ids.is_empty() {
            metadata.add("Topics", entry.item.topic_ids.join(", "));
        }
        model.add_key_values(metadata);
        model.add_paragraph(entry.item.content.clone());

        if let Some(presentation) = entry.item.presentation.as_ref() {
            let mut variants = presentation::KeyValueGroup::with_title("Présentations");
            if let Some(compact) = presentation.compact.as_deref() {
                variants.add("Version compacte", compact);
            }
            if let Some(detailed) = presentation.detailed.as_deref() {
                variants.add("Version développée", detailed);
            }
            if !variants.pairs.is_empty() {
                model.add_key_values(variants);
            }
        }
        let mut supplementary = presentation::KeyValueGroup::new();
        if let Some(latex) = entry.item.latex.as_deref() {
            supplementary.add("LaTeX", latex);
        }
        if let Some(explanation) = entry.item.explanation.as_deref() {
            supplementary.add("Explication", explanation);
        }
        if !supplementary.pairs.is_empty() {
            model.add_key_values(supplementary);
        }

        if !entry.item.evidence.is_empty() {
            let mut evidence =
                presentation::PresentationTable::new(["Source", "Position", "Citation"]);
            for proof in &entry.item.evidence {
                let source = short_ref_from_str(&proof.resource_id)
                    .unwrap_or_else(|| proof.resource_id.clone());
                let location = if let Some(page) = proof.page_number {
                    format!("page {page}")
                } else if let (Some(start), Some(end)) = (proof.start_ms, proof.end_ms) {
                    format!("{start}–{end} ms")
                } else {
                    "extrait texte".to_owned()
                };
                evidence.add_row([
                    source,
                    location,
                    proof.quote_or_excerpt.as_deref().unwrap_or("—").replace('\n', " "),
                ]);
            }
            model.add_heading("Preuves");
            model.add_table(evidence);
        }
    }

    model.add_paragraph(review_actions(&review.run_reference));
    emit_presentation(json, &model)
}

pub(crate) fn emit_digest_run_diff(
    json: bool,
    diff: &nemo_app::DigestRunDiffOutcome,
) -> Result<()> {
    let model = digest_run_diff_presentation(diff)?;
    emit_presentation(json, &model)
}

fn digest_run_diff_presentation(
    diff: &nemo_app::DigestRunDiffOutcome,
) -> Result<PresentationModel> {
    let mut model =
        presentation_from_data(format!("Comparaison des digests — {}", diff.session_title), diff)?;

    let mut runs = presentation::KeyValueGroup::with_title("Runs comparés");
    runs.add(
        "Base",
        format!(
            "{} · {} · {} · {} / {}",
            diff.previous_run.run_reference,
            crate::cli::handlers::format_instant_text(&diff.previous_run.created_at),
            diff.previous_run.provider_profile_id,
            diff.previous_run.provider_kind,
            diff.previous_run.model,
        ),
    );
    runs.add(
        "Cible",
        format!(
            "{} · {} · {} · {} / {}",
            diff.current_run.run_reference,
            crate::cli::handlers::format_instant_text(&diff.current_run.created_at),
            diff.current_run.provider_profile_id,
            diff.current_run.provider_kind,
            diff.current_run.model,
        ),
    );
    runs.add(
        "Éléments",
        format!(
            "+{} · -{} · ~{} · ={}",
            count_noun(diff.added_items.len() as u64, "ajouté", "ajoutés"),
            count_noun(diff.removed_items.len() as u64, "supprimé", "supprimés"),
            count_noun(diff.changed_items.len() as u64, "modifié", "modifiés"),
            count_noun(diff.unchanged_items as u64, "inchangé", "inchangés"),
        ),
    );
    model.add_key_values(runs);

    if !diff.added_items.is_empty() {
        model.add_heading("Éléments ajoutés");
        let mut table = presentation::PresentationTable::new(["Type", "Identifiant", "Contenu"]);
        for item in &diff.added_items {
            table.add_row([item.kind.label().to_owned(), item.id.clone(), item.content.clone()]);
        }
        model.add_table(table);
    }
    if !diff.removed_items.is_empty() {
        model.add_heading("Éléments supprimés");
        let mut table = presentation::PresentationTable::new(["Type", "Identifiant", "Contenu"]);
        for item in &diff.removed_items {
            table.add_row([item.kind.label().to_owned(), item.id.clone(), item.content.clone()]);
        }
        model.add_table(table);
    }
    if !diff.changed_items.is_empty() {
        model.add_heading("Éléments modifiés");
        for item in &diff.changed_items {
            model.add_heading(format!("{} · {}", item.item_id, item.after.kind.label()));
            let mut table = presentation::PresentationTable::new(["Champ", "Avant", "Après"]);
            for field in &item.changed_fields {
                table.add_row([
                    digest_item_field_label(field).to_owned(),
                    digest_item_field_value(&item.before, field),
                    digest_item_field_value(&item.after, field),
                ]);
            }
            model.add_table(table);
        }
    }

    let coverage = &diff.source_coverage;
    let before_percent = coverage
        .before
        .coverage_percent
        .map(|value| format!("{value}%"))
        .unwrap_or_else(|| "n/a".to_owned());
    let after_percent = coverage
        .after
        .coverage_percent
        .map(|value| format!("{value}%"))
        .unwrap_or_else(|| "n/a".to_owned());
    let mut sources = presentation::KeyValueGroup::with_title("Couverture des sources");
    sources.add(
        "Base",
        format!(
            "{}/{} {} ({before_percent}) · {}",
            coverage.before.cited_source_ids.len(),
            coverage.before.available_source_ids.len(),
            if coverage.before.available_source_ids.len() <= 1 {
                "source citée"
            } else {
                "sources citées"
            },
            count_noun(coverage.before.evidence_reference_count as u64, "preuve", "preuves"),
        ),
    );
    sources.add(
        "Cible",
        format!(
            "{}/{} {} ({after_percent}) · {}",
            coverage.after.cited_source_ids.len(),
            coverage.after.available_source_ids.len(),
            if coverage.after.available_source_ids.len() <= 1 {
                "source citée"
            } else {
                "sources citées"
            },
            count_noun(coverage.after.evidence_reference_count as u64, "preuve", "preuves"),
        ),
    );
    if !coverage.newly_cited_source_ids.is_empty() {
        sources.add("Nouvelles sources citées", coverage.newly_cited_source_ids.join(", "));
    }
    if !coverage.no_longer_cited_source_ids.is_empty() {
        sources
            .add("Sources qui ne sont plus citées", coverage.no_longer_cited_source_ids.join(", "));
    }
    if !coverage.added_source_ids.is_empty() {
        sources.add("Sources ajoutées au run", coverage.added_source_ids.join(", "));
    }
    if !coverage.removed_source_ids.is_empty() {
        sources.add("Sources retirées du run", coverage.removed_source_ids.join(", "));
    }
    if !coverage.before.uncited_source_ids.is_empty() {
        sources.add("Non citées dans la base", coverage.before.uncited_source_ids.join(", "));
    }
    if !coverage.after.uncited_source_ids.is_empty() {
        sources.add("Non citées dans la cible", coverage.after.uncited_source_ids.join(", "));
    }
    model.add_key_values(sources);
    if !coverage.evidence_count_deltas.is_empty() {
        model.add_heading("Évolution des preuves par ressource");
        let mut table =
            presentation::PresentationTable::new(["Ressource", "Avant", "Après", "Écart"]);
        for delta in &coverage.evidence_count_deltas {
            let resource =
                short_ref_from_str(&delta.resource_id).unwrap_or_else(|| delta.resource_id.clone());
            let signed_delta =
                if delta.delta > 0 { format!("+{}", delta.delta) } else { delta.delta.to_string() };
            table.add_row([
                resource,
                delta.before_count.to_string(),
                delta.after_count.to_string(),
                signed_delta,
            ]);
        }
        model.add_table(table);
    }
    Ok(model)
}

fn digest_item_field_label(field: &str) -> &str {
    match field {
        "kind" => "Type",
        "content" => "Contenu",
        "latex" => "LaTeX",
        "explanation" => "Explication",
        "purposes" => "Finalités pédagogiques",
        "importance" => "Importance",
        "presentation" => "Variantes de présentation",
        "topic_ids" => "Topics associés",
        "evidence" => "Preuves et provenance",
        "review_state" => "État de revue",
        other => other,
    }
}

fn digest_item_field_value(item: &nemo_domain::digest::DigestItem, field: &str) -> String {
    match field {
        "kind" => item.kind.label().to_owned(),
        "content" => item.content.clone(),
        "latex" => item.latex.clone().unwrap_or_else(|| "—".to_owned()),
        "explanation" => item.explanation.clone().unwrap_or_else(|| "—".to_owned()),
        "purposes" => {
            let values = item
                .purposes
                .iter()
                .map(|purpose| match purpose {
                    nemo_domain::digest::DigestPurpose::Memorize => "mémoriser",
                    nemo_domain::digest::DigestPurpose::Understand => "comprendre",
                    nemo_domain::digest::DigestPurpose::Apply => "appliquer",
                    nemo_domain::digest::DigestPurpose::Revise => "réviser",
                    nemo_domain::digest::DigestPurpose::PrepareExam => "préparer une évaluation",
                })
                .collect::<Vec<_>>();
            if values.is_empty() { "—".to_owned() } else { values.join(", ") }
        }
        "importance" => item.importance.map_or_else(
            || "—".to_owned(),
            |importance| match importance {
                nemo_domain::digest::DigestImportance::Essential => "essentielle".to_owned(),
                nemo_domain::digest::DigestImportance::Important => "importante".to_owned(),
                nemo_domain::digest::DigestImportance::Supplementary => "complémentaire".to_owned(),
            },
        ),
        "presentation" => {
            let Some(presentation) = item.presentation.as_ref() else {
                return "—".to_owned();
            };
            let mut values = Vec::new();
            if let Some(compact) = presentation.compact.as_deref() {
                values.push(format!("Compacte : {compact}"));
            }
            if let Some(detailed) = presentation.detailed.as_deref() {
                values.push(format!("Développée : {detailed}"));
            }
            if values.is_empty() { "—".to_owned() } else { values.join("\n") }
        }
        "topic_ids" => {
            if item.topic_ids.is_empty() {
                "—".to_owned()
            } else {
                item.topic_ids.join(", ")
            }
        }
        "evidence" => {
            if item.evidence.is_empty() {
                return "—".to_owned();
            }
            item.evidence
                .iter()
                .map(|proof| {
                    let resource = short_ref_from_str(&proof.resource_id)
                        .unwrap_or_else(|| proof.resource_id.clone());
                    let position = if let Some(page) = proof.page_number {
                        format!("page {page}")
                    } else if let (Some(start), Some(end)) = (proof.start_ms, proof.end_ms) {
                        format!("{start}–{end} ms")
                    } else {
                        "extrait texte".to_owned()
                    };
                    let quote = proof.quote_or_excerpt.as_deref().unwrap_or("—").replace('\n', " ");
                    format!("{resource} · {position} · {quote}")
                })
                .collect::<Vec<_>>()
                .join("\n")
        }
        "review_state" => match item.review_state {
            nemo_domain::digest::DigestReviewState::NeedsReview => "à relire".to_owned(),
            nemo_domain::digest::DigestReviewState::Unsupported => "sans support".to_owned(),
        },
        _ => "—".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::{digest_item_field_value, digest_run_diff_presentation};

    fn digest_item(
        content: &str,
        state: &str,
        evidence_quote: &str,
    ) -> Result<nemo_domain::digest::DigestItem, serde_json::Error> {
        serde_json::from_value(serde_json::json!({
            "id": "stable-item",
            "kind": "definition",
            "content": content,
            "review_state": state,
            "topic_ids": ["topic-a", "topic-b"],
            "evidence": [{
                // Keep the evidence reference short so the before/after citation remains visible.
                "resource_id": "r",
                "session_id": "session-a",
                "page_number": 3,
                "start_ms": null,
                "end_ms": null,
                "quote_or_excerpt": evidence_quote
            }],
            "latex": format!("\\text{{{content}}}"),
            "explanation": format!("Explication {content}"),
            "purposes": ["understand", "apply"],
            "importance": "important",
            "presentation": {
                "compact": format!("Résumé {content}"),
                "detailed": format!("Version développée {content}")
            }
        }))
    }

    #[test]
    fn digest_item_diff_values_cover_all_semantic_fields() -> Result<(), Box<dyn std::error::Error>>
    {
        let item = digest_item("contenu cible", "needs_review", "citation cible")?;
        assert_eq!(digest_item_field_value(&item, "kind"), "Définition");
        assert_eq!(digest_item_field_value(&item, "content"), "contenu cible");
        assert_eq!(digest_item_field_value(&item, "latex"), "\\text{contenu cible}");
        assert_eq!(digest_item_field_value(&item, "explanation"), "Explication contenu cible");
        assert_eq!(digest_item_field_value(&item, "purposes"), "comprendre, appliquer");
        assert_eq!(digest_item_field_value(&item, "importance"), "importante");
        assert!(digest_item_field_value(&item, "presentation").contains("Résumé contenu cible"));
        assert_eq!(digest_item_field_value(&item, "topic_ids"), "topic-a, topic-b");
        assert!(digest_item_field_value(&item, "evidence").contains("citation cible"));
        assert_eq!(digest_item_field_value(&item, "review_state"), "à relire");
        Ok(())
    }

    #[test]
    fn pretty_runs_diff_renders_before_and_after_for_each_changed_field()
    -> Result<(), Box<dyn std::error::Error>> {
        let before = digest_item("contenu initial", "needs_review", "citation initiale")?;
        let after = digest_item("contenu révisé", "unsupported", "citation révisée")?;
        let diff = nemo_app::DigestRunDiffOutcome {
            session_id: "session-a".to_owned(),
            session_title: "Séance de comparaison".to_owned(),
            previous_run: nemo_app::DigestRunSummary {
                run_id: "run-1".to_owned(),
                run_reference: "run-1".to_owned(),
                created_at: "2026-11-20T10:00:00Z".to_owned(),
                provider_profile_id: "profile-a".to_owned(),
                provider_kind: "openai_compatible".to_owned(),
                model: "model-a".to_owned(),
                item_count: 1,
            },
            current_run: nemo_app::DigestRunSummary {
                run_id: "run-2".to_owned(),
                run_reference: "run-2".to_owned(),
                created_at: "2026-11-21T10:00:00Z".to_owned(),
                provider_profile_id: "profile-b".to_owned(),
                provider_kind: "openai_compatible".to_owned(),
                model: "model-b".to_owned(),
                item_count: 1,
            },
            added_items: Vec::new(),
            removed_items: Vec::new(),
            changed_items: vec![nemo_app::DigestItemChange {
                item_id: "stable-item".to_owned(),
                changed_fields: vec![
                    "content".to_owned(),
                    "latex".to_owned(),
                    "explanation".to_owned(),
                    "presentation".to_owned(),
                    "evidence".to_owned(),
                    "review_state".to_owned(),
                ],
                before,
                after,
            }],
            unchanged_items: 0,
            source_coverage: nemo_app::DigestSourceCoverageDiff {
                before: nemo_app::DigestSourceCoverageSnapshot {
                    available_source_ids: vec!["resource-a".to_owned()],
                    cited_source_ids: vec!["resource-a".to_owned()],
                    uncited_source_ids: Vec::new(),
                    evidence_reference_count: 1,
                    coverage_percent: Some(100),
                },
                after: nemo_app::DigestSourceCoverageSnapshot {
                    available_source_ids: vec!["resource-a".to_owned(), "resource-b".to_owned()],
                    cited_source_ids: vec!["resource-a".to_owned()],
                    uncited_source_ids: vec!["resource-b".to_owned()],
                    evidence_reference_count: 1,
                    coverage_percent: Some(50),
                },
                added_source_ids: vec!["resource-b".to_owned()],
                removed_source_ids: Vec::new(),
                newly_cited_source_ids: Vec::new(),
                no_longer_cited_source_ids: Vec::new(),
                evidence_count_deltas: vec![nemo_app::DigestEvidenceCountDelta {
                    resource_id: "resource-a".to_owned(),
                    before_count: 1,
                    after_count: 2,
                    delta: 1,
                }],
            },
        };
        let model = digest_run_diff_presentation(&diff)?;
        let mut output = Cursor::new(Vec::new());
        crate::cli::output::render_model_to(&mut output, false, &model, false)?;
        let rendered = String::from_utf8(output.into_inner())?;
        for value in [
            "contenu initial",
            "contenu révisé",
            "\\text{contenu initial}",
            "\\text{contenu révisé}",
            "Explication contenu initial",
            "Explication contenu révisé",
            "citation initiale",
            "citation révisée",
            "Sources ajoutées au run",
            "Évolution des preuves par ressource",
            "+1",
        ] {
            assert!(rendered.contains(value), "sortie diff manquante : {value}");
        }
        Ok(())
    }
}
