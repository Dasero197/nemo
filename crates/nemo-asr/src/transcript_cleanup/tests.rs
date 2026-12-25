use nemo_core::{PromptDelivery, SegmentDisposition, TranscriptionOutput};

use super::{CleanupContext, CleanupPrompt, apply};
use crate::whisper_json::parse_whisper_json;

const COURSE_PROMPT: &str = "Cours de bases de données distribuées en français. Conserver les \
termes anglais, sigles et noms propres tels que prononcés ; ne pas inventer ni reformuler. Noms \
propres et termes techniques : fragmentation, réplication, SGBD, NoSQL";

/// Contexte d'un run qui a soumis le prompt du cours avec cette portée.
fn prompted(delivery: PromptDelivery) -> CleanupContext<'static> {
    CleanupContext {
        prompt: Some(CleanupPrompt { text: COURSE_PROMPT, delivery }),
        ..CleanupContext::default()
    }
}

/// Analyse puis nettoie un JSON brut dans ce contexte.
fn clean_with(
    bytes: &[u8],
    context: &CleanupContext<'_>,
) -> Result<TranscriptionOutput, Box<dyn std::error::Error>> {
    let mut parsed = parse_whisper_json(bytes)?;
    apply(&mut parsed, context);
    Ok(parsed.output)
}

/// Analyse puis nettoie un JSON brut sans prompt ni lexique.
fn clean(bytes: &[u8]) -> Result<TranscriptionOutput, Box<dyn std::error::Error>> {
    clean_with(bytes, &CleanupContext::default())
}

