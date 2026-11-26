use super::*;

pub(crate) fn emit_digest_review(json: bool, review: &nemo_app::DigestReviewDraft) -> Result<()> {
    let mut model = presentation_from_data(
        format!("Digest {} — {}", review.run_reference, review.session_title),
        review,
    )?;

    let mut summary = presentation::KeyValueGroup::with_title("Revue");
    summary
        .add("Séance", review.session_id.clone())
        .add(
            "Révision",
            format!(
                "{} · {} approuvés · {} rejetés · {} en attente",
                review.review_revision,
                review.approved_count,
                review.rejected_count,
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
            "{}. {:?} · {}",
            index + 1,
            entry.item.kind,
            entry.item.id
        ));
        let mut metadata = presentation::KeyValueGroup::new();
        metadata.add_pair(
            presentation::KeyValuePair::new("État", label.0)
                .with_badge(presentation::PresentationBadge::new(label.0, label.1)),
        );
        if let Some(importance) = entry.item.importance {
            metadata.add(
                "Importance",
                match importance {
                    nemo_llm::DigestImportance::Essential => "essentielle",
                    nemo_llm::DigestImportance::Important => "importante",
                    nemo_llm::DigestImportance::Supplementary => "complémentaire",
                },
            );
        }
        if !entry.item.purposes.is_empty() {
            let purposes = entry
                .item
                .purposes
                .iter()
                .map(|purpose| match purpose {
                    nemo_llm::DigestPurpose::Memorize => "mémoriser",
                    nemo_llm::DigestPurpose::Understand => "comprendre",
                    nemo_llm::DigestPurpose::Apply => "appliquer",
                    nemo_llm::DigestPurpose::Revise => "réviser",
                    nemo_llm::DigestPurpose::PrepareExam => "préparer une évaluation",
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
            let mut evidence = presentation::PresentationTable::new(["Source", "Position", "Citation"]);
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

    model.add_paragraph(format!(
        "Actions : nemo review {} approve <item-id> | reject <item-id> [--reason TEXT] | edit <item-id> [--content TEXT] [--latex TEX] [--explanation TEXT] | adopt",
        review.run_reference
    ));
    emit_presentation(json, &model)
}

pub(crate) fn emit_digest_run_diff(json: bool, diff: &nemo_app::DigestRunDiffOutcome) -> Result<()> {
    let mut model = presentation_from_data(
        format!("Comparaison des digests — {}", diff.session_title),
        diff,
    )?;

    let mut runs = presentation::KeyValueGroup::with_title("Runs comparés");
    runs.add(
        "Base",
        format!(
            "{} · {} · {} · {} / {}",
            diff.previous_run.run_reference,
            diff.previous_run.created_at,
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
            diff.current_run.created_at,
            diff.current_run.provider_profile_id,
            diff.current_run.provider_kind,
            diff.current_run.model,
        ),
    );
    runs.add(
        "Éléments",
        format!(
            "+{} ajoutés · -{} supprimés · ~{} modifiés · ={} inchangés",
            diff.added_items.len(),
            diff.removed_items.len(),
            diff.changed_items.len(),
            diff.unchanged_items,
        ),
    );
    model.add_key_values(runs);

    if !diff.added_items.is_empty() {
        model.add_heading("Éléments ajoutés");
        let mut table = presentation::PresentationTable::new(["Type", "Identifiant", "Contenu"]);
        for item in &diff.added_items {
            table.add_row([format!("{:?}", item.kind), item.id.clone(), item.content.clone()]);
        }
        model.add_table(table);
    }
    if !diff.removed_items.is_empty() {
        model.add_heading("Éléments supprimés");
        let mut table = presentation::PresentationTable::new(["Type", "Identifiant", "Contenu"]);
        for item in &diff.removed_items {
            table.add_row([format!("{:?}", item.kind), item.id.clone(), item.content.clone()]);
        }
        model.add_table(table);
    }
    if !diff.changed_items.is_empty() {
        model.add_heading("Éléments modifiés");
        let mut table = presentation::PresentationTable::new([
            "Identifiant",
            "Champs modifiés",
            "Avant",
            "Après",
        ]);
        for item in &diff.changed_items {
            table.add_row([
                item.item_id.clone(),
                item.changed_fields.join(", "),
                item.before.content.clone(),
                item.after.content.clone(),
            ]);
        }
        model.add_table(table);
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
            "{}/{} sources citées ({before_percent}) · {} preuves",
            coverage.before.cited_source_ids.len(),
            coverage.before.available_source_ids.len(),
            coverage.before.evidence_reference_count,
        ),
    );
    sources.add(
        "Cible",
        format!(
            "{}/{} sources citées ({after_percent}) · {} preuves",
            coverage.after.cited_source_ids.len(),
            coverage.after.available_source_ids.len(),
            coverage.after.evidence_reference_count,
        ),
    );
    if !coverage.newly_cited_source_ids.is_empty() {
        sources.add("Nouvelles sources citées", coverage.newly_cited_source_ids.join(", "));
    }
    if !coverage.no_longer_cited_source_ids.is_empty() {
        sources.add(
            "Sources qui ne sont plus citées",
            coverage.no_longer_cited_source_ids.join(", "),
        );
    }
    if !coverage.before.uncited_source_ids.is_empty() {
        sources.add(
            "Non citées dans la base",
            coverage.before.uncited_source_ids.join(", "),
        );
    }
    if !coverage.after.uncited_source_ids.is_empty() {
        sources.add(
            "Non citées dans la cible",
            coverage.after.uncited_source_ids.join(", "),
        );
    }
    model.add_key_values(sources);
    emit_presentation(json, &model)
}
