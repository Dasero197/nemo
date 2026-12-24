//! Avis de charge d'un traitement IA volumineux : digest, suggestion de topics
//! et génération de questions partagent le même texte.

use super::*;
use crate::cli::hints;

/// Traitement dont la charge est annoncée.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WorkloadOperation {
    Digest,
    TopicSuggestions,
    QuestionGeneration,
}

/// Reprise d'un run : étapes déjà validées et plan mesuré avec les limites actuelles.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct WorkloadResume {
    pub(crate) validated_steps: u64,
    /// Appels qui restent à faire.
    pub(crate) remaining_calls: u64,
    /// Appels du plan accepté, quand le plan a grandi depuis.
    pub(crate) grown_from_calls: Option<u64>,
}

/// Ce que l'avis doit savoir de la commande en cours.
#[derive(Debug, Clone)]
pub(crate) struct WorkloadNoticeContext<'a> {
    pub(crate) operation: WorkloadOperation,
    /// Séance (digest, topics) ou run du digest (questions) cités dans les commandes.
    pub(crate) target: &'a str,
    /// Commande qui accepte la charge avec `--yes`.
    pub(crate) accept_command: String,
    pub(crate) profile_id: &'a str,
    pub(crate) ollama: bool,
    pub(crate) enrichment: bool,
    pub(crate) resume: Option<WorkloadResume>,
}

const NO_BREAK_SPACE: char = '\u{a0}';

pub(crate) use nemo_core::format_count;

/// Dixièmes en nombre à virgule décimale (`172` donne `17,2`).
fn format_tenths(tenths: u64) -> String {
    format!("{},{}", format_count(tenths / 10), tenths % 10)
}

/// Rapport aux sources : `17,2 ×`.
fn format_amplification(tenths: u64) -> String {
    format!("{}{NO_BREAK_SPACE}×", format_tenths(tenths))
}

/// Jetons envoyés, en millions à partir d'un million.
fn format_tokens(tokens: u64) -> String {
    if tokens >= 1_000_000 {
        format!("{}{NO_BREAK_SPACE}M", format_tenths(tokens / 100_000))
    } else {
        format_count(tokens)
    }
}

/// Parties du nombre d'appels, sans les parties nulles.
fn call_parts(workload: &nemo_app::AiWorkload, operation: WorkloadOperation) -> Vec<String> {
    let map = match operation {
        WorkloadOperation::Digest => "pour lire tes sources",
        WorkloadOperation::TopicSuggestions => "pour lire tes sources",
        WorkloadOperation::QuestionGeneration => "pour lire les éléments du digest",
    };
    [
        (workload.map_calls, map),
        (workload.reduce_calls, "pour les regrouper"),
        (workload.source_questions_calls, "pour en extraire les questions"),
    ]
    .into_iter()
    .filter(|(calls, _)| *calls > 0)
    .map(|(calls, what)| format!("{} {what}", format_count(calls)))
    .collect()
}

/// Ligne « Charge » de `digest plan` et `digest estimate`.
pub(crate) fn workload_charge_row(workload: &nemo_app::AiWorkload) -> String {
    let parts = [
        ("Map", workload.map_calls),
        ("Reduce", workload.reduce_calls),
        ("questions sources", workload.source_questions_calls),
    ]
    .into_iter()
    .filter(|(_, calls)| *calls > 0)
    .map(|(name, calls)| format!("{name} {}", format_count(calls)))
    .collect::<Vec<_>>()
    .join(" · ");
    let mut row = format!("≈ {} ({parts})", count_noun(workload.total_calls, "appel", "appels"));
    row.push_str(&format!(
        " · ≈ {} jetons envoyés · {} les sources",
        format_tokens(workload.planned_input_tokens),
        format_amplification(workload.amplification_tenths),
    ));
    if workload.enrichment_not_counted {
        row.push_str(" · enrichissement non compté");
    }
    if !workload.source_questions_planned {
        row.push_str(" · questions sources non planifiées");
    }
    row
}