#[test]
fn repeated_sequence_detection_does_not_bridge_a_quarantined_segment()
-> Result<(), Box<dyn std::error::Error>> {
    let before = (0..3)
        .map(|index| {
            format!(
                r#"{{"offsets":{{"from":{},"to":{}}},"text":"Phrase répétée"}}"#,
                index * 1_000,
                index * 1_000 + 800,
            )
        })
        .collect::<Vec<_>>()
        .join(",");
    let invalid = r#"{"offsets":{"from":3000,"to":3000},"text":"segment à isoler"}"#;
    let after = (0..3)
        .map(|index| {
            format!(
                r#"{{"offsets":{{"from":{},"to":{}}},"text":"Phrase répétée"}}"#,
                4_000 + index * 1_000,
                4_800 + index * 1_000,
            )
        })
        .collect::<Vec<_>>()
        .join(",");
    let input = format!(r#"{{"transcription":[{before},{invalid},{after}]}}"#);
    let output = clean(input.as_bytes())?;

    assert_eq!(output.segments.len(), 6);
    assert!(output.diagnostics.iter().any(|item| item.code == "invalid_segment_duration"));
    assert!(!output.diagnostics.iter().any(|item| item.code == "repeated_segment_sequence"));
    Ok(())
}

#[test]
fn repeated_sequence_diagnostic_keeps_original_whisper_segment_indices()
-> Result<(), Box<dyn std::error::Error>> {
    let invalid = r#"{"offsets":{"from":500,"to":500},"text":"segment à isoler"}"#;
    let repeated = (0..5)
        .map(|index| {
            format!(
                r#"{{"offsets":{{"from":{} ,"to":{}}},"text":"Phrase répétée"}}"#,
                1_000 + index * 1_000,
                1_800 + index * 1_000
            )
        })
        .collect::<Vec<_>>()
        .join(",");
    let json = format!(r#"{{"transcription":[{invalid},{repeated}]}}"#);
    let output = clean(json.as_bytes())?;
    let removed = output
        .diagnostics
        .iter()
        .filter(|item| item.code == "repeated_segment_sequence")
        .map(|item| (item.source_segment_index, item.source_segment_end_index))
        .collect::<Vec<_>>();
    // Le segment source 2 est la première occurrence, gardée ; 3 à 6 sont retirés.
    assert_eq!(removed, vec![(3, Some(6)), (4, Some(6)), (5, Some(6)), (6, Some(6))]);
    assert_eq!(output.segments.len(), 1);
    Ok(())
}

#[test]
fn removes_repeated_segments_keeping_the_first_occurrence() -> Result<(), Box<dyn std::error::Error>>
{
    let repeated = (0..6)
        .map(|index| {
            format!(
                r#"{{"offsets":{{"from":{},"to":{}}},"text":"Même phrase"}}"#,
                index * 1_000,
                index * 1_000 + 900
            )
        })
        .collect::<Vec<_>>()
        .join(",");
    let json = format!(r#"{{"transcription":[{repeated}]}}"#);
    let output = clean(json.as_bytes())?;
    assert_eq!(output.segments.len(), 1);
    assert_eq!(output.segments[0].start_ms, 0);
    assert_eq!(
        output.diagnostics.iter().filter(|item| item.code == "repeated_segment_sequence").count(),
        5
    );
    Ok(())
}

#[test]
fn three_repeats_of_a_long_sentence_are_a_loop_but_short_ones_need_five()
-> Result<(), Box<dyn std::error::Error>> {
    let segment = |index: usize, text: &str| {
        format!(
            r#"{{"offsets":{{"from":{},"to":{}}},"text":"{text}"}}"#,
            index * 1_000,
            index * 1_000 + 900
        )
    };
    let long = (0..3)
        .map(|index| segment(index, "Conserver les termes anglais et sigles."))
        .collect::<Vec<_>>();
    let short = (3..7).map(|index| segment(index, "D'accord.")).collect::<Vec<_>>();
    let json = format!(r#"{{"transcription":[{},{}]}}"#, long.join(","), short.join(","));
    let output = clean(json.as_bytes())?;
    // Une phrase de quatre mots ou plus répétée trois fois : deux segments retirés.
    // « D'accord. » quatre fois reste sous le seuil de cinq : rien n'est retiré.
    assert_eq!(output.segments.len(), 5);
    assert_eq!(
        output.diagnostics.iter().filter(|item| item.code == "repeated_segment_sequence").count(),
        2
    );
    Ok(())
}

#[test]
fn a_segment_looping_on_a_short_phrase_is_shortened_to_one_occurrence()
-> Result<(), Box<dyn std::error::Error>> {
    let json = r#"{"transcription":[
        {"offsets":{"from":0,"to":2000},"text":"Le sharding répartit les données."},
        {"offsets":{"from":2000,"to":9000},"text":"Vous n'avez pas de composites, vous n'avez pas de composites, vous n'avez pas de composites, vous n'avez pas de composites, vous n'avez pas de composites."}
    ]}"#;
    let output = clean(json.as_bytes())?;
    let texts = output.segments.iter().map(|segment| segment.text.as_str()).collect::<Vec<_>>();
    assert_eq!(texts, ["Le sharding répartit les données.", "Vous n'avez pas de composites,"]);
    assert_eq!((output.segments[1].start_ms, output.segments[1].end_ms), (2_000, 9_000));
    let diagnostic = output
        .diagnostics
        .iter()
        .find(|item| item.code == "repeated_phrase_in_segment")
        .ok_or("diagnostic de boucle absent")?;
    assert_eq!(diagnostic.source_segment_index, 2);
    assert_eq!(
        diagnostic.disposition,
        Some(SegmentDisposition::TrimmedRepetition { start_char: 30, end_char: 154 })
    );
    assert!(diagnostic.message.contains("ramenée à une occurrence ; 4 répétitions"));
    Ok(())
}

#[test]
fn a_segment_looping_on_a_single_word_keeps_one_occurrence_and_a_short_insistence_stays()
-> Result<(), Box<dyn std::error::Error>> {
    // Sorties réelles d'un cours enregistré en salle, plus deux témoins.
    let raw = serde_json::json!({"transcription": [
        {"offsets": {"from": 0, "to": 2000}, "text": " SGBD, SGBD, SGBD, SGBD, SGBD, SGBD,"},
        {"offsets": {"from": 2000, "to": 4000},
         "text": " Gros chutes, sénat, Sénat, sénat, sénat, sénat, sénat, sénat,..."},
        {"offsets": {"from": 4000, "to": 6000}, "text": " SGBD, SGBD, SGBD, c'est le système."},
        {"offsets": {"from": 6000, "to": 8000}, "text": " La clé vaut 0 0 0 0 0 0 0 1."}
    ]});
    let output = clean(&serde_json::to_vec(&raw)?)?;
    let texts = output.segments.iter().map(|segment| segment.text.as_str()).collect::<Vec<_>>();
    assert_eq!(
        texts,
        [
            "SGBD,",
            "Gros chutes, sénat,",
            "SGBD, SGBD, SGBD, c'est le système.",
            "La clé vaut 0 0 0 0 0 0 0 1."
        ]
    );
    let loops = output
        .diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.code == "repeated_phrase_in_segment")
        .map(|diagnostic| (diagnostic.source_segment_index, diagnostic.message.as_str()))
        .collect::<Vec<_>>();
    assert_eq!(loops.len(), 2);
    assert_eq!(loops[0].0, 1);
    assert!(loops[0].1.contains("« sgbd » est répétée 6 fois"));
    assert_eq!(loops[1].0, 2);
    assert!(loops[1].1.contains("« sénat » est répétée 7 fois"));
    Ok(())
}

#[test]
fn a_trailing_loop_leaves_the_words_before_it_and_the_timestamps()
-> Result<(), Box<dyn std::error::Error>> {
    let words = (1..=40).map(|index| format!("mot{index}")).collect::<Vec<_>>().join(" ");
    let text = format!(" {words} {}", ["SGBD,"; 10].join(" "));
    let raw = serde_json::json!({"transcription": [
        {"offsets": {"from": 1000, "to": 21000}, "text": text}
    ]});
    let mut parsed = parse_whisper_json(&serde_json::to_vec(&raw)?)?;
    let report = apply(&mut parsed, &CleanupContext::default());
    let segment = &parsed.output.segments[0];
    assert_eq!(segment.text, format!("{words} SGBD,"));
    assert_eq!((segment.start_ms, segment.end_ms), (1_000, 21_000));
    let diagnostic = &parsed.output.diagnostics[0];
    // Le texte retiré se relit dans le texte source à ces positions.
    let Some(SegmentDisposition::TrimmedRepetition { start_char, end_char }) =
        diagnostic.disposition
    else {
        return Err("répétition sans positions".into());
    };
    let source = text.trim().chars().collect::<Vec<_>>();
    let removed = source[start_char..end_char].iter().collect::<String>();
    assert_eq!(removed.trim(), ["SGBD,"; 9].join(" "));
    assert_eq!(diagnostic.text.as_deref(), Some(removed.trim()));
    assert_eq!(report.loops_shortened, 1);
    assert_eq!(report.removed_duration_ms, 0);
    Ok(())
}

#[test]
fn six_identical_words_are_a_loop_but_three_are_speech() -> Result<(), Box<dyn std::error::Error>> {
    let raw = serde_json::json!({"transcription": [
        {"offsets": {"from": 0, "to": 2000}, "text": " non non non non non non"},
        {"offsets": {"from": 2000, "to": 3000}, "text": " non non non"}
    ]});
    let output = clean(&serde_json::to_vec(&raw)?)?;
    let texts = output.segments.iter().map(|segment| segment.text.as_str()).collect::<Vec<_>>();
    assert_eq!(texts, ["non", "non non non"]);
    assert_eq!(output.diagnostics.len(), 1);
    Ok(())
}

#[test]
fn identical_looping_segments_never_make_the_passage_disappear()
-> Result<(), Box<dyn std::error::Error>> {
    let looping = "SGBD, SGBD, SGBD, SGBD, SGBD, SGBD, SGBD";
    let segments = (0..5)
        .map(|index| {
            serde_json::json!({
                "offsets": {"from": index * 1_000, "to": index * 1_000 + 900},
                "text": looping
            })
        })
        .collect::<Vec<_>>();
    let raw = serde_json::json!({"transcription": segments});
    let mut parsed = parse_whisper_json(&serde_json::to_vec(&raw)?)?;
    let report = apply(&mut parsed, &CleanupContext::default());
    // La première copie reste, ramenée à une occurrence ; les quatre autres
    // sont des copies retirées.
    let texts =
        parsed.output.segments.iter().map(|segment| segment.text.as_str()).collect::<Vec<_>>();
    assert_eq!(texts, ["SGBD,"]);
    assert_eq!(parsed.source_segment_indices, [1]);
    assert_eq!((report.copies_removed, report.loops_shortened), (4, 1));
    assert_eq!(report.removed_duration_ms, 3_600);
    Ok(())
}

#[test]
fn segments_in_another_script_are_removed_only_from_a_latin_script_transcript()
-> Result<(), Box<dyn std::error::Error>> {
    let segments = serde_json::json!([
        {"offsets": {"from": 0, "to": 2000},
         "text": " Présent 的領域, 最多, 最多, 可下, 寨蘭的環境"},
        {"offsets": {"from": 2000, "to": 4000}, "text": " B-tree,точно."},
        {"offsets": {"from": 4000, "to": 7000},
         "text": " La sélection σ et la projection π de l'algèbre relationnelle."},
        {"offsets": {"from": 7000, "to": 10000},
         "text": " Le mot привет signifie bonjour, retenez-le pour la suite du cours."}
    ]);
    let french = serde_json::json!({"result": {"language": "fr"}, "transcription": segments});
    let output = clean(&serde_json::to_vec(&french)?)?;
    let texts = output.segments.iter().map(|segment| segment.text.as_str()).collect::<Vec<_>>();
    // « B-tree,точно » : autant de lettres latines que cyrilliques, il reste.
    assert_eq!(
        texts,
        [
            "B-tree,точно.",
            "La sélection σ et la projection π de l'algèbre relationnelle.",
            "Le mot привет signifie bonjour, retenez-le pour la suite du cours."
        ]
    );
    let removed = output
        .diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.code == "unexpected_script")
        .map(|diagnostic| diagnostic.source_segment_index)
        .collect::<Vec<_>>();
    assert_eq!(removed, [1]);
    // Défaut probable : retiré, il attend une décision.
    assert!(
        output
            .diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.code == "unexpected_script")
            .all(|diagnostic| diagnostic.disposition
                == Some(SegmentDisposition::RemovedPendingReview))
    );

    // Langue écrite dans un autre alphabet, ou langue inconnue : rien n'est retiré.
    for result in [serde_json::json!({"language": "ru"}), serde_json::json!({})] {
        let other = serde_json::json!({"result": result, "transcription": segments});
        assert_eq!(clean(&serde_json::to_vec(&other)?)?.segments.len(), 4);
    }
    Ok(())
}

