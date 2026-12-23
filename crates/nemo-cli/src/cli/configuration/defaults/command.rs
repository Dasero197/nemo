//! Commande `nemo config defaults` : validation des valeurs saisies et exécution des sous-commandes.
use super::*;

/// Vérifie une clé et sa valeur avant `config defaults set`. Les valeurs
/// acceptées viennent de `nemo_config::KEY_SPECS` ; une clé réglée par une autre
/// commande renvoie vers elle.
pub(crate) fn validate_default_value(key: &str, value: &str) -> Result<()> {
    if DefaultsRegistry::RETIRED_KEYS.contains(&key) {
        bail!(
            "`{key}` n'existe plus : une fonctionnalité utilise le profil par défaut de la capacité qu'elle déclare. Choisis-le avec `nemo config providers defaults set <capacité> <profil>`, ou passe `--provider` à la commande"
        );
    }
    if key.starts_with("transcription.") {
        bail!(
            "`{key}` appartient à l’ancienne configuration de transcription ; elle est migrée automatiquement vers `nemo config asr`. Les nouveaux réglages sont gérés par `nemo config asr` (voir `nemo config asr --help`)."
        );
    }
    let Some(spec) = nemo_config::key_spec(key) else {
        bail!("clé de default non prise en charge : {key}");
    };
    match spec.owner {
        nemo_config::KeyOwner::Defaults => spec.check(value).map_err(anyhow::Error::from),
        // Toute la configuration ASR vit sous `nemo config asr`, qui vérifie les
        // dépendances entre moteur, Transcribe Set, modèle et profil distant.
        nemo_config::KeyOwner::Asr | nemo_config::KeyOwner::Migration => {
            bail!("`{key}` se règle avec `nemo config asr` : {}", asr_command_for(key))
        }
        // Profil audio et débruitage vocal : `nemo config audio`.
        nemo_config::KeyOwner::Audio => {
            bail!("`{key}` se règle avec `nemo config audio` : {}", audio_command_for(key))
        }
        nemo_config::KeyOwner::Obsolete => bail!("{}", obsolete_key_reason(key)),
    }
}

/// Valeur effective d'un réglage de génération : la clé `defaults.toml` d'abord,
/// puis la valeur du profil résolu, enfin ce qu'un nouveau profil recevrait
/// (`ai.generation` des defaults livrés, jamais l'ancien bloc `llm`).
fn effective_generation_setting(
    defaults: &DefaultsRegistry,
    key: &str,
    profile_value: Option<String>,
    shipped: impl std::fmt::Display,
) -> String {
    defaults
        .values
        .get(key)
        .cloned()
        .or(profile_value)
        .unwrap_or_else(|| format!("{shipped} (profil)"))
}

/// Pourquoi une clé obsolète ne se règle plus, et ce qui la remplace.
fn obsolete_key_reason(key: &str) -> &'static str {
    match key {
        "digest.model" => {
            "digest.model est obsolète : renseigne le modèle directement dans `nemo config providers add` ; chaque modèle doit partager son profil avec ses propres capacités et ratios"
        }
        "digest.max_output_tokens" => {
            "digest.max_output_tokens est obsolète : configure les capacités et ratios avec `nemo config providers set-model-limits` et `nemo config providers set-budget-ratios`"
        }
        _ => "cette clé est obsolète et n'est plus modifiable",
    }
}

/// Ce que `config defaults list` affiche d'une clé obsolète.
fn obsolete_key_listing(key: &str) -> &'static str {
    match key {
        "digest.model" => "non modifiable ; configurer le modèle dans le profil fournisseur",
        "digest.max_output_tokens" => {
            "non modifiable ; configurer les capacités dans le profil fournisseur"
        }
        _ => "non modifiable",
    }
}