/// Ligne sur la part des consignes fixes, quand elle dépasse la moitié d'une requête Map.
pub(crate) fn workload_fixed_instructions_line(workload: &nemo_app::AiWorkload) -> Option<String> {
    let percent = workload.fixed_instruction_percent.filter(|percent| *percent > 50)?;
    Some(format!(
        "Les consignes fixes de Nemo occupent {percent}{NO_BREAK_SPACE}% de chaque requête Map : \
         la fenêtre du modèle laisse peu de place à tes sources."
    ))
}

struct Words {
    this: &'static str,
    large: &'static str,
    very_large: &'static str,
    starts: &'static str,
    reduce_it: &'static str,
    warning_title: &'static str,
    confirm_title: &'static str,
    cancelled_label: &'static str,
    cancelled: &'static str,
    amplified_of: &'static str,
}

const fn words(operation: WorkloadOperation) -> Words {
    match operation {
        WorkloadOperation::Digest => Words {
            this: "ce digest",
            large: "est gros",
            very_large: "est très volumineux",
            starts: "il ne se lance pas",
            reduce_it: "réduis-le",
            warning_title: "Digest volumineux",
            confirm_title: "Digest très volumineux — ton accord est demandé",
            cancelled_label: "Digest annulé",
            cancelled: "Digest annulé",
            amplified_of: "de tes sources",
        },
        WorkloadOperation::TopicSuggestions => Words {
            this: "cette suggestion de topics",
            large: "est grosse",
            very_large: "est très volumineuse",
            starts: "elle ne se lance pas",
            reduce_it: "réduis-la",
            warning_title: "Suggestion de sujets volumineuse",
            confirm_title: "Suggestion de sujets très volumineuse — ton accord est demandé",
            cancelled_label: "Suggestion annulée",
            cancelled: "Suggestion annulée",
            amplified_of: "de tes sources",
        },
        WorkloadOperation::QuestionGeneration => Words {
            this: "cette génération de questions",
            large: "est grosse",
            very_large: "est très volumineuse",
            starts: "elle ne se lance pas",
            reduce_it: "réduis-la",
            warning_title: "Génération de questions volumineuse",
            confirm_title: "Génération de questions très volumineuse — ton accord est demandé",
            cancelled_label: "Génération annulée",
            cancelled: "Génération annulée",
            amplified_of: "des éléments du digest",
        },
    }
}

fn capitalized(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map_or_else(String::new, |first| first.to_uppercase().chain(chars).collect())
}

fn threshold_clause(label: &str, calls: u64, amplification: u64) -> String {
    match (calls, amplification) {
        (0, 0) => format!("{label} : désactivé"),
        (calls, 0) => {
            format!("{label} à {} (amplification désactivée)", count_noun(calls, "appel", "appels"))
        }
        (0, amplification) => {
            format!("{label} à {amplification}{NO_BREAK_SPACE}× (nombre d'appels désactivé)")
        }
        (calls, amplification) => {
            format!(
                "{label} à {} ou {amplification}{NO_BREAK_SPACE}×",
                count_noun(calls, "appel", "appels")
            )
        }
    }
}