#[test]
fn segments_copying_the_prompt_are_removed_and_reported() -> Result<(), Box<dyn std::error::Error>>
{
    // Sorties réelles d'un cours enregistré en salle.
    let raw = serde_json::json!({
        "result": {"language": "fr"},
        "transcription": [
            {"offsets": {"from": 0, "to": 3000},
             "text": " Conserver les termes anglais, sigles et noms propres et termes techniques."},
            {"offsets": {"from": 3000, "to": 8000},
             "text": " Cours de bases de données. Conserver les termes anglais, sigles et noms propres."},
            {"offsets": {"from": 8000, "to": 12000},
             "text": " En mode AP, on priorise souvent les bases de données du type NoSQL."},
            {"offsets": {"from": 12000, "to": 15000},
             "text": " La fragmentation, c'est découper une table."}
        ]
    });
    let bytes = serde_json::to_vec(&raw)?;

    let output = clean_with(&bytes, &prompted(PromptDelivery::UntilDisplaced))?;
    let texts = output.segments.iter().map(|segment| segment.text.as_str()).collect::<Vec<_>>();
    assert_eq!(
        texts,
        [
            "En mode AP, on priorise souvent les bases de données du type NoSQL.",
            "La fragmentation, c'est découper une table."
        ]
    );
    let echoes = output
        .diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.code == "prompt_echo")
        .map(|diagnostic| diagnostic.source_segment_index)
        .collect::<Vec<_>>();
    assert_eq!(echoes, [1, 2]);
    // Défaut probable : retiré, il attend une décision.
    assert!(
        output
            .diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.code == "prompt_echo")
            .all(|diagnostic| diagnostic.disposition
                == Some(SegmentDisposition::RemovedPendingReview))
    );

    // Sans prompt soumis au modèle, aucun segment n'est un écho.
    let unprompted = clean(&bytes)?;
    assert_eq!(unprompted.segments.len(), 4);
    Ok(())
}

