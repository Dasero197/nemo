//! Commande `nemo config defaults` : validation des valeurs saisies et exécution des sous-commandes.
use super::*;

pub(crate) fn validate_default_value(key: &str, value: &str) -> Result<()> {
    match key {
        "vault.path" => {
            let path = Path::new(value);
            if !path.is_absolute() {
                bail!("vault.path doit être un chemin absolu");
            }
        }
        key if DefaultsRegistry::RETIRED_KEYS.contains(&key) => {
            bail!(
                "`{key}` n'existe plus : une fonctionnalité utilise le profil par défaut de la capacité qu'elle déclare. Choisis-le avec `nemo config providers defaults set <capacité> <profil>`, ou passe `--provider` à la commande"
            );
        }
        "digest.model" => {
            bail!(
                "digest.model est obsolète : renseigne le modèle directement dans `nemo config providers add` ; chaque modèle doit partager son profil avec ses propres capacités et ratios"
            );
        }
        "digest.detail_level" => {
            if !matches!(value, "concise" | "standard" | "detailed") {
                bail!("digest.detail_level doit valoir concise, standard ou detailed");
            }
        }
        "question_generation.max_questions" => {
            let count = value
                .parse::<usize>()
                .context("question_generation.max_questions doit être un entier")?;
            if !(1..=500).contains(&count) {
                bail!("question_generation.max_questions doit être compris entre 1 et 500");
            }
        }
        "quiz.count" => {
            let count = value.parse::<usize>().context("quiz.count doit être un entier")?;
            if !(1..=100).contains(&count) {
                bail!("quiz.count doit être compris entre 1 et 100");
            }
        }
        "quiz.repeat_after_days" => {
            let days =
                value.parse::<u32>().context("quiz.repeat_after_days doit être un entier")?;
            if days > 365 {
                bail!("quiz.repeat_after_days doit être compris entre 0 et 365");
            }
        }
        "digest.temperature" => {
            let temperature =
                value.parse::<f32>().context("digest.temperature doit être un nombre")?;
            if !temperature.is_finite() || !(0.0..=2.0).contains(&temperature) {
                bail!("digest.temperature doit être comprise entre 0 et 2");
            }
        }
        "digest.max_output_tokens" => {
            bail!(
                "digest.max_output_tokens est obsolète : configure les capacités et ratios avec `nemo config providers set-model-limits` et `set-digest-ratios`"
            );
        }
        "digest.timeout_seconds" => {
            let seconds =
                value.parse::<u64>().context("digest.timeout_seconds doit être un entier")?;
            if !(1..=600).contains(&seconds) {
                bail!("digest.timeout_seconds doit être compris entre 1 et 600");
            }
        }
        "transcription.model"
        | "transcription.language"
        | "transcription.threads"
        | "transcription.timeout_seconds"
        | "transcription.program" => {
            bail!(
                "`{key}` appartient à l’ancienne configuration de transcription ; elle est migrée automatiquement vers `nemo config asr`. Les nouveaux réglages sont gérés par `nemo config asr` (voir `nemo config asr --help`)."
            );
        }
        "digest.compaction" => {
            if nemo_app::CompactionSelection::parse(value).is_none() {
                bail!(
                    "digest.compaction doit valoir auto, normalisation, nettoyage ou condensation"
                );
            }
        }
        "digest.enrichment" => {
            if !matches!(value, "true" | "false") {
                bail!("digest.enrichment doit valoir true ou false");
            }
        }
        "extract.ocr" => {
            if !matches!(value, "true" | "false") {
                bail!("extract.ocr doit valoir true ou false");
            }
        }
        "update.check" => {
            if !matches!(value, "true" | "false") {
                bail!("update.check doit valoir true ou false");
            }
        }
        key if super::super::notifications::KEYS.contains(&key) => {
            super::super::notifications::validate(key, value)?;
        }
        "extract.ocr_languages" => {
            validate_ocr_languages(value)?;
        }
        // Toute la configuration ASR vit sous `nemo config asr`, qui vérifie les
        // dépendances entre moteur, Transcribe Set, modèle et profil distant.
        key if key.starts_with("asr.") => {
            bail!("`{key}` se règle avec `nemo config asr` : {}", asr_command_for(key));
        }
        // Profil audio et débruitage vocal : `nemo config audio`.
        key if key.starts_with("audio.") => {
            bail!("`{key}` se règle avec `nemo config audio` : {}", audio_command_for(key));
        }
        _ => bail!("clé de default non prise en charge : {key}"),
    }
    Ok(())
}