/// Avis de charge : titre et pastille selon le niveau, cause, pistes pour réduire
/// et seuils réglables. Même texte pour `digest plan`, `estimate`, `run`, `resume`,
/// `topics suggest` et `questions generate`.
pub(crate) fn workload_notice_model(
    workload: &nemo_app::AiWorkload,
    assessment: &nemo_app::WorkloadAssessment,
    context: &WorkloadNoticeContext<'_>,
) -> PresentationModel {
    let words = words(context.operation);
    let confirmation = assessment.level == nemo_app::WorkloadLevel::ConfirmationRequired;
    let mut model = if confirmation {
        PresentationModel::with_title(words.confirm_title)
            .with_badge(PresentationBadge::error("ACCORD REQUIS"))
    } else {
        PresentationModel::with_title(words.warning_title)
            .with_badge(PresentationBadge::warning("VOLUMINEUX"))
    };
    let parts = call_parts(workload, context.operation);
    let parts = if parts.is_empty() { String::new() } else { format!(" ({})", parts.join(", ")) };
    let by_amplification = assessment.reasons.contains(&nemo_app::WorkloadReason::Amplification)
        || workload.amplification_tenths >= 20;
    let amplification = if by_amplification {
        format!(
            ", soit {} la taille {} ({} jetons)",
            format_amplification(workload.amplification_tenths),
            words.amplified_of,
            format_count(workload.source_tokens),
        )
    } else {
        String::new()
    };
    model.add_paragraph(format!(
        "{} {} : environ {}{parts} et {} jetons envoyés{amplification}.",
        capitalized(words.this),
        words.large,
        count_noun(workload.total_calls, "appel IA", "appels IA"),
        format_count(workload.planned_input_tokens),
    ));
    let fixed = workload_fixed_instructions_line(workload)
        .map_or_else(String::new, |line| format!(" {line}"));
    model.add_paragraph(format!(
        "Cela peut durer très longtemps, et coûter cher chez un fournisseur payant. Cause : la \
         fenêtre du profil `{}` ne laisse que {} jetons de sources par appel, et les consignes \
         fixes de Nemo sont renvoyées à chaque appel.{fixed}",
        context.profile_id,
        format_count(u64::from(workload.content_tokens_per_call)),
    ));
    if context.enrichment {
        model.add_paragraph(
            "L'enrichissement (`--enrich`) s'ajoute : son nombre d'appels n'est connu qu'après le digest."
                .to_owned(),
        );
    }
    if let Some(resume) = context.resume {
        model.add_paragraph(format!(
            "Reprise : {} {} ; il en reste environ {} sur {}.",
            count_noun(resume.validated_steps, "étape déjà validée", "étapes déjà validées"),
            if resume.validated_steps <= 1 {
                "n'est pas rejouée"
            } else {
                "ne sont pas rejouées"
            },
            format_count(resume.remaining_calls),
            format_count(workload.total_calls),
        ));
        if let Some(old) = resume.grown_from_calls {
            model.add_paragraph(format!(
                "Les limites du profil ont changé depuis ton accord : le plan est passé de {} à {}.",
                format_count(old),
                count_noun(workload.total_calls, "appel", "appels"),
            ));
        }
    }
    model.add_list(PresentationList::bullet(reduction_advice(context)));
    model.add_paragraph(
        "Les petits modèles locaux conviennent mieux à la compaction et à la transcription qu'au digest, qui relit toutes tes sources."
            .to_owned(),
    );
    let thresholds = assessment.thresholds;
    model.add_paragraph(format!(
        "Seuils : {}, {} (`{}`).",
        threshold_clause("avertissement", thresholds.warn_calls, thresholds.warn_amplification),
        threshold_clause(
            "accord demandé",
            thresholds.confirm_calls,
            thresholds.confirm_amplification,
        ),
        hints::config_defaults_set_workload("workload.confirm_calls"),
    ));
    model
}

/// Pistes pour réduire la charge, avec les commandes du traitement en cours.
fn reduction_advice(context: &WorkloadNoticeContext<'_>) -> Vec<String> {
    let target = context.target;
    let mut advice = Vec::new();
    let profile = match context.operation {
        WorkloadOperation::Digest => {
            advice.push(format!(
                "prends moins de documents : `{}`, puis relis le plan avec `{}` ;",
                hints::digest_prepare_exclude(target),
                hints::digest_plan(target),
            ));
            advice.push(format!(
                "condense d'abord les sources : `{}`, puis `{}` ;",
                hints::compact_run("condensation", target),
                hints::digest_prepare_compaction(target, "auto"),
            ));
            format!(
                "prends un modèle à plus grande fenêtre : `{}`, puis `{}` ;",
                hints::digest_plan_with_provider(target),
                hints::digest_run_with_provider(target),
            )
        }
        WorkloadOperation::TopicSuggestions => format!(
            "prends un modèle à plus grande fenêtre : `{}` ;",
            hints::topics_suggest_with_provider(target),
        ),
        WorkloadOperation::QuestionGeneration => format!(
            "prends un modèle à plus grande fenêtre : `{}` ;",
            hints::questions_generate_with_provider(target),
        ),
    };
    advice.push(profile);
    advice.push(format!(
        "si la fenêtre enregistrée du profil est plus petite que celle du modèle, corrige-la : `{}`{}",
        hints::provider_set_model_limits(
            context.profile_id,
            &[(hints::ModelLimit::ContextTokens, None)],
        ),
        if context.ollama { " ;" } else { "." },
    ));
    if context.ollama {
        advice.push(format!(
            "avec Ollama, `{}` agrandit la fenêtre (la mémoire demandée augmente).",
            hints::provider_set_context_limit_choose(context.profile_id),
        ));
    }
    advice
}