/// Segments numérotés d'une seconde chacun, à partir de `texts`.
fn one_second_segments(texts: &[&str]) -> Vec<serde_json::Value> {
    texts
        .iter()
        .enumerate()
        .map(|(index, text)| {
            serde_json::json!({
                "offsets": {"from": index * 1_000, "to": index * 1_000 + 1_000},
                "text": format!(" {text}")
            })
        })
        .collect()
}

const FRENCH: &str = "Le professeur explique la réplication des données entre plusieurs \
serveurs et la façon de garder chaque copie cohérente après une panne du réseau.";
const RUSSIAN: &str = "Доверяй, но проверяй.";

#[test]
fn a_script_of_the_course_lexicon_is_expected() -> Result<(), Box<dyn std::error::Error>> {
    let raw = serde_json::json!({"result": {"language": "fr"},
        "transcription": one_second_segments(&[FRENCH, RUSSIAN, FRENCH])});
    let bytes = serde_json::to_vec(&raw)?;
    assert_eq!(clean(&bytes)?.segments.len(), 2);

    let lexicon = vec!["проверка".to_owned()];
    let context = CleanupContext { lexicon_terms: &lexicon, ..CleanupContext::default() };
    let output = clean_with(&bytes, &context)?;
    assert_eq!(output.segments.len(), 3);
    assert!(output.diagnostics.is_empty());
    Ok(())
}

