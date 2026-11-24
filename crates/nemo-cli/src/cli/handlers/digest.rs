use super::*;

pub(crate) fn print_digest_review(review: &nemo_app::DigestReviewDraft) {
    print!(
        "{}",
        pretty::heading(&format!("Digest {} — {}", review.run_reference, review.session_title))
    );
    print!("{}", pretty::label_value("Séance", &review.session_id));
    print!(
        "{}",
        pretty::label_value(
            "Révision",
            &format!(
                "{} · {} approuvés · {} rejetés · {} en attente",
                review.review_revision,
                review.approved_count,
                review.rejected_count,
                review.pending_count,
            ),
        )
    );
    print!("{}", pretty::label_value("Artefact", &review.digest_path));
    for (index, entry) in review.items.iter().enumerate() {
        let label = match entry.review_state.as_str() {
            "approved" => "APPROUVÉ",
            "rejected" => "REJETÉ",
            "unsupported" => "SANS SUPPORT",
            _ => "À RELIRE",
        };
        println!();
        print!(
            "{}",
            pretty::heading(&format!("{}. {:?} · {}", index + 1, entry.item.kind, entry.item.id,))
        );
        println!("État : {}", pretty::status_label(label));
        println!("{}", entry.item.content);
        if let Some(importance) = entry.item.importance {
            println!(
                "Importance : {}",
                match importance {
                    nemo_llm::DigestImportance::Essential => "essentielle",
                    nemo_llm::DigestImportance::Important => "importante",
                    nemo_llm::DigestImportance::Supplementary => "complémentaire",
                }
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
            println!("Finalités : {purposes}");
        }
        if let Some(presentation) = entry.item.presentation.as_ref() {
            if let Some(compact) = presentation.compact.as_deref() {
                println!("Version compacte : {compact}");
            }
            if let Some(detailed) = presentation.detailed.as_deref() {
                println!("Version développée : {detailed}");
            }
        }
        if let Some(latex) = entry.item.latex.as_deref() {
            println!("LaTeX : {latex}");
        }
        if let Some(explanation) = entry.item.explanation.as_deref() {
            println!("Explication : {explanation}");
        }
        if !entry.item.topic_ids.is_empty() {
            println!("Topics : {}", entry.item.topic_ids.join(", "));
        }
        if let Some(reason) = entry.review_reason.as_deref() {
            println!("Motif : {reason}");
        }
        for evidence in &entry.item.evidence {
            let source = short_ref_from_str(&evidence.resource_id)
                .unwrap_or_else(|| evidence.resource_id.clone());
            let location = if let Some(page) = evidence.page_number {
                format!("page {page}")
            } else if let (Some(start), Some(end)) = (evidence.start_ms, evidence.end_ms) {
                format!("{start}–{end} ms")
            } else {
                "extrait texte".to_owned()
            };
            println!("  Source : {source} · {location}");
            if let Some(quote) = evidence.quote_or_excerpt.as_deref() {
                println!("    Citation : {}", quote.replace('\n', " "));
            }
        }
    }
    println!(
        "\nActions : nemo review {} approve <item-id> | reject <item-id> [--reason TEXT] | edit <item-id> [--content TEXT] [--latex TEX] [--explanation TEXT] | adopt",
        review.run_reference
    );
}

pub(crate) fn print_digest_run_diff(diff: &nemo_app::DigestRunDiffOutcome) {
    print!("{}", pretty::heading(&format!("Comparaison des digests — {}", diff.session_title)));
    print!(
        "{}",
        pretty::label_value(
            "Base",
            &format!(
                "{} · {} · {} · {} / {}",
                diff.previous_run.run_reference,
                diff.previous_run.created_at,
                diff.previous_run.provider_profile_id,
                diff.previous_run.provider_kind,
                diff.previous_run.model,
            ),
        )
    );
    print!(
        "{}",
        pretty::label_value(
            "Cible",
            &format!(
                "{} · {} · {} · {} / {}",
                diff.current_run.run_reference,
                diff.current_run.created_at,
                diff.current_run.provider_profile_id,
                diff.current_run.provider_kind,
                diff.current_run.model,
            ),
        )
    );
    print!(
        "{}",
        pretty::label_value(
            "Éléments",
            &format!(
                "+{} ajoutés · -{} supprimés · ~{} modifiés · ={} inchangés",
                diff.added_items.len(),
                diff.removed_items.len(),
                diff.changed_items.len(),
                diff.unchanged_items,
            ),
        )
    );
    for item in &diff.added_items {
        println!();
        print!("{}", pretty::heading(&format!("Ajout · {:?} · {}", item.kind, item.id)));
        println!("{}", item.content);
    }
    for item in &diff.removed_items {
        println!();
        print!("{}", pretty::heading(&format!("Suppression · {:?} · {}", item.kind, item.id)));
        println!("{}", item.content);
    }
    for item in &diff.changed_items {
        println!();
        print!("{}", pretty::heading(&format!("Modification · {}", item.item_id)));
        print!("{}", pretty::label_value("Champs modifiés", &item.changed_fields.join(", ")));
        if item.before.content != item.after.content {
            print!("{}", pretty::label_value("Avant", &item.before.content));
            print!("{}", pretty::label_value("Après", &item.after.content));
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
    println!();
    print!("{}", pretty::heading("Couverture des sources"));
    print!(
        "{}",
        pretty::label_value(
            "Base",
            &format!(
                "{}/{} sources citées ({before_percent}) · {} preuves",
                coverage.before.cited_source_ids.len(),
                coverage.before.available_source_ids.len(),
                coverage.before.evidence_reference_count,
            ),
        )
    );
    print!(
        "{}",
        pretty::label_value(
            "Cible",
            &format!(
                "{}/{} sources citées ({after_percent}) · {} preuves",
                coverage.after.cited_source_ids.len(),
                coverage.after.available_source_ids.len(),
                coverage.after.evidence_reference_count,
            ),
        )
    );
    if !coverage.newly_cited_source_ids.is_empty() {
        print!(
            "{}",
            pretty::label_value(
                "Nouvelles sources citées",
                &coverage.newly_cited_source_ids.join(", ")
            )
        );
    }
    if !coverage.no_longer_cited_source_ids.is_empty() {
        print!(
            "{}",
            pretty::label_value(
                "Sources qui ne sont plus citées",
                &coverage.no_longer_cited_source_ids.join(", ")
            )
        );
    }
    if !coverage.before.uncited_source_ids.is_empty() {
        print!(
            "{}",
            pretty::label_value(
                "Non citées dans la base",
                &coverage.before.uncited_source_ids.join(", ")
            )
        );
    }
    if !coverage.after.uncited_source_ids.is_empty() {
        print!(
            "{}",
            pretty::label_value(
                "Non citées dans la cible",
                &coverage.after.uncited_source_ids.join(", ")
            )
        );
    }
}