/// Question posée dans un terminal avant un traitement très volumineux.
pub(crate) fn workload_question(
    workload: &nemo_app::AiWorkload,
    operation: WorkloadOperation,
    resuming: bool,
) -> String {
    let words = words(operation);
    let verb = if resuming { "Reprendre" } else { "Lancer" };
    format!(
        "{verb} quand même {} de {} (≈ {} jetons envoyés) ?",
        words.this,
        count_noun(workload.total_calls, "appel", "appels"),
        format_tokens(workload.planned_input_tokens),
    )
}

/// Message d'une réponse « non » dans un terminal.
pub(crate) fn workload_declined_message(context: &WorkloadNoticeContext<'_>) -> (String, String) {
    let words = words(context.operation);
    (
        format!(
            "{} : rien n'a été envoyé au fournisseur. {} avec les commandes ci-dessus, ou relance avec `{}`.",
            words.cancelled,
            capitalized(words.reduce_it),
            context.accept_command
        ),
        words.cancelled_label.to_owned(),
    )
}

/// Erreur d'un traitement très volumineux sans terminal ni `--yes`.
pub(crate) fn workload_refusal_message(
    workload: &nemo_app::AiWorkload,
    context: &WorkloadNoticeContext<'_>,
) -> String {
    let words = words(context.operation);
    let reduce = match context.operation {
        WorkloadOperation::Digest => {
            format!(
                "{} (`{}` montre la charge)",
                words.reduce_it,
                hints::digest_plan(context.target)
            )
        }
        _ => format!("{} avec les pistes ci-dessus", words.reduce_it),
    };
    format!(
        "{} {} (≈ {}, {} la taille {}) : {} sans accord hors terminal. Ajoute `--yes` pour l'accepter (`{}`) ou {reduce}.",
        words.this,
        words.very_large,
        count_noun(workload.total_calls, "appel IA", "appels IA"),
        format_amplification(workload.amplification_tenths),
        words.amplified_of,
        words.starts,
        context.accept_command,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn workload() -> nemo_app::AiWorkload {
        nemo_app::AiWorkload {
            map_calls: 560,
            reduce_calls: 38,
            source_questions_calls: 2,
            total_calls: 600,
            planned_input_tokens: 2_400_000,
            source_tokens: 140_000,
            amplification_tenths: 171,
            content_tokens_per_call: 5_000,
            source_questions_planned: true,
            enrichment_not_counted: false,
            fixed_instruction_percent: Some(60),
        }
    }

    fn assessment(workload: &nemo_app::AiWorkload) -> nemo_app::WorkloadAssessment {
        workload.assess(&nemo_app::WorkloadThresholds::default())
    }

    fn context(
        operation: WorkloadOperation,
        ollama: bool,
        enrichment: bool,
    ) -> WorkloadNoticeContext<'static> {
        WorkloadNoticeContext {
            operation,
            target: "a1b2c3",
            accept_command: hints::digest_run_yes("a1b2c3").to_string(),
            profile_id: "local",
            ollama,
            enrichment,
            resume: None,
        }
    }

    fn render(model: &PresentationModel) -> Result<String, Box<dyn std::error::Error>> {
        let mut pretty = Cursor::new(Vec::new());
        crate::cli::output::render_model_to(&mut pretty, false, model, false)?;
        Ok(String::from_utf8(pretty.into_inner())?)
    }

    #[test]
    fn numbers_use_thin_space_groups_and_the_decimal_comma() {
        assert_eq!(format_count(412), "412");
        assert_eq!(format_count(2_400_000), "2\u{202f}400\u{202f}000");
        assert_eq!(format_tenths(171), "17,1");
        assert_eq!(format_tokens(2_400_000), "2,4\u{a0}M");
        assert_eq!(format_tokens(95_000), "95\u{202f}000");
    }

    #[test]
    fn the_charge_row_omits_empty_parts_and_names_what_is_not_counted() {
        let mut load = workload();
        load.reduce_calls = 0;
        load.enrichment_not_counted = true;
        let row = workload_charge_row(&load);
        assert!(row.contains("≈ 600 appels (Map 560 · questions sources 2)"), "{row}");
        assert!(row.contains("2,4\u{a0}M jetons envoyés"), "{row}");
        assert!(row.contains("17,1\u{a0}× les sources"), "{row}");
        assert!(row.ends_with("enrichissement non compté"), "{row}");
    }

    #[test]
    fn the_confirmation_notice_names_the_causes_the_fixes_and_the_thresholds()
    -> Result<(), Box<dyn std::error::Error>> {
        let load = workload();
        let assessed = assessment(&load);
        assert_eq!(assessed.level, nemo_app::WorkloadLevel::ConfirmationRequired);
        let model = workload_notice_model(
            &load,
            &assessed,
            &context(WorkloadOperation::Digest, false, false),
        );
        let text = render(&model)?;
        for expected in [
            "Digest très volumineux — ton accord est demandé",
            "ACCORD REQUIS",
            "environ 600 appels IA (560 pour lire tes sources, 38 pour les regrouper, 2 pour en extraire les questions)",
            "17,1\u{a0}× la taille de tes sources (140\u{202f}000 jetons)",
            "la fenêtre du profil `local` ne laisse que 5\u{202f}000 jetons de sources par appel",
            "occupent 60\u{a0}% de chaque requête Map",
            "nemo digest prepare a1b2c3 --exclude <ressource>",
            "nemo digest plan a1b2c3",
            "nemo compact run --mode condensation a1b2c3",
            "nemo digest prepare a1b2c3 --compaction auto",
            "nemo digest plan a1b2c3 --provider <profil>",
            "nemo digest run a1b2c3 --provider <profil>",
            "nemo config providers set-model-limits local --max-context-tokens N",
            "Les petits modèles locaux conviennent mieux à la compaction et à la transcription qu'au digest",
            "accord demandé à 500 appels ou 20\u{a0}×",
            "nemo config defaults set workload.confirm_calls N",
        ] {
            assert!(text.contains(expected), "texte absent : {expected}\n{text}");
        }
        assert!(!text.contains("set-context-limit"), "{text}");
        assert!(!text.contains("--enrich"), "{text}");
        Ok(())
    }

    #[test]
    fn the_ollama_line_and_the_enrichment_paragraph_appear_only_when_they_apply()
    -> Result<(), Box<dyn std::error::Error>> {
        let load = workload();
        let assessed = assessment(&load);
        let text = render(&workload_notice_model(
            &load,
            &assessed,
            &context(WorkloadOperation::Digest, true, true),
        ))?;
        assert!(
            text.contains("nemo config providers set-context-limit local --tokens N"),
            "{text}"
        );
        assert!(text.contains("L'enrichissement (`--enrich`) s'ajoute"), "{text}");
        Ok(())
    }

    #[test]
    fn the_warning_tier_uses_its_own_title_and_the_other_operations_their_words()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut load = workload();
        load.total_calls = 50;
        load.map_calls = 50;
        load.reduce_calls = 0;
        load.source_questions_calls = 0;
        load.planned_input_tokens = 100_000;
        load.amplification_tenths = 10;
        load.fixed_instruction_percent = None;
        let assessed = assessment(&load);
        assert_eq!(assessed.level, nemo_app::WorkloadLevel::Warning);
        let digest = render(&workload_notice_model(
            &load,
            &assessed,
            &context(WorkloadOperation::Digest, false, false),
        ))?;
        assert!(digest.contains("Digest volumineux"), "{digest}");
        assert!(digest.contains("VOLUMINEUX"), "{digest}");
        assert!(!digest.contains("soit"), "sous 2 ×, le rapport n'est pas cité : {digest}");
        let topics = render(&workload_notice_model(
            &load,
            &assessed,
            &context(WorkloadOperation::TopicSuggestions, false, false),
        ))?;
        assert!(topics.contains("Suggestion de sujets volumineuse"), "{topics}");
        assert!(topics.contains("nemo topics suggest a1b2c3 --provider <profil>"), "{topics}");
        assert!(!topics.contains("--exclude"), "{topics}");
        let questions = render(&workload_notice_model(
            &load,
            &assessed,
            &context(WorkloadOperation::QuestionGeneration, false, false),
        ))?;
        assert!(questions.contains("Génération de questions volumineuse"), "{questions}");
        assert!(questions.contains("nemo questions generate --run a1b2c3 --provider <profil>"));
        Ok(())
    }

    #[test]
    fn a_resume_says_what_is_left_and_when_the_plan_grew() -> Result<(), Box<dyn std::error::Error>>
    {
        let load = workload();
        let assessed = assessment(&load);
        let mut resumed = context(WorkloadOperation::Digest, false, false);
        resumed.resume = Some(WorkloadResume {
            validated_steps: 300,
            remaining_calls: 112,
            grown_from_calls: Some(90),
        });
        let text = render(&workload_notice_model(&load, &assessed, &resumed))?;
        assert!(
            text.contains(
                "Reprise : 300 étapes déjà validées ne sont pas rejouées ; il en reste environ 112 sur 600."
            ),
            "{text}"
        );
        assert!(text.contains("le plan est passé de 90 à 600 appels"), "{text}");
        Ok(())
    }

    #[test]
    fn the_refusal_the_question_and_the_cancellation_name_the_accepting_command() {
        let load = workload();
        let digest = context(WorkloadOperation::Digest, false, false);
        let refusal = workload_refusal_message(&load, &digest);
        assert!(refusal.contains("ce digest est très volumineux (≈ 600 appels IA, 17,1\u{a0}× la taille de tes sources)"), "{refusal}");
        assert!(refusal.contains("`nemo digest run a1b2c3 --yes`"), "{refusal}");
        assert!(refusal.contains("`nemo digest plan a1b2c3`"), "{refusal}");
        let (declined, label) = workload_declined_message(&digest);
        assert_eq!(label, "Digest annulé");
        assert!(declined.contains("rien n'a été envoyé au fournisseur"), "{declined}");
        assert!(declined.contains("`nemo digest run a1b2c3 --yes`"), "{declined}");
        assert_eq!(
            workload_question(&load, WorkloadOperation::Digest, false),
            "Lancer quand même ce digest de 600 appels (≈ 2,4\u{a0}M jetons envoyés) ?"
        );
        assert!(workload_question(&load, WorkloadOperation::Digest, true).starts_with("Reprendre"));
    }

    #[test]
    fn the_fixed_instruction_line_needs_more_than_half_a_request() {
        let mut load = workload();
        load.fixed_instruction_percent = Some(49);
        assert!(workload_fixed_instructions_line(&load).is_none());
        load.fixed_instruction_percent = Some(50);
        assert!(workload_fixed_instructions_line(&load).is_none());
        load.fixed_instruction_percent = Some(51);
        assert!(workload_fixed_instructions_line(&load).is_some());
    }

    #[test]
    fn threshold_clauses_stay_grammatical_when_a_threshold_is_disabled() {
        assert_eq!(
            threshold_clause("accord demandé", 500, 20),
            "accord demandé à 500 appels ou 20\u{a0}×"
        );
        assert_eq!(
            threshold_clause("accord demandé", 0, 20),
            "accord demandé à 20\u{a0}× (nombre d'appels désactivé)"
        );
        assert_eq!(
            threshold_clause("avertissement", 40, 0),
            "avertissement à 40 appels (amplification désactivée)"
        );
        assert_eq!(threshold_clause("accord demandé", 0, 0), "accord demandé : désactivé");
    }
}