#[test]
fn a_transcript_mostly_in_another_script_suspects_the_language()
-> Result<(), Box<dyn std::error::Error>> {
    let raw = serde_json::json!({"result": {"language": "fr"},
        "transcription": one_second_segments(&[RUSSIAN, RUSSIAN, "Да.", RUSSIAN])});
    let bytes = serde_json::to_vec(&raw)?;
    let mut parsed = parse_whisper_json(&bytes)?;
    let report = apply(&mut parsed, &CleanupContext::default());
    assert_eq!(parsed.output.segments.len(), 4);
    assert!(report.suspect_language && report.pending_decision == 0);
    let diagnostic = &parsed.output.diagnostics[0];
    assert_eq!(diagnostic.code, "suspect_detected_language");
    assert_eq!(diagnostic.source_segment_index, 0);
    assert!(diagnostic.message.contains("100 % du texte"), "{}", diagnostic.message);
    assert!(diagnostic.message.contains("probablement mal détectée"));

    // Langue fixée par l'utilisateur : c'est l'audio qui est en cause.
    let context = CleanupContext { requested_language: Some("fr"), ..CleanupContext::default() };
    let output = clean_with(&bytes, &context)?;
    assert!(output.diagnostics[0].message.contains("la langue fixée « fr »"));
    Ok(())
}

#[test]
fn too_many_probable_defects_suspend_their_removal() -> Result<(), Box<dyn std::error::Error>> {
    let french = (1..=6).map(|part| format!("Partie {part}. {FRENCH}")).collect::<Vec<_>>();
    // Quatre segments sur dix, 40 % de la parole transcrite, mais une minorité
    // des lettres : la langue n'est pas en cause, le retrait l'est.
    let mut texts = french.iter().map(String::as_str).collect::<Vec<_>>();
    texts.extend([RUSSIAN; 4]);
    let raw = serde_json::json!({"result": {"language": "fr"},
        "transcription": one_second_segments(&texts)});
    let mut parsed = parse_whisper_json(&serde_json::to_vec(&raw)?)?;
    let report = apply(&mut parsed, &CleanupContext::default());
    assert_eq!(parsed.output.segments.len(), 10);
    assert!(report.suspended && !report.suspect_language);
    assert_eq!((report.flagged, report.pending_decision, report.removed_duration_ms), (4, 0, 0));
    assert!(
        parsed
            .output
            .diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.code == "unexpected_script")
            .all(|diagnostic| diagnostic.disposition == Some(SegmentDisposition::Flagged))
    );
    let suspended = parsed
        .output
        .diagnostics
        .iter()
        .find(|diagnostic| diagnostic.code == "cleanup_suspended")
        .ok_or("nettoyage suspendu non signalé")?;
    assert!(suspended.message.starts_with("4 segments (4 s, 40 % de la parole transcrite)"));

    // Trois segments seulement : ils sont retirés, même au-delà de 20 %.
    let mut texts = french.iter().map(String::as_str).collect::<Vec<_>>();
    texts.extend([RUSSIAN; 3]);
    let raw = serde_json::json!({"result": {"language": "fr"},
        "transcription": one_second_segments(&texts)});
    let output = clean(&serde_json::to_vec(&raw)?)?;
    assert_eq!(output.segments.len(), 6);
    Ok(())
}