/// Commande `nemo config asr` qui remplace `config defaults set` pour une clé ASR.
fn asr_command_for(key: &str) -> &'static str {
    match key {
        "asr.default_engine" => "`nemo config asr engine set <faster-whisper|whisper.cpp|remote>`",
        "asr.language" => "`nemo config asr set-language <auto|code>`",
        "asr.default_model" => "`nemo config asr local set-model <modèle>`",
        "asr.default_transcribe_set" => "`nemo config asr local transcribe-set set-default <id>`",
        "asr.timeout_seconds" => "`nemo config asr local set-timeout <secondes>`",
        "asr.whisper_cpp_program" => "`nemo config asr local set-whisper-cpp-program <programme>`",
        "asr.local.engine" => "`nemo config asr local set-engine <faster-whisper|whisper.cpp>`",
        "asr.remote.segment_seconds" => "`nemo config asr remote set-segment-seconds <secondes>`",
        "asr.legacy_model_reference" => {
            "réservée à la migration ; choisis un modèle du catalogue avec `nemo config asr local set-model`"
        }
        _ => "`nemo config asr --help`",
    }
}

/// Commande `nemo config audio` qui remplace `config defaults set` pour une clé audio.
fn audio_command_for(key: &str) -> &'static str {
    match key {
        "audio.profile" => "`nemo config audio set-profile <minimal|speech|lecture-room>`",
        "audio.voice_enhancement" => {
            "`nemo config audio voice-enhancement set <none|rnnoise|deep-filter>`"
        }
        "audio.rnnoise.model" | "audio.rnnoise.mix_percent" => {
            "`nemo config audio voice-enhancement rnnoise --model <modèle> --mix-percent <1-100>`"
        }
        "audio.deep_filter.attenuation_limit_db" | "audio.deep_filter.post_filter" => {
            "`nemo config audio voice-enhancement deep-filter --attenuation-limit-db <1-100> --post-filter <true|false>`"
        }
        _ => "`nemo config audio --help`",
    }
}

pub(crate) fn validate_ocr_languages(value: &str) -> Result<&'static str> {
    match value {
        "fra" => Ok("fra"),
        "eng" => Ok("eng"),
        "fra+eng" => Ok("fra+eng"),
        _ => bail!("langues OCR autorisées : fra, eng, fra+eng"),
    }
}