/// Catalogue de `config defaults list` : les clés réglées par `config defaults
/// set`, puis les clés obsolètes, dans l'ordre de `nemo_config::KEY_SPECS`.
pub(crate) fn defaults_catalogue() -> serde_json::Value {
    let settable = nemo_config::KEY_SPECS
        .iter()
        .filter(|spec| spec.owner == nemo_config::KeyOwner::Defaults)
        .map(|spec| {
            let accepted = spec.rule.choices().map_or_else(
                || serde_json::json!(spec.rule.describe()),
                |choices| serde_json::json!(choices),
            );
            serde_json::json!({"key": spec.key, "type": spec.rule.kind(), "accepted": accepted})
        });
    let obsolete = nemo_config::KEY_SPECS
        .iter()
        .filter(|spec| spec.owner == nemo_config::KeyOwner::Obsolete)
        .map(|spec| {
            serde_json::json!({"key": spec.key, "type": "obsolète", "accepted": obsolete_key_listing(spec.key)})
        });
    serde_json::Value::Array(settable.chain(obsolete).collect())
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
        let fields = defaults_catalogue();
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
        // Le reset complet n'a pas besoin de lire l'ancien fichier, mais en garde une
        // copie ; le reset d'une clé la retire avant toute validation. Les deux
        // réparent un fichier devenu invalide.
        let (mut defaults, backup) = match key {
            None => (DefaultsRegistry::default(), backup_defaults(&defaults_path)?),
            Some(_) => (read_defaults_unvalidated(&defaults_path)?, None),
        };
        // Les profils par défaut appartiennent au registre `nemo-ai`, une capacité à la
        // fois (`nemo config providers defaults`) : un reset de defaults n'y touche pas.
        defaults.reset(key.as_deref())?;
        if let Some(key) = key.as_deref().filter(|key| key.starts_with("workload.")) {
            // Retrouver la valeur livrée d'un seuil peut la placer au-delà de l'autre seuil
            // de la paire : même contrôle que pour `set`, avant l'écriture.
            resolve_workload_thresholds(&defaults).with_context(|| {
                format!("`{key}` n'est pas réinitialisé : change d'abord l'autre seuil de la paire")
            })?;
        }
        save_defaults(&defaults_path, &defaults)?;
        let mut sentences = vec![match key {
            Some(key) => format!("Le réglage `{key}` retrouve sa valeur par défaut."),
            None => "Tous les réglages explicites sont effacés ; les valeurs par défaut de Nemo s'appliquent."
                .to_owned(),
        }];
        if let Some(backup) = &backup {
            sentences.push(format!(
                "Une copie de l'ancien fichier est gardée dans {}.",
                backup.display()
            ));
        }
        if key.is_some() {
            sentences.push(format!(
                "{} autre(s) réglage(s) explicite(s) restent en place.",
                defaults.values.len()
            ));
        }
        return emit_saved(
            json,
            "Réglages réinitialisés",
            sentences,
            &serde_json::json!({
                "status": "reset",
                "key": key,
                "remaining": defaults.values,
                "backup": backup.map(|path| path.display().to_string()),
            }),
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
            let effective_profile = effective_provider
                .get("value")
                .and_then(serde_json::Value::as_str)
                .and_then(|id| registry.get(id));
            let result = serde_json::json!({
                "config_file": defaults_path.display().to_string(),
                "configured": defaults.values.clone(),
                "effective": {
                    "vault.path": defaults.values.get("vault.path").cloned().unwrap_or_else(|| "non configuré".to_owned()),
                    "text_generation.provider": effective_provider.clone(),
                    "digest.model": "obsolète (ignoré) — modèle stocké dans le profil fournisseur",
                    "digest.detail_level": digest_detail_level,
                    "digest.temperature": effective_generation_setting(&defaults, "digest.temperature", effective_profile.map(|profile| profile.temperature.to_string()), nemo_config::defaults().ai.generation.temperature),
                    "digest.max_output_tokens": "obsolète (ignoré) — budgets calculés depuis le profil fournisseur",
                    "digest.timeout_seconds": effective_generation_setting(&defaults, "digest.timeout_seconds", effective_profile.map(|profile| profile.timeout_seconds.to_string()), nemo_config::defaults().ai.generation.timeout_seconds),
                    "digest.enrichment": resolve_digest_enrichment(None, &defaults)?.to_string(),
                    "question_generation.max_questions": question_generation_max_questions,
                    "quiz.count": quiz_count,
                    "quiz.repeat_after_days": quiz_repeat_after_days,
                    "extract.ocr": defaults.values.get("extract.ocr").cloned().unwrap_or_else(|| nemo_config::defaults().document_extraction.ocr.to_string()),
                    "extract.ocr_languages": defaults.values.get("extract.ocr_languages").cloned().unwrap_or_else(|| nemo_config::defaults().document_extraction.ocr_languages.clone()),
                    "update.check": defaults.values.get("update.check").cloned().unwrap_or_else(|| "true".to_owned()),
                    "notifications.enabled": effective_user_default(&defaults, "notifications.enabled"),
                    "notifications.events": effective_user_default(&defaults, "notifications.events"),
                    "notifications.min_task_seconds": effective_user_default(&defaults, "notifications.min_task_seconds"),
                    "notifications.input_wait_seconds": effective_user_default(&defaults, "notifications.input_wait_seconds"),
                    "notifications.when_focus_unknown": effective_user_default(&defaults, "notifications.when_focus_unknown"),
                    "notifications.backend": effective_user_default(&defaults, "notifications.backend"),
                    "notifications.focus_detection": effective_user_default(&defaults, "notifications.focus_detection"),
                    "onboarding.postpone_hours": effective_user_default(&defaults, "onboarding.postpone_hours"),
                    "workload.warn_calls": effective_user_default(&defaults, "workload.warn_calls"),
                    "workload.confirm_calls": effective_user_default(&defaults, "workload.confirm_calls"),
                    "workload.warn_amplification": effective_user_default(&defaults, "workload.warn_amplification"),
                    "workload.confirm_amplification": effective_user_default(&defaults, "workload.confirm_amplification"),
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
                    result["effective"]["digest.temperature"]
                        .as_str()
                        .map_or_else(|| "—".to_owned(), decimal_comma_text),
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
                    "Génération de questions : au plus {} par génération",
                    counted_setting(
                        result["effective"]["question_generation.max_questions"]
                            .as_str()
                            .unwrap_or(
                                nemo_config::defaults()
                                    .user_defaults
                                    .get("question_generation.max_questions")
                                    .map_or("", String::as_str)
                            ),
                        "question candidate",
                        "questions candidates",
                    )
                );
                crate::nemo_println!(
                    "Quiz : {} · répétition après {}",
                    counted_setting(
                        result["effective"]["quiz.count"].as_str().unwrap_or(
                            nemo_config::defaults()
                                .user_defaults
                                .get("quiz.count")
                                .map_or("", String::as_str)
                        ),
                        "question",
                        "questions",
                    ),
                    counted_setting(
                        result["effective"]["quiz.repeat_after_days"].as_str().unwrap_or(
                            nemo_config::defaults()
                                .user_defaults
                                .get("quiz.repeat_after_days")
                                .map_or("", String::as_str)
                        ),
                        "jour",
                        "jours",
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
            // La valeur enregistrée est la forme normalisée (point décimal) : c'est elle que
            // le `--json` rend ; le texte lisible l'écrit avec la virgule du français.
            let value = defaults.values.get(&key).cloned().unwrap_or(value);
            if key.starts_with("workload.") {
                // Une paire de seuils incohérente ferait échouer chaque digest, suggestion
                // et génération de questions : elle est refusée ici, avant l'écriture.
                resolve_workload_thresholds(&defaults).with_context(|| {
                    format!(
                        "`{key}` {value} n'est pas enregistré : change d'abord l'autre seuil de la paire"
                    )
                })?;
            }
            save_defaults(&defaults_path, &defaults)?;
            emit_saved(
                json,
                "Réglage enregistré",
                vec![
                    format!("Réglage `{key}` : {}.", decimal_comma_text(&value)),
                    format!("Il est écrit dans {}.", defaults_path.display()),
                ],
                &serde_json::json!({"status":"saved", "key":key, "value":value, "config":defaults_path.display().to_string()}),
            )?;
        }
        DefaultsCommand::Reset { .. } => bail!("le reset des defaults n'a pas été traité"),
    }
    Ok(())
}

/// Un réglage entier suivi de son nom accordé (`1 jour`, `3 jours`) ; une valeur qui n'est pas
/// un entier reste telle quelle, au pluriel.
fn counted_setting(value: &str, singular: &str, plural: &str) -> String {
    value.trim().parse::<u64>().map_or_else(
        |_| format!("{value} {plural}"),
        |count| nemo_core::count_noun(count, singular, plural),
    )
}

#[cfg(test)]
mod generation_setting_tests {
    use super::*;

    fn registry_with(key: &str, value: &str) -> DefaultsRegistry {
        let mut defaults = DefaultsRegistry::default();
        defaults.values.insert(key.to_owned(), value.to_owned());
        defaults
    }

    #[test]
    fn configured_key_wins_over_profile_and_shipped() {
        let defaults = registry_with("digest.temperature", "0.7");
        let value = effective_generation_setting(
            &defaults,
            "digest.temperature",
            Some("0.2".to_owned()),
            0.1,
        );
        assert_eq!(value, "0.7");
    }

    #[test]
    fn profile_value_wins_over_shipped() {
        let value = effective_generation_setting(
            &DefaultsRegistry::default(),
            "digest.timeout_seconds",
            Some("45".to_owned()),
            90,
        );
        assert_eq!(value, "45");
    }

    #[test]
    fn without_profile_the_new_profile_defaults_are_shown() {
        let shipped = &nemo_config::defaults().ai.generation;
        let value = effective_generation_setting(
            &DefaultsRegistry::default(),
            "digest.timeout_seconds",
            None,
            shipped.timeout_seconds,
        );
        assert_eq!(value, format!("{} (profil)", shipped.timeout_seconds));
    }

    #[test]
    fn obsolete_key_messages_cite_existing_commands() {
        use clap::CommandFactory;
        let keys = ["digest.model", "digest.max_output_tokens"];
        for key in keys {
            let message = obsolete_key_reason(key);
            for command in message.split('`').skip(1).step_by(2) {
                let mut words = command.split_whitespace();
                assert_eq!(words.next(), Some("nemo"), "{key} : {command}");
                let mut current = crate::cli::Cli::command();
                for word in words {
                    current = current
                        .find_subcommand(word)
                        .unwrap_or_else(|| panic!("{key} cite une commande inconnue : {command}"))
                        .clone();
                }
            }
        }
    }

    #[test]
    fn a_setting_agrees_with_its_noun() {
        assert_eq!(counted_setting("1", "jour", "jours"), "1 jour");
        assert_eq!(counted_setting("0", "jour", "jours"), "0 jour");
        assert_eq!(counted_setting("10", "question", "questions"), "10 questions");
        assert_eq!(counted_setting("", "jour", "jours"), " jours");
    }
}