#[test]
fn an_echo_is_looked_for_only_where_the_prompt_applies() -> Result<(), Box<dyn std::error::Error>> {
    // Le cours lit son propre vocabulaire, au début et à la dixième minute.
    let read_aloud = "Conserver les termes anglais, sigles et noms propres tels que prononcés.";
    let raw = serde_json::json!({"result": {"language": "fr"}, "transcription": [
        {"offsets": {"from": 0, "to": 4000}, "text": format!(" {read_aloud}")},
        {"offsets": {"from": 4000, "to": 600_000}, "text": format!(" {FRENCH}")},
        {"offsets": {"from": 600_000, "to": 604_000}, "text": format!(" {read_aloud}")}
    ]});
    let bytes = serde_json::to_vec(&raw)?;
    let echoes = |delivery| -> Result<Vec<usize>, Box<dyn std::error::Error>> {
        let output = clean_with(&bytes, &prompted(delivery))?;
        Ok(output
            .diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.code == "prompt_echo")
            .map(|diagnostic| diagnostic.source_segment_index)
            .collect())
    };
    // faster-whisper : seule la première fenêtre reçoit le prompt.
    assert_eq!(echoes(PromptDelivery::FirstWindowOnly)?, [1]);
    // whisper.cpp avec contexte : toutes les fenêtres, mais jamais rejeté d'office.
    assert_eq!(echoes(PromptDelivery::UntilDisplaced)?, [1, 3]);
    let output = clean_with(&bytes, &prompted(PromptDelivery::UntilDisplaced))?;
    assert!(
        output
            .diagnostics
            .iter()
            .all(|diagnostic| diagnostic.disposition
                == Some(SegmentDisposition::RemovedPendingReview))
    );
    assert!(echoes(PromptDelivery::NotSent)?.is_empty());
    Ok(())
}

#[test]
fn no_phrase_is_removed_for_its_wording() -> Result<(), Box<dyn std::error::Error>> {
    // Une formule de fin de vidéo, prononcée pour de vrai : rien ne la retire.
    let raw = serde_json::json!({"result": {"language": "fr"},
        "transcription": one_second_segments(&[FRENCH, "Merci d'avoir regardé cette vidéo."])});
    let bytes = serde_json::to_vec(&raw)?;
    for context in [CleanupContext::default(), prompted(PromptDelivery::UntilDisplaced)] {
        let output = clean_with(&bytes, &context)?;
        assert_eq!(output.segments.len(), 2);
        assert!(output.diagnostics.is_empty());
    }
    Ok(())
}

#[test]
fn a_dictated_multi_word_digit_sequence_is_not_shortened() -> Result<(), Box<dyn std::error::Error>>
{
    let raw = serde_json::json!({"transcription": [
        {"offsets": {"from": 0, "to": 2000}, "text": " 1 0 1 0 1 0 1 0 1 0"},
        {"offsets": {"from": 2000, "to": 4000}, "text": " 0 1 2 3 0 1 2 3 0 1 2 3 0 1 2 3 0 1 2 3"}
    ]});
    let output = clean(&serde_json::to_vec(&raw)?)?;
    let texts = output.segments.iter().map(|segment| segment.text.as_str()).collect::<Vec<_>>();
    assert_eq!(texts, ["1 0 1 0 1 0 1 0 1 0", "0 1 2 3 0 1 2 3 0 1 2 3 0 1 2 3 0 1 2 3"]);
    assert!(output.diagnostics.iter().all(|item| item.code != "repeated_phrase_in_segment"));
    Ok(())
}