pub(crate) fn run_defaults_config(command: DefaultsCommand, json: bool) -> Result<()> {
    if matches!(command, DefaultsCommand::List) {
        let fields = serde_json::json!([
            {"key":"vault.path","type":"chemin","accepted":"chemin absolu"},
            {"key":"digest.detail_level","type":"enum","accepted":["concise","standard","detailed"]},
            {"key":"digest.temperature","type":"nombre","accepted":"nombre fini entre 0 et 2"},
            {"key":"digest.timeout_seconds","type":"entier","accepted":"1 à 600"},
            {"key":"digest.enrichment","type":"booléen","accepted":["true","false"]},
            {"key":"digest.compaction","type":"enum","accepted":["auto","normalisation","nettoyage","condensation"]},
            {"key":"question_generation.max_questions","type":"entier","accepted":"1 à 500"},
            {"key":"quiz.count","type":"entier","accepted":"1 à 100"},
            {"key":"quiz.repeat_after_days","type":"entier","accepted":"0 à 365"},
            {"key":"extract.ocr","type":"booléen","accepted":["true","false"]},
            {"key":"extract.ocr_languages","type":"enum","accepted":["fra","eng","fra+eng"]},
            {"key":"update.check","type":"booléen","accepted":["true","false"]},
            {"key":"notifications.enabled","type":"booléen","accepted":["true","false"]},
            {"key":"notifications.events","type":"liste","accepted":"task_completed, task_failed, input_required (séparés par des virgules)"},
            {"key":"notifications.min_task_seconds","type":"entier","accepted":"0 à 86400"},
            {"key":"notifications.input_wait_seconds","type":"entier","accepted":"0 à 3600"},
            {"key":"notifications.when_focus_unknown","type":"enum","accepted":["notify","skip"]},
            {"key":"notifications.backend","type":"enum","accepted":["auto","terminal","system"]},
            {"key":"notifications.focus_detection","type":"booléen","accepted":["true","false"]},
            {"key":"digest.model","type":"obsolète","accepted":"non modifiable ; configurer le modèle dans le profil fournisseur"},
            {"key":"digest.max_output_tokens","type":"obsolète","accepted":"non modifiable ; configurer les capacités dans le profil fournisseur"}
        ]);
        if json {
            emit(true, &fields)?;
        } else {
            let rows = fields
                .as_array()
                .context("catalogue des defaults invalide")?
                .iter()
                .map(|field| {
                    let accepted = field.get("accepted").context("valeur acceptée absente")?;
                    let accepted = match accepted {
                        serde_json::Value::Array(values) => values
                            .iter()
                            .map(|value| {
                                value.as_str().map_or_else(|| value.to_string(), str::to_owned)
                            })
                            .collect::<Vec<_>>()
                            .join(", "),
                        serde_json::Value::String(value) => value.clone(),
                        value => value.to_string(),
                    };
                    let constraint = field
                        .get("constraint")
                        .and_then(serde_json::Value::as_str)
                        .map_or_else(String::new, |value| format!(" ({value})"));
                    let key = field
                        .get("key")
                        .and_then(serde_json::Value::as_str)
                        .context("clé de default absente")?;
                    let value_type = field
                        .get("type")
                        .and_then(serde_json::Value::as_str)
                        .context("type de default absent")?;
                    Ok(vec![
                        key.to_owned(),
                        value_type.to_owned(),
                        format!("{accepted}{constraint}"),
                    ])
                })
                .collect::<Result<Vec<_>>>()?;
            let mut model = nemo_core::PresentationModel::with_title("Defaults configurables");
            let mut table = nemo_core::PresentationTable::new(["Clé", "Type", "Valeur"]);
            for row in rows {
                table.add_row(row);
            }
            model.add_table(table);
            emit_presentation(false, &model)?;
        }
        return Ok(());
    }
    let defaults_path = defaults_config_path()?;
    if let DefaultsCommand::Reset { key } = &command {
        // Le reset complet n'a pas besoin de lire l'ancien fichier ; le reset d'une clé la
        // retire avant toute validation. Les deux réparent un fichier devenu invalide.
        let mut defaults = match key {
            None => DefaultsRegistry::default(),
            Some(_) => read_defaults_unvalidated(&defaults_path)?,
        };
        // Les profils par défaut appartiennent au registre `nemo-ai`, une capacité à la
        // fois (`nemo config providers defaults`) : un reset de defaults n'y touche pas.
        defaults.reset(key.as_deref())?;
        save_defaults(&defaults_path, &defaults)?;
        return emit(
            json,
            &serde_json::json!({"status":"reset", "key":key, "remaining":defaults.values}),
        );
    }
    let providers_store = provider_config_store()?;
    let registry = load_provider_registry(&providers_store)?;
    let mut defaults = load_defaults(&defaults_path)?;
    match command {
        DefaultsCommand::List => bail!("la liste des defaults n'a pas été traitée"),
        DefaultsCommand::Show => {
            let digest_detail_level = effective_default_value(&defaults, "digest.detail_level")?;
            let question_generation_max_questions =
                effective_default_value(&defaults, "question_generation.max_questions")?;
            let quiz_count = effective_default_value(&defaults, "quiz.count")?;
            let quiz_repeat_after_days =
                effective_default_value(&defaults, "quiz.repeat_after_days")?;
            // Le Digest déclare `text_generation` : son profil est le défaut de
            // cette capacité, dont dépendent température et délai effectifs.
            let effective_provider = match registry.resolve_for(AiCapability::TextGeneration, None)
            {
                Ok(resolved) => serde_json::json!({
                    "value": resolved.profile.id,
                    "source": match resolved.source {
                        nemo_ai::DefaultSource::CapabilityDefault => "capability_default",
                        _ => "unique_compatible_profile",
                    },
                }),
                Err(error) => {
                    serde_json::json!({"value": null, "source": "ambiguous_or_missing", "detail": error.to_string()})
                }
            };
            let result = serde_json::json!({
                "config_file": defaults_path.display().to_string(),
                "configured": defaults.values.clone(),
                "effective": {
                    "vault.path": defaults.values.get("vault.path").cloned().unwrap_or_else(|| "non configuré".to_owned()),
                    "text_generation.provider": effective_provider.clone(),
                    "digest.model": "obsolète (ignoré) — modèle stocké dans le profil fournisseur",
                    "digest.detail_level": digest_detail_level,
                    "digest.temperature": defaults.values.get("digest.temperature").cloned().unwrap_or_else(|| effective_provider.get("value").and_then(serde_json::Value::as_str).and_then(|id| registry.get(id)).map(|profile| profile.temperature.to_string()).unwrap_or_else(|| format!("{} (profil)", nemo_config::defaults().llm.generation.temperature))),
                    "digest.max_output_tokens": "obsolète (ignoré) — budgets calculés depuis le profil fournisseur",
                    "digest.timeout_seconds": defaults.values.get("digest.timeout_seconds").cloned().unwrap_or_else(|| effective_provider.get("value").and_then(serde_json::Value::as_str).and_then(|id| registry.get(id)).map(|profile| profile.timeout_seconds.to_string()).unwrap_or_else(|| format!("{} (profil)", nemo_config::defaults().llm.generation.timeout_seconds))),
                    "digest.enrichment": resolve_digest_enrichment(None, &defaults)?.to_string(),
                    "question_generation.max_questions": question_generation_max_questions,
                    "quiz.count": quiz_count,
                    "quiz.repeat_after_days": quiz_repeat_after_days,
                    "extract.ocr": defaults.values.get("extract.ocr").cloned().unwrap_or_else(|| nemo_config::defaults().document_extraction.ocr.to_string()),
                    "extract.ocr_languages": defaults.values.get("extract.ocr_languages").cloned().unwrap_or_else(|| nemo_config::defaults().document_extraction.ocr_languages.clone()),
                    "update.check": defaults.values.get("update.check").cloned().unwrap_or_else(|| "true".to_owned()),
                    "notifications.enabled": effective_notification(&defaults, "notifications.enabled"),
                    "notifications.events": effective_notification(&defaults, "notifications.events"),
                    "notifications.min_task_seconds": effective_notification(&defaults, "notifications.min_task_seconds"),
                    "notifications.input_wait_seconds": effective_notification(&defaults, "notifications.input_wait_seconds"),
                    "notifications.when_focus_unknown": effective_notification(&defaults, "notifications.when_focus_unknown"),
                    "notifications.backend": effective_notification(&defaults, "notifications.backend"),
                    "notifications.focus_detection": effective_notification(&defaults, "notifications.focus_detection"),
                },
            });
            if json {
                emit(true, &result)?;
            } else {
                crate::nemo_println!("Defaults configurés (distincts du contexte courant)");
                if defaults.values.is_empty() {
                    crate::nemo_println!("  Aucun default explicite configuré.");
                } else {
                    for (key, value) in &defaults.values {
                        crate::nemo_println!("  {key} = {value}");
                    }
                }
                match effective_provider.get("value").and_then(serde_json::Value::as_str) {
                    Some(value) => crate::nemo_println!(
                        "Profil text_generation effectif : {value} ({}) — profils par défaut : `nemo config providers defaults show`",
                        effective_provider["source"].as_str().unwrap_or("unknown")
                    ),
                    None => crate::nemo_println!(
                        "Profil text_generation effectif : non résolu — {}",
                        effective_provider["detail"].as_str().unwrap_or("choisis un défaut")
                    ),
                }
                crate::nemo_println!(
                    "Vault effectif : {}",
                    result["effective"]["vault.path"].as_str().unwrap_or("non configuré")
                );
                crate::nemo_println!(
                    "Digest : modèle {} · température {} · budgets issus du profil provider · timeout {} s",
                    result["effective"]["digest.model"].as_str().unwrap_or("—"),
                    result["effective"]["digest.temperature"].as_str().unwrap_or("—"),
                    result["effective"]["digest.timeout_seconds"].as_str().unwrap_or("—")
                );
                crate::nemo_println!(
                    "Digest : détail {}",
                    result["effective"]["digest.detail_level"].as_str().unwrap_or(
                        nemo_config::defaults()
                            .user_defaults
                            .get("digest.detail_level")
                            .map(String::as_str)
                            .unwrap_or("")
                    )
                );
                crate::nemo_println!(
                    "Génération de questions : au plus {} questions candidates par génération",
                    result["effective"]["question_generation.max_questions"].as_str().unwrap_or(
                        nemo_config::defaults()
                            .user_defaults
                            .get("question_generation.max_questions")
                            .map(String::as_str)
                            .unwrap_or("")
                    )
                );
                crate::nemo_println!(
                    "Quiz : {} questions · répétition après {} jour(s)",
                    result["effective"]["quiz.count"].as_str().unwrap_or(
                        nemo_config::defaults()
                            .user_defaults
                            .get("quiz.count")
                            .map(String::as_str)
                            .unwrap_or("")
                    ),
                    result["effective"]["quiz.repeat_after_days"].as_str().unwrap_or(
                        nemo_config::defaults()
                            .user_defaults
                            .get("quiz.repeat_after_days")
                            .map(String::as_str)
                            .unwrap_or("")
                    )
                );
                crate::nemo_println!("ASR : configuration dans `nemo config asr show`.");
                crate::nemo_println!(
                    "OCR : {} · langues : {}",
                    result["effective"]["extract.ocr"].as_str().unwrap_or("—"),
                    result["effective"]["extract.ocr_languages"].as_str().unwrap_or(
                        nemo_config::defaults().document_extraction.ocr_languages.as_str()
                    )
                );
                crate::nemo_println!(
                    "Enrichissement pédagogique du digest : {}",
                    result["effective"]["digest.enrichment"].as_str().unwrap_or("false")
                );
                crate::nemo_println!(
                    "Vérification des mises à jour : {}",
                    result["effective"]["update.check"].as_str().unwrap_or("true")
                );
            }
        }
        DefaultsCommand::Set { key, value } => {
            validate_default_value(&key, &value)?;
            defaults.set(&key, &value)?;
            save_defaults(&defaults_path, &defaults)?;
            emit(
                json,
                &serde_json::json!({"status":"saved", "key":key, "value":value, "config":defaults_path.display().to_string()}),
            )?;
        }
        DefaultsCommand::Reset { .. } => bail!("le reset des defaults n'a pas été traité"),
    }
    Ok(())
}
