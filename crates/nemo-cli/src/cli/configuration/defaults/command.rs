//! Commande `nemo config defaults` : validation des valeurs saisies et exécution des sous-commandes.
use super::*;

pub(crate) fn validate_default_value(
    key: &str,
    value: &str,
    registry: &ProviderRegistry,
) -> Result<()> {
    match key {
        "vault.path" => {
            let path = Path::new(value);
            if !path.is_absolute() {
                bail!("vault.path doit être un chemin absolu");
            }
        }
        "digest.provider"
        | "compaction.provider"
        | "compaction.nettoyage.provider"
        | "compaction.condensation.provider" => {
            if registry.get(value).is_none() {
                bail!(
                    "profil fournisseur `{value}` introuvable ; consulte `nemo config providers list`"
                );
            }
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
                "`{key}` appartient à l’ancienne configuration de transcription ; elle est migrée automatiquement vers `nemo config asr`. Les nouveaux réglages sont gérés par `nemo config asr engine`, `model` et `transcribe-set`."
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
        // Ces deux choix dépendent l'un de l'autre et, pour `remote`, d'un profil de
        // transcription : seules les commandes `config asr` savent les vérifier ensemble.
        "asr.default_engine" => {
            bail!(
                "asr.default_engine se règle avec `nemo config asr engine set <faster-whisper|whisper.cpp|remote>`, qui vérifie le Transcribe Set et le profil distant"
            );
        }
        "asr.remote.provider" => {
            let profile = registry.get(value).with_context(|| {
                format!(
                    "profil fournisseur `{value}` introuvable ; consulte `nemo config providers list`"
                )
            })?;
            if !profile.supports(AiCapability::Transcription) {
                bail!(
                    "le profil `{value}` ne déclare pas la capacité transcription ; ajoute `--capability transcription` à `nemo config providers add`"
                );
            }
        }
        "asr.remote.segment_seconds" => {
            let seconds = value
                .trim()
                .parse::<u64>()
                .context("asr.remote.segment_seconds doit être un entier")?;
            if !nemo_core::REMOTE_SEGMENT_SECONDS_RANGE.contains(&seconds) {
                bail!("asr.remote.segment_seconds doit être compris entre 60 et 1800");
            }
        }
        "asr.default_model" => {
            if !matches!(value, "tiny" | "base" | "small" | "medium" | "large-v3") {
                bail!("asr.default_model doit être un ID du catalogue ASR");
            }
        }
        "asr.default_transcribe_set" => {
            bail!(
                "asr.default_transcribe_set se règle avec `nemo config asr transcribe-set set-default <id>`, qui vérifie que le set existe et convient au moteur"
            );
        }
        "asr.language" => {
            let normalized = value.trim();
            if normalized != "auto"
                && (!(2..=3).contains(&normalized.len())
                    || !normalized.bytes().all(|byte| byte.is_ascii_alphabetic()))
            {
                bail!("asr.language doit être auto ou un code alphanumérique court");
            }
        }
        "asr.timeout_seconds" => {
            let seconds =
                value.trim().parse::<u64>().context("asr.timeout_seconds doit être un entier")?;
            if !(1..=86_400).contains(&seconds) {
                bail!("asr.timeout_seconds doit être compris entre 1 et 86400");
            }
        }
        "asr.whisper_cpp_program" => {
            if value.trim().is_empty()
                || value.chars().count() > 2_048
                || value.chars().any(char::is_control)
            {
                bail!("asr.whisper_cpp_program doit être un nom ou chemin d’exécutable valide");
            }
        }
        "asr.legacy_model_reference" => {
            bail!(
                "asr.legacy_model_reference est réservé à la migration ; utilise `nemo config asr model set-default` après avoir choisi un modèle du catalogue"
            );
        }
        _ => bail!("clé de default non prise en charge : {key}"),
    }
    Ok(())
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
        let registry = load_provider_registry(&provider_config_store()?)?;
        let provider_ids =
            registry.providers.iter().map(|profile| profile.id.as_str()).collect::<Vec<_>>();
        let fields = serde_json::json!([
            {"key":"vault.path","type":"chemin","accepted":"chemin absolu"},
            {"key":"digest.provider","type":"identifiant","accepted":provider_ids,"constraint":"ID d'un profil configuré"},
            {"key":"digest.detail_level","type":"enum","accepted":["concise","standard","detailed"]},
            {"key":"digest.temperature","type":"nombre","accepted":"nombre fini entre 0 et 2"},
            {"key":"digest.timeout_seconds","type":"entier","accepted":"1 à 600"},
            {"key":"digest.enrichment","type":"booléen","accepted":["true","false"]},
            {"key":"digest.compaction","type":"enum","accepted":["auto","normalisation","nettoyage","condensation"]},
            {"key":"compaction.provider","type":"identifiant","accepted":provider_ids,"constraint":"ID d'un profil configuré"},
            {"key":"compaction.nettoyage.provider","type":"identifiant","accepted":provider_ids,"constraint":"ID d'un profil configuré"},
            {"key":"compaction.condensation.provider","type":"identifiant","accepted":provider_ids,"constraint":"ID d'un profil configuré"},
            {"key":"question_generation.max_questions","type":"entier","accepted":"1 à 500"},
            {"key":"quiz.count","type":"entier","accepted":"1 à 100"},
            {"key":"quiz.repeat_after_days","type":"entier","accepted":"0 à 365"},
            {"key":"asr.default_engine","type":"enum","accepted":["faster-whisper","whisper.cpp","remote"],"set_with":"nemo config asr engine set"},
            {"key":"asr.remote.provider","type":"identifiant","accepted":provider_ids,"constraint":"ID d'un profil configuré avec la capacité transcription (Gemini)"},
            {"key":"asr.remote.segment_seconds","type":"entier","accepted":"60 à 1800"},
            {"key":"asr.default_model","type":"enum","accepted":["tiny","base","small","medium","large-v3"]},
            {"key":"asr.default_transcribe_set","type":"identifiant","accepted":"slug de 1 à 48 caractères","set_with":"nemo config asr transcribe-set set-default"},
            {"key":"asr.language","type":"code de langue","accepted":"auto ou code ISO de deux ou trois lettres"},
            {"key":"asr.timeout_seconds","type":"entier","accepted":"1 à 86400"},
            {"key":"asr.whisper_cpp_program","type":"exécutable","accepted":"nom ou chemin d’exécutable sans caractère de contrôle"},
            {"key":"asr.legacy_model_reference","type":"référence historique","accepted":"réservée à la migration, non utilisée"},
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
        // Le fournisseur par défaut du registre (capacité `text_generation`) sert aussi
        // aux questions, aux topics et à la compaction : il se change avec
        // `nemo config providers use`, jamais en effet de bord d'un reset de defaults.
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
            let asr_preferences = nemo_core::AsrPreferences::from_layers(
                &nemo_config::defaults().user_defaults,
                &defaults.values,
            )
            .context("résolution des préférences ASR effectives")?;
            let transcribe_set_store = nemo_asr::TranscribeSetStore::new(
                nemo_config::user_config_directory()?.join("transcribe-sets"),
            );
            let asr_threads =
                match transcribe_set_store.load(&asr_preferences.default_transcribe_set) {
                    Ok(set) => set.common.execution.threads.to_string(),
                    Err(error) => format!("indisponible ({error})"),
                };
            let legacy_model_reference = defaults
                .values
                .get("asr.legacy_model_reference")
                .cloned()
                .unwrap_or_else(|| "aucune".to_owned());
            let available =
                registry.providers.iter().map(|profile| profile.id.clone()).collect::<Vec<_>>();
            let effective_provider = if available.is_empty() {
                serde_json::json!({"value": null, "source": "none", "detail": "aucun fournisseur configuré"})
            } else {
                match defaults.resolve(
                    "digest.provider",
                    None,
                    registry.default_provider.as_deref(),
                    &available,
                ) {
                    Ok(resolved) => {
                        serde_json::json!({"value": resolved.value, "source": resolved.source})
                    }
                    Err(error) => {
                        serde_json::json!({"value": null, "source": "ambiguous_or_missing", "detail": error.to_string()})
                    }
                }
            };
            let result = serde_json::json!({
                "config_file": defaults_path.display().to_string(),
                "configured": defaults.values.clone(),
                "effective": {
                    "vault.path": defaults.values.get("vault.path").cloned().unwrap_or_else(|| "non configuré".to_owned()),
                    "digest.provider": effective_provider.clone(),
                    "digest.model": "obsolète (ignoré) — modèle stocké dans le profil fournisseur",
                    "digest.detail_level": digest_detail_level,
                    "digest.temperature": defaults.values.get("digest.temperature").cloned().unwrap_or_else(|| effective_provider.get("value").and_then(serde_json::Value::as_str).and_then(|id| registry.get(id)).map(|profile| profile.temperature.to_string()).unwrap_or_else(|| format!("{} (profil)", nemo_config::defaults().llm.generation.temperature))),
                    "digest.max_output_tokens": "obsolète (ignoré) — budgets calculés depuis le profil fournisseur",
                    "digest.timeout_seconds": defaults.values.get("digest.timeout_seconds").cloned().unwrap_or_else(|| effective_provider.get("value").and_then(serde_json::Value::as_str).and_then(|id| registry.get(id)).map(|profile| profile.timeout_seconds.to_string()).unwrap_or_else(|| format!("{} (profil)", nemo_config::defaults().llm.generation.timeout_seconds))),
                    "digest.enrichment": resolve_digest_enrichment(None, &defaults)?.to_string(),
                    "question_generation.max_questions": question_generation_max_questions,
                    "quiz.count": quiz_count,
                    "quiz.repeat_after_days": quiz_repeat_after_days,
                    "asr.default_engine": asr_preferences.default_engine.as_str(),
                    "asr.default_model": asr_preferences.default_model.as_str(),
                    "asr.default_transcribe_set": asr_preferences.default_transcribe_set,
                    "asr.language": asr_preferences.language,
                    "asr.timeout_seconds": asr_preferences.timeout_seconds.to_string(),
                    "asr.whisper_cpp_program": asr_preferences.whisper_cpp_program,
                    "asr.threads": asr_threads,
                    "asr.legacy_model_reference": legacy_model_reference,
                    "asr.remote.provider": asr_preferences.remote_provider,
                    "asr.remote.segment_seconds": asr_preferences.remote_segment_seconds.to_string(),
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
                        "Fournisseur digest effectif : {value} ({})",
                        effective_provider["source"].as_str().unwrap_or("unknown")
                    ),
                    None => crate::nemo_println!(
                        "Fournisseur digest effectif : non résolu — {}",
                        effective_provider["detail"].as_str().unwrap_or("configure un default")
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
                crate::nemo_println!(
                    "ASR : {} · modèle {} · set {} · {} threads · langue {} · timeout {} s",
                    result["effective"]["asr.default_engine"].as_str().unwrap_or("—"),
                    result["effective"]["asr.default_model"].as_str().unwrap_or("—"),
                    result["effective"]["asr.default_transcribe_set"].as_str().unwrap_or("—"),
                    result["effective"]["asr.threads"].as_str().unwrap_or("—"),
                    result["effective"]["asr.language"].as_str().unwrap_or("—"),
                    result["effective"]["asr.timeout_seconds"].as_str().unwrap_or("—")
                );
                if result["effective"]["asr.legacy_model_reference"] != "aucune" {
                    crate::nemo_println!(
                        "Ancienne référence de modèle inactive : {} (choisis un modèle du catalogue avec `nemo config asr model set-default`).",
                        result["effective"]["asr.legacy_model_reference"].as_str().unwrap_or("—")
                    );
                }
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
            validate_default_value(&key, &value, &registry)?;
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
